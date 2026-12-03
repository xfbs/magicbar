//! Messages between the `magicbar` CLI and the device, over USB.
//!
//! The device has a vendor-specific USB interface ([`INTERFACE_CLASS`] etc.) with
//! one bulk endpoint each way. The CLI sends a [`Request`], the device answers with
//! one [`Response`]; one at a time, never the other way round.
//!
//! On the wire each message is `postcard`, then COBS-encoded and ended with a `0`
//! byte ([`encode`] / [`decode`]). COBS leaves no `0` inside the message, so a reader
//! that loses its place (a cut-off message, a reset) is back in step at the next `0`.
//!
//! **Changing these types changes the wire format**: bump [`VERSION`]. The CLI asks
//! for [`Request::Info`] first and refuses to talk to a different version.

#![no_std]

use serde::{Deserialize, Serialize};

mod dh;
pub mod link;

/// Protocol version. Bump on any change to the types below.
///
/// - 1: first version
/// - 2: time zones as POSIX TZ strings (`SetTime`, `Info`)
/// - 3: `Log`
/// - 4: Wi-Fi (`WifiStatus`, `WifiSet`, `WifiForget`, `WifiScan`, `WifiScanResult`)
/// - 5: `Info::device_key`
/// - 6: server link (`ServerSet`, `ServerStatus`, `AddLogin`; [`link`])
/// - 7: `WifiInfo::change` (a new network is tried before it's kept)
/// - 8: `Info::commit`
pub const VERSION: u16 = 8;

/// USB vendor ID the device uses (Raspberry Pi, as for pico-sdk devices).
pub const USB_VID: u16 = 0x2e8a;
/// USB product ID the device uses (pico-sdk CDC, which picotool recognises).
pub const USB_PID: u16 = 0x000a;
/// Interface class of the config interface: vendor specific.
pub const INTERFACE_CLASS: u8 = 0xff;
/// Interface subclass: `M` for magicbar.
pub const INTERFACE_SUBCLASS: u8 = b'M';
/// Interface protocol.
pub const INTERFACE_PROTOCOL: u8 = 1;
/// Packet size of the bulk endpoints.
pub const MAX_PACKET: u16 = 64;
/// Longest encoded message, including COBS overhead and the final `0`.
pub const MAX_MESSAGE: usize = 256;
/// Most log bytes in one [`Response::Log`].
pub const LOG_CHUNK: usize = 192;

/// App names, e.g. `ALARM`.
pub type Name = heapless::String<16>;
/// Setting labels and short values, e.g. `TIME`, `07:30`.
pub type Label = heapless::String<10>;
/// Notification text.
pub type Text = heapless::String<128>;
/// A POSIX TZ string, e.g. `CET-1CEST,M3.5.0,M10.5.0/3`.
pub type Zone = heapless::String<48>;
/// A Wi-Fi network name.
pub type Ssid = heapless::String<32>;
/// A server address: `host:port` (port optional: [`link::PORT`]).
pub type Address = heapless::String<64>;
/// A Wi-Fi passphrase (8..=63 characters, or empty for an open network).
pub type Password = heapless::String<64>;

/// From the CLI to the device.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Request {
    /// Who are you? Answered with [`Response::Info`].
    Info,
    /// Describe setting number `n` (0, 1, 2, … until [`Response::Setting`]`(None)`).
    Setting(u16),
    /// Change a setting. `app` and `label` match case-insensitively.
    Set {
        /// e.g. `ALARM`.
        app: Name,
        /// e.g. `TIME`.
        label: Label,
        /// The new value. Must fit the setting's kind.
        value: Value,
    },
    /// Set the clock: it is `unix_ms` now, in time zone `zone`.
    SetTime {
        /// Milliseconds since 1970, UTC.
        unix_ms: i64,
        /// POSIX TZ string, with the daylight-saving rule if the zone has one.
        zone: Zone,
    },
    /// Show a notification.
    Notify {
        /// The message.
        text: Text,
        /// Its colour, RGB.
        color: [u8; 3],
    },
    /// Log bytes from position `from` (bytes logged since boot), as many as fit.
    /// Ask again from `start + data.len()` for more.
    Log {
        /// Position to read from. 0 for everything still kept.
        from: u64,
    },
    /// How Wi-Fi is doing. Answered with [`Response::Wifi`].
    WifiStatus,
    /// Use this network from now on (saved), and join it.
    WifiSet {
        /// Network name.
        ssid: Ssid,
        /// Passphrase; empty for an open network. Never sent back.
        password: Password,
    },
    /// Forget the network and disconnect.
    WifiForget,
    /// Start looking for networks; read them with [`Request::WifiScanResult`].
    WifiScan,
    /// Network `n` found by the last scan.
    WifiScanResult(u8),
    /// Connect to this server from now on (saved). An empty address: no server.
    /// Only over USB.
    ServerSet {
        /// `host:port`.
        address: Address,
        /// The server's public key: the device only talks to a server that has it.
        key: [u8; 32],
    },
    /// Which server, and how the connection is doing. Answered with
    /// [`Response::Server`].
    ServerStatus,
    /// Let this CLI use the device through the server: the device tells the server
    /// over its own connection. Only over USB (physical access is the proof).
    AddLogin {
        /// The CLI's public key.
        cli_key: [u8; 32],
        /// What to call it in the list of logins.
        name: Name,
    },
    /// Restart (saves pending settings first). Answered before restarting.
    Reboot,
    /// Restart into the boot ROM's USB mode, for flashing. Answered before restarting.
    Bootsel,
}

/// From the device to the CLI.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Response {
    /// Answer to [`Request::Info`].
    Info(Info),
    /// Answer to [`Request::Setting`]: `None` past the last one.
    Setting(Option<SettingInfo>),
    /// Answer to [`Request::Log`].
    Log {
        /// Position of `data[0]`. Later than asked for if those bytes were already
        /// overwritten (the device keeps only the most recent log).
        start: u64,
        /// The bytes: text, lines ending in `\n`. Empty if there's nothing new.
        data: heapless::Vec<u8, LOG_CHUNK>,
        /// Position after the newest byte. Smaller than `from` if the device restarted.
        end: u64,
    },
    /// Answer to [`Request::WifiStatus`].
    Wifi(WifiInfo),
    /// Answer to [`Request::ServerStatus`].
    Server(ServerInfo),
    /// Answer to [`Request::WifiScanResult`].
    ScanResult {
        /// Whether the scan has finished (results may still be coming in if not).
        done: bool,
        /// Network `n`, if there are that many.
        network: Option<Network>,
    },
    /// The request was carried out.
    Done,
    /// It wasn't.
    Error(Error),
}

/// About the device.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Info {
    /// [`VERSION`] of the device's protocol.
    pub protocol: u16,
    /// Firmware version, e.g. `0.1.0`.
    pub firmware: Label,
    /// The commit it was built from: `3f9c2e1`, `3f9c2e1-dirty` (changes not
    /// committed), or `unknown`.
    pub commit: heapless::String<20>,
    /// Milliseconds since boot.
    pub uptime_ms: u64,
    /// The device's idea of the time, if it has one.
    pub unix_ms: Option<i64>,
    /// Its time zone's offset from UTC right now (local minus UTC), in minutes.
    pub utc_offset_min: i32,
    /// Its time zone as a POSIX TZ string (empty for UTC).
    pub zone: Zone,
    /// Its public X25519 key: who it is (to the server, and in the CLI's device list).
    pub device_key: [u8; 32],
}

/// A short, human-checkable form of a public key: its first 4 bytes, `a1b2-c3d4`.
/// For showing, not for identifying (use the whole key for that).
pub fn fingerprint(key: &[u8; 32]) -> heapless::String<9> {
    let mut out = heapless::String::new();
    for (i, b) in key[..4].iter().enumerate() {
        if i == 2 {
            let _ = out.push('-');
        }
        let _ = core::fmt::write(&mut out, format_args!("{b:02x}"));
    }
    out
}

/// Bytes as lower-case hex, for `format!` and friends: `Hex(&key).to_string()`.
pub struct Hex<'a>(pub &'a [u8]);

impl core::fmt::Display for Hex<'_> {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        self.0.iter().try_for_each(|b| write!(f, "{b:02x}"))
    }
}

/// A 32-byte key from 64 hex digits (either case; spaces around are ignored).
pub fn key_from_hex(text: &str) -> Option<[u8; 32]> {
    let text = text.trim();
    if text.len() != 64 || !text.is_ascii() {
        return None;
    }
    let mut key = [0u8; 32];
    for (i, byte) in key.iter_mut().enumerate() {
        *byte = u8::from_str_radix(&text[2 * i..2 * i + 2], 16).ok()?;
    }
    Some(key)
}

/// The server connection.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ServerInfo {
    /// Where (empty: no server set).
    pub address: Address,
    /// The server's public key, as set.
    pub key: [u8; 32],
    /// How it's going.
    pub state: LinkState,
}

/// How a connection is doing.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum LinkState {
    /// Not set up, or waiting for Wi-Fi.
    Off,
    /// Connecting.
    Connecting,
    /// Connected and checked.
    Connected,
    /// The last attempt failed (why); trying again after a pause.
    Retrying(heapless::String<24>),
}

/// How Wi-Fi is doing.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct WifiInfo {
    /// Where it is.
    pub state: WifiState,
    /// The network it's set to (empty if none).
    pub ssid: Ssid,
    /// IPv4 address, once connected.
    pub ip: Option<[u8; 4]>,
    /// Signal strength in dBm while connected.
    pub rssi: Option<i16>,
    /// What happened to the last change of network.
    pub change: WifiChange,
}

/// What happened to the last change of network: a new one is tried first, and the
/// old one kept if it doesn't work.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum WifiChange {
    /// None since the device started (or there was no network to go back to).
    #[default]
    None,
    /// Trying this network.
    Trying(Ssid),
    /// This network works and is saved.
    Kept(Ssid),
    /// This network didn't work; back on the old one.
    Rejected {
        /// The network tried.
        ssid: Ssid,
        /// Why, e.g. `wrong password?`.
        reason: heapless::String<24>,
    },
}

/// Where Wi-Fi is.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum WifiState {
    /// The chip is starting.
    Starting,
    /// No network set.
    Off,
    /// Trying to join (attempt number, from 1).
    Connecting(u32),
    /// Joined, waiting for an address.
    Joined,
    /// Joined, with an address.
    Connected,
    /// The last attempt failed (why); retrying after a pause.
    Retrying(heapless::String<24>),
}

/// A network found by a scan.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Network {
    /// Its name.
    pub ssid: Ssid,
    /// Signal strength in dBm.
    pub rssi: i16,
    /// Radio channel (2.4 GHz: 1..=14).
    pub channel: u8,
    /// Whether it needs a passphrase.
    pub secured: bool,
}

/// One setting: where it lives, what it holds, and its value.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct SettingInfo {
    /// e.g. `ALARM`, or `SYSTEM`.
    pub app: Name,
    /// e.g. `TIME`.
    pub label: Label,
    /// What it can hold.
    pub kind: Kind,
    /// Its value now.
    pub value: Value,
    /// The value as the device shows it, e.g. `+5:30` for a time zone.
    pub shown: Label,
}

/// What a setting can hold.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Kind {
    /// On or off.
    Toggle,
    /// One of these.
    Choice(heapless::Vec<Label, 8>),
    /// A whole number in `min..=max`, in steps of `step`.
    Number {
        /// Smallest.
        min: i32,
        /// Largest.
        max: i32,
        /// Step.
        step: i32,
    },
    /// Hours and minutes.
    Time,
    /// A calendar date.
    Date,
}

/// A setting's value.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Value {
    /// For [`Kind::Toggle`].
    Toggle(bool),
    /// For [`Kind::Choice`]: index into the options.
    Choice(u8),
    /// For [`Kind::Number`].
    Number(i32),
    /// For [`Kind::Time`].
    Time {
        /// `0..24`.
        hour: u8,
        /// `0..60`.
        minute: u8,
    },
    /// For [`Kind::Date`].
    Date {
        /// e.g. 2026.
        year: i16,
        /// `1..=12`.
        month: u8,
        /// `1..=31`.
        day: u8,
    },
}

/// Why a request failed.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Error {
    /// The bytes weren't a request this device understands (a version mismatch?).
    BadRequest,
    /// No setting with that app and label.
    UnknownSetting,
    /// The value doesn't fit the setting (wrong kind or out of range).
    InvalidValue,
    /// The device couldn't make sense of the TZ string.
    InvalidZone,
    /// Wi-Fi credentials that can't work (no name, or a passphrase that isn't 8..=63
    /// characters).
    InvalidCredentials,
    /// Needs a server connection, and there isn't one right now.
    NotConnected,
}

impl Request {
    /// Requests that only make sense from someone at the device: the server refuses to
    /// pass them on.
    pub fn usb_only(&self) -> bool {
        matches!(self, Request::ServerSet { .. } | Request::AddLogin { .. } | Request::Bootsel)
    }
}

/// Encode `message` into `buf` (COBS, ending in `0`), returning the bytes to send.
pub fn encode<'b, T: Serialize>(
    message: &T,
    buf: &'b mut [u8],
) -> Result<&'b mut [u8], postcard::Error> {
    postcard::to_slice_cobs(message, buf)
}

/// Decode one message from `frame`: the bytes up to and including the `0`. Decodes
/// in place, so `frame` is changed.
pub fn decode<'de, T: Deserialize<'de>>(frame: &'de mut [u8]) -> Result<T, postcard::Error> {
    postcard::from_bytes_cobs(frame)
}

#[cfg(test)]
mod tests {
    extern crate std;
    use super::*;

    #[test]
    fn hex_keys_round_trip() {
        let key: [u8; 32] = core::array::from_fn(|i| (i * 7) as u8);
        let text = std::format!("{}", Hex(&key));
        assert_eq!(text.len(), 64);
        assert_eq!(key_from_hex(&text), Some(key));
        assert_eq!(key_from_hex(&std::format!(" {} ", text.to_uppercase())), Some(key));
        assert_eq!(key_from_hex(&text[..62]), None, "too short");
        assert_eq!(key_from_hex(&text.replace('0', "g")), None, "not hex");
    }

    fn round_trip<T: Serialize + for<'de> Deserialize<'de> + PartialEq + core::fmt::Debug>(
        message: T,
    ) {
        let mut buf = [0u8; MAX_MESSAGE];
        let frame = encode(&message, &mut buf).unwrap();
        assert_eq!(frame.last(), Some(&0), "ends in 0");
        assert!(!frame[..frame.len() - 1].contains(&0), "no 0 inside");
        let back: T = decode(frame).unwrap();
        assert_eq!(back, message);
    }

    #[test]
    fn requests_round_trip() {
        round_trip(Request::Info);
        round_trip(Request::Setting(3));
        round_trip(Request::Set {
            app: Name::try_from("ALARM").unwrap(),
            label: Label::try_from("TIME").unwrap(),
            value: Value::Time { hour: 0, minute: 0 }, // zeros in the data
        });
        round_trip(Request::SetTime {
            unix_ms: 0,
            zone: Zone::try_from("<-02>2<-01>,M3.5.0/-1,M10.5.0/0").unwrap(),
        });
        round_trip(Request::Notify {
            text: Text::try_from("build failed").unwrap(),
            color: [255, 0, 0],
        });
    }

    #[test]
    fn largest_messages_fit() {
        let long = || Label::try_from("ABCDEFGHIJ").unwrap();
        round_trip(Response::Setting(Some(SettingInfo {
            app: Name::try_from("ABCDEFGHIJKLMNOP").unwrap(),
            label: long(),
            kind: Kind::Choice((0..8).map(|_| long()).collect()),
            value: Value::Date { year: 2026, month: 12, day: 31 },
            shown: long(),
        })));
        round_trip(Request::Notify {
            text: Text::try_from("x".repeat(128).as_str()).unwrap(),
            color: [0, 0, 0],
        });
        round_trip(Response::Info(Info {
            protocol: VERSION,
            firmware: long(),
            commit: heapless::String::try_from("x".repeat(20).as_str()).unwrap(),
            uptime_ms: u64::MAX,
            unix_ms: Some(i64::MIN),
            utc_offset_min: i32::MIN,
            zone: Zone::try_from("x".repeat(48).as_str()).unwrap(),
            device_key: [0xff; 32],
        }));
        round_trip(Request::WifiSet {
            ssid: Ssid::try_from("x".repeat(32).as_str()).unwrap(),
            password: Password::try_from("y".repeat(64).as_str()).unwrap(),
        });
        round_trip(Response::Wifi(WifiInfo {
            state: WifiState::Retrying(
                heapless::String::try_from("x".repeat(24).as_str()).unwrap(),
            ),
            ssid: Ssid::try_from("x".repeat(32).as_str()).unwrap(),
            ip: Some([255; 4]),
            rssi: Some(i16::MIN),
            change: WifiChange::Rejected {
                ssid: Ssid::try_from("x".repeat(32).as_str()).unwrap(),
                reason: heapless::String::try_from("x".repeat(24).as_str()).unwrap(),
            },
        }));
        round_trip(Response::ScanResult {
            done: true,
            network: Some(Network {
                ssid: Ssid::try_from("x".repeat(32).as_str()).unwrap(),
                rssi: -90,
                channel: 13,
                secured: true,
            }),
        });
        round_trip(Response::Log {
            start: u64::MAX,
            data: (0..LOG_CHUNK).map(|i| i as u8).collect(), // zeros included
            end: u64::MAX,
        });
        round_trip(Request::SetTime {
            unix_ms: i64::MIN,
            zone: Zone::try_from("x".repeat(48).as_str()).unwrap(),
        });
    }

    #[test]
    fn fingerprints() {
        let mut key = [0u8; 32];
        key[..4].copy_from_slice(&[0xa1, 0xb2, 0xc3, 0xd4]);
        assert_eq!(fingerprint(&key).as_str(), "a1b2-c3d4");
    }

    #[test]
    fn garbage_is_an_error_not_a_panic() {
        let mut junk = [7u8, 200, 13, 0];
        assert!(decode::<Request>(&mut junk).is_err());
    }
}
