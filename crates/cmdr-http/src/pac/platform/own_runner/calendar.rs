//! `weekdayRange`, `dateRange`, and `timeRange`: whether now falls in a range, both ends included,
//! in local time or, with a last argument of `'GMT'`, UTC. A range that runs backward wraps
//! (`'SAT', 'MON'`; 22 to 6), except one of whole dates with their years, which is empty.

use jiff::ZonedDateTime;
use jiff::civil::DateTime;
use jiff::tz::TimeZone;

/// The most arguments one of these takes: a full date or time twice, and `'GMT'`.
pub(super) const MAX_PARTS: usize = 7;

const WEEKDAYS: [&str; 7] = ["SUN", "MON", "TUE", "WED", "THU", "FRI", "SAT"];
const MONTHS: [&str; 12] = [
    "JAN", "FEB", "MAR", "APR", "MAY", "JUN", "JUL", "AUG", "SEP", "OCT", "NOV", "DEC",
];

/// One argument: a number (or a string holding one), or an upper-cased word.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum Part {
    Number(i32),
    Word(String),
}

impl Part {
    pub(super) fn read(text: &str) -> Self {
        let text = text.trim();
        match text.parse() {
            Ok(number) => Part::Number(number),
            Err(_) => Part::Word(text.to_ascii_uppercase()),
        }
    }
}

/// One helper's rule: whether it holds at a wall-clock time, or `None` when its arguments make no
/// range.
pub(super) type Rule = fn(&[Part], DateTime) -> Option<bool>;

/// Whether `rule` holds `now`, its `'GMT'` read off the end of `parts` first.
pub(super) fn judge(rule: Rule, parts: &[Part], now: &ZonedDateTime) -> Option<bool> {
    match parts.split_last() {
        Some((Part::Word(word), range)) if word == "GMT" => rule(range, now.with_time_zone(TimeZone::UTC).datetime()),
        _ => rule(parts, now.datetime()),
    }
}

/// Whether `value` is between `low` and `high`, going around the end when they run backward.
fn within<T: Ord>(low: T, value: T, high: T) -> bool {
    if low <= high {
        low <= value && value <= high
    } else {
        value >= low || value <= high
    }
}

/// `(day)` or `(first, last)`.
pub(super) fn weekday_range(parts: &[Part], now: DateTime) -> Option<bool> {
    let days = parts
        .iter()
        .map(|part| position(&WEEKDAYS, part))
        .collect::<Option<Vec<_>>>()?;
    let today = now.weekday().to_sunday_zero_offset();
    match days[..] {
        [day] => Some(day == today),
        [first, last] => Some(within(first, today, last)),
        _ => None,
    }
}

/// `(hour)`, `(hour, hour)`, `(hour, minute, hour, minute)`, or the same with seconds. An end
/// without its smaller parts runs through the last of them: 9 to 17 ends at 17:59:59.
pub(super) fn time_range(parts: &[Part], now: DateTime) -> Option<bool> {
    let numbers = parts
        .iter()
        .map(|part| match part {
            Part::Number(number) => Some(*number),
            Part::Word(_) => None,
        })
        .collect::<Option<Vec<_>>>()?;
    let clock = [now.hour(), now.minute(), now.second()].map(i32::from);
    let (from, to) = match numbers.len() {
        1 => (&numbers[..], &numbers[..]),
        2 | 4 | 6 => numbers.split_at(numbers.len() / 2),
        _ => return None,
    };
    let valid = |end: &[i32]| {
        end.iter()
            .zip([23, 59, 59])
            .all(|(part, most)| (0..=most).contains(part))
    };
    (valid(from) && valid(to)).then(|| within(from, &clock[..from.len()], to))
}

/// A `dateRange` argument by what it can only be: a day, a month, or a year.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum DatePart {
    Day(i32),
    Month(i32),
    Year(i32),
}

/// A day, a month, a year, or a range of days, months, years, day-and-months, month-and-years, or
/// full dates.
pub(super) fn date_range(parts: &[Part], now: DateTime) -> Option<bool> {
    use DatePart::{Day, Month, Year};
    let parts = parts
        .iter()
        .map(|part| match part {
            Part::Number(day @ 1..=31) => Some(Day(*day)),
            Part::Number(year @ 32..) => Some(Year(*year)),
            Part::Number(_) => None,
            Part::Word(_) => position(&MONTHS, part).map(|month| Month(i32::from(month) + 1)),
        })
        .collect::<Option<Vec<_>>>()?;
    let (day, month, year) = (i32::from(now.day()), i32::from(now.month()), i32::from(now.year()));
    // Biggest part first in each pair, so they compare as dates do.
    Some(match parts[..] {
        [Day(only)] => day == only,
        [Month(only)] => month == only,
        [Year(only)] => year == only,
        [Day(from), Day(to)] => within(from, day, to),
        [Month(from), Month(to)] => within(from, month, to),
        [Year(from), Year(to)] => from <= year && year <= to,
        [Day(d1), Month(m1), Day(d2), Month(m2)] => within((m1, d1), (month, day), (m2, d2)),
        [Month(m1), Year(y1), Month(m2), Year(y2)] => (y1, m1) <= (year, month) && (year, month) <= (y2, m2),
        [Day(d1), Month(m1), Year(y1), Day(d2), Month(m2), Year(y2)] => {
            (y1, m1, d1) <= (year, month, day) && (year, month, day) <= (y2, m2, d2)
        }
        _ => return None,
    })
}

/// Where `part` stands in `names`.
fn position(names: &[&str], part: &Part) -> Option<i8> {
    let Part::Word(word) = part else {
        return None;
    };
    let at = names.iter().position(|name| name == word)?;
    i8::try_from(at).ok()
}
