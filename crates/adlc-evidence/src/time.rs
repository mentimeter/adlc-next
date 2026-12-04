use std::time::{SystemTime, UNIX_EPOCH};

pub(crate) fn now() -> String {
    let seconds = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs();
    format_utc(seconds)
}

pub(crate) fn format_utc(seconds: u64) -> String {
    // Civil date from days since the Unix epoch, using Gregorian 400-year eras.
    let z = (seconds / 86400) as i64 + 719468;
    let era = z / 146097;
    let doe = z - era * 146097;
    let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146096) / 365;
    let mut year = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = doy - (153 * mp + 2) / 5 + 1;
    let month = mp + if mp < 10 { 3 } else { -9 };
    year += i64::from(month <= 2);
    let time = seconds % 86400;
    format!(
        "{year:04}-{month:02}-{day:02}T{:02}:{:02}:{:02}Z",
        time / 3600,
        time / 60 % 60,
        time % 60
    )
}

/// Seconds since the Unix epoch of a UTC time such as `2026-11-12T03:19:09Z`. The inverse of
/// [`format_utc`].
pub(crate) fn utc_seconds(text: &str) -> Option<u64> {
    let b = text.as_bytes();
    if b.len() != 20
        || b[4] != b'-'
        || b[7] != b'-'
        || b[10] != b'T'
        || b[13] != b':'
        || b[16] != b':'
        || b[19] != b'Z'
    {
        return None;
    }
    let num = |from: usize, to: usize| -> Option<i64> {
        let part = &text[from..to];
        part.bytes()
            .all(|c| c.is_ascii_digit())
            .then(|| part.parse().ok())?
    };
    let (year, month, day) = (num(0, 4)?, num(5, 7)?, num(8, 10)?);
    let (hour, minute, second) = (num(11, 13)?, num(14, 16)?, num(17, 19)?);
    if !(1..=12).contains(&month)
        || !(1..=31).contains(&day)
        || hour > 23
        || minute > 59
        || second > 60
    {
        return None;
    }
    // Days from the civil date, using Gregorian 400-year eras.
    let y = if month <= 2 { year - 1 } else { year };
    let era = y.div_euclid(400);
    let yoe = y - era * 400;
    let mp = (month + 9) % 12;
    let doy = (153 * mp + 2) / 5 + day - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    let days = era * 146097 + doe - 719468;
    u64::try_from(days * 86400 + hour * 3600 + minute * 60 + second).ok()
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn utc_epoch_leap_days_and_year_boundaries() {
        for (seconds, expected) in [
            (0, "1970-01-01T00:00:00Z"),
            (951782400, "2000-02-29T00:00:00Z"),
            (1709164800, "2024-02-29T00:00:00Z"),
            (1735689599, "2024-12-31T23:59:59Z"),
            (4102444799, "2099-12-31T23:59:59Z"),
            (1794476707, "2026-11-12T09:45:07Z"),
        ] {
            assert_eq!(format_utc(seconds), expected, "timestamp {seconds}");
        }
    }

    #[test]
    fn utc_seconds_reads_statement_times() {
        assert_eq!(utc_seconds("1970-01-01T00:00:00Z"), Some(0));
        assert_eq!(utc_seconds("2000-03-01T00:00:00Z"), Some(951_868_800));
        assert_eq!(utc_seconds("2026-11-12T03:19:09Z"), Some(1_794_453_549));
        assert_eq!(utc_seconds("2026-11-12 03:19:09Z"), None);
        assert_eq!(utc_seconds("t"), None);
    }

    #[test]
    fn utc_seconds_is_the_inverse_of_format_utc() {
        for seconds in [0, 951782400, 1709164800, 1735689599, 4102444799, 1794476707] {
            assert_eq!(utc_seconds(&format_utc(seconds)), Some(seconds));
        }
    }

    #[test]
    fn utc_seconds_refuses_other_shapes_and_fields_out_of_range() {
        for text in [
            "",
            "2026-12-02T18:00:00+00:00",
            "2026-12-02T18:00:00z",
            "2026-12-02T18:00:00Z ",
            "2026-12-02T18:00:0\u{e9}",
            "+026-12-02T18:00:00Z",
            "2026-13-02T18:00:00Z",
            "2026-00-02T18:00:00Z",
            "2026-12-00T18:00:00Z",
            "2026-12-32T18:00:00Z",
            "2026-12-02T24:00:00Z",
            "2026-12-02T18:60:00Z",
            "2026-12-02T18:00:61Z",
            "1969-12-31T23:59:59Z",
        ] {
            assert_eq!(utc_seconds(text), None, "{text:?}");
        }
    }
}
