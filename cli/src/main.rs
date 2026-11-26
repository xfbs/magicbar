//! `magicbar`: set up and control a magicbar over USB.

mod device;
mod parse;

use std::io::{Read, Write};
use std::time::Duration;

use anyhow::{Context, Result, bail};
use clap::{Parser, Subcommand};
use magicbar_protocol::{Error, Kind, Label, Name, Request, Response, SettingInfo, Text};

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
    /// Follow the device's log (Ctrl-C to stop).
    Logs,
    /// Restart the device (settings are saved first).
    Reboot,
    /// Restart the device into its USB boot mode, ready for `picotool load`.
    Bootsel,
}

#[derive(Subcommand)]
enum TimeAction {
    /// Set the device's clock and time zone from this computer.
    Sync,
}

fn main() -> Result<()> {
    match Cli::parse().command {
        Command::Info => info(),
        Command::Settings { app, label, value } => settings(app, label, value),
        Command::Time { action: None } => time(),
        Command::Time { action: Some(TimeAction::Sync) } => time_sync(),
        Command::Notify { text, color } => notify(&text, &color),
        Command::Logs => logs(),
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
    Ok(())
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
    println!("device    {}", parse::device_time(info.unix_ms, info.utc_offset_min));
    let local = chrono::Local::now();
    println!("here      {}", local.format("%Y-%m-%d %H:%M:%S %:z"));
    if let Some(ms) = info.unix_ms {
        let behind = (local.timestamp_millis() - ms) as f64 / 1000.0;
        println!("device is {:.1} s {}", behind.abs(), if behind >= 0.0 { "behind" } else { "ahead" });
    }
    Ok(())
}

fn time_sync() -> Result<()> {
    let mut device = Device::open()?;
    let local = chrono::Local::now();
    let request = Request::SetTime {
        unix_ms: local.timestamp_millis(),
        utc_offset_min: local.offset().local_minus_utc() / 60,
    };
    match device.request(&request)? {
        Response::Done => println!("set to {}", local.format("%Y-%m-%d %H:%M:%S %:z")),
        other => bail!("unexpected answer: {other:?}"),
    }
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

/// Stream the device's USB serial log to stdout.
fn logs() -> Result<()> {
    let port = serialport::available_ports()
        .context("listing serial ports")?
        .into_iter()
        .filter(|p| {
            matches!(&p.port_type, serialport::SerialPortType::UsbPort(usb)
                if usb.vid == magicbar_protocol::USB_VID && usb.pid == magicbar_protocol::USB_PID)
        })
        // macOS lists each port as tty.* and cu.*; cu.* is the one to open.
        .min_by_key(|p| !p.port_name.contains("/cu."))
        .context("no magicbar log port found: is it plugged in?")?;
    eprintln!("following {} (Ctrl-C to stop)", port.port_name);

    let mut serial = serialport::new(&port.port_name, 115_200)
        .timeout(Duration::from_millis(500))
        .open()
        .with_context(|| format!("opening {}", port.port_name))?;
    let mut buf = [0u8; 256];
    let stdout = std::io::stdout();
    loop {
        match serial.read(&mut buf) {
            Ok(n) => {
                let mut out = stdout.lock();
                out.write_all(&buf[..n])?;
                out.flush()?;
            }
            Err(e) if e.kind() == std::io::ErrorKind::TimedOut => {}
            Err(e) => return Err(e).context("the device went away"),
        }
    }
}
