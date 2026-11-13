use adlc_core::settings::Settings;
#[test]
fn missing_file_uses_defaults() {
    assert!(
        !Settings::read(std::path::Path::new("/nonexistent/adlc-settings.json"))
            .unwrap()
            .pull_request_hold
    );
}
#[test]
fn empty_override_uses_defaults() {
    assert!(
        !Settings::from_paths(Some(std::ffi::OsString::new()), None)
            .unwrap()
            .pull_request_hold
    );
}
fn invalid(text: &str) {
    let dir = std::env::temp_dir().join(format!(
        "settings-test-{}-{}",
        std::process::id(),
        text.len()
    ));
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join("settings.json");
    std::fs::write(&path, text).unwrap();
    let error = Settings::read(&path).unwrap_err();
    assert_eq!(error.code, "settings-invalid");
    assert!(error.next.contains("pullRequest.hold"));
    assert!(error.next.contains(path.to_str().unwrap()));
    std::fs::remove_file(path).unwrap();
    std::fs::remove_dir(dir).unwrap();
}
#[test]
fn invalid_json() {
    invalid("{");
}
#[test]
fn non_boolean_hold() {
    invalid(r#"{"pullRequest":{"hold":"yes"}}"#);
}
