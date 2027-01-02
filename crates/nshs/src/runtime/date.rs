//! The dates of times, in the proleptic Gregorian calendar.

const DAY: i64 = 86_400_000;

/// Part `part` of time `t` in milliseconds from 1970: the year, the month
/// (from 0), the day, the day of the week, or the milliseconds of the day.
/// NaN of none.
pub fn part(t: f64, part: u32) -> f64 {
    // (A time in local time may be a day out of the range of dates.)
    if t.is_nan() || t.abs() > 8.65e15 {
        return f64::NAN;
    }
    let (day, ms) = split(t as i64, DAY);
    let value = match part {
        3 => (day + 4).rem_euclid(7),
        4 => ms,
        _ => {
            let (year, month, of_month) = civil(day);
            [year, month, of_month][part as usize]
        }
    };
    value as f64
}

/// How many times `by` is in `value`, rounded down, and what is left.
fn split(value: i64, by: i64) -> (i64, i64) {
    (value.div_euclid(by), value.rem_euclid(by))
}

/// The year, month (from 0) and day of the month of a day from 1970-01-01
/// (after Howard Hinnant's `civil_from_days`).
fn civil(day: i64) -> (i64, i64, i64) {
    let (era, of_era) = split(day + 719_468, 146_097);
    let years = (of_era - of_era / 1460 + of_era / 36524 - of_era / 146_096) / 365;
    let of_year = of_era - (365 * years + years / 4 - years / 100);
    let from_march = (5 * of_year + 2) / 153;
    let of_month = of_year - (153 * from_march + 2) / 5 + 1;
    let month = (from_march + 2) % 12;
    (years + era * 400 + i64::from(month < 2), month, of_month)
}

/// A time as `YYYY-MM-DDTHH:mm:ss.sssZ`, with six digits and a sign for
/// other years than 0 to 9999.
pub fn iso_text(t: f64) -> String {
    let (day, ms) = split(t as i64, DAY);
    let (year, month, of_month) = civil(day);
    let mut text = Vec::with_capacity(27);
    let mut digits = |mut value: i64, count: usize, after: u8| {
        let at = text.len();
        text.resize(at + count, b'0');
        for c in text[at..].iter_mut().rev() {
            *c += (value % 10) as u8;
            value /= 10;
        }
        text.push(after);
    };
    if (0..=9999).contains(&year) {
        digits(year, 4, b'-');
    } else {
        digits(year.abs(), 6, b'-');
    }
    digits(month + 1, 2, b'-');
    digits(of_month, 2, b'T');
    digits(ms / 3_600_000, 2, b':');
    digits(ms / 60_000 % 60, 2, b':');
    digits(ms / 1000 % 60, 2, b'.');
    digits(ms % 1000, 3, b'Z');
    let text = String::from_utf8(text).expect("ASCII");
    match year {
        0..=9999 => text,
        ..0 => format!("-{text}"),
        _ => format!("+{text}"),
    }
}
