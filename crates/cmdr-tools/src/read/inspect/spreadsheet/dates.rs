//! Days and times, which a workbook stores as plain numbers: whole days since its day 0, with the
//! time as a fraction. Only the cell's number format says that a number is one.

use std::collections::HashMap;

use jiff::ToSpan;
use jiff::civil::{Date, date};

/// 9999-12-31, the last day Excel knows.
const LAST_DAY: f64 = 2_958_465.0;
const DAY_SECONDS: i64 = 86_400;

/// What a cell's number format says its number is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Kind {
    Number,
    /// A day, a time of day, or both.
    Moment,
    /// Hours past 24 keep counting (`[h]:mm`).
    Duration,
}

/// The custom formats a workbook declares, by id.
pub(super) type Formats = HashMap<u32, Kind>;

impl Kind {
    /// The format numbered `id`: the workbook's own, else Excel's built-in (ECMA-376 part 1,
    /// 18.8.30, the East Asian dates included).
    pub(super) fn of_id(id: u32, custom: &Formats) -> Self {
        if let Some(kind) = custom.get(&id) {
            return *kind;
        }
        match id {
            14..=22 | 27..=36 | 45 | 47 | 50..=58 => Self::Moment,
            46 => Self::Duration,
            _ => Self::Number,
        }
    }
}

/// What a format code shows: a date letter outside quotes, escapes, and `[...]` makes it a moment,
/// and an elapsed unit (`[h]`) a duration. Its first section speaks for it.
pub(super) fn kind_of_format(code: &str) -> Kind {
    if code.eq_ignore_ascii_case("general") {
        return Kind::Number;
    }
    let mut kind = Kind::Number;
    let mut chars = code.chars();
    while let Some(c) = chars.next() {
        match c.to_ascii_lowercase() {
            ';' => break,
            '"' => while chars.next().is_some_and(|c| c != '"') {},
            // The next character is itself: escaped, a space of its width, or a fill.
            '\\' | '_' | '*' => {
                chars.next();
            }
            '[' => {
                let inside: String = chars.by_ref().take_while(|c| *c != ']').collect();
                let mut units = inside.chars().map(|c| c.to_ascii_lowercase());
                if units
                    .next()
                    .is_some_and(|unit| "hms".contains(unit) && units.all(|c| c == unit))
                {
                    return Kind::Duration;
                }
            }
            'y' | 'm' | 'd' | 'h' | 's' => kind = Kind::Moment,
            _ => {}
        }
    }
    kind
}

/// `serial` as `kind` reads it, or `None` when it's no such thing (the stored number then stands).
pub(super) fn spoken(serial: f64, kind: Kind, from_1904: bool) -> Option<String> {
    if !(0.0..=LAST_DAY).contains(&serial) {
        return None;
    }
    let seconds = (serial * DAY_SECONDS as f64).round() as i64;
    let (day, rest) = (seconds / DAY_SECONDS, seconds % DAY_SECONDS);
    match kind {
        Kind::Number => None,
        Kind::Duration => Some(format!(
            "{}:{:02}:{:02}",
            seconds / 3600,
            seconds / 60 % 60,
            seconds % 60
        )),
        // Day 0 is no day: a time on its own.
        Kind::Moment if day == 0 => Some(clock(rest)),
        Kind::Moment => {
            let named = named_day(day, from_1904)?;
            Some(match rest {
                0 => named,
                rest => format!("{named} {}", clock(rest)),
            })
        }
    }
}

fn clock(seconds: i64) -> String {
    let (hours, minutes) = (seconds / 3600, seconds / 60 % 60);
    match seconds % 60 {
        0 => format!("{hours:02}:{minutes:02}"),
        seconds => format!("{hours:02}:{minutes:02}:{seconds:02}"),
    }
}

/// The calendar day `day` days after day 0. Excel's 1900 calendar has a February 29 that never
/// was, kept from Lotus 1-2-3, so the days before it count from one day later.
fn named_day(day: i64, from_1904: bool) -> Option<String> {
    let zero: Date = match (from_1904, day) {
        (true, _) => date(1904, 1, 1),
        (false, 60) => return Some("1900-02-29".to_string()),
        (false, 0..60) => date(1899, 12, 31),
        (false, _) => date(1899, 12, 30),
    };
    zero.checked_add(day.days()).ok().map(|day| day.to_string())
}
