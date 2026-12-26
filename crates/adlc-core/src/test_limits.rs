//! Test-build limit overrides from `ADLC_NEXT_TEST_LIMITS`.
//!
//! The value is a comma-separated list of `name=milliseconds` entries. A release build does
//! not compile this module, so it has no code that reads the variable.
use std::time::Duration;

pub(crate) fn duration(name: &str, fallback: Duration) -> Duration {
    let Ok(value) = std::env::var("ADLC_NEXT_TEST_LIMITS") else {
        return fallback;
    };
    for entry in value.split(',') {
        let Some((key, millis)) = entry.trim().split_once('=') else {
            continue;
        };
        if key.trim() != name {
            continue;
        }
        if let Ok(millis) = millis.trim().parse::<u64>() {
            return Duration::from_millis(millis);
        }
    }
    fallback
}
