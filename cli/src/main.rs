//! `magicbar`: set up and control a magicbar over USB.

mod device;
mod parse;
mod wifi;
mod zone;

use std::io::Write;
use std::time::Duration;

use anyhow::{Result, bail};
use clap::{Parser, Subcommand};
use magicbar_protocol::{Error, Kind, Label, Name, Request, Response, SettingInfo, Text, Zone};

use crate::device::Device;

#[derive(Parser)]
#[command(name = "magicbar", version, about = "Set up and control a magicbar over USB")]
struct Cli {
    #[command(subcommand)]
    command: Command,
}

#[derive(Subcommand)]
enum Command {
    /// Firmware version, uptime, and the device's clock.
    Info,
    /// List, show or change settings.
    ///
    /// `settings` lists all, `settings alarm` one app's, `settings alarm time` shows one,
    /// `settings alarm time 06:45` changes it.
    Settings {
        /// App name (`alarm`, `clock`, … or `system`).
        app: Option<String>,
        /// Setting label (`time`, `on`, …).
        label: Option<String>,
        /// New value: `on`/`off`, a number, a choice, `HH:MM`, `YYYY-MM-DD`.
        value: Option<String>,
    },
    /// The device's clock.
    Time {
        #[command(subcommand)]
        action: Option<TimeAction>,
    },
    /// Show a notification on the device.
    Notify {
        /// The text.
        text: String,
        /// Colour: a name (`red`, `green`, …) or `#rrggbb`.
        #[arg(long, default_value = "yellow")]
        color: String,
    },
    /// The device's log since boot, then new lines as they come (Ctrl-C to stop).
    Logs {
        /// Print what's there and stop.
        #[arg(long)]
        no_follow: bool,
    },
    /// Wi-Fi: status, or `set`, `scan`, `forget`.
    Wifi {
        #[command(subcommand)]
        action: Option<WifiAction>,
    },
    /// Guided setup: Wi-Fi and clock.
    Setup,
    /// Restart the device (settings are saved first).
    Reboot,
    /// Restart the device into its USB boot mode, ready for `picotool load`.
    Bootsel,
}

#[derive(Subcommand)]
enum WifiAction {
    /// Use this network (saved on the device) and join it.
    Set {
        /// Network name.
        ssid: String,
        /// Passphrase; asked for (without echo) if not given. Empty for an open network.
        #[arg(long)]
        password: Option<String>,
    },
    /// List the networks the device can see (2.4 GHz only).
    Scan,
    /// Forget the network and turn Wi-Fi off.
    Forget,
}

#[derive(Subcommand)]
enum TimeAction {
    /// Set the device's clock and time zone (with daylight saving) from this computer.
    Sync {
        /// Use this zone instead: a name (`Europe/London`) or a POSIX TZ string
        /// (`GMT0BST,M3.5.0/1,M10.5.0`).
        #[arg(long)]
        zone: Option<String>,
    },
}

fn main() -> Result<()> {
    match Cli::parse().command {
        Command::Info => info(),
        Command::Settings { app, label, value } => settings(app, label, value),
        Command::Time { action: None } => time(),
        Command::Time { action: Some(TimeAction::Sync { zone }) } => time_sync(zone.as_deref()),
        Command::Notify { text, color } => notify(&text, &color),
        Command::Logs { no_follow } => logs(!no_follow),
        Command::Wifi { action: None } => wifi::status(),
        Command::Wifi { action: Some(WifiAction::Set { ssid, password }) } => wifi::set(&ssid, password),
        Command::Wifi { action: Some(WifiAction::Scan) } => wifi::scan(),
        Command::Wifi { action: Some(WifiAction::Forget) } => wifi::forget(),
        Command::Setup => wifi::setup(),
        Command::Reboot => simple(Request::Reboot, "restarting"),
        Command::Bootsel => simple(Request::Bootsel, "restarting into USB boot mode"),
    }
}

fn info() -> Result<()> {
    let mut device = Device::open()?;
    let Response::Info(info) = device.request(&Request::Info)? else {
        bail!("unexpected answer");
    };
    println!("firmware  {}", info.firmware);
    println!("protocol  {}", info.protocol);
    println!("uptime    {}", parse::duration(Duration::from_millis(info.uptime_ms)));
    println!("time      {}", parse::device_time(info.unix_ms, info.utc_offset_min));
    println!("zone      {}", zone_shown(&info.zone));
    Ok(())
}

fn zone_shown(zone: &str) -> &str {
    if zone.is_empty() { "UTC" } else { zone }
}

/// Every setting on the device, in order.
fn all_settings(device: &mut Device) -> Result<Vec<SettingInfo>> {
    let mut out = Vec::new();
    for n in 0.. {
        match device.request(&Request::Setting(n))? {
            Response::Setting(Some(s)) => out.push(s),
            Response::Setting(None) => break,
            other => bail!("unexpected answer: {other:?}"),
        }
    }
    Ok(out)
}

fn settings(app: Option<String>, label: Option<String>, value: Option<String>) -> Result<()> {
    let mut device = Device::open()?;
    let all = all_settings(&mut device)?;
    let matching: Vec<&SettingInfo> = all
        .iter()
        .filter(|s| app.as_deref().is_none_or(|a| s.app.eq_ignore_ascii_case(a)))
        .filter(|s| label.as_deref().is_none_or(|l| s.label.eq_ignore_ascii_case(l)))
        .collect();
    if matching.is_empty() {
        let apps: Vec<&str> = all.iter().map(|s| s.app.as_str()).collect::<std::collections::BTreeSet<_>>().into_iter().collect();
        bail!("no such setting. Apps with settings: {}", apps.join(", ").to_lowercase());
    }

    let Some(value) = value else {
        print_settings(&matching);
        return Ok(());
    };
    let setting = matching[0];
    let parsed = parse::value(&value, setting)?;
    let request = Request::Set {
        app: setting.app.clone(),
        label: setting.label.clone(),
        value: parsed,
    };
    match device.request(&request)? {
        Response::Done => {}
        Response::Error(Error::InvalidValue) => bail!("the device refused {value:?} for {} {}", setting.app, setting.label),
        other => bail!("unexpected answer: {other:?}"),
    }
    // Show what it is now, as the device sees it.
    let now = all_settings(&mut device)?;
    let updated: Vec<&SettingInfo> = now.iter().filter(|s| s.app == setting.app && s.label == setting.label).collect();
    print_settings(&updated);
    Ok(())
}

fn print_settings(settings: &[&SettingInfo]) {
    let mut last_app: Option<&Name> = None;
    for s in settings {
        if last_app != Some(&s.app) {
            println!("{}", s.app.to_lowercase());
            last_app = Some(&s.app);
        }
        println!("  {:<8} {:<8} {}", s.label.to_lowercase(), s.shown, hint(&s.kind));
    }
}

/// What values a setting takes, for the listing.
fn hint(kind: &Kind) -> String {
    match kind {
        Kind::Toggle => "on | off".into(),
        Kind::Choice(options) => options.iter().map(Label::as_str).collect::<Vec<_>>().join(" | ").to_lowercase(),
        Kind::Number { min, max, step: 1 } => format!("{min}..{max}"),
        Kind::Number { min, max, step } => format!("{min}..{max}, steps of {step}"),
        Kind::Time => "HH:MM".into(),
        Kind::Date => "YYYY-MM-DD".into(),
    }
}

fn time() -> Result<()> {
    let mut device = Device::open()?;
    let Response::Info(info) = device.request(&Request::Info)? else {
        bail!("unexpected answer");
    };
    println!("device    {}  ({})", parse::device_time(info.unix_ms, info.utc_offset_min), zone_shown(&info.zone));
    let local = chrono::Local::now();
    println!("here      {}", local.format("%Y-%m-%d %H:%M:%S %:z"));
    if let Some(ms) = info.unix_ms {
        let behind = (local.timestamp_millis() - ms) as f64 / 1000.0;
        println!("device is {:.1} s {}", behind.abs(), if behind >= 0.0 { "behind" } else { "ahead" });
    }
    Ok(())
}

fn time_sync(zone: Option<&str>) -> Result<()> {
    let tz = match zone {
        Some(z) => zone::lookup(z)?,
        None => zone::local().unwrap_or_else(|| {
            // No zone file: today's offset, without daylight saving.
            let offset = chrono::Local::now().offset().local_minus_utc() / 60;
            eprintln!("couldn't read this computer's time zone rule; using a fixed offset");
            zone::fixed(offset)
        }),
    };
    let zone = Zone::try_from(tz.as_str()).map_err(|_| anyhow::anyhow!("time zone string too long: {tz}"))?;

    let mut device = Device::open()?;
    let now = chrono::Utc::now();
    let request = Request::SetTime { unix_ms: now.timestamp_millis(), zone };
    match device.request(&request)? {
        Response::Done => {}
        Response::Error(Error::InvalidZone) => bail!("the device didn't accept the time zone {tz:?}"),
        other => bail!("unexpected answer: {other:?}"),
    }
    let Response::Info(info) = device.request(&Request::Info)? else {
        bail!("unexpected answer");
    };
    println!("set to {}  ({tz})", parse::device_time(info.unix_ms, info.utc_offset_min));
    Ok(())
}

fn notify(text: &str, color: &str) -> Result<()> {
    let color = parse::color(color)?;
    let text = Text::try_from(text).map_err(|_| anyhow::anyhow!("text too long (at most 128 bytes)"))?;
    simple(Request::Notify { text, color }, "shown")
}

fn simple(request: Request, done: &str) -> Result<()> {
    let mut device = Device::open()?;
    match device.request(&request)? {
        Response::Done => println!("{done}"),
        other => bail!("unexpected answer: {other:?}"),
    }
    Ok(())
}

/// Print the device's log since boot (as much as it keeps), then follow it.
fn logs(follow: bool) -> Result<()> {
    let mut device = Device::open()?;
    let mut position = 0u64;
    let stdout = std::io::stdout();
    loop {
        let response = match device.request(&Request::Log { from: position }) {
            Ok(r) => r,
            Err(_) if follow => {
                // Unplugged or restarting: wait for it to come back.
                eprintln!("(device went away, waiting…)");
                device = reconnect();
                eprintln!("(back)");
                continue;
            }
            Err(e) => return Err(e),
        };
        let Response::Log { start, data, end } = response else {
            bail!("unexpected answer: {response:?}");
        };
        if end < position {
            eprintln!("(device restarted)");
            position = 0;
            continue;
        }
        let mut bytes = &data[..];
        if start > position {
            // The beginning was overwritten: skip the partial line we landed in.
            if position > 0 {
                eprintln!("(some lines were lost)");
            }
            if let Some(newline) = bytes.iter().position(|&b| b == b'\n') {
                bytes = &bytes[newline + 1..];
            }
        }
        {
            let mut out = stdout.lock();
            out.write_all(bytes)?;
            out.flush()?;
        }
        position = start + data.len() as u64;
        if position >= end {
            if !follow {
                return Ok(());
            }
            std::thread::sleep(Duration::from_millis(100));
        }
    }
}

/// Wait until the device can be opened again.
fn reconnect() -> Device {
    loop {
        std::thread::sleep(Duration::from_millis(500));
        if let Ok(device) = Device::open() {
            return device;
        }
    }
}
