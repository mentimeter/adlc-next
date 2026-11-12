mod support;
use adlc_conformance::core::Serve;
use serde_json::{Value, json};
use std::path::{Path, PathBuf};
use std::time::Duration;
use support::model::assert_refusal;

struct Scenario {
    top: PathBuf,
    run: String,
    serve: Serve,
    sent: u32,
}
impl Scenario {
    fn new(label: &str, required: bool, reason: &str) -> Self {
        let top = support::scratch_repo(label);
        let source =
            Path::new(env!("CARGO_MANIFEST_DIR")).join("../../conformance/packs/rust/test-repo");
        for file in ["Cargo.toml", "Cargo.lock", "src/lib.rs", "tests/passing.rs"] {
            let target = top.join(file);
            std::fs::create_dir_all(target.parent().unwrap()).unwrap();
            // Checkout may use CRLF. Keep scratch edits and rustfmt on LF.
            let text = std::fs::read_to_string(source.join(file))
                .unwrap()
                .replace("\r\n", "\n");
            std::fs::write(target, text).unwrap();
        }
        std::fs::write(top.join(".gitignore"), "/target\n").unwrap();
        std::fs::create_dir_all(top.join(".adlc")).unwrap();
        std::fs::write(
            top.join(".adlc/config.json"),
            r#"{"test":{"command":"cargo test --offline"}}"#,
        )
        .unwrap();
        for args in [
            vec!["add", "."],
            vec![
                "-c",
                "user.name=Fixture",
                "-c",
                "user.email=fixture@example.invalid",
                "-c",
                "commit.gpgsign=false",
                "commit",
                "--quiet",
                "-m",
                "fixture",
            ],
        ] {
            assert!(
                std::process::Command::new("git")
                    .args(args)
                    .current_dir(&top)
                    .status()
                    .unwrap()
                    .success()
            );
        }
        // Share artifacts across this scenario's commands, not across different
        // fixture roots with the same package name and different source text.
        let target = Path::new(env!("CARGO_TARGET_TMPDIR"))
            .join("build-step-target")
            .join(top.file_name().unwrap());
        let serve = Serve::start_with_env(
            Path::new(support::BIN),
            &top,
            &[
                ("ADLC_NEXT_STEP_TABLE", "build-steps"),
                ("CARGO_TARGET_DIR", target.to_str().unwrap()),
            ],
        )
        .unwrap();
        let mut scenario = Self {
            top,
            run: String::new(),
            serve,
            sent: 0,
        };
        let reply = scenario.ask("start", json!({"request":"Make zero-weight shipping free"}));
        assert_eq!(reply["step"], "test-first", "{reply}");
        assert_eq!(reply["dispatch"]["role"], "builder");
        scenario.run = reply["run"].as_str().unwrap().into();
        let mut ticket: Value = serde_json::from_str(include_str!(
            "../../adlc-ticket/tests/fixtures/tickets/good/basic.json"
        ))
        .unwrap();
        ticket["id"] = json!(scenario.run);
        ticket["tests"] = json!({"required":required,"skipReason":reason});
        let dir = scenario.top.join(format!(".adlc/changes/{}", scenario.run));
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("ticket.json"), ticket.to_string()).unwrap();
        scenario.spec("cargo test --offline", &support::file_check("NOTES.md"));
        scenario
    }
    fn ask(&mut self, op: &str, extra: Value) -> Value {
        self.sent += 1;
        let mut request = extra;
        request["id"] = json!(self.sent.to_string());
        request["session"] = json!("builder-scenario");
        request["op"] = json!(op);
        self.serve
            .ask(&request.to_string(), Duration::from_secs(90))
            .unwrap()
    }
    fn done(&mut self) -> Value {
        self.ask("done", json!({}))
    }
    fn state(&self) -> PathBuf {
        self.top.join(".git/adlc-next/runs").join(&self.run)
    }
    fn spec(&self, first: &str, second: &str) {
        std::fs::write(self.top.join(format!(".adlc/changes/{}/spec.md", self.run)),
            format!("# Shipping\n\n## Intent\nKeep checks core-driven.\n\n## Done when\nTests pass.\nNotes exist.\n\n## Out of scope\n\n## Appendix\nCheck 1: `{first}`\nCheck 2: `{second}`\n")).unwrap();
    }
}

#[test]
fn test_first_refuses_green_accepts_red_persists_hashes_and_build_refuses_frozen_edits() {
    let mut s = Scenario::new("build-red-green", true, "");
    std::fs::copy(s.top.join("tests/passing.rs"), s.top.join("tests/free.rs")).unwrap();
    s.ask("next", json!({}));
    assert!(!s.state().join("output/test-first").exists());
    let reply = s.done();
    assert_refusal(&reply, "not-ready");
    assert!(
        reply["refusal"]["message"]
            .as_str()
            .unwrap()
            .contains("passed; it must fail first"),
        "{reply}"
    );
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let script = s.top.join("signal");
        std::fs::write(&script, "#!/bin/sh\nkill -TERM $$\n").unwrap();
        std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o755)).unwrap();
        let config = s.top.join(".adlc/config.json");
        let original = std::fs::read(&config).unwrap();
        std::fs::write(&config, r#"{"test":{"command":"./signal"}}"#).unwrap();
        let reply = s.done();
        assert_refusal(&reply, "not-ready");
        assert!(
            reply["refusal"]["message"]
                .as_str()
                .unwrap()
                .contains("Signal"),
            "{reply}"
        );
        std::fs::write(config, original).unwrap();
    }
    let failing = "use shipping::shipping_fee;\n\n#[test]\nfn zero_weight_is_free() {\n    assert_eq!(shipping_fee(0, false), 0);\n}\n";
    std::fs::write(s.top.join("tests/free.rs"), failing).unwrap();
    s.spec("cargo test --offline", &support::file_check("Cargo.toml"));
    let reply = s.done();
    assert_eq!(reply["step"], "build", "{reply}");
    assert!(
        !s.state().join("output/build").exists(),
        "opening a step must not run commands"
    );
    let frozen: Value =
        serde_json::from_str(&std::fs::read_to_string(s.state().join("frozen.json")).unwrap())
            .unwrap();
    for path in ["tests/free.rs", ".adlc/config.json"] {
        let entry = frozen["files"]
            .as_array()
            .unwrap()
            .iter()
            .find(|v| v["path"] == path)
            .unwrap();
        assert_eq!(entry["sha256"].as_str().unwrap().len(), 64);
    }
    let denied = s.ask(
        "tool-before",
        json!({"tool":"write","args":{"filePath":s.top.join("tests/free.rs"),"content":"changed"}}),
    );
    assert_eq!(denied["decision"], "deny", "{denied}");
    assert!(
        denied["reason"]
            .as_str()
            .unwrap()
            .to_lowercase()
            .contains("frozen")
    );
    std::fs::write(s.top.join("tests/free.rs"), format!("{failing}// edited\n")).unwrap();
    let reply = s.done();
    assert_refusal(&reply, "not-ready");
    assert!(
        reply["refusal"]["message"]
            .as_str()
            .unwrap()
            .contains("tests/free.rs"),
        "{reply}"
    );
    assert!(
        reply["refusal"]["message"]
            .as_str()
            .unwrap()
            .contains("Frozen test or config"),
        "{reply}"
    );
    assert!(
        !s.state().join("output/build").exists(),
        "drift must refuse before commands run"
    );
    std::fs::write(s.top.join("tests/free.rs"), failing).unwrap();
    let config = s.top.join(".adlc/config.json");
    let original = std::fs::read(&config).unwrap();
    std::fs::write(
        &config,
        json!({"test":{"command":support::file_check("Cargo.toml")}}).to_string(),
    )
    .unwrap();
    let reply = s.done();
    assert_refusal(&reply, "not-ready");
    assert!(
        reply["refusal"]["message"]
            .as_str()
            .unwrap()
            .contains(".adlc/config.json"),
        "{reply}"
    );
    std::fs::write(config, original).unwrap();
    let saved = std::fs::read(s.state().join("frozen.json")).unwrap();
    std::fs::write(s.state().join("frozen.json"), "broken").unwrap();
    let denied = s.ask(
        "tool-before",
        json!({"tool":"write","args":{"filePath":s.top.join("src/lib.rs"),"content":"changed"}}),
    );
    assert_eq!(denied["decision"], "deny", "{denied}");
    assert!(denied["reason"].as_str().unwrap().contains("frozen.json"));
    std::fs::write(s.state().join("frozen.json"), saved).unwrap();
    let file = s.top.join("src/lib.rs");
    let implementation = std::fs::read_to_string(&file).unwrap().replace(
        "    if weight_kg > 30 {",
        "    if weight_kg == 0 {\n        return 0;\n    }\n    if weight_kg > 30 {",
    );
    std::fs::write(file, implementation).unwrap();
    assert_eq!(s.done()["step"], "static-checks");
    assert!(s.done()["step"].is_null());
}

#[test]
fn build_runs_every_done_when_check_itself_and_skip_needs_a_reason() {
    let mut s = Scenario::new("build-checks", false, "  ");
    let reply = s.done();
    assert_refusal(&reply, "not-ready");
    assert!(
        reply["refusal"]["next"]
            .as_str()
            .unwrap()
            .contains("tests.skipReason")
    );
    let ticket_path = s.top.join(format!(".adlc/changes/{}/ticket.json", s.run));
    let mut ticket: Value =
        serde_json::from_str(&std::fs::read_to_string(&ticket_path).unwrap()).unwrap();
    ticket["tests"]["skipReason"] = json!("Documentation only");
    std::fs::write(ticket_path, ticket.to_string()).unwrap();
    assert_eq!(s.done()["step"], "build");
    let frozen = adlc_packs::freeze::Frozen::load(&s.state())
        .unwrap()
        .expect("skip saves an explicit freeze");
    assert_eq!(frozen.files.len(), 1);
    assert_eq!(frozen.files[0].path, ".adlc/config.json");
    s.ask("next", json!({}));
    assert!(!s.state().join("output/build").exists());
    s.spec(
        &support::file_check("FIRST.md"),
        &support::file_check("NOTES.md"),
    );
    let reply = s.done();
    assert_refusal(&reply, "not-ready");
    let message = reply["refusal"]["message"].as_str().unwrap();
    assert!(
        message.contains("Check 1") && message.contains("Check 2"),
        "all checks must run after a failure: {message}"
    );
    s.spec("cargo test --offline", &support::file_check("NOTES.md"));
    let reply = s.done();
    assert_refusal(&reply, "not-ready");
    let message = reply["refusal"]["message"].as_str().unwrap();
    assert!(
        message.contains("Check 2") && message.contains("exit code 1"),
        "{message}"
    );
    assert!(s.state().join("output/build/test.log").exists());
    assert!(s.state().join("output/build/check-1.log").exists());
    assert!(s.state().join("output/build/check-2.log").exists());
    std::fs::write(s.top.join("NOTES.md"), "Synthetic notes.\n").unwrap();
    assert_eq!(s.done()["step"], "static-checks");
    assert!(s.done()["step"].is_null());
}

#[test]
fn build_attempts_other_checks_when_a_program_is_missing() {
    let mut s = Scenario::new(
        "build-missing-program",
        false,
        "Synthetic check-only change",
    );
    assert_eq!(s.done()["step"], "build");
    // Both commands create `checked`; only the Unix case needs `touch`.
    let marker = if cfg!(windows) {
        "git config --file checked fixture.checked true"
    } else {
        "touch checked"
    };
    s.spec("adlc-fixture-no-such-program", marker);
    let reply = s.done();
    assert_refusal(&reply, "not-ready");
    assert!(
        reply["refusal"]["message"]
            .as_str()
            .unwrap()
            .contains("adlc-fixture-no-such-program")
    );
    assert!(
        s.top.join("checked").exists(),
        "a missing program must not stop the remaining checks"
    );
    assert!(s.state().join("output/build/test.log").exists());
}

#[test]
fn deleting_the_freeze_and_weakening_the_test_cannot_finish_build() {
    let mut s = Scenario::new("deleted-freeze", true, "");
    std::fs::write(
        s.top.join("tests/new.rs"),
        "#[test]\nfn missing() {\n    panic!(\"missing behaviour\");\n}\n",
    )
    .unwrap();
    assert_eq!(s.done()["step"], "build");
    s.spec("cargo test --offline", &support::file_check("Cargo.toml"));
    std::fs::remove_file(s.state().join("frozen.json")).unwrap();
    std::fs::write(s.top.join("tests/new.rs"), "#[test]\nfn missing() {}\n").unwrap();
    let reply = s.done();
    assert_refusal(&reply, "not-ready");
    assert!(
        reply["refusal"]["message"]
            .as_str()
            .unwrap()
            .contains("frozen.json"),
        "{reply}"
    );
}
