//! The CLI's own files, in `~/.config/magicbar/` (or `$XDG_CONFIG_HOME/magicbar`, or
//! `$MAGICBAR_CONFIG_DIR`):
//!
//! - `key`: this CLI's secret X25519 key, made on first use (only readable by you)
//! - `devices.toml`: devices reached through a server, by name

use std::collections::BTreeMap;
use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};

use anyhow::{Context, Result, bail};
use serde::{Deserialize, Serialize};

/// Names that are commands, so they can't name a device.
pub const RESERVED: &[&str] = &["usb", "devices", "login", "logout", "help"];

/// Where the CLI keeps its files.
pub fn dir() -> PathBuf {
    if let Some(dir) = std::env::var_os("MAGICBAR_CONFIG_DIR") {
        return PathBuf::from(dir);
    }
    if let Some(xdg) = std::env::var_os("XDG_CONFIG_HOME").filter(|v| !v.is_empty()) {
        return PathBuf::from(xdg).join("magicbar");
    }
    let home = std::env::var_os("HOME").unwrap_or_default();
    PathBuf::from(home).join(".config").join("magicbar")
}

/// This CLI's key pair: (secret, public). Made and saved on first use.
pub fn cli_key(dir: &Path) -> Result<([u8; 32], [u8; 32])> {
    let path = dir.join("key");
    let secret: [u8; 32] = match fs::read(&path) {
        Ok(bytes) => bytes
            .try_into()
            .map_err(|_| anyhow::anyhow!("{} isn't a 32-byte key", path.display()))?,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            let mut secret = [0u8; 32];
            getrandom::fill(&mut secret).map_err(|e| anyhow::anyhow!("no randomness: {e}"))?;
            write_private(&path, &secret)?;
            secret
        }
        Err(e) => return Err(e).with_context(|| format!("reading {}", path.display())),
    };
    let public =
        x25519_dalek::PublicKey::from(&x25519_dalek::StaticSecret::from(secret)).to_bytes();
    Ok((secret, public))
}

/// Write `data` to a new file that only you can read.
fn write_private(path: &Path, data: &[u8]) -> Result<()> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).with_context(|| format!("creating {}", parent.display()))?;
    }
    let mut options = fs::OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    let mut file = options.open(path).with_context(|| format!("creating {}", path.display()))?;
    file.write_all(data)?;
    Ok(())
}

/// A device reached through a server.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Known {
    /// Its public key, hex.
    pub key: String,
    /// The server it's reached through, `host:port`.
    pub server: String,
    /// That server's public key, hex.
    pub server_key: String,
}

/// `devices.toml`.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Devices {
    /// By name.
    #[serde(default)]
    pub devices: BTreeMap<String, Known>,
}

impl Devices {
    /// Read `devices.toml` from `dir`; empty if there's none yet.
    pub fn load(dir: &Path) -> Result<Self> {
        let path = dir.join("devices.toml");
        match fs::read_to_string(&path) {
            Ok(text) => {
                toml::from_str(&text).with_context(|| format!("reading {}", path.display()))
            }
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(Self::default()),
            Err(e) => Err(e).with_context(|| format!("reading {}", path.display())),
        }
    }

    /// Write `devices.toml` to `dir`.
    pub fn save(&self, dir: &Path) -> Result<()> {
        fs::create_dir_all(dir).with_context(|| format!("creating {}", dir.display()))?;
        let path = dir.join("devices.toml");
        fs::write(&path, toml::to_string_pretty(self)?)
            .with_context(|| format!("writing {}", path.display()))
    }

    /// Add or replace a device. Names must be usable on the command line.
    pub fn insert(&mut self, name: &str, known: Known) -> Result<()> {
        check_name(name)?;
        self.devices.insert(name.to_string(), known);
        Ok(())
    }
}

/// A device name: short, simple, and not a command.
pub fn check_name(name: &str) -> Result<()> {
    if RESERVED.contains(&name) || name.starts_with("usb:") {
        bail!("{name:?} is a command, so it can't name a device");
    }
    let ok = !name.is_empty()
        && name.len() <= 32
        && name.chars().all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
        && !name.starts_with('-');
    if !ok {
        bail!("device names are letters, digits, '-' and '_', at most 32 (got {name:?})");
    }
    Ok(())
}

/// Bytes as lower-case hex.
pub fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

/// A 32-byte key from 64 hex digits.
pub fn unhex(text: &str) -> Result<[u8; 32]> {
    let text = text.trim();
    if text.len() != 64 || !text.is_ascii() {
        bail!("expected a key: 64 hex digits");
    }
    let mut key = [0u8; 32];
    for (i, byte) in key.iter_mut().enumerate() {
        *byte = u8::from_str_radix(&text[2 * i..2 * i + 2], 16)
            .map_err(|_| anyhow::anyhow!("expected hex digits"))?;
    }
    Ok(key)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn key_is_made_once_and_kept_private() {
        let dir = tempfile::tempdir().unwrap();
        let (secret, public) = cli_key(dir.path()).unwrap();
        assert_eq!(cli_key(dir.path()).unwrap(), (secret, public), "same key the second time");
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = fs::metadata(dir.path().join("key")).unwrap().permissions().mode();
            assert_eq!(mode & 0o777, 0o600);
        }
    }

    #[test]
    fn devices_round_trip() {
        let dir = tempfile::tempdir().unwrap();
        assert_eq!(Devices::load(dir.path()).unwrap(), Devices::default(), "none yet");
        let mut devices = Devices::default();
        let known = Known {
            key: hex(&[0xab; 32]),
            server: "magicbar.example:7700".into(),
            server_key: hex(&[0xcd; 32]),
        };
        devices.insert("desk", known.clone()).unwrap();
        devices.save(dir.path()).unwrap();
        let back = Devices::load(dir.path()).unwrap();
        assert_eq!(back.devices.get("desk"), Some(&known));
        println!("{}", fs::read_to_string(dir.path().join("devices.toml")).unwrap());
    }

    #[test]
    fn hex_round_trip() {
        let key = [0x0f; 32];
        assert_eq!(unhex(&hex(&key)).unwrap(), key);
        assert!(unhex("abc").is_err());
        assert!(unhex(&"zz".repeat(32)).is_err());
    }

    #[test]
    fn names() {
        for ok in ["desk", "office-2", "my_bar"] {
            assert!(check_name(ok).is_ok(), "{ok}");
        }
        for bad in ["usb", "devices", "usb:2", "", "-x", "a b", "kitchen!"] {
            assert!(check_name(bad).is_err(), "{bad:?}");
        }
    }
}
