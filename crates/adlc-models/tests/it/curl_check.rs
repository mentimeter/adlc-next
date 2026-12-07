#![cfg(unix)]
use crate::support;
use adlc_models::{ApiKey, check_curl};
use std::time::{Duration, Instant};

#[test]
fn missing_curl_names_the_install_fix() {
    let (_dir, spend) = support::spend_path();
    let path = spend.with_file_name("missing-curl");
    let error = check_curl(&path).unwrap_err();
    assert!(
        error.contains("7.54.0") && error.contains("ADLC_CURL"),
        "{error}"
    );
}
#[test]
fn old_curl_names_the_install_fix() {
    let (_dir, program) = support::fake_curl("echo 'curl 7.53.1 test'");
    let error = check_curl(program).unwrap_err();
    assert!(
        error.contains("7.53.1") && error.contains("7.54.0") && error.contains("ADLC_CURL"),
        "{error}"
    );
}
#[test]
fn minimum_curl_is_accepted_without_the_gateway_key() {
    let (_dir, program) = support::fake_curl(&format!(
        "test -z \"${{{}}}\" || exit 1\necho 'curl 7.54.0 test'",
        ApiKey::ENV
    ));
    assert_eq!(check_curl(program).unwrap(), (7, 54, 0));
}
#[test]
fn silent_curl_is_refused() {
    let (_dir, program) = support::fake_curl("exit 0");
    let error = check_curl(program).unwrap_err();
    assert!(error.contains("ADLC_CURL"), "{error}");
}
#[test]
fn hung_curl_version_check_is_bounded() {
    let started = Instant::now();
    let (_dir, program) = support::fake_curl("exec /bin/sleep 20");
    let error = check_curl(program).unwrap_err();
    assert!(started.elapsed() < Duration::from_secs(12));
    assert!(
        error.contains("curl --version exceeded the 5 s limit.") && error.contains("ADLC_CURL"),
        "{error}"
    );
}
