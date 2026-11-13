#[path = "../../adlc-evidence/tests/support/repo.rs"]
mod fixture;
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

#[test]
fn bad_settings_refuse_start_with_the_path_and_key() {
    let repo = fixture::Repo::new();
    let path = repo.0.join(".git/settings.json");
    std::fs::write(&path, r#"{"pullRequest":{"hold":1}}"#).unwrap();
    let output = adlc_conformance::core::isolated_command(env!("CARGO_BIN_EXE_adlc-next"))
        .current_dir(&repo.0)
        .env("ADLC_NEXT_SETTINGS", &path)
        .args(["start", "Synthetic documentation"])
        .output()
        .unwrap();
    let reply: serde_json::Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(reply["refusal"]["code"], "settings-invalid", "{reply}");
    assert!(
        reply["refusal"]["next"]
            .as_str()
            .unwrap()
            .contains("pullRequest.hold")
    );
    assert!(
        reply["refusal"]["next"]
            .as_str()
            .unwrap()
            .contains(path.to_str().unwrap())
    );
}
