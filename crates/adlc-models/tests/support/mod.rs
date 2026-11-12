#![allow(dead_code)]

use adlc_models::*;
use serde_json::json;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};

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

pub fn spend_path() -> PathBuf {
    static N: AtomicU64 = AtomicU64::new(0);
    // The time keeps a reused process id from reaching an old spend file, and
    // create_dir fails rather than append to one.
    let dir = PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join(format!(
        "spend-{}-{}-{}",
        std::process::id(),
        N.fetch_add(1, Ordering::Relaxed),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    std::fs::create_dir(&dir).unwrap();
    dir.join("spend.jsonl")
}

#[cfg(unix)]
pub fn fake_curl(script: &str) -> PathBuf {
    use std::os::unix::fs::PermissionsExt;
    let path = spend_path().with_file_name("curl");
    std::fs::write(&path, format!("#!/bin/sh\n{script}\n")).unwrap();
    std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o700)).unwrap();
    path
}
