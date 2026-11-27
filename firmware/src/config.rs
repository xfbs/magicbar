//! Answering the CLI: requests come from the USB task, are handled in the main loop
//! (which owns the manager), and the response goes back.
//!
//! ```text
//! USB task ────┐                                      ┌─► RESPONSES ─────► USB task
//!              ├─REQUESTS─► main loop: handle(manager) ┤
//! server task ─┘                                      └─► NET_RESPONSES ─► server task
//! ```

use embassy_sync::blocking_mutex::raw::CriticalSectionRawMutex;
use embassy_sync::channel::Channel;
use magicbar_core::Rgb888;
use magicbar_core::app::{Manager, SetError};
use magicbar_core::net::{self as net, Credentials, ServerConfig, ServerState};
use magicbar_core::settings::{Kind as CoreKind, Value as CoreValue};
use magicbar_core::zone::TimeZone;
use magicbar_protocol::{
    Address, Error, Info, Kind, Label, LinkState, Name, Network, Request, Response, ServerInfo,
    SettingInfo, VERSION, Value, WifiInfo, WifiState, Zone,
};

use crate::wifi;

/// Where a request came from (and so where its answer goes).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Source {
    /// Someone at the device.
    Usb,
    /// The server (passing on a logged-in CLI's request, or its own).
    Server,
}

/// Requests waiting for the main loop.
pub static REQUESTS: Channel<CriticalSectionRawMutex, (Source, Request), 2> = Channel::new();
/// Answers for the USB task.
pub static RESPONSES: Channel<CriticalSectionRawMutex, Response, 1> = Channel::new();
/// Answers for the server task.
pub static NET_RESPONSES: Channel<CriticalSectionRawMutex, Response, 1> = Channel::new();

/// Something to do after the response has gone out.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum After {
    /// Save this Wi-Fi network (`None`: forget it) and tell the Wi-Fi task.
    Wifi(Option<Credentials>),
    /// Save this server (`None`: none) and tell the server task.
    Server(Option<ServerConfig>),
    /// Tell the server this CLI may use the device.
    AddLogin([u8; 32], magicbar_protocol::Name),
    /// Nothing.
    Nothing,
    /// Save the time now (it was just set).
    SaveTime,
    /// Restart, after saving.
    Reboot,
    /// Restart into the boot ROM's USB mode, after saving.
    Bootsel,
}

/// Carry out `request`.
pub fn handle<const N: usize>(
    request: Request,
    manager: &mut Manager<'_, N>,
    now_ms: u64,
    device_key: &[u8; 32],
) -> (Response, After) {
    match request {
        Request::Info => (
            Response::Info(Info {
                protocol: VERSION,
                firmware: Label::try_from(env!("CARGO_PKG_VERSION")).unwrap_or_default(),
                commit: heapless::String::try_from(env!("MAGICBAR_COMMIT")).unwrap_or_default(),
                uptime_ms: now_ms,
                unix_ms: manager.clock().unix_ms(now_ms),
                utc_offset_min: manager.clock().utc_offset_min(now_ms),
                zone: Zone::try_from(manager.clock().zone().text()).unwrap_or_default(),
                device_key: *device_key,
            }),
            After::Nothing,
        ),
        Request::Setting(n) => {
            let info = manager.entry(n.into()).map(|e| SettingInfo {
                app: Name::try_from(e.app).unwrap_or_default(),
                label: Label::try_from(e.setting.label).unwrap_or_default(),
                kind: to_wire_kind(&e.setting.kind),
                value: to_wire(e.value),
                shown: e.value.show(&e.setting.kind),
            });
            (Response::Setting(info), After::Nothing)
        }
        Request::Set { app, label, value } => {
            let response = match manager.set_entry(&app, &label, from_wire(value)) {
                Ok(()) => Response::Done,
                Err(SetError::Unknown) => Response::Error(Error::UnknownSetting),
                Err(SetError::Invalid) => Response::Error(Error::InvalidValue),
            };
            (response, After::Nothing)
        }
        Request::SetTime { unix_ms, zone } => {
            let Ok(zone) = TimeZone::parse(&zone) else {
                return (Response::Error(Error::InvalidZone), After::Nothing);
            };
            let clock = manager.clock_mut();
            clock.set(now_ms, unix_ms);
            clock.set_zone(zone);
            (Response::Done, After::SaveTime)
        }
        Request::Notify { text, color: [r, g, b] } => {
            manager.notify(&text, Rgb888::new(r, g, b));
            (Response::Done, After::Nothing)
        }
        Request::Log { from } => {
            let mut data = [0u8; magicbar_protocol::LOG_CHUNK];
            let chunk = crate::logbuf::read(from, &mut data);
            let response = Response::Log {
                start: chunk.start,
                data: data[..chunk.len].iter().copied().collect(),
                end: chunk.end,
            };
            (response, After::Nothing)
        }
        Request::WifiStatus => (Response::Wifi(wifi_info(wifi::status())), After::Nothing),
        Request::WifiSet { ssid, password } => {
            let creds = Credentials {
                ssid: net::Ssid::try_from(ssid.as_str()).unwrap_or_default(),
                password: net::Password::try_from(password.as_str()).unwrap_or_default(),
            };
            match creds.validate() {
                Ok(()) => (Response::Done, After::Wifi(Some(creds))),
                Err(_) => (Response::Error(Error::InvalidCredentials), After::Nothing),
            }
        }
        Request::WifiForget => (Response::Done, After::Wifi(None)),
        Request::WifiScan => {
            wifi::start_scan();
            (Response::Done, After::Nothing)
        }
        Request::WifiScanResult(n) => {
            let (done, found) = wifi::scan_result(n.into());
            let network = found.map(|f| Network {
                ssid: magicbar_protocol::Ssid::try_from(f.ssid.as_str()).unwrap_or_default(),
                rssi: f.rssi,
                channel: f.channel,
                secured: f.secured,
            });
            (Response::ScanResult { done, network }, After::Nothing)
        }
        Request::ServerSet { address, key } => {
            let config = (!address.is_empty()).then(|| ServerConfig {
                address: net::Address::try_from(address.as_str()).unwrap_or_default(),
                key,
            });
            (Response::Done, After::Server(config))
        }
        Request::ServerStatus => {
            let status = crate::server::status();
            let info = ServerInfo {
                address: Address::try_from(status.address.as_str()).unwrap_or_default(),
                key: crate::server::config().map_or([0; 32], |c| c.key),
                state: match status.state {
                    ServerState::Off => LinkState::Off,
                    ServerState::Connecting => LinkState::Connecting,
                    ServerState::Connected => LinkState::Connected,
                    ServerState::Retrying { reason } => LinkState::Retrying(reason),
                },
            };
            (Response::Server(info), After::Nothing)
        }
        Request::AddLogin { cli_key, name } => {
            if crate::server::status().state == ServerState::Connected {
                (Response::Done, After::AddLogin(cli_key, name))
            } else {
                (Response::Error(Error::NotConnected), After::Nothing)
            }
        }
        Request::Reboot => (Response::Done, After::Reboot),
        Request::Bootsel => (Response::Done, After::Bootsel),
    }
}

fn wifi_info(s: net::WifiStatus) -> WifiInfo {
    WifiInfo {
        state: match s.state {
            net::WifiState::Starting => WifiState::Starting,
            net::WifiState::Off => WifiState::Off,
            net::WifiState::Connecting { attempt } => WifiState::Connecting(attempt),
            net::WifiState::Joined => WifiState::Joined,
            net::WifiState::Connected => WifiState::Connected,
            net::WifiState::Retrying { reason } => WifiState::Retrying(reason),
        },
        ssid: magicbar_protocol::Ssid::try_from(s.ssid.as_str()).unwrap_or_default(),
        ip: s.ip,
        rssi: s.rssi,
        change: match wifi::change() {
            net::WifiChange::None => magicbar_protocol::WifiChange::None,
            net::WifiChange::Trying(ssid) => {
                magicbar_protocol::WifiChange::Trying(wire_ssid(&ssid))
            }
            net::WifiChange::Kept(ssid) => magicbar_protocol::WifiChange::Kept(wire_ssid(&ssid)),
            net::WifiChange::Rejected { ssid, reason } => {
                magicbar_protocol::WifiChange::Rejected { ssid: wire_ssid(&ssid), reason }
            }
        },
    }
}

fn wire_ssid(ssid: &net::Ssid) -> magicbar_protocol::Ssid {
    magicbar_protocol::Ssid::try_from(ssid.as_str()).unwrap_or_default()
}

fn to_wire(value: CoreValue) -> Value {
    match value {
        CoreValue::Toggle(on) => Value::Toggle(on),
        CoreValue::Choice(i) => Value::Choice(i.min(255) as u8),
        CoreValue::Number(n) => Value::Number(n),
        CoreValue::Time { hour, minute } => Value::Time { hour, minute },
        CoreValue::Date { year, month, day } => Value::Date { year: year as i16, month, day },
    }
}

fn from_wire(value: Value) -> CoreValue {
    match value {
        Value::Toggle(on) => CoreValue::Toggle(on),
        Value::Choice(i) => CoreValue::Choice(i.into()),
        Value::Number(n) => CoreValue::Number(n),
        Value::Time { hour, minute } => CoreValue::Time { hour, minute },
        Value::Date { year, month, day } => CoreValue::Date { year: year.into(), month, day },
    }
}

fn to_wire_kind(kind: &CoreKind) -> Kind {
    match *kind {
        CoreKind::Toggle | CoreKind::Action(_) => Kind::Toggle,
        CoreKind::Choice(options) => {
            Kind::Choice(options.iter().filter_map(|o| Label::try_from(*o).ok()).collect())
        }
        CoreKind::Number { min, max, step, .. } => Kind::Number { min, max, step },
        CoreKind::Time => Kind::Time,
        CoreKind::Date => Kind::Date,
    }
}
