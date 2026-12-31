//! Calendar helpers. `date_range` and the ISO 8601 reader are shared by the SQL
//! functions and the in-memory evaluator, so fixed cases below cover them.
use super::Unit;
use jiff::{
    Timestamp, ToSpan,
    civil::{Date, DateTime},
    tz::TimeZone,
};

/// Longest accepted range, about 270 years of days.
const MAX_UNITS: usize = 100_000;

/// An ISO 8601 date or time as Unix seconds. Without an offset it is UTC;
/// fractions of a second are dropped. Anything else is `None`.
pub fn seconds(text: &str) -> Option<i64> {
    // Every accepted form starts with YYYY-MM-DD.
    if !matches!(text.as_bytes(), [_, _, _, _, b'-', _, _, b'-', _, _, ..]) {
        return None;
    }
    let t = if let Ok(t) = text.parse::<Timestamp>() {
        t
    } else {
        let local = if text.len() == 10 {
            text.parse::<Date>().ok()?.at(0, 0, 0, 0)
        } else if text.ends_with(['Z', 'z', ']']) {
            return None;
        } else {
            text.parse::<DateTime>().ok()?
        };
        TimeZone::UTC.to_timestamp(local).ok()?
    };
    Some(t.as_nanosecond().div_euclid(1_000_000_000) as i64)
}
fn date(t: i64) -> Option<Date> {
    let d = Timestamp::from_second(t)
        .ok()?
        .to_zoned(TimeZone::UTC)
        .date();
    (d.year() >= 0).then_some(d)
}
fn label(d: Date, unit: Unit) -> String {
    match unit {
        Unit::Year => format!("{:04}", d.year()),
        Unit::Month => format!("{:04}-{:02}", d.year(), d.month()),
        Unit::Day => format!("{:04}-{:02}-{:02}", d.year(), d.month(), d.day()),
    }
}
pub fn trunc(t: i64, unit: Unit) -> Option<String> {
    date(t).map(|d| label(d, unit))
}
/// Every unit from `start` up to, not including, `end`. Without an end only the
/// unit of the start. `Err` when the range is unreasonably long.
pub fn range(start: i64, end: Option<i64>, unit: Unit) -> Result<Option<Vec<String>>, String> {
    let last = match end {
        None => start,
        Some(end) if end <= start => return Ok(Some(vec![])),
        Some(end) => end - 1,
    };
    let (Some(first), Some(last)) = (date(start), date(last)) else {
        return Ok(None);
    };
    let (mut at, step) = match unit {
        Unit::Year => (first.first_of_year(), 1.year()),
        Unit::Month => (first.first_of_month(), 1.month()),
        Unit::Day => (first, 1.day()),
    };
    let mut out = Vec::new();
    while at <= last {
        if out.len() == MAX_UNITS {
            return Err(format!(
                "date_range is longer than {MAX_UNITS} {}s",
                unit.name()
            ));
        }
        out.push(label(at, unit));
        match at.checked_add(step) {
            Ok(next) => at = next,
            Err(_) => break,
        }
    }
    Ok(Some(out))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn reads_iso_8601_only() {
        for (text, wanted) in [
            ("1970-01-02", Some(86_400)),
            ("1970-01-01T00:00:01Z", Some(1)),
            ("1970-01-01T00:00:01.999999999Z", Some(1)),
            ("1969-12-31T23:59:59.5Z", Some(-1)),
            ("1970-01-01 00:00:01", Some(1)),
            ("1970-01-01T02:00:00+02:00", Some(0)),
            ("2026-02-31", None),
            ("1700000000", None),
            ("now", None),
            ("12:00", None),
            ("", None),
            ("2026-10", None),
            ("20261001", None),
        ] {
            assert_eq!(seconds(text), wanted, "{text}");
        }
    }
    #[test]
    fn ranges_exclude_the_end() {
        let run = |a: &str, b: Option<&str>, unit| {
            range(seconds(a).unwrap(), b.map(|b| seconds(b).unwrap()), unit)
                .unwrap()
                .unwrap()
        };
        assert_eq!(
            run("2026-02-28", Some("2026-05-01"), Unit::Month),
            ["2026-02", "2026-03", "2026-04"]
        );
        assert_eq!(
            run("2026-02-28", Some("2026-03-01T00:00:01Z"), Unit::Day),
            ["2026-02-28", "2026-03-01"]
        );
        assert_eq!(
            run("2025-12-31", Some("2026-01-02"), Unit::Year),
            ["2025", "2026"]
        );
        assert_eq!(run("2026-01-31", None, Unit::Month), ["2026-01"]);
        assert!(run("2026-02-01", Some("2026-02-01"), Unit::Day).is_empty());
        assert!(range(-60_000_000_000, Some(200_000_000_000), Unit::Day).is_err());
    }
}
