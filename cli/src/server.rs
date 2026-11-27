//! `magicbar <device> server …`, logging in (`magicbar usb login NAME`, `magicbar login
//! NAME CODE`), and who's logged in (`magicbar NAME logins`, `… logout`).

use std::time::{Duration, Instant};

use anyhow::{Context, Result, bail};
use magicbar_protocol::link::LoginResult;
use magicbar_protocol::{
    Address, Error, LinkState, Name, Request, Response, ServerInfo, fingerprint,
};

use crate::remote::Remote;

use crate::config::{self, Known};
use crate::device::Target;

fn fetch(device: &mut crate::device::Device) -> Result<ServerInfo> {
    match device.request(&Request::ServerStatus)? {
        Response::Server(info) => Ok(info),
        other => bail!("unexpected answer: {other:?}"),
    }
}

fn describe(info: &ServerInfo) -> String {
    if info.address.is_empty() {
        return "no server set (magicbar usb server set HOST:PORT KEY)".into();
    }
    let state = match &info.state {
        LinkState::Off => "waiting for the network".to_string(),
        LinkState::Connecting => "connecting".to_string(),
        LinkState::Connected => "connected".to_string(),
        LinkState::Retrying(why) => format!("{why} (retrying)"),
    };
    format!("{}  key {}  {state}", info.address, fingerprint(&info.key))
}

/// `magicbar <device> server`.
pub fn status(target: &Target) -> Result<()> {
    let mut device = target.open()?;
    println!("{}", describe(&fetch(&mut device)?));
    Ok(())
}

/// `magicbar usb server set ADDRESS KEY`.
pub fn set(target: &Target, address: &str, key: Option<&str>) -> Result<()> {
    let (address, key) = if address == "none" {
        (Address::new(), [0u8; 32])
    } else {
        let Some(key) = key else {
            bail!("the server's key is needed too: it's printed when magicbar-server starts")
        };
        let address = Address::try_from(address)
            .map_err(|_| anyhow::anyhow!("address too long (at most 64 characters)"))?;
        (address, config::unhex(key)?)
    };
    let mut device = target.open()?;
    if !device.is_usb() {
        bail!("changing the server only works over USB");
    }
    match device.request(&Request::ServerSet { address, key })? {
        Response::Done => {}
        other => bail!("unexpected answer: {other:?}"),
    }
    // Follow along for a moment.
    let start = Instant::now();
    let mut last = String::new();
    loop {
        let info = fetch(&mut device)?;
        let line = describe(&info);
        if line != last {
            println!("{line}");
            last = line;
        }
        if info.address.is_empty()
            || info.state == LinkState::Connected
            || start.elapsed() > Duration::from_secs(15)
        {
            return Ok(());
        }
        std::thread::sleep(Duration::from_millis(500));
    }
}

/// `magicbar usb login NAME`: the device vouches for this CLI to its server, and the
/// CLI remembers the device as NAME.
pub fn login(target: &Target, name: &str, label: Option<&str>) -> Result<()> {
    config::check_name(name)?;
    let dir = config::dir();
    let (_, cli_key) = config::cli_key(&dir)?;
    let mut device = target.open()?;
    if !device.is_usb() {
        bail!("logging in this way needs the board on USB: magicbar usb login {name}");
    }
    let Response::Info(info) = device.request(&Request::Info)? else { bail!("unexpected answer") };
    let server = fetch(&mut device)?;
    if server.address.is_empty() {
        bail!("the board has no server set: magicbar usb server set HOST:PORT KEY");
    }
    if server.state != LinkState::Connected {
        bail!("the board isn't connected to its server ({})", describe(&server));
    }

    let label = label_or_hostname(label);
    match device.request(&Request::AddLogin { cli_key, name: label.clone() })? {
        Response::Done => {}
        Response::Error(Error::NotConnected) => {
            bail!("the board lost its server connection; try again")
        }
        other => bail!("unexpected answer: {other:?}"),
    }

    let mut devices = config::Devices::load(&dir)?;
    devices.insert(
        name,
        Known {
            key: config::hex(&info.device_key),
            server: server.address.to_string(),
            server_key: config::hex(&server.key),
        },
    )?;
    devices.save(&dir)?;
    drop(device);

    // Check it works through the server (the login takes a moment to arrive there).
    let named = Target::Named(name.to_string());
    let start = Instant::now();
    loop {
        match named.open() {
            Ok(_) => {
                println!(
                    "logged in: `magicbar {name} …` now goes through {} (as {label})",
                    server.address
                );
                return Ok(());
            }
            Err(e) if start.elapsed() > Duration::from_secs(5) => {
                bail!("saved as {name}, but reaching it through the server failed: {e:#}")
            }
            Err(_) => std::thread::sleep(Duration::from_millis(300)),
        }
    }
}

/// What the device calls this CLI: `label`, or this computer's name (at most 16
/// characters).
fn label_or_hostname(label: Option<&str>) -> Name {
    let label = label
        .map(str::to_string)
        .unwrap_or_else(|| gethostname::gethostname().to_string_lossy().into_owned());
    Name::try_from(label.chars().take(16).collect::<String>().as_str()).unwrap_or_default()
}

/// `magicbar login NAME CODE`: log in with the code shown in the device's Network
/// app; someone at the device accepts (hold C).
pub fn login_with_code(
    name: &str,
    code: &str,
    server: Option<&str>,
    server_key: Option<&str>,
    label: Option<&str>,
) -> Result<()> {
    config::check_name(name)?;
    if magicbar_protocol::link::normalize_code(code).is_none() {
        bail!(
            "{code:?} isn't a login code: it looks like 7Q2K-M9XD-4H6P (Network app, after the server status)"
        );
    }
    let dir = config::dir();
    let devices = config::Devices::load(&dir)?;
    let (server, server_key) = match (server, server_key) {
        (Some(s), Some(k)) => (s.to_string(), config::unhex(k)?),
        (Some(_), None) | (None, Some(_)) => bail!("give both --server and --server-key"),
        (None, None) => {
            // The server we already use, if there's just one.
            let mut known: Vec<(&str, &str)> = devices
                .devices
                .values()
                .map(|d| (d.server.as_str(), d.server_key.as_str()))
                .collect();
            known.sort();
            known.dedup();
            match known.as_slice() {
                [(s, k)] => (s.to_string(), config::unhex(k)?),
                [] => bail!(
                    "which server? --server HOST:PORT --server-key KEY (printed when magicbar-server starts)"
                ),
                _ => bail!(
                    "several servers known: say which with --server HOST:PORT --server-key KEY"
                ),
            }
        }
    };

    let (secret, _) = config::cli_key(&dir)?;
    let label = label_or_hostname(label);
    let mut remote = Remote::connect(&server, &server_key, &secret, [0; 32], name)?;
    println!("asking {name}: hold C on the device to accept (D declines)…");
    let device = match remote.login(code, &label)? {
        LoginResult::Accepted { device } => device,
        LoginResult::WrongCode => bail!("no device on {server} has that code"),
        LoginResult::TooManyTries => bail!("too many wrong codes for that device: wait a minute"),
        LoginResult::Offline => bail!("that device isn't connected to the server right now"),
        LoginResult::Declined => bail!("declined on the device"),
        LoginResult::NoAnswer => bail!("nobody answered on the device in time"),
    };

    let mut devices = devices;
    devices.insert(
        name,
        Known {
            key: config::hex(&device),
            server: server.clone(),
            server_key: config::hex(&server_key),
        },
    )?;
    devices.save(&dir)?;
    println!("logged in: `magicbar {name} …` now goes through {server} (as {label})");
    Ok(())
}

/// `magicbar NAME logins`.
pub fn logins(target: &Target) -> Result<()> {
    let mut remote = target.open_remote()?;
    let (_, me) = config::cli_key(&config::dir())?;
    let list = remote.logins()?;
    if list.is_empty() {
        println!("nobody is logged in");
    }
    let now = chrono::Utc::now().timestamp();
    for login in list {
        let ago = |t: u64| {
            crate::parse::duration(Duration::from_secs(now.saturating_sub(t as i64).max(0) as u64))
        };
        let used = login
            .last_used
            .map(|t| format!("used {} ago", ago(t)))
            .unwrap_or_else(|| "never used".into());
        let from = if login.last_ip.is_empty() {
            String::new()
        } else {
            format!(" from {}", login.last_ip)
        };
        let you = if login.cli_key == me { "  (this CLI)" } else { "" };
        println!(
            "{:<16} key {}  added {} ago, {used}{from}{you}",
            login.name,
            fingerprint(&login.cli_key),
            ago(login.added)
        );
    }
    Ok(())
}

/// `magicbar NAME logout WHO`: end someone's login (by name or key fingerprint).
pub fn logout_other(target: &Target, who: &str) -> Result<()> {
    let mut remote = target.open_remote()?;
    let list = remote.logins()?;
    let matching: Vec<_> = list
        .iter()
        .filter(|l| l.name.eq_ignore_ascii_case(who) || fingerprint(&l.cli_key).as_str() == who)
        .collect();
    match matching.as_slice() {
        [one] => {
            remote.revoke(one.cli_key)?;
            println!("logged out {} ({})", one.name, fingerprint(&one.cli_key));
            Ok(())
        }
        [] => bail!("nobody called {who:?} is logged in (see `logins`)"),
        _ => bail!("several logins are called {who:?}: use the key instead (see `logins`)"),
    }
}

/// `magicbar logout NAME`: end this CLI's login and forget the device.
pub fn logout(name: &str) -> Result<()> {
    let dir = config::dir();
    let mut devices = config::Devices::load(&dir)?;
    if !devices.devices.contains_key(name) {
        bail!("no device called {name:?} (see `magicbar devices`)");
    }
    let (_, me) = config::cli_key(&dir)?;
    match Target::Named(name.to_string()).open_remote().and_then(|mut r| r.revoke(me)) {
        Ok(()) => println!("logged out of {name}"),
        Err(e) => eprintln!("couldn't tell the server ({e:#}); forgetting {name} anyway"),
    }
    devices.devices.remove(name);
    devices.save(&dir).context("saving devices.toml")?;
    Ok(())
}
