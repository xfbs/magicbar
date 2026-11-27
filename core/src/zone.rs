//! Time zones with daylight saving, as POSIX TZ strings.
//!
//! A POSIX TZ string holds a zone's whole rule in a few bytes, e.g. Berlin:
//!
//! ```text
//! CET-1CEST,M3.5.0,M10.5.0/3
//! │  │ │    │       └ DST ends: October, last (5th) Sunday (0), at 03:00 local DST time
//! │  │ │    └ DST starts: March, last Sunday, at 02:00 (the default) local standard time
//! │  │ └ name in summer (offset defaults to one hour more)
//! │  └ offset: hours to ADD to local time to get UTC, so -1 means UTC+1
//! └ name in winter
//! ```
//!
//! Every system's time-zone files end with this string (`/etc/localtime`), so the CLI
//! can send the computer's zone without a table of zone names.
//!
//! Supported: names as letters or `<…>`, offsets `[+-]h[:mm[:ss]]`, rules `Mm.w.d`,
//! `Jn` and `n`, with `/time` (which may be negative or past 24 h). Not supported: a
//! summer name with no rule (pre-2007 US default); [`TimeZone::parse`] refuses it.

use crate::time::{days_from_civil, is_leap_year};

/// Longest TZ string kept (real ones are under 40 bytes).
pub const MAX_LEN: usize = 48;
/// The TZ string type.
pub type ZoneText = heapless::String<MAX_LEN>;

/// When DST starts or ends: a day of the year and a time of day.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Rule {
    day: RuleDay,
    /// Seconds after local midnight of that day (may be negative or over 24 h).
    time_s: i32,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum RuleDay {
    /// `Mm.w.d`: month `m`, the `w`-th (5 = last) weekday `d` (0 = Sunday).
    Month { month: u8, week: u8, weekday: u8 },
    /// `Jn`: day `n` of 1..=365, never counting 29 February.
    Julian1(u16),
    /// `n`: day `n` of 0..=365, counting 29 February.
    Julian0(u16),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Dst {
    /// Seconds east of UTC in summer.
    offset_s: i32,
    start: Rule,
    end: Rule,
}

/// A time zone: a UTC offset, and optionally a daylight-saving rule.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TimeZone {
    /// The string it was parsed from (empty for UTC).
    text: ZoneText,
    /// Seconds east of UTC in winter (standard time).
    std_offset_s: i32,
    dst: Option<Dst>,
}

/// Why a TZ string was refused.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ParseError;

impl Default for TimeZone {
    fn default() -> Self {
        Self::utc()
    }
}

impl TimeZone {
    /// UTC, no daylight saving.
    pub const fn utc() -> Self {
        Self { text: ZoneText::new(), std_offset_s: 0, dst: None }
    }

    /// A fixed offset from UTC, no daylight saving (e.g. set on the device by hand).
    pub fn fixed(offset_min: i32) -> Self {
        let mut text = ZoneText::new();
        // POSIX offsets are UTC minus local: the sign is flipped.
        let (sign, m) = (if offset_min > 0 { '-' } else { '+' }, offset_min.unsigned_abs());
        let _ = core::fmt::write(&mut text, format_args!("<UTC>{sign}{}:{:02}", m / 60, m % 60));
        Self { text, std_offset_s: offset_min * 60, dst: None }
    }

    /// Parse a POSIX TZ string, e.g. `CET-1CEST,M3.5.0,M10.5.0/3`.
    pub fn parse(text: &str) -> Result<Self, ParseError> {
        let stored = ZoneText::try_from(text).map_err(|_| ParseError)?;
        let mut p = Parser { s: text.as_bytes(), i: 0 };
        p.name()?;
        let std_offset_s = -p.offset()?;
        if p.done() {
            return Ok(Self { text: stored, std_offset_s, dst: None });
        }
        p.name()?;
        let dst_offset_s = if p.peek() == Some(b',') { std_offset_s + 3600 } else { -p.offset()? };
        // A summer name needs a rule; we don't guess the old US default.
        p.expect(b',')?;
        let start = p.rule()?;
        p.expect(b',')?;
        let end = p.rule()?;
        if !p.done() {
            return Err(ParseError);
        }
        Ok(Self {
            text: stored,
            std_offset_s,
            dst: Some(Dst { offset_s: dst_offset_s, start, end }),
        })
    }

    /// The TZ string this came from (`<UTC>+0:00` style for fixed offsets, empty for
    /// UTC).
    pub fn text(&self) -> &str {
        &self.text
    }

    /// Whether this zone has daylight saving.
    pub fn has_dst(&self) -> bool {
        self.dst.is_some()
    }

    /// Seconds east of UTC at the instant `unix_s`.
    pub fn offset_s_at(&self, unix_s: i64) -> i32 {
        let Some(dst) = self.dst else {
            return self.std_offset_s;
        };
        // The year by local standard time; transitions near New Year don't happen.
        let local_days = (unix_s + i64::from(self.std_offset_s)).div_euclid(86_400);
        let year = crate::time::DateTime::from_unix_ms(local_days * 86_400_000).year;
        // Start is given in standard time, end in summer time.
        let start = rule_utc_s(&dst.start, year, self.std_offset_s);
        let end = rule_utc_s(&dst.end, year, dst.offset_s);
        let summer = if start < end {
            (start..end).contains(&unix_s) // northern hemisphere
        } else {
            unix_s >= start || unix_s < end // southern: summer spans New Year
        };
        if summer { dst.offset_s } else { self.std_offset_s }
    }
}

/// When `rule` happens in `year`, in UTC seconds, given the offset in force before it.
fn rule_utc_s(rule: &Rule, year: i32, offset_before_s: i32) -> i64 {
    let days = match rule.day {
        RuleDay::Month { month, week, weekday } => {
            let first = days_from_civil(year, month, 1);
            // 1970-01-01 was a Thursday: 4 with Sunday = 0.
            let first_weekday = (first + 4).rem_euclid(7) as u8;
            let mut day = 1 + (weekday + 7 - first_weekday) % 7 + (week - 1) * 7;
            let len = crate::time::days_in_month(year, month);
            while day > len {
                day -= 7; // "week 5" means the last one
            }
            first + i64::from(day) - 1
        }
        RuleDay::Julian1(n) => {
            let skip_leap = is_leap_year(year) && n >= 60;
            days_from_civil(year, 1, 1) + i64::from(n) - 1 + i64::from(skip_leap)
        }
        RuleDay::Julian0(n) => days_from_civil(year, 1, 1) + i64::from(n),
    };
    days * 86_400 + i64::from(rule.time_s) - i64::from(offset_before_s)
}

struct Parser<'a> {
    s: &'a [u8],
    i: usize,
}

impl Parser<'_> {
    fn peek(&self) -> Option<u8> {
        self.s.get(self.i).copied()
    }

    fn done(&self) -> bool {
        self.i == self.s.len()
    }

    fn expect(&mut self, c: u8) -> Result<(), ParseError> {
        if self.peek() == Some(c) {
            self.i += 1;
            Ok(())
        } else {
            Err(ParseError)
        }
    }

    /// `CET`, or `<+0530>`: at least three characters.
    fn name(&mut self) -> Result<(), ParseError> {
        let start = self.i;
        if self.peek() == Some(b'<') {
            self.i += 1;
            while self.peek().is_some_and(|c| c != b'>') {
                self.i += 1;
            }
            self.expect(b'>')?;
            return if self.i - start >= 5 { Ok(()) } else { Err(ParseError) };
        }
        while self.peek().is_some_and(|c| c.is_ascii_alphabetic()) {
            self.i += 1;
        }
        if self.i - start >= 3 { Ok(()) } else { Err(ParseError) }
    }

    fn number(&mut self) -> Result<i32, ParseError> {
        let start = self.i;
        let mut n: i32 = 0;
        while let Some(c @ b'0'..=b'9') = self.peek() {
            n = n
                .checked_mul(10)
                .and_then(|n| n.checked_add(i32::from(c - b'0')))
                .ok_or(ParseError)?;
            self.i += 1;
        }
        if self.i == start { Err(ParseError) } else { Ok(n) }
    }

    /// `[+-]h[:mm[:ss]]` in seconds.
    fn offset(&mut self) -> Result<i32, ParseError> {
        let sign = match self.peek() {
            Some(b'-') => {
                self.i += 1;
                -1
            }
            Some(b'+') => {
                self.i += 1;
                1
            }
            _ => 1,
        };
        let hours = self.number()?;
        let mut secs = hours * 3600;
        for unit in [60, 1] {
            if self.peek() != Some(b':') {
                break;
            }
            self.i += 1;
            let n = self.number()?;
            if n >= 60 {
                return Err(ParseError);
            }
            secs += n * unit;
        }
        if hours > 167 {
            return Err(ParseError);
        }
        Ok(sign * secs)
    }

    /// `Mm.w.d[/time]`, `Jn[/time]` or `n[/time]`.
    fn rule(&mut self) -> Result<Rule, ParseError> {
        let day = match self.peek() {
            Some(b'M') => {
                self.i += 1;
                let month = self.number()?;
                self.expect(b'.')?;
                let week = self.number()?;
                self.expect(b'.')?;
                let weekday = self.number()?;
                if !(1..=12).contains(&month) || !(1..=5).contains(&week) || weekday > 6 {
                    return Err(ParseError);
                }
                RuleDay::Month { month: month as u8, week: week as u8, weekday: weekday as u8 }
            }
            Some(b'J') => {
                self.i += 1;
                let n = self.number()?;
                if !(1..=365).contains(&n) {
                    return Err(ParseError);
                }
                RuleDay::Julian1(n as u16)
            }
            _ => {
                let n = self.number()?;
                if n > 365 {
                    return Err(ParseError);
                }
                RuleDay::Julian0(n as u16)
            }
        };
        let time_s = if self.peek() == Some(b'/') {
            self.i += 1;
            self.offset()?
        } else {
            2 * 3600
        };
        Ok(Rule { day, time_s })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Offset in minutes at `unix_s`.
    fn at(zone: &TimeZone, unix_s: i64) -> i32 {
        zone.offset_s_at(unix_s) / 60
    }

    /// Checks a transition found by Python's `zoneinfo` (the system tz database):
    /// `before` minutes one second earlier, `after` at the instant.
    fn transition(tz: &str, unix_s: i64, before: i32, after: i32) {
        let zone = TimeZone::parse(tz).unwrap();
        assert_eq!(at(&zone, unix_s - 1), before, "{tz} just before {unix_s}");
        assert_eq!(at(&zone, unix_s), after, "{tz} at {unix_s}");
    }

    #[test]
    fn berlin_2026() {
        let tz = "CET-1CEST,M3.5.0,M10.5.0/3";
        transition(tz, 1_774_746_000, 60, 120); // 2026-03-29 01:00 UTC
        transition(tz, 1_792_890_000, 120, 60); // 2026-10-25 01:00 UTC
    }

    #[test]
    fn new_york_2026() {
        let tz = "EST5EDT,M3.2.0,M11.1.0";
        transition(tz, 1_772_953_200, -300, -240); // 2026-03-08 07:00 UTC
        transition(tz, 1_793_512_800, -240, -300); // 2026-11-01 06:00 UTC
    }

    #[test]
    fn sydney_2026_summer_spans_new_year() {
        let tz = "AEST-10AEDT,M10.1.0,M4.1.0/3";
        transition(tz, 1_775_318_400, 660, 600); // 2026-04-04 16:00 UTC
        transition(tz, 1_791_043_200, 600, 660); // 2026-10-03 16:00 UTC
        let zone = TimeZone::parse(tz).unwrap();
        assert_eq!(at(&zone, 1_767_225_600), 660, "1 January is summer");
    }

    #[test]
    fn nuuk_2026_odd_names_and_negative_times() {
        let tz = "<-02>2<-01>,M3.5.0/-1,M10.5.0/0";
        transition(tz, 1_774_746_000, -120, -60);
        transition(tz, 1_792_890_000, -60, -120);
    }

    #[test]
    fn fixed_offsets() {
        let india = TimeZone::parse("IST-5:30").unwrap();
        assert_eq!(at(&india, 0), 330);
        assert!(!india.has_dst());
        assert_eq!(at(&TimeZone::parse("UTC0").unwrap(), 0), 0);
        let fixed = TimeZone::fixed(-210);
        assert_eq!(at(&fixed, 0), -210);
        assert_eq!(TimeZone::parse(fixed.text()).unwrap(), fixed, "fixed zones round-trip as text");
        assert_eq!(TimeZone::parse(TimeZone::fixed(60).text()).unwrap().offset_s_at(0), 3600);
    }

    #[test]
    fn julian_rules() {
        // Same as Berlin 2026, written as day numbers: Mar 29 = J88, Oct 25 = J298.
        let zone = TimeZone::parse("CET-1CEST,J88/2,J298/3").unwrap();
        assert_eq!(at(&zone, 1_774_746_000), 120);
        assert_eq!(at(&zone, 1_792_890_000), 60);
        // Zero-based, counting 29 Feb: 2026 has none, so day 87 is 29 March.
        let zero = TimeZone::parse("CET-1CEST,87,297/3").unwrap();
        assert_eq!(at(&zero, 1_774_746_000), 120);
    }

    #[test]
    fn refuses_nonsense() {
        for bad in [
            "",
            "C",
            "CET",
            "CET-1CEST",
            "CET-1CEST,M13.5.0,M10.5.0",
            "CET-1CEST,M3.5.0",
            "CET-1 x",
            "<+01",
            "CET-200",
        ] {
            assert_eq!(TimeZone::parse(bad), Err(ParseError), "{bad:?}");
        }
        assert!(TimeZone::parse(&"A".repeat(MAX_LEN + 1)).is_err(), "too long to keep");
    }
}
