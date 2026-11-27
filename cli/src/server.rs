//! `magicbar <device> server …` and `magicbar usb login NAME`.

use std::time::{Duration, Instant};

use anyhow::{Result, bail};
use magicbar_protocol::{Address, Error, LinkState, Name, Request, Response, ServerInfo, fingerprint};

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
        let Some(key) = key else { bail!("the server's key is needed too: it's printed when magicbar-server starts") };
        let address = Address::try_from(address).map_err(|_| anyhow::anyhow!("address too long (at most 64 characters)"))?;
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
        if info.address.is_empty() || info.state == LinkState::Connected || start.elapsed() > Duration::from_secs(15) {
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

    let label = label.map(str::to_string).unwrap_or_else(|| gethostname::gethostname().to_string_lossy().into_owned());
    let label = Name::try_from(label.chars().take(16).collect::<String>().as_str()).unwrap_or_default();
    match device.request(&Request::AddLogin { cli_key, name: label.clone() })? {
        Response::Done => {}
        Response::Error(Error::NotConnected) => bail!("the board lost its server connection; try again"),
        other => bail!("unexpected answer: {other:?}"),
    }

    let mut devices = config::Devices::load(&dir)?;
    devices.insert(
        name,
        Known { key: config::hex(&info.device_key), server: server.address.to_string(), server_key: config::hex(&server.key) },
    )?;
    devices.save(&dir)?;
    drop(device);

    // Check it works through the server (the login takes a moment to arrive there).
    let named = Target::Named(name.to_string());
    let start = Instant::now();
    loop {
        match named.open() {
            Ok(_) => {
                println!("logged in: `magicbar {name} …` now goes through {} (as {label})", server.address);
                return Ok(());
            }
            Err(e) if start.elapsed() > Duration::from_secs(5) => bail!("saved as {name}, but reaching it through the server failed: {e:#}"),
            Err(_) => std::thread::sleep(Duration::from_millis(300)),
        }
    }
}
