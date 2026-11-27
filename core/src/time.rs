//! Wall-clock time: what time it is, as opposed to how long since boot.
//!
//! The device only counts milliseconds since boot. [`WallClock`] remembers how that
//! maps to real time once something sets it (build time, CLI, server), and turns it
//! into a local [`DateTime`].
//!
//! Time zones, with daylight saving, are POSIX TZ strings: see [`crate::zone`].

use crate::zone::TimeZone;

/// Milliseconds in a day.
const DAY_MS: i64 = 86_400_000;

/// A calendar date and time of day.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct DateTime {
    /// Year, e.g. 2026.
    pub year: i32,
    /// Month, `1..=12`.
    pub month: u8,
    /// Day of the month, `1..=31`.
    pub day: u8,
    /// Hour, `0..24`.
    pub hour: u8,
    /// Minute, `0..60`.
    pub minute: u8,
    /// Second, `0..60`.
    pub second: u8,
    /// Day of the week, Monday = 0.
    pub weekday: u8,
}

impl DateTime {
    /// The date and time `ms` milliseconds after 1970-01-01 00:00 (negative is before).
    pub fn from_unix_ms(ms: i64) -> Self {
        let days = ms.div_euclid(DAY_MS);
        let secs = ms.rem_euclid(DAY_MS) / 1000;
        let (year, month, day) = civil_from_days(days);
        Self {
            year,
            month,
            day,
            hour: (secs / 3600) as u8,
            minute: (secs / 60 % 60) as u8,
            second: (secs % 60) as u8,
            // 1970-01-01 was a Thursday.
            weekday: (days + 3).rem_euclid(7) as u8,
        }
    }

    /// `MON` … `SUN`.
    pub fn weekday_name(&self) -> &'static str {
        ["MON", "TUE", "WED", "THU", "FRI", "SAT", "SUN"][self.weekday as usize]
    }

    /// `JAN` … `DEC`.
    pub fn month_name(&self) -> &'static str {
        ["JAN", "FEB", "MAR", "APR", "MAY", "JUN", "JUL", "AUG", "SEP", "OCT", "NOV", "DEC"]
            [self.month as usize - 1]
    }
}

/// Year, month, day for a count of days since 1970-01-01.
///
/// Howard Hinnant's `civil_from_days`: exact for the proleptic Gregorian calendar.
fn civil_from_days(days: i64) -> (i32, u8, u8) {
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097; // day of era, 0..146097
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365; // year of era
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100); // day of year, from March 1
    let mp = (5 * doy + 2) / 153; // month, from March = 0
    let day = (doy - (153 * mp + 2) / 5 + 1) as u8;
    let month = if mp < 10 { mp + 3 } else { mp - 9 } as u8;
    let year = (yoe + era * 400 + i64::from(month <= 2)) as i32;
    (year, month, day)
}

/// Days since 1970-01-01 for a date. Inverse of `civil_from_days` (Hinnant's
/// `days_from_civil`).
pub fn days_from_civil(year: i32, month: u8, day: u8) -> i64 {
    let y = i64::from(year) - i64::from(month <= 2);
    let era = y.div_euclid(400);
    let yoe = y - era * 400;
    let m = i64::from(month);
    let doy = (153 * (if m > 2 { m - 3 } else { m + 9 }) + 2) / 5 + i64::from(day) - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146_097 + doe - 719_468
}

/// Whether `year` has a 29 February.
pub fn is_leap_year(year: i32) -> bool {
    (year % 4 == 0 && year % 100 != 0) || year % 400 == 0
}

/// Days in `month` (`1..=12`) of `year`.
pub fn days_in_month(year: i32, month: u8) -> u8 {
    match month {
        2 if is_leap_year(year) => 29,
        2 => 28,
        4 | 6 | 9 | 11 => 30,
        _ => 31,
    }
}

impl DateTime {
    /// Milliseconds since 1970 for this date and time, read as UTC (`weekday` is
    /// ignored).
    pub fn to_unix_ms(&self) -> i64 {
        let days = days_from_civil(self.year, self.month, self.day);
        let secs =
            i64::from(self.hour) * 3600 + i64::from(self.minute) * 60 + i64::from(self.second);
        days * DAY_MS + secs * 1000
    }
}

/// Maps time since boot to real time, once something has told it the time.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct WallClock {
    /// Unix time in ms at boot (`now_ms = 0`), once known.
    unix_ms_at_boot: Option<i64>,
    zone: TimeZone,
}

impl WallClock {
    /// A clock that doesn't know the time yet, at UTC.
    pub const fn new() -> Self {
        Self { unix_ms_at_boot: None, zone: TimeZone::utc() }
    }

    /// It is `unix_ms` now, `now_ms` after boot.
    pub fn set(&mut self, now_ms: u64, unix_ms: i64) {
        self.unix_ms_at_boot = Some(unix_ms - now_ms as i64);
    }

    /// It is `local` (local time, in this clock's time zone) now, `now_ms` after boot.
    ///
    /// Around a daylight-saving change a local time can be ambiguous (the hour that
    /// repeats) or missing (the hour that's skipped); either way this picks a nearby
    /// reading, which is fine for setting a clock by hand.
    pub fn set_local(&mut self, now_ms: u64, local: &DateTime) {
        let as_utc_s = local.to_unix_ms().div_euclid(1000);
        // Guess with the offset at "local read as UTC", then correct once.
        let guess_s = as_utc_s - i64::from(self.zone.offset_s_at(as_utc_s));
        let offset_s = self.zone.offset_s_at(guess_s);
        self.set(now_ms, local.to_unix_ms() - i64::from(offset_s) * 1000);
    }

    /// Whether the time has been set.
    pub fn is_set(&self) -> bool {
        self.unix_ms_at_boot.is_some()
    }

    /// The time zone.
    pub fn zone(&self) -> &TimeZone {
        &self.zone
    }

    /// Use `zone`, e.g. with daylight saving. Keeps the moment in time; only the
    /// local reading changes.
    pub fn set_zone(&mut self, zone: TimeZone) {
        self.zone = zone;
    }

    /// Set the time zone to a fixed offset from UTC, in minutes (e.g. 60 for CET),
    /// with no daylight saving.
    pub fn set_utc_offset_min(&mut self, minutes: i32) {
        self.zone = TimeZone::fixed(minutes);
    }

    /// Offset from UTC at `now_ms` after boot, in minutes (it changes with daylight
    /// saving). The zone's winter offset while the clock isn't set.
    pub fn utc_offset_min(&self, now_ms: u64) -> i32 {
        let unix_s = self.unix_ms(now_ms).map_or(0, |ms| ms.div_euclid(1000));
        self.zone.offset_s_at(unix_s) / 60
    }

    /// Unix time in ms at `now_ms` after boot, if set.
    pub fn unix_ms(&self, now_ms: u64) -> Option<i64> {
        self.unix_ms_at_boot.map(|boot| boot + now_ms as i64)
    }

    /// Local date and time at `now_ms` after boot, if set.
    pub fn local(&self, now_ms: u64) -> Option<DateTime> {
        let unix = self.unix_ms(now_ms)?;
        let offset_s = self.zone.offset_s_at(unix.div_euclid(1000));
        Some(DateTime::from_unix_ms(unix + i64::from(offset_s) * 1000))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn dt(
        year: i32,
        month: u8,
        day: u8,
        hour: u8,
        minute: u8,
        second: u8,
        weekday: u8,
    ) -> DateTime {
        DateTime { year, month, day, hour, minute, second, weekday }
    }

    #[test]
    fn epoch() {
        assert_eq!(DateTime::from_unix_ms(0), dt(1970, 1, 1, 0, 0, 0, 3));
    }

    #[test]
    fn known_dates() {
        // 1_700_000_000 s: Tuesday 2023-11-14 22:13:20 UTC.
        assert_eq!(DateTime::from_unix_ms(1_700_000_000_000), dt(2023, 11, 14, 22, 13, 20, 1));
        // Leap day 2000 (divisible by 400): Tuesday.
        assert_eq!(DateTime::from_unix_ms(951_782_400_000), dt(2000, 2, 29, 0, 0, 0, 1));
        // 2100 is not a leap year: Feb 28 is followed by Mar 1.
        let feb28 = DateTime::from_unix_ms(4_107_456_000_000);
        assert_eq!((feb28.month, feb28.day), (2, 28));
        let next = DateTime::from_unix_ms(4_107_456_000_000 + DAY_MS);
        assert_eq!((next.month, next.day), (3, 1));
    }

    #[test]
    fn before_epoch() {
        // One second before: Wednesday 1969-12-31 23:59:59.
        assert_eq!(DateTime::from_unix_ms(-1000), dt(1969, 12, 31, 23, 59, 59, 2));
        assert_eq!(DateTime::from_unix_ms(-1), dt(1969, 12, 31, 23, 59, 59, 2), "rounds down");
    }

    #[test]
    fn names() {
        let t = DateTime::from_unix_ms(1_700_000_000_000);
        assert_eq!((t.weekday_name(), t.month_name()), ("TUE", "NOV"));
    }

    #[test]
    fn days_round_trip() {
        for days in (-800_000..800_000).step_by(997) {
            let (y, m, d) = civil_from_days(days);
            assert_eq!(days_from_civil(y, m, d), days, "{y}-{m}-{d}");
        }
    }

    #[test]
    fn unix_round_trip() {
        let t = DateTime::from_unix_ms(1_700_000_000_000);
        assert_eq!(t.to_unix_ms(), 1_700_000_000_000);
    }

    #[test]
    fn month_lengths() {
        assert_eq!(days_in_month(2026, 2), 28);
        assert_eq!(days_in_month(2028, 2), 29);
        assert_eq!(days_in_month(2100, 2), 28);
        assert_eq!(days_in_month(2000, 2), 29);
        assert_eq!(days_in_month(2026, 11), 30);
    }

    #[test]
    fn set_local_respects_the_offset() {
        let mut clock = WallClock::new();
        clock.set_utc_offset_min(60);
        let local =
            DateTime { year: 2026, month: 11, day: 26, hour: 9, minute: 30, second: 0, weekday: 0 };
        clock.set_local(1000, &local);
        let back = clock.local(1000).unwrap();
        assert_eq!((back.hour, back.minute, back.day), (9, 30, 26));
        assert_eq!(
            clock.unix_ms(1000).unwrap(),
            local.to_unix_ms() - 3_600_000,
            "UTC is an hour behind"
        );
    }

    #[test]
    fn local_time_follows_daylight_saving() {
        let mut clock = WallClock::new();
        clock.set_zone(TimeZone::parse("CET-1CEST,M3.5.0,M10.5.0/3").unwrap());
        // 2026-03-29 00:59:59 UTC, one second before clocks go forward.
        clock.set(0, 1_774_745_999_000);
        let before = clock.local(0).unwrap();
        let after = clock.local(1000).unwrap();
        assert_eq!((before.hour, before.minute, before.second), (1, 59, 59));
        assert_eq!((after.hour, after.minute, after.second), (3, 0, 0), "02:00 → 03:00");
        assert_eq!(clock.utc_offset_min(1000), 120);
    }

    #[test]
    fn set_local_in_summer() {
        let mut clock = WallClock::new();
        clock.set_zone(TimeZone::parse("CET-1CEST,M3.5.0,M10.5.0/3").unwrap());
        let july =
            DateTime { year: 2026, month: 7, day: 1, hour: 12, minute: 0, second: 0, weekday: 2 };
        clock.set_local(0, &july);
        assert_eq!(clock.unix_ms(0), Some(july.to_unix_ms() - 2 * 3_600_000), "UTC+2 in July");
        let back = clock.local(0).unwrap();
        assert_eq!((back.hour, back.minute), (12, 0));
    }

    #[test]
    fn clock_follows_uptime() {
        let mut clock = WallClock::new();
        assert!(clock.local(5000).is_none());
        clock.set(5000, 1_700_000_000_000);
        assert_eq!(clock.unix_ms(6000), Some(1_700_000_001_000));
        assert_eq!(clock.local(6000).unwrap().second, 21);
    }

    #[test]
    fn utc_offset_crosses_midnight() {
        let mut clock = WallClock::new();
        clock.set(0, 1_700_000_000_000); // 22:13:20 UTC, Tuesday
        clock.set_utc_offset_min(120);
        let t = clock.local(0).unwrap();
        assert_eq!((t.day, t.hour, t.minute, t.weekday), (15, 0, 13, 2));
    }
}
