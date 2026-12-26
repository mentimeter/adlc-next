#![allow(dead_code)]
use serde_json::Value;
use std::path::{Path, PathBuf};

pub const SETTINGS: &str = ".git/personal/settings.json";

pub struct Stub {
    program: PathBuf,
    output: PathBuf,
}

impl Stub {
    pub fn new(repo: &Path, enabled: bool, action: &str) -> Self {
        let program = repo.join(".git/notifier stub");
        let output = program.with_extension("args");
        crate::support::write_executable(
            &program,
            &format!("#!/bin/sh\nprintf '%s\\n' \"$#\" \"$@\" >> \"$0.args\"\n{action}\n"),
            0o700,
        );
        let settings = repo.join(SETTINGS);
        std::fs::create_dir_all(settings.parent().unwrap()).unwrap();
        std::fs::write(settings, format!(r#"{{"notify":{{"waiting":{enabled}}}}}"#)).unwrap();
        Self { program, output }
    }

    pub fn env(&self) -> (&'static str, &str) {
        ("ADLC_NEXT_NOTIFIER", self.program.to_str().unwrap())
    }

    pub fn args(&self) -> String {
        std::fs::read_to_string(&self.output).unwrap_or_default()
    }

    pub fn title(repo: &Path) -> String {
        format!("adlc-next: {}", repo.file_name().unwrap().to_str().unwrap())
    }

    pub fn expect(&self, repo: &Path, texts: &[&str]) {
        let title = Self::title(repo);
        let expected: String = texts
            .iter()
            .map(|text| format!("2\n{title}\n{text}\n"))
            .collect();
        assert_eq!(self.args(), expected);
    }
}

pub fn events(log: Vec<Value>) -> Vec<(String, bool)> {
    log.into_iter()
        .filter(|entry| entry["event"] == "notified")
        .map(|entry| {
            assert!(entry["ts"].is_u64(), "{entry}");
            (
                entry["moment"].as_str().unwrap().into(),
                entry["sent"].as_bool().unwrap(),
            )
        })
        .collect()
}
