use crate::support;

use adlc_conformance::model_stub::Stub;
use serde_json::{Value, json};
use std::{ffi::OsStr, io::Write, process::Stdio};

#[test]
fn binary_commands_remove_provider_settings_before_explicit_overrides() {
    let mut command = support::command();
    for name in ["AI_GATEWAY_API_KEY", "ADLC_AI_GATEWAY_URL", "ADLC_CURL"] {
        assert!(
            command
                .get_envs()
                .any(|(key, value)| key == name && value.is_none())
        );
    }
    let stub = Stub::start(vec![]);
    let url = stub.url();
    command.env("ADLC_AI_GATEWAY_URL", &url);
    assert!(
        command
            .get_envs()
            .any(|(key, value)| key == "ADLC_AI_GATEWAY_URL" && value == Some(OsStr::new(&url)))
    );
}

#[test]
fn signals_conformance_is_pure_with_a_configured_provider() {
    let repo = support::scratch_repo("signals-conformance-offline");
    let stub = Stub::start(vec![]);
    let mut child = support::command()
        .args(["conformance", "signals"])
        .current_dir(&repo)
        .env("AI_GATEWAY_API_KEY", ["synthetic", "key"].join("-"))
        .env("ADLC_AI_GATEWAY_URL", stub.url())
        .env("ADLC_CURL", repo.join("must-not-run-curl"))
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    let input = json!({"id":"offline","phase":"request","request":"Edit README.md","judge":{"verdicts":[
        {"signal":"behavior-change","verdict":"none","reason":"docs"},
        {"signal":"unclear-request","verdict":"none","reason":"clear"}
    ]}});
    writeln!(child.stdin.take().unwrap(), "{input}").unwrap();
    let output = child.wait_with_output().unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let reply: Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(reply["signals"], json!([]));
    assert_eq!(
        reply["judgeAsked"],
        json!(["behavior-change", "unclear-request"])
    );
    assert!(stub.requests().is_empty());
    assert!(!repo.join(".git/adlc-next").exists());
}
