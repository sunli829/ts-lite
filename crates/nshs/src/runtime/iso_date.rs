//! The dates of ISO 8601 `Date.parse` takes.

use crate::runtime::{string::Units, Heap};

const DAY: i64 = 86_400_000;

impl Heap {
    /// The time of a date in the format `Date.parse` takes: `YYYY`,
    /// `YYYY-MM` or `YYYY-MM-DD` (the year also as `±YYYYYY`), each perhaps
    /// with `THH:mm` (or a space for the `T`), `:ss`, `.sss` and `Z`,
    /// `±HH:mm` or `±HHmm`. A date with a time and no zone is local time.
    /// `None` for other text, and beyond the times a `Date` can have.
    pub(crate) fn parse_iso_date(&self, text: Units<'_>) -> Option<f64> {
        let (time, local) = match text {
            Units::One(text) => parse(text),
            // (A piece cut out of text in Chinese, say, shares its units.)
            Units::Two(text) => {
                let ascii = text.iter().map(|&c| u8::try_from(c).ok());
                parse(&ascii.collect::<Option<Vec<u8>>>()?)
            }
        }?;
        let time = if local { self.utc_of_local(time) } else { time };
        (time.abs() <= 8_640_000_000_000_000).then_some(time as f64)
    }

    /// The UTC time of a local time, as `__fromLocal` of the prelude.
    fn utc_of_local(&self, time: i64) -> i64 {
        let offset = |time: i64| self.local_offset(time as f64) as i64;
        let (before, after) = (offset(time - DAY), offset(time + DAY));
        // (A time the clocks skip counts from the offset before; one they
        // repeat is the first of the two.)
        if before != after && offset(time - before) != before && offset(time - after) == after {
            return time - after;
        }
        time - before
    }
}

/// The time of a date of this format, and whether it is in local time.
fn parse(text: &[u8]) -> Option<(i64, bool)> {
    // (The number the `n` digits at `at` write.)
    let digits = |at: usize, n: usize| {
        let mut value = 0i64;
        for &c in text.get(at..at + n)? {
            value = value * 10 + i64::from(c.is_ascii_digit().then(|| c - b'0')?);
        }
        Some(value)
    };
    let is = |at: usize, c: u8| text.get(at) == Some(&c);
    let (year, mut at) = match text.first()? {
        b'+' => (digits(1, 6)?, 7),
        b'-' => (-digits(1, 6).filter(|&year| year > 0)?, 7),
        _ => (digits(0, 4)?, 4),
    };
    let (mut month, mut day) = (1, 1);
    if is(at, b'-') {
        month = digits(at + 1, 2)?;
        at += 3;
        if is(at, b'-') {
            day = digits(at + 1, 2)?;
            at += 3;
        }
    }
    if !(1..=12).contains(&month) || !(1..=31).contains(&day) {
        return None;
    }
    let mut ms = 0;
    let timed = is(at, b'T') || is(at, b' ');
    if timed {
        let (hour, minute) = (digits(at + 1, 2)?, digits(at + 4, 2)?);
        if !is(at + 3, b':') || minute > 59 {
            return None;
        }
        ms = (hour * 60 + minute) * 60_000;
        at += 6;
        if is(at, b':') {
            ms += digits(at + 1, 2).filter(|&second| second < 60)? * 1000;
            at += 3;
            if is(at, b'.') {
                at += 1;
                let n = text[at..].iter().take_while(|c| c.is_ascii_digit()).count();
                if n == 0 {
                    return None;
                }
                // (Digits after the first three are cut off.)
                let kept = n.min(3);
                ms += digits(at, kept)? * [100, 10, 1][kept - 1];
                at += n;
            }
        }
        // (`24:00` is the end of the day.)
        if ms > DAY {
            return None;
        }
    }
    let mut local = timed;
    if let Some(&c @ (b'Z' | b'+' | b'-')) = text.get(at) {
        local = false;
        at += 1;
        if c != b'Z' {
            let hours = digits(at, 2)?;
            at += if is(at + 2, b':') { 3 } else { 2 };
            let offset = (hours * 60 + digits(at, 2)?) * 60_000;
            ms += if c == b'-' { offset } else { -offset };
            at += 2;
        }
    }
    (at == text.len()).then_some((days(year, month, day) * DAY + ms, local))
}

/// The days from 1970-01-01 to a date (after Howard Hinnant's
/// `days_from_civil`).
fn days(year: i64, month: i64, day: i64) -> i64 {
    let year = if month <= 2 { year - 1 } else { year };
    let era = year.div_euclid(400);
    let of_era = year.rem_euclid(400);
    let of_year = (153 * ((month + 9) % 12) + 2) / 5 + day - 1;
    era * 146_097 + of_era * 365 + of_era / 4 - of_era / 100 + of_year - 719_468
}
