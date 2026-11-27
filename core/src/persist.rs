//! Keeping settings across reboots.
//!
//! - **What:** every app setting (as listed for the menu), plus brightness and
//!   volume ([`Manager::snapshot`]); the time zone, as its TZ string; and the last
//!   known time
//! - **Keys:** a hash of `APP/LABEL` (e.g. `ALARM/TIME`), or `SYS/…` for the system.
//!   Renaming an app or a label loses that setting (it goes back to its default)
//! - **When:** [`Saver`] writes only what changed, once nothing has changed for
//!   [`SAVE_DELAY_MS`], so holding a button doesn't write on every step. The time is
//!   saved every [`TIME_SAVE_EVERY_MS`]: after a reboot the clock is then behind only
//!   by however long the board was off
//! - **Where:** [`Store`] keeps them in a key-value map on any NOR flash
//!   (`sequential-storage`, which spreads writes over the area to limit wear)

use core::ops::Range;

use embedded_storage_async::nor_flash::NorFlash;
use sequential_storage::cache::{Cache, Uncached};
use sequential_storage::map::{MapConfig, MapStorage, SerializationError, Value as StoredValue};

use crate::app::Manager;
use crate::identity::SecretKey;
use crate::net::{Address, Credentials, LoginCode, Password, ServerConfig, Ssid};
use crate::settings::Value;
use crate::zone::{TimeZone, ZoneText};

/// A storage key: a hash of `scope/name`.
pub type Key = u32;

/// Settings kept at most.
pub const MAX_SAVED: usize = 48;
/// Write once settings have been unchanged this long.
pub const SAVE_DELAY_MS: u64 = 3000;
/// Save the time this often.
pub const TIME_SAVE_EVERY_MS: u64 = 60_000;

/// Every saved setting with its current value.
pub type Snapshot = heapless::Vec<(Key, Value), MAX_SAVED>;

/// The key for `scope/name` (FNV-1a).
pub const fn key(scope: &str, name: &str) -> Key {
    const fn mix(mut hash: u32, bytes: &[u8]) -> u32 {
        let mut i = 0;
        while i < bytes.len() {
            hash ^= bytes[i] as u32;
            hash = hash.wrapping_mul(0x0100_0193);
            i += 1;
        }
        hash
    }
    let hash = mix(0x811c_9dc5, scope.as_bytes());
    let hash = mix(hash, b"/");
    mix(hash, name.as_bytes())
}

/// Where the last known time is kept.
pub const TIME_KEY: Key = key("SYS", "UNIX_MS");
/// Where the time zone is kept, as its TZ string.
pub const ZONE_KEY: Key = key("SYS", "ZONE");
/// Where the device's secret key is kept (made once, on first boot).
pub const DEVICE_KEY: Key = key("SYS", "DEVICE_KEY");
/// Where the device's login code is kept (given by the server).
pub const CODE_KEY: Key = key("SYS", "LOGIN_CODE");
/// Where the server address and key are kept. An empty address means "none".
pub const SERVER_KEY: Key = key("SYS", "SERVER");
/// Where the Wi-Fi network is kept. An empty name means "forgotten".
pub const WIFI_KEY: Key = key("SYS", "WIFI");
/// Where a fixed UTC offset was kept before time zones had daylight saving. Only
/// read, so settings saved then still load.
const OLD_UTC_KEY: Key = key("SYS", "UTC");

/// What is stored under a key.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Stored {
    /// A setting.
    Setting(Value),
    /// Milliseconds since 1970.
    UnixMs(i64),
    /// A time zone's TZ string.
    Zone(ZoneText),
    /// The Wi-Fi network (unencrypted: anyone with the board can read the flash).
    Wifi(Credentials),
    /// The device's secret key (unencrypted, like the Wi-Fi password).
    SecretKey(SecretKey),
    /// Which server to connect to.
    Server(ServerConfig),
    /// The login code the server gave this device.
    Code(LoginCode),
}

// Tags for the stored bytes. Never reuse a number: old flash contents would be misread.
const TAG_TOGGLE: u8 = 0;
const TAG_CHOICE: u8 = 1;
const TAG_NUMBER: u8 = 2;
const TAG_TIME: u8 = 3;
const TAG_DATE: u8 = 4;
const TAG_UNIX_MS: u8 = 16;
const TAG_ZONE: u8 = 17;
const TAG_WIFI: u8 = 18;
const TAG_SECRET_KEY: u8 = 19;
const TAG_SERVER: u8 = 20;
const TAG_CODE: u8 = 21;

impl<'a> StoredValue<'a> for Stored {
    fn serialize_into(&self, buffer: &mut [u8]) -> Result<usize, SerializationError> {
        let mut bytes = heapless::Vec::<u8, 112>::new();
        let mut put =
            |b: &[u8]| bytes.extend_from_slice(b).map_err(|_| SerializationError::InvalidData);
        match self {
            Stored::Zone(text) => {
                put(&[TAG_ZONE, text.len() as u8])?;
                put(text.as_bytes())?;
            }
            Stored::Code(code) => {
                put(&[TAG_CODE, code.len() as u8])?;
                put(code.as_bytes())?;
            }
            Stored::Server(c) => {
                put(&[TAG_SERVER])?;
                put(&c.key)?;
                put(&[c.address.len() as u8])?;
                put(c.address.as_bytes())?;
            }
            Stored::SecretKey(k) => {
                put(&[TAG_SECRET_KEY])?;
                put(k)?;
            }
            Stored::Wifi(c) => {
                put(&[TAG_WIFI, c.ssid.len() as u8])?;
                put(c.ssid.as_bytes())?;
                put(&[c.password.len() as u8])?;
                put(c.password.as_bytes())?;
            }
            &Stored::Setting(Value::Toggle(on)) => put(&[TAG_TOGGLE, on.into()])?,
            &Stored::Setting(Value::Choice(i)) => put(&[TAG_CHOICE, i.min(255) as u8])?,
            &Stored::Setting(Value::Number(n)) => {
                put(&[TAG_NUMBER])?;
                put(&n.to_le_bytes())?;
            }
            &Stored::Setting(Value::Time { hour, minute }) => put(&[TAG_TIME, hour, minute])?,
            &Stored::Setting(Value::Date { year, month, day }) => {
                put(&[TAG_DATE])?;
                put(&(year as i16).to_le_bytes())?;
                put(&[month, day])?;
            }
            &Stored::UnixMs(ms) => {
                put(&[TAG_UNIX_MS])?;
                put(&ms.to_le_bytes())?;
            }
        }
        let out = buffer.get_mut(..bytes.len()).ok_or(SerializationError::BufferTooSmall)?;
        out.copy_from_slice(&bytes);
        Ok(bytes.len())
    }

    fn deserialize_from(buffer: &'a [u8]) -> Result<(Self, usize), SerializationError> {
        const BAD: SerializationError = SerializationError::InvalidFormat;
        let (&tag, rest) = buffer.split_first().ok_or(BAD)?;
        let take = |n: usize| rest.get(..n).ok_or(BAD);
        let value = match tag {
            TAG_TOGGLE => (Stored::Setting(Value::Toggle(take(1)?[0] != 0)), 2),
            TAG_CHOICE => (Stored::Setting(Value::Choice(take(1)?[0].into())), 2),
            TAG_NUMBER => {
                let n = i32::from_le_bytes(take(4)?.try_into().map_err(|_| BAD)?);
                (Stored::Setting(Value::Number(n)), 5)
            }
            TAG_TIME => {
                let b = take(2)?;
                (Stored::Setting(Value::Time { hour: b[0], minute: b[1] }), 3)
            }
            TAG_DATE => {
                let b = take(4)?;
                let year = i16::from_le_bytes([b[0], b[1]]).into();
                (Stored::Setting(Value::Date { year, month: b[2], day: b[3] }), 5)
            }
            TAG_ZONE => {
                let len = usize::from(take(1)?[0]);
                let text =
                    core::str::from_utf8(rest[1..].get(..len).ok_or(BAD)?).map_err(|_| BAD)?;
                (Stored::Zone(ZoneText::try_from(text).map_err(|_| BAD)?), 2 + len)
            }
            TAG_CODE => {
                let len = usize::from(take(1)?[0]);
                let text =
                    core::str::from_utf8(rest.get(1..1 + len).ok_or(BAD)?).map_err(|_| BAD)?;
                (Stored::Code(LoginCode::try_from(text).map_err(|_| BAD)?), 2 + len)
            }
            TAG_SERVER => {
                let key: [u8; 32] = take(32)?.try_into().map_err(|_| BAD)?;
                let len = usize::from(*rest.get(32).ok_or(BAD)?);
                let address =
                    core::str::from_utf8(rest.get(33..33 + len).ok_or(BAD)?).map_err(|_| BAD)?;
                let address = Address::try_from(address).map_err(|_| BAD)?;
                (Stored::Server(ServerConfig { address, key }), 34 + len)
            }
            TAG_SECRET_KEY => {
                let key: SecretKey = take(32)?.try_into().map_err(|_| BAD)?;
                (Stored::SecretKey(key), 33)
            }
            TAG_WIFI => {
                let ssid_len = usize::from(take(1)?[0]);
                let ssid = rest.get(1..1 + ssid_len).ok_or(BAD)?;
                let pw_len = usize::from(*rest.get(1 + ssid_len).ok_or(BAD)?);
                let pw = rest.get(2 + ssid_len..2 + ssid_len + pw_len).ok_or(BAD)?;
                fn text(b: &[u8]) -> Result<&str, SerializationError> {
                    core::str::from_utf8(b).map_err(|_| SerializationError::InvalidFormat)
                }
                let creds = Credentials {
                    ssid: Ssid::try_from(text(ssid)?).map_err(|_| BAD)?,
                    password: Password::try_from(text(pw)?).map_err(|_| BAD)?,
                };
                (Stored::Wifi(creds), 3 + ssid_len + pw_len)
            }
            TAG_UNIX_MS => {
                let ms = i64::from_le_bytes(take(8)?.try_into().map_err(|_| BAD)?);
                (Stored::UnixMs(ms), 9)
            }
            _ => return Err(BAD),
        };
        Ok(value)
    }
}

/// Decides what to write and when: only what changed, once things have settled.
#[derive(Debug)]
pub struct Saver {
    /// What is in flash.
    saved: Snapshot,
    /// What was there at the last poll, and since when.
    seen: Snapshot,
    changed_at_ms: u64,
    last_time_save_ms: Option<u64>,
    /// The zone in flash (`None` until the first save after boot).
    saved_zone: Option<ZoneText>,
}

impl Saver {
    /// Start from what is in flash (or, right after loading, the current state).
    pub fn new(saved: Snapshot) -> Self {
        Self {
            seen: saved.clone(),
            saved,
            changed_at_ms: 0,
            last_time_save_ms: None,
            saved_zone: None,
        }
    }

    /// Settings to write now: those that differ from what is saved, once nothing
    /// has changed for [`SAVE_DELAY_MS`]. Assumes the caller writes them.
    pub fn due(&mut self, now_ms: u64, current: &Snapshot) -> Snapshot {
        if *current != self.seen {
            self.seen = current.clone();
            self.changed_at_ms = now_ms;
        }
        let mut out = Snapshot::new();
        if self.seen == self.saved || now_ms.saturating_sub(self.changed_at_ms) < SAVE_DELAY_MS {
            return out;
        }
        for &(key, value) in &self.seen {
            if !self.saved.contains(&(key, value)) {
                let _ = out.push((key, value));
            }
        }
        self.saved = self.seen.clone();
        out
    }

    /// Settings to write right away, settled or not: before a restart.
    pub fn flush(&mut self, current: &Snapshot) -> Snapshot {
        self.seen = current.clone();
        self.changed_at_ms = 0;
        let out = self.seen.iter().filter(|item| !self.saved.contains(item)).copied().collect();
        self.saved = self.seen.clone();
        out
    }

    /// Whether `zone` needs saving (it changed, or hasn't been saved since boot).
    /// Zones change rarely and on purpose, so there is no waiting.
    pub fn zone_due(&mut self, zone: &TimeZone) -> bool {
        let due = self.saved_zone.as_deref() != Some(zone.text());
        if due {
            self.saved_zone = ZoneText::try_from(zone.text()).ok();
        }
        due
    }

    /// Whether to save the time now (every [`TIME_SAVE_EVERY_MS`]).
    pub fn time_due(&mut self, now_ms: u64) -> bool {
        let due = self.last_time_save_ms.is_none_or(|last| now_ms >= last + TIME_SAVE_EVERY_MS);
        if due {
            self.last_time_save_ms = Some(now_ms);
        }
        due
    }
}

/// A storage error, without the flash driver's details.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Error {
    /// The flash itself failed.
    Flash,
    /// No room left (should not happen: the map reclaims space from old values).
    Full,
    /// The storage area held something unreadable; it was erased.
    Corrupted,
    /// Anything else.
    Other,
}

impl<E> From<sequential_storage::Error<E>> for Error {
    fn from(e: sequential_storage::Error<E>) -> Self {
        match e {
            sequential_storage::Error::Storage { .. } => Error::Flash,
            sequential_storage::Error::FullStorage => Error::Full,
            sequential_storage::Error::Corrupted { .. } => Error::Corrupted,
            _ => Error::Other,
        }
    }
}

type Map<F> = MapStorage<Key, F, Cache<Uncached, Uncached, Uncached, Key>>;

/// What [`Store::load`] did.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Loaded {
    /// Settings put back.
    pub settings: usize,
    /// Whether a saved time was used.
    pub time: bool,
    /// Whether the storage was unreadable and had to be erased.
    pub erased: bool,
}

/// Settings in a key-value map on `flash`, within `range`.
pub struct Store<F: NorFlash> {
    map: Option<Map<F>>,
    range: Range<u32>,
    buffer: [u8; 128],
}

impl<F: NorFlash> Store<F> {
    /// Use `range` of `flash` (whole erase blocks, at least two).
    pub fn new(flash: F, range: Range<u32>) -> Self {
        let map = MapStorage::new(flash, MapConfig::new(range.clone()), Cache::new_uncached());
        Self { map: Some(map), range, buffer: [0; 128] }
    }

    fn map(&mut self) -> &mut Map<F> {
        self.map.as_mut().expect("map is always put back")
    }

    /// Erase the whole area and start empty.
    pub async fn erase(&mut self) -> Result<(), Error> {
        let (mut flash, _) = self.map.take().expect("map is always put back").destroy();
        let result = flash.erase(self.range.start, self.range.end).await.map_err(|_| Error::Flash);
        self.map =
            Some(MapStorage::new(flash, MapConfig::new(self.range.clone()), Cache::new_uncached()));
        result
    }

    /// Store one value.
    pub async fn save(&mut self, key: Key, value: Stored) -> Result<(), Error> {
        let Self { map, buffer, .. } = self;
        let map = map.as_mut().expect("map is always put back");
        Ok(map.store_item(buffer, &key, &value).await?)
    }

    /// Read one value, if there is one.
    pub async fn get(&mut self, key: Key) -> Result<Option<Stored>, Error> {
        let mut buffer = self.buffer;
        Ok(self.map().fetch_item::<Stored>(&mut buffer, &key).await?)
    }

    /// Put saved settings back into `manager`, and the saved time if it is later than
    /// what the clock says (it is set from the build time before this). An unreadable
    /// area is erased, so a bad flash never stops the device from starting.
    pub async fn load<const N: usize>(
        &mut self,
        manager: &mut Manager<'_, N>,
        now_ms: u64,
    ) -> Loaded {
        let mut loaded = Loaded::default();
        for (key, _) in manager.snapshot() {
            match self.get(key).await {
                Ok(Some(Stored::Setting(value))) => {
                    manager.restore(key, value);
                    loaded.settings += 1;
                }
                Ok(_) => {}
                Err(Error::Corrupted) => {
                    let _ = self.erase().await;
                    loaded.erased = true;
                    return loaded;
                }
                // One bad entry: skip it, keep the default.
                Err(_) => {}
            }
        }
        match self.get(ZONE_KEY).await {
            Ok(Some(Stored::Zone(text))) => {
                if let Ok(zone) = TimeZone::parse(&text) {
                    manager.clock_mut().set_zone(zone);
                }
            }
            _ => {
                if let Ok(Some(Stored::Setting(Value::Number(min)))) = self.get(OLD_UTC_KEY).await {
                    manager.clock_mut().set_utc_offset_min(min.clamp(-12 * 60, 14 * 60));
                }
            }
        }
        if let Ok(Some(Stored::UnixMs(saved))) = self.get(TIME_KEY).await {
            let clock = manager.clock_mut();
            if clock.unix_ms(now_ms).is_none_or(|current| saved > current) {
                clock.set(now_ms, saved);
                loaded.time = true;
            }
        }
        loaded
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use embassy_futures::block_on;
    use embedded_storage_async::nor_flash::{
        ErrorType, NorFlashError, NorFlashErrorKind, ReadNorFlash,
    };

    /// NOR flash in memory: erase sets 0xFF, writes can only clear bits.
    pub struct MemFlash(pub Vec<u8>);

    #[derive(Debug)]
    pub struct MemError;

    impl NorFlashError for MemError {
        fn kind(&self) -> NorFlashErrorKind {
            NorFlashErrorKind::Other
        }
    }

    impl ErrorType for MemFlash {
        type Error = MemError;
    }

    impl ReadNorFlash for MemFlash {
        const READ_SIZE: usize = 1;
        async fn read(&mut self, offset: u32, bytes: &mut [u8]) -> Result<(), MemError> {
            let start = offset as usize;
            bytes.copy_from_slice(self.0.get(start..start + bytes.len()).ok_or(MemError)?);
            Ok(())
        }
        fn capacity(&self) -> usize {
            self.0.len()
        }
    }

    impl NorFlash for MemFlash {
        const WRITE_SIZE: usize = 1;
        const ERASE_SIZE: usize = 4096;
        async fn erase(&mut self, from: u32, to: u32) -> Result<(), MemError> {
            self.0.get_mut(from as usize..to as usize).ok_or(MemError)?.fill(0xff);
            Ok(())
        }
        async fn write(&mut self, offset: u32, bytes: &[u8]) -> Result<(), MemError> {
            let start = offset as usize;
            let target = self.0.get_mut(start..start + bytes.len()).ok_or(MemError)?;
            for (t, b) in target.iter_mut().zip(bytes) {
                *t &= b;
            }
            Ok(())
        }
    }

    pub fn erased_flash(pages: usize) -> MemFlash {
        MemFlash(vec![0xff; pages * 4096])
    }

    #[test]
    fn keys_differ_and_are_stable() {
        assert_ne!(key("ALARM", "TIME"), key("CLOCK", "TIME"));
        assert_ne!(key("AB", "C"), key("A", "BC"), "the slash separates");
        assert_eq!(
            key("ALARM", "TIME"),
            0xfef7_defe,
            "standard FNV-1a; changing it loses everyone's settings"
        );
    }

    #[test]
    fn values_round_trip() {
        let values = [
            Stored::Setting(Value::Toggle(true)),
            Stored::Setting(Value::Choice(2)),
            Stored::Setting(Value::Number(-210)),
            Stored::Setting(Value::Time { hour: 7, minute: 30 }),
            Stored::Setting(Value::Date { year: 2026, month: 11, day: 27 }),
            Stored::UnixMs(1_764_000_000_000),
            Stored::Zone(ZoneText::try_from("CET-1CEST,M3.5.0,M10.5.0/3").unwrap()),
            Stored::Zone(ZoneText::try_from("x".repeat(crate::zone::MAX_LEN).as_str()).unwrap()),
            Stored::Wifi(Credentials {
                ssid: Ssid::try_from("x".repeat(32).as_str()).unwrap(),
                password: Password::try_from("y".repeat(64).as_str()).unwrap(),
            }),
            Stored::Wifi(Credentials { ssid: Ssid::new(), password: Password::new() }),
            Stored::SecretKey([0xa5; 32]),
            Stored::Server(ServerConfig {
                address: Address::try_from("x".repeat(64).as_str()).unwrap(),
                key: [7; 32],
            }),
            Stored::Server(ServerConfig { address: Address::new(), key: [0; 32] }),
            Stored::Code(LoginCode::try_from("7Q2K-M9XD-4H6P").unwrap()),
        ];
        for v in values {
            let mut buf = [0u8; 128];
            let n = v.serialize_into(&mut buf).unwrap();
            assert_eq!(Stored::deserialize_from(&buf[..n]).unwrap(), (v, n));
        }
        assert!(Stored::deserialize_from(&[99, 0, 0]).is_err(), "unknown tag");
        assert!(Stored::deserialize_from(&[TAG_NUMBER, 1]).is_err(), "too short");
    }

    #[test]
    fn store_keeps_the_latest_value() {
        block_on(async {
            let mut store = Store::new(erased_flash(4), 0..4 * 4096);
            assert_eq!(store.get(1).await, Ok(None));
            for n in 0..2000 {
                store.save(1, Stored::Setting(Value::Number(n))).await.unwrap();
            }
            store.save(2, Stored::UnixMs(5)).await.unwrap();
            assert_eq!(
                store.get(1).await,
                Ok(Some(Stored::Setting(Value::Number(1999)))),
                "old values reclaimed"
            );
            assert_eq!(store.get(2).await, Ok(Some(Stored::UnixMs(5))));
        });
    }

    #[test]
    fn garbage_is_erased_not_fatal() {
        block_on(async {
            let mut flash = erased_flash(4);
            for (i, b) in flash.0.iter_mut().enumerate() {
                *b = (i * 7 + 3) as u8;
            }
            let mut store = Store::new(flash, 0..4 * 4096);
            let result = store.get(1).await;
            if result.is_err() {
                store.erase().await.unwrap();
            }
            store.save(1, Stored::UnixMs(1)).await.unwrap();
            assert_eq!(store.get(1).await, Ok(Some(Stored::UnixMs(1))));
        });
    }

    #[test]
    fn settings_survive_a_reboot() {
        use crate::apps::{alarm::Alarm, clock::Clock, life::Life, status::Status, timer::Timer};
        use crate::input::{Button, Event, Press};
        use crate::settings::Settings as _;

        block_on(async {
            let mut flash = erased_flash(16);

            // First boot: change some things and save everything that changed.
            {
                let (mut clock, mut alarm, mut timer) = (Clock::new(), Alarm::new(), Timer::new());
                let (mut status, mut life) = (Status::new(), Life::new(1));
                let mut m =
                    Manager::new([&mut clock, &mut alarm, &mut timer, &mut status, &mut life], 0);
                m.clock_mut().set(0, 1_000_000_000_000);
                let mut saver = Saver::new(m.snapshot());

                drop(m);
                alarm.set(0, Value::Toggle(true));
                alarm.set(1, Value::Time { hour: 6, minute: 45 });
                timer.set(0, Value::Number(25));
                clock.set(0, Value::Toggle(false));
                let mut m =
                    Manager::new([&mut clock, &mut alarm, &mut timer, &mut status, &mut life], 0);
                m.clock_mut().set(0, 1_000_000_000_000);
                m.clock_mut().set_utc_offset_min(60);
                for _ in 0..3 {
                    m.handle(Event { button: Button::BrightnessUp, press: Press::Down }, 0);
                    m.handle(Event { button: Button::BrightnessUp, press: Press::Up }, 0);
                }

                let mut store = Store::new(flash, 0..16 * 4096);
                assert!(saver.due(0, &m.snapshot()).is_empty(), "just changed: wait");
                let changes = saver.due(SAVE_DELAY_MS, &m.snapshot());
                assert_eq!(changes.len(), 5, "alarm on + time, timer, clock secs, brightness");
                m.clock_mut().set_zone(TimeZone::parse("CET-1CEST,M3.5.0,M10.5.0/3").unwrap());
                assert!(saver.zone_due(m.clock().zone()));
                let zone = ZoneText::try_from(m.clock().zone().text()).unwrap();
                store.save(ZONE_KEY, Stored::Zone(zone)).await.unwrap();
                for (key, value) in changes {
                    store.save(key, Stored::Setting(value)).await.unwrap();
                }
                store.save(TIME_KEY, Stored::UnixMs(1_000_000_500_000)).await.unwrap();
                flash = store.map.take().unwrap().destroy().0;
            }

            // Reboot: fresh apps with defaults, clock from an older build time.
            let (mut clock, mut alarm, mut timer) = (Clock::new(), Alarm::new(), Timer::new());
            let (mut status, mut life) = (Status::new(), Life::new(1));
            let mut m =
                Manager::new([&mut clock, &mut alarm, &mut timer, &mut status, &mut life], 0);
            m.clock_mut().set(0, 1_000_000_000_000);
            let mut store = Store::new(flash, 0..16 * 4096);
            let loaded = store.load(&mut m, 0).await;
            assert_eq!(loaded, Loaded { settings: 5, time: true, erased: false });
            assert_eq!(
                m.clock().unix_ms(0),
                Some(1_000_000_500_000),
                "saved time is later than the build"
            );
            assert!(m.clock().zone().has_dst(), "the zone with its daylight-saving rule");
            assert_eq!(
                m.clock().utc_offset_min(0),
                120,
                "the saved time, 2001-09-09, is summer: UTC+2"
            );
            let steps = f32::from(crate::levels::STEPS);
            assert_eq!(m.brightness(), (steps / 2.0 + 3.0) / steps);
            drop(m);
            assert_eq!(alarm.get(0), Value::Toggle(true));
            assert_eq!(alarm.get(1), Value::Time { hour: 6, minute: 45 });
            assert_eq!(timer.get(0), Value::Number(25));
            assert_eq!(clock.get(0), Value::Toggle(false));
        });
    }

    #[test]
    fn every_saved_setting_has_its_own_key() {
        use crate::apps::{alarm::Alarm, clock::Clock, life::Life, status::Status, timer::Timer};
        let (mut clock, mut alarm, mut timer) = (Clock::new(), Alarm::new(), Timer::new());
        let (mut status, mut life) = (Status::new(), Life::new(1));
        let mut m = Manager::new([&mut clock, &mut alarm, &mut timer, &mut status, &mut life], 0);
        let snapshot = m.snapshot();
        let mut keys: Vec<Key> = snapshot.iter().map(|(k, _)| *k).chain([TIME_KEY]).collect();
        let n = keys.len();
        keys.sort();
        keys.dedup();
        assert_eq!(keys.len(), n);
        assert!(n < MAX_SAVED, "room to grow");
    }

    #[test]
    fn bad_saved_values_are_ignored() {
        use crate::apps::alarm::Alarm;
        use crate::settings::Settings as _;
        let mut alarm = Alarm::new();
        let mut x = Alarm::new();
        let mut m = Manager::new([&mut alarm, &mut x], 0);
        m.restore(key("ALARM", "TIME"), Value::Time { hour: 25, minute: 0 });
        m.restore(key("ALARM", "TIME"), Value::Toggle(true));
        m.restore(key("NOPE", "NOPE"), Value::Toggle(true));
        drop(m);
        assert_eq!(alarm.get(1), Value::Time { hour: 7, minute: 0 }, "default kept");
    }

    fn snap(items: &[(Key, i32)]) -> Snapshot {
        items.iter().map(|&(k, n)| (k, Value::Number(n))).collect()
    }

    #[test]
    fn saver_waits_for_things_to_settle() {
        let mut saver = Saver::new(snap(&[(1, 0), (2, 0)]));
        assert!(saver.due(0, &snap(&[(1, 0), (2, 0)])).is_empty(), "nothing changed");

        saver.due(1000, &snap(&[(1, 5), (2, 0)]));
        saver.due(2000, &snap(&[(1, 6), (2, 0)])); // still changing
        assert!(saver.due(4999, &snap(&[(1, 6), (2, 0)])).is_empty(), "not settled yet");
        let written = saver.due(5000, &snap(&[(1, 6), (2, 0)]));
        assert_eq!(written, snap(&[(1, 6)]), "only the changed key");
        assert!(saver.due(9000, &snap(&[(1, 6), (2, 0)])).is_empty(), "already saved");
    }

    #[test]
    fn flush_writes_unsettled_changes() {
        let mut saver = Saver::new(snap(&[(1, 0), (2, 0)]));
        saver.due(1000, &snap(&[(1, 5), (2, 0)]));
        assert_eq!(saver.flush(&snap(&[(1, 5), (2, 0)])), snap(&[(1, 5)]));
        assert!(saver.due(10_000, &snap(&[(1, 5), (2, 0)])).is_empty(), "not written twice");
    }

    #[test]
    fn wifi_credentials_survive_and_can_be_forgotten() {
        block_on(async {
            let mut store = Store::new(erased_flash(4), 0..4 * 4096);
            let home = Credentials {
                ssid: Ssid::try_from("home").unwrap(),
                password: Password::try_from("correct horse").unwrap(),
            };
            store.save(WIFI_KEY, Stored::Wifi(home.clone())).await.unwrap();
            assert_eq!(store.get(WIFI_KEY).await, Ok(Some(Stored::Wifi(home))));
            let forgotten = Credentials { ssid: Ssid::new(), password: Password::new() };
            store.save(WIFI_KEY, Stored::Wifi(forgotten.clone())).await.unwrap();
            assert_eq!(store.get(WIFI_KEY).await, Ok(Some(Stored::Wifi(forgotten))));
        });
    }

    #[test]
    fn zone_saved_once_then_on_change() {
        let mut saver = Saver::new(Snapshot::new());
        let berlin = TimeZone::parse("CET-1CEST,M3.5.0,M10.5.0/3").unwrap();
        assert!(saver.zone_due(&berlin), "first time after boot");
        assert!(!saver.zone_due(&berlin));
        assert!(saver.zone_due(&TimeZone::fixed(60)));
    }

    #[test]
    fn old_fixed_offset_still_loads() {
        use crate::apps::alarm::Alarm;
        block_on(async {
            let mut store = Store::new(erased_flash(4), 0..4 * 4096);
            store.save(OLD_UTC_KEY, Stored::Setting(Value::Number(120))).await.unwrap();
            let (mut a, mut b) = (Alarm::new(), Alarm::new());
            let mut m = Manager::new([&mut a, &mut b], 0);
            store.load(&mut m, 0).await;
            assert_eq!(m.clock().utc_offset_min(0), 120);
        });
    }

    #[test]
    fn saver_time_every_minute() {
        let mut saver = Saver::new(Snapshot::new());
        assert!(saver.time_due(0));
        assert!(!saver.time_due(TIME_SAVE_EVERY_MS - 1));
        assert!(saver.time_due(TIME_SAVE_EVERY_MS));
    }
}
