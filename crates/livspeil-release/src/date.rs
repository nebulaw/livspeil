// SPDX-FileCopyrightText: 2026 Livspeil contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! Dates of releases: `YYYY-MM-DDTHH:MM:SS` with an offset (`+04:00`, or
//! `Z`), the local time of the build with its offset, so the id reads as
//! the owner's clock and releases still order by the moment they were
//! made.

/// The parts of a date as written.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Parts {
    year: i64,
    month: u32,
    day: u32,
    hour: u32,
    minute: u32,
    second: u32,
    /// Offset from UTC in minutes.
    offset: i64,
}

fn digits(s: &str) -> Option<u32> {
    if s.is_empty() || !s.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    s.parse().ok()
}

fn parts(date: &str) -> Option<Parts> {
    let b = date.as_bytes();
    if b.len() < 20 || b[4] != b'-' || b[7] != b'-' || b[10] != b'T' || b[13] != b':' {
        return None;
    }
    if b[16] != b':' {
        return None;
    }
    let p = Parts {
        year: i64::from(digits(date.get(0..4)?)?),
        month: digits(date.get(5..7)?)?,
        day: digits(date.get(8..10)?)?,
        hour: digits(date.get(11..13)?)?,
        minute: digits(date.get(14..16)?)?,
        second: digits(date.get(17..19)?)?,
        offset: offset(date.get(19..)?)?,
    };
    let days = days_in_month(p.year, p.month)?;
    (p.day >= 1 && p.day <= days && p.hour < 24 && p.minute < 60 && p.second < 61).then_some(p)
}

/// `Z`, `+HH:MM` or `+HHMM` (or `-`) in minutes.
fn offset(s: &str) -> Option<i64> {
    if s == "Z" {
        return Some(0);
    }
    let sign = match s.as_bytes().first()? {
        b'+' => 1,
        b'-' => -1,
        _ => return None,
    };
    let rest = &s[1..];
    let (h, m) = match rest.len() {
        5 if rest.as_bytes()[2] == b':' => (&rest[0..2], &rest[3..5]),
        4 => (&rest[0..2], &rest[2..4]),
        _ => return None,
    };
    let (h, m) = (i64::from(digits(h)?), i64::from(digits(m)?));
    (h < 24 && m < 60).then_some(sign * (h * 60 + m))
}

fn days_in_month(year: i64, month: u32) -> Option<u32> {
    let leap = (year % 4 == 0 && year % 100 != 0) || year % 400 == 0;
    Some(match month {
        1 | 3 | 5 | 7 | 8 | 10 | 12 => 31,
        4 | 6 | 9 | 11 => 30,
        2 if leap => 29,
        2 => 28,
        _ => return None,
    })
}

/// Days since 1970-01-01 of a civil date (Howard Hinnant's algorithm).
fn days_from_civil(year: i64, month: u32, day: u32) -> i64 {
    let y = if month <= 2 { year - 1 } else { year };
    let era = y.div_euclid(400);
    let yoe = y - era * 400;
    let m = i64::from(month);
    let doy = (153 * (if m > 2 { m - 3 } else { m + 9 }) + 2) / 5 + i64::from(day) - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146_097 + doe - 719_468
}

/// The civil date of a day count since 1970-01-01.
fn civil_from_days(days: i64) -> (i64, u32, u32) {
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = doy - (153 * mp + 2) / 5 + 1;
    let month = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = yoe + era * 400 + i64::from(month <= 2);
    #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
    (year, month as u32, day as u32)
}

/// Seconds since the Unix epoch of `date`, if it is a date as releases
/// write it.
#[must_use]
pub fn date_seconds(date: &str) -> Option<i64> {
    let p = parts(date)?;
    let days = days_from_civil(p.year, p.month, p.day);
    let local =
        days * 86_400 + i64::from(p.hour) * 3600 + i64::from(p.minute) * 60 + i64::from(p.second);
    Some(local - p.offset * 60)
}

/// `date` written the one way manifests keep it: the offset as `+HH:MM`
/// (`date +%Y-%m-%dT%H:%M:%S%z` prints `+0400`; `Z` stays `Z`). `None`
/// if it is not a date.
#[must_use]
pub fn normalize_date(date: &str) -> Option<String> {
    let p = parts(date.trim())?;
    let off = if date.trim().ends_with('Z') {
        "Z".to_owned()
    } else {
        let sign = if p.offset < 0 { '-' } else { '+' };
        let a = p.offset.abs();
        format!("{sign}{:02}:{:02}", a / 60, a % 60)
    };
    Some(format!(
        "{:04}-{:02}-{:02}T{:02}:{:02}:{:02}{off}",
        p.year, p.month, p.day, p.hour, p.minute, p.second
    ))
}

/// The UTC date of `seconds` since the Unix epoch, as manifests keep it.
#[must_use]
pub fn utc_date(seconds: i64) -> String {
    let days = seconds.div_euclid(86_400);
    let rest = seconds.rem_euclid(86_400);
    let (y, m, d) = civil_from_days(days);
    format!(
        "{y:04}-{m:02}-{d:02}T{:02}:{:02}:{:02}Z",
        rest / 3600,
        rest % 3600 / 60,
        rest % 60
    )
}

/// The UTC date now, as manifests keep it.
#[must_use]
pub fn utc_now() -> String {
    let seconds = |d: std::time::Duration| i64::try_from(d.as_secs()).unwrap_or(i64::MAX);
    utc_date(
        match std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH) {
            Ok(after) => seconds(after),
            Err(before) => -seconds(before.duration()),
        },
    )
}

/// `YYYYMMDD-HHMM` of `date`, in its own (local) time.
#[must_use]
pub fn stamp(date: &str) -> Option<String> {
    let p = parts(date)?;
    Some(format!(
        "{:04}{:02}{:02}-{:02}{:02}",
        p.year, p.month, p.day, p.hour, p.minute
    ))
}

/// `YYYY-MM-DD HH:MM` of `date`, in its own time, for people; the date as
/// written if it does not read.
#[must_use]
pub fn short_date(date: &str) -> String {
    match parts(date) {
        Some(p) => format!(
            "{:04}-{:02}-{:02} {:02}:{:02}",
            p.year, p.month, p.day, p.hour, p.minute
        ),
        None => date.to_owned(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dates_read_and_order_by_the_moment() {
        assert_eq!(date_seconds("1970-01-01T00:00:00Z"), Some(0));
        assert_eq!(date_seconds("1970-01-01T04:00:00+04:00"), Some(0));
        assert_eq!(date_seconds("1969-12-31T23:00:00-01:00"), Some(0));
        assert_eq!(
            date_seconds("2026-12-05T21:40:00+0400"),
            Some(1_796_492_400)
        );
        // A later local time in a zone further east can be the earlier moment.
        assert!(
            date_seconds("2026-12-05T22:00:00+04:00") < date_seconds("2026-12-05T21:00:00+02:00")
        );
        for bad in [
            "",
            "2026-12-05",
            "2026-12-05 21:40:00Z",
            "2026-13-05T21:40:00Z",
            "2026-02-30T21:40:00Z",
            "2026-12-05T24:00:00Z",
            "2026-12-05T21:40:00",
            "2026-12-05T21:40:00+4",
            "2026-12-05T21:40:00+04:00x",
            "２026-12-05T21:40:00Z",
        ] {
            assert_eq!(date_seconds(bad), None, "{bad:?}");
        }
        assert_eq!(date_seconds("2024-02-29T00:00:00Z"), Some(1_709_164_800));
    }

    #[test]
    fn dates_are_written_one_way() {
        assert_eq!(
            normalize_date("2026-12-05T21:40:12+0400\n").as_deref(),
            Some("2026-12-05T21:40:12+04:00")
        );
        assert_eq!(
            normalize_date("2026-12-05T21:40:12-0530").as_deref(),
            Some("2026-12-05T21:40:12-05:30")
        );
        assert_eq!(
            normalize_date("2026-12-05T21:40:12Z").as_deref(),
            Some("2026-12-05T21:40:12Z")
        );
        assert_eq!(normalize_date("yesterday"), None);
        assert_eq!(utc_date(0), "1970-01-01T00:00:00Z");
        assert_eq!(utc_date(1_796_492_412), "2026-12-05T17:40:12Z");
        assert_eq!(utc_date(-1), "1969-12-31T23:59:59Z");
        for s in [0, 951_782_400, 1_709_164_800, 4_102_444_799] {
            assert_eq!(date_seconds(&utc_date(s)), Some(s));
        }
        assert_eq!(
            stamp("2026-12-05T21:40:12+04:00").as_deref(),
            Some("20261205-2140")
        );
        assert_eq!(short_date("2026-12-05T21:40:12+04:00"), "2026-12-05 21:40");
        assert_eq!(short_date("odd"), "odd");
    }
}
