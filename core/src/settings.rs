//! Settings: what apps (and the system) let you change in the menu.
//!
//! An app lists its settings as [`Setting`]s (label + [`Kind`]) and reads and writes
//! them as [`Value`]s; the shared menu ([`crate::menu`]) draws and edits them. Apps
//! never draw menus themselves.
//!
//! The browse screen shows `LABEL  VALUE` on one line of the 5×8 font (10
//! characters), so labels must be short: label + space + longest value ≤ 10.

use crate::time::days_in_month;

/// Characters on one browse line.
pub const LINE_CHARS: usize = 10;

/// One thing you can change.
#[derive(Clone, Copy, Debug)]
pub struct Setting {
    /// Short name, upper case. See the module docs for the length limit.
    pub label: &'static str,
    /// What kind of value it holds.
    pub kind: Kind,
}

/// The kinds of setting the menu knows how to edit.
#[derive(Clone, Copy, Debug)]
pub enum Kind {
    /// On or off. C flips it straight away.
    Toggle,
    /// Something to do, not a value: C does it (`set` gets `Value::Toggle(true)`).
    /// Shows this text where a value would be, e.g. `ALL` in `LOGOUT ALL`.
    Action(&'static str),
    /// One of a few named options.
    Choice(&'static [&'static str]),
    /// A whole number in `min..=max`, changing by `step`, shown with `format`.
    Number {
        /// Smallest value.
        min: i32,
        /// Largest value.
        max: i32,
        /// Change per press.
        step: i32,
        /// How to show it, e.g. minutes as `+5:30`.
        format: fn(i32) -> Text,
    },
    /// Hours and minutes, edited one after the other.
    Time,
    /// Day, month, year, edited one after the other.
    Date,
}

/// A short string for showing values.
pub type Text = heapless::String<LINE_CHARS>;

/// A setting's value. Must match its [`Kind`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Value {
    /// For [`Kind::Toggle`].
    Toggle(bool),
    /// For [`Kind::Choice`]: index into the options.
    Choice(usize),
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
        year: i32,
        /// `1..=12`.
        month: u8,
        /// `1..=31`.
        day: u8,
    },
}

/// Smallest and largest year the date editor allows.
const YEARS: (i32, i32) = (2000, 2099);

impl Value {
    /// Whether this value is the right shape for `kind` (and in range), e.g. before
    /// putting back a saved value.
    pub fn fits(&self, kind: &Kind) -> bool {
        match (self, kind) {
            (Value::Toggle(_), Kind::Toggle | Kind::Action(_)) => true,
            (Value::Choice(i), Kind::Choice(options)) => *i < options.len(),
            (Value::Number(n), Kind::Number { min, max, .. }) => (*min..=*max).contains(n),
            (Value::Time { hour, minute }, Kind::Time) => *hour < 24 && *minute < 60,
            (Value::Date { year, month, day }, Kind::Date) => {
                (1..=12).contains(month) && *day >= 1 && *day <= days_in_month(*year, *month)
            }
            _ => false,
        }
    }

    /// How many fields the editor steps through.
    pub fn fields(&self) -> u8 {
        match self {
            Value::Time { .. } => 2,
            Value::Date { .. } => 3,
            _ => 1,
        }
    }

    /// Change field `field` by `delta` steps. Times and dates wrap around (23 → 0),
    /// numbers and years stop at their limits.
    pub fn adjust(&mut self, kind: &Kind, field: u8, delta: i32) {
        match (self, kind) {
            (Value::Toggle(on), _) => *on = !*on,
            (Value::Choice(i), Kind::Choice(options)) => {
                *i = wrap(*i as i32 + delta, 0, options.len() as i32 - 1) as usize;
            }
            (Value::Number(n), Kind::Number { min, max, step, .. }) => {
                *n = (*n + delta * step).clamp(*min, *max);
            }
            (Value::Time { hour, minute }, _) => match field {
                0 => *hour = wrap(i32::from(*hour) + delta, 0, 23) as u8,
                _ => *minute = wrap(i32::from(*minute) + delta, 0, 59) as u8,
            },
            (Value::Date { year, month, day }, _) => {
                match field {
                    0 => {
                        *day = wrap(
                            i32::from(*day) + delta,
                            1,
                            i32::from(days_in_month(*year, *month)),
                        ) as u8
                    }
                    1 => *month = wrap(i32::from(*month) + delta, 1, 12) as u8,
                    _ => *year = (*year + delta).clamp(YEARS.0, YEARS.1),
                }
                // 31 January → February: keep the day valid.
                *day = (*day).min(days_in_month(*year, *month));
            }
            _ => {}
        }
    }

    /// The value as shown on the browse line, e.g. `ON`, `07:30`, `26.11`.
    pub fn show(&self, kind: &Kind) -> Text {
        let mut out = Text::new();
        match (self, kind) {
            (_, Kind::Action(text)) => {
                let _ = out.push_str(text);
            }
            (Value::Toggle(on), _) => {
                let _ = out.push_str(if *on { "ON" } else { "OFF" });
            }
            (Value::Choice(i), Kind::Choice(options)) => {
                let _ = out.push_str(options.get(*i).copied().unwrap_or("?"));
            }
            (Value::Number(n), Kind::Number { format, .. }) => return format(*n),
            (Value::Time { hour, minute }, _) => {
                let _ = core::fmt::write(&mut out, format_args!("{hour:02}:{minute:02}"));
            }
            (Value::Date { month, day, .. }, _) => {
                let _ = core::fmt::write(&mut out, format_args!("{day:02}.{month:02}"));
            }
            _ => {
                let _ = out.push_str("?");
            }
        }
        out
    }

    /// The editor's fields as two-character groups, e.g. `["07", "30"]`, or `None`
    /// for single values (shown with [`show`](Self::show) instead).
    pub fn groups(&self) -> Option<heapless::Vec<heapless::String<2>, 3>> {
        let two = |v: i32| crate::text::two_digits(v.rem_euclid(100) as u32);
        let mut out = heapless::Vec::new();
        match *self {
            Value::Time { hour, minute } => {
                let _ = out.push(two(hour.into()));
                let _ = out.push(two(minute.into()));
            }
            Value::Date { year, month, day } => {
                let _ = out.push(two(day.into()));
                let _ = out.push(two(month.into()));
                let _ = out.push(two(year));
            }
            _ => return None,
        }
        Some(out)
    }
}

/// `v` wrapped into `min..=max`.
fn wrap(v: i32, min: i32, max: i32) -> i32 {
    min + (v - min).rem_euclid(max - min + 1)
}

/// Something with settings: an app, or the system.
pub trait Settings {
    /// The settings, in menu order.
    fn list(&self) -> &'static [Setting];
    /// Current value of setting `index`.
    fn get(&self, index: usize) -> Value;
    /// Store a new value for setting `index`.
    fn set(&mut self, index: usize, value: Value);
}

/// The longest text a setting's value can show as, for checking labels fit.
pub fn widest_value(kind: &Kind) -> usize {
    match kind {
        Kind::Toggle => 3,
        Kind::Action(text) => text.len(),
        Kind::Choice(options) => options.iter().map(|o| o.len()).max().unwrap_or(0),
        Kind::Number { min, max, step, format } => {
            let mut widest = 0;
            let mut n = *min;
            while n <= *max {
                widest = widest.max(format(n).len());
                n += step;
            }
            widest
        }
        Kind::Time | Kind::Date => 5,
    }
}

/// Whether `setting` fits on one browse line.
pub fn fits(setting: &Setting) -> bool {
    setting.label.len() + 1 + widest_value(&setting.kind) <= LINE_CHARS
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn time_wraps() {
        let mut v = Value::Time { hour: 23, minute: 59 };
        v.adjust(&Kind::Time, 0, 1);
        v.adjust(&Kind::Time, 1, 1);
        assert_eq!(v, Value::Time { hour: 0, minute: 0 });
        v.adjust(&Kind::Time, 1, -1);
        assert_eq!(v, Value::Time { hour: 0, minute: 59 });
    }

    #[test]
    fn date_keeps_the_day_valid() {
        let mut v = Value::Date { year: 2026, month: 1, day: 31 };
        v.adjust(&Kind::Date, 1, 1); // → February
        assert_eq!(v, Value::Date { year: 2026, month: 2, day: 28 });
        let mut leap = Value::Date { year: 2028, month: 2, day: 28 };
        leap.adjust(&Kind::Date, 0, 1);
        assert_eq!(leap, Value::Date { year: 2028, month: 2, day: 29 });
        leap.adjust(&Kind::Date, 0, 1);
        assert_eq!(leap, Value::Date { year: 2028, month: 2, day: 1 }, "wraps within the month");
    }

    #[test]
    fn numbers_stop_at_limits() {
        let kind = Kind::Number { min: 0, max: 10, step: 5, format: |_| Text::new() };
        let mut v = Value::Number(5);
        v.adjust(&kind, 0, 3);
        assert_eq!(v, Value::Number(10));
        v.adjust(&kind, 0, -9);
        assert_eq!(v, Value::Number(0));
    }

    #[test]
    fn choices_wrap() {
        let kind = Kind::Choice(&["A", "B", "C"]);
        let mut v = Value::Choice(0);
        v.adjust(&kind, 0, -1);
        assert_eq!(v, Value::Choice(2));
        assert_eq!(v.show(&kind).as_str(), "C");
    }

    #[test]
    fn shown_values() {
        assert_eq!(Value::Toggle(true).show(&Kind::Toggle).as_str(), "ON");
        assert_eq!(Value::Time { hour: 7, minute: 5 }.show(&Kind::Time).as_str(), "07:05");
        assert_eq!(
            Value::Date { year: 2026, month: 11, day: 3 }.show(&Kind::Date).as_str(),
            "03.11"
        );
    }
}
