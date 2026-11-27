//! Time zones as POSIX TZ strings, read from the system's zone files.
//!
//! Every TZif zone file (version 2 or later) ends with the zone's rule as a POSIX TZ
//! string, e.g. `CET-1CEST,M3.5.0,M10.5.0/3`. That one line is all the device needs
//! to follow daylight saving by itself.

use std::path::Path;

use anyhow::{Context, Result, bail};

/// This computer's zone, from `/etc/localtime`.
pub fn local() -> Option<String> {
    footer(&std::fs::read("/etc/localtime").ok()?)
}

/// A zone by name (`Europe/London`) from the system's zone files, or a POSIX TZ
/// string as given (the device checks it).
pub fn lookup(name: &str) -> Result<String> {
    // Zone names never contain commas or angle brackets; TZ strings with rules do.
    let tz_string = name.contains(',') || name.starts_with('<');
    if !tz_string {
        for dir in ["/usr/share/zoneinfo", "/var/db/timezone/zoneinfo"] {
            let path = Path::new(dir).join(name);
            if let Ok(data) = std::fs::read(&path) {
                return footer(&data).with_context(|| {
                    format!("{} has no TZ rule (old zone file?)", path.display())
                });
            }
        }
        if name.contains('/') {
            bail!("unknown time zone {name:?} (try a name like Europe/Berlin, or a TZ string)");
        }
    }
    Ok(name.to_string())
}

/// A fixed offset (minutes east of UTC) as a TZ string. POSIX flips the sign.
pub fn fixed(offset_min: i32) -> String {
    let (sign, m) = (if offset_min > 0 { '-' } else { '+' }, offset_min.unsigned_abs());
    format!("<UTC>{sign}{}:{:02}", m / 60, m % 60)
}

/// The TZ string at the end of a TZif file.
fn footer(data: &[u8]) -> Option<String> {
    if !data.starts_with(b"TZif") || data.get(4).is_none_or(|&v| v < b'2') {
        return None;
    }
    let body = data.strip_suffix(b"\n")?;
    let start = body.iter().rposition(|&b| b == b'\n')? + 1;
    let tz = std::str::from_utf8(&body[start..]).ok()?;
    (!tz.is_empty() && tz.is_ascii()).then(|| tz.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_the_rule_from_zone_files() {
        // These exist on macOS and most Linux systems.
        assert_eq!(lookup("Europe/Berlin").unwrap(), "CET-1CEST,M3.5.0,M10.5.0/3");
        assert_eq!(lookup("Asia/Kolkata").unwrap(), "IST-5:30");
        assert!(lookup("Mars/Olympus").is_err());
        assert!(local().is_some(), "this computer has a zone");
    }

    #[test]
    fn tz_strings_pass_through() {
        assert_eq!(lookup("GMT0BST,M3.5.0/1,M10.5.0").unwrap(), "GMT0BST,M3.5.0/1,M10.5.0");
        assert_eq!(lookup("IST-5:30").unwrap(), "IST-5:30", "no rule, no slash");
        assert_eq!(
            lookup("<-02>2<-01>,M3.5.0/-1,M10.5.0/0").unwrap(),
            "<-02>2<-01>,M3.5.0/-1,M10.5.0/0"
        );
    }

    #[test]
    fn fixed_offsets() {
        assert_eq!(fixed(60), "<UTC>-1:00");
        assert_eq!(fixed(-210), "<UTC>+3:30");
        assert_eq!(fixed(0), "<UTC>+0:00");
    }

    #[test]
    fn footer_needs_a_v2_file() {
        assert_eq!(footer(b"TZif2....\nCET-1\n"), Some("CET-1".into()));
        assert_eq!(footer(b"TZif\0....\nCET-1\n"), None, "version 1 has no footer");
        assert_eq!(footer(b"hello\nCET-1\n"), None);
    }
}
