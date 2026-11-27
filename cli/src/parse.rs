//! Turning what the user types into protocol values, and back.

use std::time::Duration;

use anyhow::{Result, bail};
use magicbar_protocol::{Kind, SettingInfo, Value};

/// Parse `text` as a value for `setting`.
pub fn value(text: &str, setting: &SettingInfo) -> Result<Value> {
    let t = text.trim();
    Ok(match &setting.kind {
        Kind::Toggle => Value::Toggle(match t.to_ascii_lowercase().as_str() {
            "on" | "true" | "yes" | "1" => true,
            "off" | "false" | "no" | "0" => false,
            _ => bail!("expected on or off, got {text:?}"),
        }),
        Kind::Choice(options) => {
            let i = options.iter().position(|o| o.eq_ignore_ascii_case(t)).ok_or_else(|| {
                anyhow::anyhow!("expected one of {}", options.join(", ").to_lowercase())
            })?;
            Value::Choice(i as u8)
        }
        Kind::Number { min, max, step } => {
            // The time zone is stored in minutes but shown as hours (`+1`, `-3:30`).
            let n = if setting.app.eq_ignore_ascii_case("SYSTEM")
                && setting.label.eq_ignore_ascii_case("UTC")
            {
                utc_offset(t)?
            } else {
                t.parse::<i32>()
                    .map_err(|_| anyhow::anyhow!("expected a whole number, got {text:?}"))?
            };
            if !(*min..=*max).contains(&n) || (n - min) % step != 0 {
                bail!("{n} is out of range ({min}..{max}, steps of {step})");
            }
            Value::Number(n)
        }
        Kind::Time => {
            let (h, m) =
                t.split_once(':').ok_or_else(|| anyhow::anyhow!("expected HH:MM, got {text:?}"))?;
            let (hour, minute): (u8, u8) = (h.parse()?, m.parse()?);
            if hour > 23 || minute > 59 {
                bail!("{text:?} is not a time of day");
            }
            Value::Time { hour, minute }
        }
        Kind::Date => {
            let parts: Vec<&str> = t.split(['-', '.']).collect();
            let [a, b, c] = parts.as_slice() else { bail!("expected YYYY-MM-DD, got {text:?}") };
            // YYYY-MM-DD, or DD.MM.YYYY.
            let (y, m, d) = if a.len() == 4 { (a, b, c) } else { (c, b, a) };
            Value::Date { year: y.parse()?, month: m.parse()?, day: d.parse()? }
        }
    })
}

/// `+1` → 60, `-3:30` → -210, `5:45` → 345, `0` → 0. Hours, optionally with minutes.
fn utc_offset(text: &str) -> Result<i32> {
    let (sign, rest) = match text.as_bytes().first() {
        Some(b'-') => (-1, &text[1..]),
        Some(b'+') => (1, &text[1..]),
        _ => (1, text),
    };
    let (h, m) = rest.split_once(':').unwrap_or((rest, "0"));
    let bad =
        || anyhow::anyhow!("expected an offset from UTC in hours, like +1 or -3:30, got {text:?}");
    let (h, m): (i32, i32) = (h.parse().map_err(|_| bad())?, m.parse().map_err(|_| bad())?);
    if m >= 60 {
        return Err(bad());
    }
    Ok(sign * (h * 60 + m))
}

/// A colour name or `#rrggbb`.
pub fn color(text: &str) -> Result<[u8; 3]> {
    let named = match text.to_ascii_lowercase().as_str() {
        "red" => Some([255, 0, 0]),
        "green" => Some([0, 200, 40]),
        "blue" => Some([0, 80, 255]),
        "yellow" => Some([255, 200, 0]),
        "orange" => Some([255, 120, 0]),
        "cyan" => Some([0, 200, 255]),
        "magenta" | "pink" => Some([255, 0, 160]),
        "white" => Some([255, 255, 255]),
        _ => None,
    };
    if let Some(c) = named {
        return Ok(c);
    }
    let hex = text.strip_prefix('#').unwrap_or(text);
    if hex.len() != 6 {
        bail!("expected a colour name or #rrggbb, got {text:?}");
    }
    let byte = |i: usize| u8::from_str_radix(&hex[i..i + 2], 16);
    Ok([byte(0)?, byte(2)?, byte(4)?])
}

/// `3d 4h 5m 6s`, leaving out leading zeros.
pub fn duration(d: Duration) -> String {
    let s = d.as_secs();
    let (days, hours, minutes, seconds) = (s / 86_400, s / 3600 % 24, s / 60 % 60, s % 60);
    match (days, hours, minutes) {
        (0, 0, 0) => format!("{seconds}s"),
        (0, 0, _) => format!("{minutes}m {seconds}s"),
        (0, _, _) => format!("{hours}h {minutes}m {seconds}s"),
        _ => format!("{days}d {hours}h {minutes}m {seconds}s"),
    }
}

/// The device's clock, in its own time zone.
pub fn device_time(unix_ms: Option<i64>, utc_offset_min: i32) -> String {
    let Some(ms) = unix_ms else {
        return "not set".into();
    };
    let Some(zone) = chrono::FixedOffset::east_opt(utc_offset_min * 60) else {
        return format!("bad time zone ({utc_offset_min} min)");
    };
    match chrono::DateTime::from_timestamp_millis(ms) {
        Some(t) => t.with_timezone(&zone).format("%Y-%m-%d %H:%M:%S %:z").to_string(),
        None => format!("out of range ({ms} ms)"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use magicbar_protocol::{Label, Name};

    fn setting(app: &str, label: &str, kind: Kind) -> SettingInfo {
        SettingInfo {
            app: Name::try_from(app).unwrap(),
            label: Label::try_from(label).unwrap(),
            kind,
            value: Value::Toggle(false),
            shown: Label::new(),
        }
    }

    #[test]
    fn toggles() {
        let s = setting("ALARM", "ACTIVE", Kind::Toggle);
        assert_eq!(value("On", &s).unwrap(), Value::Toggle(true));
        assert_eq!(value("false", &s).unwrap(), Value::Toggle(false));
        assert!(value("maybe", &s).is_err());
    }

    #[test]
    fn choices_by_name() {
        let options =
            ["DAILY", "WKDAY", "WKEND"].map(|o| Label::try_from(o).unwrap()).into_iter().collect();
        let s = setting("ALARM", "DAYS", Kind::Choice(options));
        assert_eq!(value("wkend", &s).unwrap(), Value::Choice(2));
        assert!(value("sometimes", &s).is_err());
    }

    #[test]
    fn numbers_in_range() {
        let s = setting("ALARM", "SNOOZE", Kind::Number { min: 1, max: 30, step: 1 });
        assert_eq!(value("9", &s).unwrap(), Value::Number(9));
        assert!(value("31", &s).is_err());
        assert!(value("nine", &s).is_err());
    }

    #[test]
    fn utc_offset_in_hours() {
        let s = setting("SYSTEM", "UTC", Kind::Number { min: -720, max: 840, step: 15 });
        assert_eq!(value("+1", &s).unwrap(), Value::Number(60));
        assert_eq!(value("-3:30", &s).unwrap(), Value::Number(-210));
        assert_eq!(value("5:45", &s).unwrap(), Value::Number(345));
        assert_eq!(value("0", &s).unwrap(), Value::Number(0));
        assert!(value("+1:07", &s).is_err(), "not a 15-minute step");
        assert!(value("+15", &s).is_err(), "out of range");
    }

    #[test]
    fn times_and_dates() {
        let t = setting("ALARM", "TIME", Kind::Time);
        assert_eq!(value("06:45", &t).unwrap(), Value::Time { hour: 6, minute: 45 });
        assert!(value("24:00", &t).is_err());
        assert!(value("0645", &t).is_err());
        let d = setting("X", "DATE", Kind::Date);
        let expected = Value::Date { year: 2026, month: 11, day: 27 };
        assert_eq!(value("2026-11-27", &d).unwrap(), expected);
        assert_eq!(value("27.11.2026", &d).unwrap(), expected);
    }

    #[test]
    fn colors() {
        assert_eq!(color("red").unwrap(), [255, 0, 0]);
        assert_eq!(color("#00ff80").unwrap(), [0, 255, 128]);
        assert!(color("#12345").is_err());
        assert!(color("plaid").is_err());
    }

    #[test]
    fn durations_and_times() {
        assert_eq!(duration(Duration::from_secs(5)), "5s");
        assert_eq!(
            duration(Duration::from_secs(3 * 86_400 + 4 * 3600 + 5 * 60 + 6)),
            "3d 4h 5m 6s"
        );
        assert_eq!(device_time(None, 0), "not set");
        assert_eq!(device_time(Some(1_700_000_000_000), 60), "2023-11-14 23:13:20 +01:00");
    }
}
