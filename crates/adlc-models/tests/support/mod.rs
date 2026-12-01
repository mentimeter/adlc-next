#![allow(dead_code)]

use adlc_conformance::fixture::Scratch;
use adlc_models::*;
use serde_json::json;
use std::path::PathBuf;

pub fn secret() -> String {
    format!(
        "{}-{}-{}",
        ["synthetic", "key"].join("-"),
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    )
}

pub fn config() -> ModelsConfig {
    ModelsConfig::from_config_json(Some(r#"{"models":{"strengths":{"cheap":"acme/small","mid":["acme/medium","globex/medium"],"frontier":"acme/large"}}}"#)).unwrap()
}

pub fn request() -> ModelRequest {
    ModelRequest {
        timeout: std::time::Duration::from_secs(60),
        model: ModelId::parse("acme/small").unwrap(),
        effort: Some("high".into()),
        system: "Return a JSON object.".into(),
        packet: "ping".into(),
        schema: json!({"type":"object","properties":{"answer":{"type":"string"}},"required":["answer"],"additionalProperties":false}),
    }
}

pub fn reply(cost: Option<f64>) -> ModelReply {
    ModelReply {
        answer: json!({"answer":"pong"}),
        usage: Usage {
            tokens_in: 10,
            tokens_out: 4,
            cost_usd: cost,
        },
        model: "acme/small".into(),
        id: Some("generation-1".into()),
    }
}

pub fn completion() -> serde_json::Value {
    json!({"id":"generation-1","model":"acme/small","choices":[{"message":{"content":"{\"answer\":\"pong\"}"}}],"usage":{"prompt_tokens":10,"completion_tokens":4,"cost":0.02}})
}

/// A spend file path in a new, empty folder. Keep the folder alive until the
/// test ends.
pub fn spend_path() -> (Scratch, PathBuf) {
    let dir = adlc_conformance::target_scratch!("spend");
    let path = dir.join("spend.jsonl");
    (dir, path)
}

/// A fake `curl` in a new folder. Keep the folder alive until the test ends.
#[cfg(unix)]
pub fn fake_curl(script: &str) -> (Scratch, PathBuf) {
    let (dir, spend) = spend_path();
    let path = spend.with_file_name("curl");
    write_executable(&path, &format!("#!/bin/sh\n{script}\n"));
    (dir, path)
}

#[cfg(unix)]
fn write_executable(path: &std::path::Path, script: &str) {
    use std::io::Write;
    use std::process::{Command, Stdio};

    // A concurrent spawn can inherit a writer until exec and cause ETXTBSY on Linux.
    // Keep the executable's write fd in a child and wait for it to close before use.
    let mut child = Command::new("/bin/sh")
        .args(["-c", "cat > \"$1\" && chmod 700 \"$1\"", "sh"])
        .arg(path)
        .stdin(Stdio::piped())
        .spawn()
        .unwrap();
    child
        .stdin
        .take()
        .unwrap()
        .write_all(script.as_bytes())
        .unwrap();
    assert!(child.wait().unwrap().success());
}
