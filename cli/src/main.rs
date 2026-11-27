//! `magicbar`: set up and control magicbars.
//!
//! `magicbar <device> <command>`: `usb` is the board plugged in (`usb:2` if there are
//! several); other names are devices reached through a server (`devices.toml`).

mod config;
mod device;
#[cfg(feature = "flash")]
mod elf;
#[cfg(feature = "flash")]
mod flash;
mod parse;
mod remote;
mod server;
mod wifi;
mod zone;

use std::io::Write;
use std::time::Duration;

use anyhow::{Result, bail};
use clap::{Parser, Subcommand};
use magicbar_protocol::{
    Error, Kind, Label, Name, Request, Response, SettingInfo, Text, Zone, fingerprint,
};

use crate::device::{Device, Target};

/// The first word: a command that doesn't target a device, or a device name.
#[derive(Parser)]
#[command(
    name = "magicbar",
    version,
    about = "Set up and control magicbars",
    override_usage = "magicbar <DEVICE> <COMMAND>   (DEVICE: usb, usb:2, or a name)\n       magicbar devices\n       magicbar login NAME CODE\n       magicbar logout NAME",
    after_help = "Device commands: info, settings, time, notify, logs, wifi, setup, server, login, logins, logout,\nreboot, bootsel (and flash, factory-reset when built with them). See `magicbar usb --help`."
)]
struct Cli {
    #[command(subcommand)]
    top: Top,
}

#[derive(Subcommand)]
enum Top {
    /// Boards on USB, devices you know, and this CLI's key.
    Devices,
    /// Log in to a device through a server with its login code (Network app); someone
    /// at the device accepts by holding C.
    Login {
        /// What to call the device, e.g. `desk`.
        name: String,
        /// The code, e.g. `7Q2K-M9XD-4H6P` (case and dashes don't matter).
        code: String,
        /// The server, `host:port` (default: the one your other devices use).
        #[arg(long)]
        server: Option<String>,
        /// The server's key (64 hex digits, printed when magicbar-server starts).
        #[arg(long)]
        server_key: Option<String>,
        /// What the device calls this CLI (default: this computer's name).
        #[arg(long = "as")]
        label: Option<String>,
    },
    /// End this CLI's login to a device and forget it.
    Logout {
        /// The device's name.
        name: String,
    },
    /// `magicbar <DEVICE> <COMMAND>`.
    #[command(external_subcommand)]
    Device(Vec<String>),
}

/// What to do with a device.
#[derive(Parser)]
struct DeviceCli {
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
    /// The server connection: status, or `set`.
    Server {
        #[command(subcommand)]
        action: Option<ServerAction>,
    },
    /// Use this device through the server from now on, as NAME (board on USB).
    Login {
        /// What to call the device, e.g. `desk`.
        name: String,
        /// What the device calls this CLI in its list of logins (default: this
        /// computer's name).
        #[arg(long = "as")]
        label: Option<String>,
    },
    /// Who is logged in to this device (through the server).
    Logins,
    /// End someone's login to this device: their name or key (see `logins`).
    Logout {
        /// Name or key fingerprint (`a1b2-c3d4`).
        who: String,
    },
    /// Write the firmware built into this magicbar (board on USB; settings kept).
    #[cfg(feature = "flash")]
    Flash,
    /// Erase everything the board has saved, its key too, so it starts as new.
    #[cfg(feature = "flash")]
    FactoryReset {
        /// Don't ask first.
        #[arg(long)]
        yes: bool,
    },
    /// Restart the device (settings are saved first).
    Reboot,
    /// Restart the device into its USB boot mode, ready for `picotool load`.
    Bootsel,
}

#[derive(Subcommand)]
enum ServerAction {
    /// Connect to this server from now on (saved on the device; USB only).
    Set {
        /// `host:port` (port optional, default 7700). `none` for no server.
        address: String,
        /// The server's key: 64 hex digits, printed by `magicbar-server` when it starts.
        key: Option<String>,
    },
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
    match Cli::parse().top {
        Top::Devices => devices(),
        Top::Login { name, code, server, server_key, label } => server::login_with_code(
            &name,
            &code,
            server.as_deref(),
            server_key.as_deref(),
            label.as_deref(),
        ),
        Top::Logout { name } => server::logout(&name),
        Top::Device(args) => {
            let name = args[0].clone();
            // Parse the rest as a device command, with `magicbar <name>` in its help.
            let program = format!("magicbar {name}");
            let cli =
                DeviceCli::parse_from(std::iter::once(program).chain(args.into_iter().skip(1)));
            run(&Target::parse(&name)?, cli.command)
        }
    }
}

fn run(target: &Target, command: Command) -> Result<()> {
    match command {
        Command::Info => info(target),
        Command::Settings { app, label, value } => settings(target, app, label, value),
        Command::Time { action: None } => time(target),
        Command::Time { action: Some(TimeAction::Sync { zone }) } => {
            time_sync(target, zone.as_deref())
        }
        Command::Notify { text, color } => notify(target, &text, &color),
        Command::Logs { no_follow } => logs(target, !no_follow),
        Command::Wifi { action: None } => wifi::status(target),
        Command::Wifi { action: Some(WifiAction::Set { ssid, password }) } => {
            wifi::set(target, &ssid, password)
        }
        Command::Wifi { action: Some(WifiAction::Scan) } => wifi::scan(target),
        Command::Wifi { action: Some(WifiAction::Forget) } => wifi::forget(target),
        Command::Setup => wifi::setup(target),
        Command::Server { action: None } => server::status(target),
        Command::Server { action: Some(ServerAction::Set { address, key }) } => {
            server::set(target, &address, key.as_deref())
        }
        Command::Login { name, label } => server::login(target, &name, label.as_deref()),
        Command::Logins => server::logins(target),
        Command::Logout { who } => server::logout_other(target, &who),
        #[cfg(feature = "flash")]
        Command::Flash => flash::flash(target),
        #[cfg(feature = "flash")]
        Command::FactoryReset { yes } => flash::factory_reset(target, yes),
        Command::Reboot => simple(target, Request::Reboot, "restarting"),
        Command::Bootsel => simple(target, Request::Bootsel, "restarting into USB boot mode"),
    }
}

/// `magicbar devices`.
fn devices() -> Result<()> {
    let dir = config::dir();
    let (_, cli_public) = config::cli_key(&dir)?;
    println!("this CLI  key {}  ({})", fingerprint(&cli_public), dir.join("key").display());
    println!();

    let boards = device::usb_boards()?;
    if boards.is_empty() {
        println!("usb       no board plugged in");
    }
    let several = boards.len() > 1;
    for (i, board) in boards.into_iter().enumerate() {
        let name = if several { format!("usb:{}", i + 1) } else { "usb".to_string() };
        let serial = board.serial().unwrap_or("no serial").to_string();
        let key = Device::connect(board)
            .and_then(|mut d| match d.request(&Request::Info)? {
                Response::Info(info) => Ok(format!("key {}", fingerprint(&info.device_key))),
                other => bail!("unexpected answer: {other:?}"),
            })
            .unwrap_or_else(|e| format!("({e})"));
        println!("{name:<9} {key}  serial {serial}");
    }

    let known = config::Devices::load(&dir)?;
    for (name, device) in &known.devices {
        let key: Vec<u8> = (0..device.key.len() / 2)
            .filter_map(|i| u8::from_str_radix(&device.key[2 * i..2 * i + 2], 16).ok())
            .collect();
        let shown = <[u8; 32]>::try_from(key.as_slice())
            .map(|k| fingerprint(&k).to_string())
            .unwrap_or("?".into());
        println!("{name:<9} key {shown}  via {}", device.server);
    }
    if known.devices.is_empty() {
        println!("\n(no devices reached through a server yet)");
    }
    Ok(())
}

fn info(target: &Target) -> Result<()> {
    let mut device = target.open()?;
    let Response::Info(info) = device.request(&Request::Info)? else {
        bail!("unexpected answer");
    };
    println!("firmware  {} ({})", info.firmware, info.commit);
    println!("protocol  {}", info.protocol);
    println!("uptime    {}", parse::duration(Duration::from_millis(info.uptime_ms)));
    println!("time      {}", parse::device_time(info.unix_ms, info.utc_offset_min));
    println!("zone      {}", zone_shown(&info.zone));
    println!("key       {}  ({})", fingerprint(&info.device_key), config::hex(&info.device_key));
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

fn settings(
    target: &Target,
    app: Option<String>,
    label: Option<String>,
    value: Option<String>,
) -> Result<()> {
    let mut device = target.open()?;
    let all = all_settings(&mut device)?;
    let matching: Vec<&SettingInfo> = all
        .iter()
        .filter(|s| app.as_deref().is_none_or(|a| s.app.eq_ignore_ascii_case(a)))
        .filter(|s| label.as_deref().is_none_or(|l| s.label.eq_ignore_ascii_case(l)))
        .collect();
    if matching.is_empty() {
        let apps: Vec<&str> = all
            .iter()
            .map(|s| s.app.as_str())
            .collect::<std::collections::BTreeSet<_>>()
            .into_iter()
            .collect();
        bail!("no such setting. Apps with settings: {}", apps.join(", ").to_lowercase());
    }

    let Some(value) = value else {
        print_settings(&matching);
        return Ok(());
    };
    let setting = matching[0];
    let parsed = parse::value(&value, setting)?;
    let request =
        Request::Set { app: setting.app.clone(), label: setting.label.clone(), value: parsed };
    match device.request(&request)? {
        Response::Done => {}
        Response::Error(Error::InvalidValue) => {
            bail!("the device refused {value:?} for {} {}", setting.app, setting.label)
        }
        other => bail!("unexpected answer: {other:?}"),
    }
    // Show what it is now, as the device sees it.
    let now = all_settings(&mut device)?;
    let updated: Vec<&SettingInfo> =
        now.iter().filter(|s| s.app == setting.app && s.label == setting.label).collect();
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
        Kind::Choice(options) => {
            options.iter().map(Label::as_str).collect::<Vec<_>>().join(" | ").to_lowercase()
        }
        Kind::Number { min, max, step: 1 } => format!("{min}..{max}"),
        Kind::Number { min, max, step } => format!("{min}..{max}, steps of {step}"),
        Kind::Time => "HH:MM".into(),
        Kind::Date => "YYYY-MM-DD".into(),
    }
}

fn time(target: &Target) -> Result<()> {
    let mut device = target.open()?;
    let Response::Info(info) = device.request(&Request::Info)? else {
        bail!("unexpected answer");
    };
    println!(
        "device    {}  ({})",
        parse::device_time(info.unix_ms, info.utc_offset_min),
        zone_shown(&info.zone)
    );
    let local = chrono::Local::now();
    println!("here      {}", local.format("%Y-%m-%d %H:%M:%S %:z"));
    if let Some(ms) = info.unix_ms {
        let behind = (local.timestamp_millis() - ms) as f64 / 1000.0;
        println!(
            "device is {:.1} s {}",
            behind.abs(),
            if behind >= 0.0 { "behind" } else { "ahead" }
        );
    }
    Ok(())
}

fn time_sync(target: &Target, zone: Option<&str>) -> Result<()> {
    let tz = match zone {
        Some(z) => zone::lookup(z)?,
        None => zone::local().unwrap_or_else(|| {
            // No zone file: today's offset, without daylight saving.
            let offset = chrono::Local::now().offset().local_minus_utc() / 60;
            eprintln!("couldn't read this computer's time zone rule; using a fixed offset");
            zone::fixed(offset)
        }),
    };
    let zone = Zone::try_from(tz.as_str())
        .map_err(|_| anyhow::anyhow!("time zone string too long: {tz}"))?;

    let mut device = target.open()?;
    let now = chrono::Utc::now();
    let request = Request::SetTime { unix_ms: now.timestamp_millis(), zone };
    match device.request(&request)? {
        Response::Done => {}
        Response::Error(Error::InvalidZone) => {
            bail!("the device didn't accept the time zone {tz:?}")
        }
        other => bail!("unexpected answer: {other:?}"),
    }
    let Response::Info(info) = device.request(&Request::Info)? else {
        bail!("unexpected answer");
    };
    println!("set to {}  ({tz})", parse::device_time(info.unix_ms, info.utc_offset_min));
    Ok(())
}

fn notify(target: &Target, text: &str, color: &str) -> Result<()> {
    let color = parse::color(color)?;
    let text =
        Text::try_from(text).map_err(|_| anyhow::anyhow!("text too long (at most 128 bytes)"))?;
    simple(target, Request::Notify { text, color }, "shown")
}

fn simple(target: &Target, request: Request, done: &str) -> Result<()> {
    let mut device = target.open()?;
    match device.request(&request)? {
        Response::Done => println!("{done}"),
        other => bail!("unexpected answer: {other:?}"),
    }
    Ok(())
}

/// Print the device's log since boot (as much as it keeps), then follow it.
fn logs(target: &Target, follow: bool) -> Result<()> {
    let mut device = target.open()?;
    let mut position = 0u64;
    let stdout = std::io::stdout();
    loop {
        let response = match device.request(&Request::Log { from: position }) {
            Ok(r) => r,
            Err(_) if follow => {
                // Unplugged or restarting: wait for it to come back.
                eprintln!("(device went away, waiting…)");
                device = reconnect(target);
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
fn reconnect(target: &Target) -> Device {
    loop {
        std::thread::sleep(Duration::from_millis(500));
        if let Ok(device) = target.open() {
            return device;
        }
    }
}
