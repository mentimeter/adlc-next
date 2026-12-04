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
}
