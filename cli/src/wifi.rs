//! `magicbar wifi …` and `magicbar setup`.

use std::io::{BufRead, Write};
use std::time::{Duration, Instant};

use anyhow::{Result, bail};
use magicbar_protocol::{Error, Network, Password, Request, Response, Ssid, WifiInfo, WifiState};

use crate::device::{Device, Target};

/// How long `wifi set` waits for a connection before giving up waiting.
const CONNECT_TIMEOUT: Duration = Duration::from_secs(30);
/// How long a scan may take.
const SCAN_TIMEOUT: Duration = Duration::from_secs(15);

/// `magicbar wifi`: how it's doing.
pub fn status(target: &Target) -> Result<()> {
    let mut device = target.open()?;
    let info = fetch_status(&mut device)?;
    println!("{}", describe(&info));
    Ok(())
}

fn fetch_status(device: &mut Device) -> Result<WifiInfo> {
    match device.request(&Request::WifiStatus)? {
        Response::Wifi(info) => Ok(info),
        other => bail!("unexpected answer: {other:?}"),
    }
}

/// One line about the state, e.g. `connected to home: 192.168.1.23, -54 dBm (good)`.
pub fn describe(info: &WifiInfo) -> String {
    let ssid = &info.ssid;
    match &info.state {
        WifiState::Starting => "starting".into(),
        WifiState::Off => "off (no network set: magicbar <device> wifi set NAME)".into(),
        WifiState::Connecting(n) if *n > 1 => format!("joining {ssid} (attempt {n})"),
        WifiState::Connecting(_) => format!("joining {ssid}"),
        WifiState::Joined => format!("joined {ssid}, waiting for an address"),
        WifiState::Retrying(why) => format!("couldn't join {ssid}: {why} (retrying)"),
        WifiState::Connected => {
            let ip = info.ip.map_or("?".into(), |[a, b, c, d]| format!("{a}.{b}.{c}.{d}"));
            match info.rssi {
                Some(rssi) => format!("connected to {ssid}: {ip}, {rssi} dBm ({})", quality(rssi)),
                None => format!("connected to {ssid}: {ip}"),
            }
        }
    }
}

/// Rough signal quality, by the usual rules of thumb.
fn quality(rssi: i16) -> &'static str {
    match rssi {
        -55.. => "excellent",
        -67..=-56 => "good",
        -75..=-68 => "fair",
        _ => "weak",
    }
}

/// `magicbar wifi set NAME [--password P]`: save it, join it, report how it went.
pub fn set(target: &Target, ssid: &str, password: Option<String>) -> Result<()> {
    let mut device = target.open()?;
    let password = match password {
        Some(p) => p,
        None => rpassword::prompt_password(format!(
            "password for {ssid} (empty for an open network): "
        ))?,
    };
    connect(&mut device, ssid, &password)
}

fn connect(device: &mut Device, ssid: &str, password: &str) -> Result<()> {
    let request = Request::WifiSet {
        ssid: Ssid::try_from(ssid)
            .map_err(|_| anyhow::anyhow!("network names are at most 32 bytes"))?,
        password: Password::try_from(password)
            .map_err(|_| anyhow::anyhow!("passwords are at most 63 characters"))?,
    };
    match device.request(&request)? {
        Response::Done => {}
        Response::Error(Error::InvalidCredentials) => {
            bail!("passwords are 8 to 63 characters (or empty for an open network)")
        }
        other => bail!("unexpected answer: {other:?}"),
    }
    println!("saved; joining {ssid}…");

    // Follow along until it's connected (or clearly isn't).
    let start = Instant::now();
    let mut last = String::new();
    loop {
        std::thread::sleep(Duration::from_millis(500));
        let info = fetch_status(device)?;
        let line = describe(&info);
        if line != last {
            println!("  {line}");
            last = line;
        }
        match info.state {
            WifiState::Connected if info.ip.is_some() => return Ok(()),
            WifiState::Retrying(why) if why.contains("password") => {
                bail!(
                    "the password seems wrong; the device keeps retrying. Run `magicbar <device> wifi set {ssid}` again to fix it"
                )
            }
            _ if start.elapsed() > CONNECT_TIMEOUT => {
                bail!(
                    "not connected after {} s; the device keeps trying (`magicbar <device> wifi` shows how it's doing)",
                    CONNECT_TIMEOUT.as_secs()
                )
            }
            _ => {}
        }
    }
}

/// `magicbar wifi forget`.
pub fn forget(target: &Target) -> Result<()> {
    let mut device = target.open()?;
    match device.request(&Request::WifiForget)? {
        Response::Done => println!("forgotten; wifi is off"),
        other => bail!("unexpected answer: {other:?}"),
    }
    Ok(())
}

/// `magicbar wifi scan`.
pub fn scan(target: &Target) -> Result<()> {
    let mut device = target.open()?;
    let networks = scan_networks(&mut device)?;
    print_networks(&networks);
    Ok(())
}

fn scan_networks(device: &mut Device) -> Result<Vec<Network>> {
    match device.request(&Request::WifiScan)? {
        Response::Done => {}
        other => bail!("unexpected answer: {other:?}"),
    }
    eprint!("scanning");
    let start = Instant::now();
    loop {
        std::thread::sleep(Duration::from_millis(500));
        eprint!(".");
        let _ = std::io::stderr().flush();
        match device.request(&Request::WifiScanResult(0))? {
            Response::ScanResult { done: true, .. } => break,
            Response::ScanResult { .. } if start.elapsed() > SCAN_TIMEOUT => {
                eprintln!();
                bail!("the scan didn't finish");
            }
            Response::ScanResult { .. } => {}
            other => bail!("unexpected answer: {other:?}"),
        }
    }
    eprintln!();
    let mut out = Vec::new();
    for n in 0..=u8::MAX {
        match device.request(&Request::WifiScanResult(n))? {
            Response::ScanResult { network: Some(network), .. } => out.push(network),
            Response::ScanResult { network: None, .. } => break,
            other => bail!("unexpected answer: {other:?}"),
        }
    }
    Ok(out)
}

fn print_networks(networks: &[Network]) {
    if networks.is_empty() {
        println!("no networks found (only 2.4 GHz networks are visible)");
    }
    for (i, n) in networks.iter().enumerate() {
        let lock = if n.secured { "" } else { "  (open)" };
        println!(
            "{:>3}  {:<32} {:>4} dBm  ch {:<2}{lock}",
            i + 1,
            n.ssid.as_str(),
            n.rssi,
            n.channel
        );
    }
}

/// `magicbar setup`: pick a network, join it, set the clock.
pub fn setup(target: &Target) -> Result<()> {
    let mut device = target.open()?;
    println!("magicbar setup\n");

    println!("1. Wi-Fi");
    let current = fetch_status(&mut device)?;
    if current.state == WifiState::Connected {
        println!("   currently {}", describe(&current));
        if !ask_yes("   change it?")? {
            return set_time(&mut device);
        }
    }
    let networks = scan_networks(&mut device)?;
    print_networks(&networks);
    let answer = ask("   network (number or name): ")?;
    let (ssid, secured) = match answer.parse::<usize>() {
        Ok(i) if (1..=networks.len()).contains(&i) => {
            (networks[i - 1].ssid.to_string(), networks[i - 1].secured)
        }
        _ if answer.is_empty() => bail!("no network chosen"),
        _ => (answer.clone(), true),
    };
    let password = if secured {
        rpassword::prompt_password(format!("   password for {ssid}: "))?
    } else {
        String::new()
    };
    connect(&mut device, &ssid, &password)?;

    println!("\n2. Clock");
    set_time(&mut device)
}

fn set_time(device: &mut Device) -> Result<()> {
    let zone = crate::zone::local().unwrap_or_else(|| {
        crate::zone::fixed(chrono::Local::now().offset().local_minus_utc() / 60)
    });
    let request = Request::SetTime {
        unix_ms: chrono::Utc::now().timestamp_millis(),
        zone: magicbar_protocol::Zone::try_from(zone.as_str())
            .map_err(|_| anyhow::anyhow!("time zone too long"))?,
    };
    match device.request(&request)? {
        Response::Done => println!("   clock set ({zone})"),
        other => bail!("unexpected answer: {other:?}"),
    }
    println!("\ndone.");
    Ok(())
}

fn ask(prompt: &str) -> Result<String> {
    print!("{prompt}");
    std::io::stdout().flush()?;
    let mut line = String::new();
    std::io::stdin().lock().read_line(&mut line)?;
    Ok(line.trim().to_string())
}

fn ask_yes(prompt: &str) -> Result<bool> {
    Ok(matches!(ask(&format!("{prompt} [y/N] "))?.to_ascii_lowercase().as_str(), "y" | "yes"))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn info(state: WifiState, rssi: Option<i16>) -> WifiInfo {
        WifiInfo { state, ssid: Ssid::try_from("home").unwrap(), ip: Some([192, 168, 1, 23]), rssi }
    }

    #[test]
    fn descriptions() {
        assert_eq!(
            describe(&info(WifiState::Connected, Some(-54))),
            "connected to home: 192.168.1.23, -54 dBm (excellent)"
        );
        assert_eq!(describe(&info(WifiState::Connecting(3), None)), "joining home (attempt 3)");
        let why = heapless::String::try_from("wrong password?").unwrap();
        assert_eq!(
            describe(&info(WifiState::Retrying(why), None)),
            "couldn't join home: wrong password? (retrying)"
        );
    }

    #[test]
    fn signal_quality() {
        assert_eq!(quality(-40), "excellent");
        assert_eq!(quality(-60), "good");
        assert_eq!(quality(-70), "fair");
        assert_eq!(quality(-85), "weak");
    }
}
