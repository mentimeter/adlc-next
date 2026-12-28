#![allow(dead_code)]
use adlc_conformance::core::Serve;
use serde_json::{Value, json};
use std::path::{Path, PathBuf};
use std::time::Duration;

pub struct Scenario {
    pub top: PathBuf,
    pub run: String,
    serve: Serve,
    sent: u32,
    // Keep the guards last so their dependents drop first.
    _target_scratch: adlc_conformance::fixture::Scratch,
    _top_scratch: adlc_conformance::fixture::Scratch,
}
impl Scenario {
    pub fn new(label: &str, required: bool, reason: &str) -> Self {
        Self::with_files(label, required, reason, &[])
    }
    /// Like `new`, with an adapter that reports `judgeDispatch`, so the judge answers through
    /// the harness.
    pub fn judged(label: &str, required: bool, reason: &str) -> Self {
        Self::build(
            label,
            required,
            reason,
            &[],
            json!({"capabilities":{"judgeDispatch":true}}),
        )
    }
    /// Like `judged`, with an adapter that also reports `modelPerDispatch` and a config that
    /// names a `cheap` model, so a judge that gives no usable answer has a cheap fallback.
    pub fn judged_cheap(label: &str, required: bool, reason: &str) -> Self {
        Self::build(
            label,
            required,
            reason,
            &[(
                ".adlc/config.json",
                r#"{"test":{"command":"cargo test --offline","selection":"configured"},"mutation":{"mode":"on"},"testFirst":{"mode":"on"},"models":{"strengths":{"cheap":"synthetic/cheap","mid":"synthetic/mid","frontier":"synthetic/frontier"},"roles":{"judge":"synthetic/judge"}}}"#,
            )],
            json!({
                "capabilities":{"judgeDispatch":true,"modelPerDispatch":true},
                "harness":{"modelNaming":"gateway","agents":["general"],"defaultAgent":"general"},
            }),
        )
    }
    /// Like `new`, with extra files or replacements committed in the run's base.
    pub fn with_files(label: &str, required: bool, reason: &str, files: &[(&str, &str)]) -> Self {
        Self::build(label, required, reason, files, json!({}))
    }
    fn build(
        label: &str,
        required: bool,
        reason: &str,
        files: &[(&str, &str)],
        mut start: Value,
    ) -> Self {
        let top = crate::support::scratch_repo(label);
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
            // These scenarios test the mutation step, so mutation is on.
            r#"{"test":{"command":"cargo test --offline","selection":"configured"},"mutation":{"mode":"on"},"testFirst":{"mode":"on"}}"#,
        )
        .unwrap();
        for (path, text) in files {
            let target = top.join(path);
            std::fs::create_dir_all(target.parent().unwrap()).unwrap();
            std::fs::write(target, text).unwrap();
        }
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
                adlc_conformance::test_env::git()
                    .args(args)
                    .current_dir(&top)
                    .status()
                    .unwrap()
                    .success()
            );
        }
        // Share artifacts across this scenario's commands, not across different
        // fixture roots with the same package name and different source text.
        let target_scratch = adlc_conformance::target_scratch!("build-step-target");
        let target = &target_scratch.path;
        let serve = Serve::start_with_env(
            Path::new(crate::support::BIN),
            &top,
            &[
                ("ADLC_NEXT_STEP_TABLE", "build-steps"),
                ("CARGO_TARGET_DIR", target.to_str().unwrap()),
            ],
        )
        .unwrap();
        let mut scenario = Self {
            top: top.path.clone(),
            run: String::new(),
            serve,
            sent: 0,
            _target_scratch: target_scratch,
            _top_scratch: top,
        };
        start["request"] = json!("Make zero-weight shipping free");
        let reply = scenario.ask("start", start);
        assert_eq!(reply["step"], "test-first", "{reply}");
        assert_eq!(reply["dispatch"]["role"], "builder");
        scenario.run = reply["run"].as_str().unwrap().into();
        let mut ticket: Value = serde_json::from_str(include_str!(
            "../../../adlc-ticket/tests/fixtures/tickets/good/basic.json"
        ))
        .unwrap();
        ticket["id"] = json!(scenario.run);
        ticket["tests"] = json!({"required":required,"skipReason":reason});
        let dir = scenario.top.join(format!(
            ".adlc/changes/{}",
            adlc_evidence::run_folder::name(&scenario.run, None)
        ));
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("ticket.json"), ticket.to_string()).unwrap();
        scenario.spec(
            "cargo test --offline",
            &crate::support::file_check("NOTES.md"),
        );
        adlc_packs::test_record::accept_planner_ticket(
            &scenario.top,
            &adlc_evidence::run_folder::name(&scenario.run, None),
            &scenario.state(),
        )
        .unwrap();
        // A fixed table has no live signal engine. Seed its test requirement as
        // validated chain evidence, never by reading the mutable ticket.
        if required {
            adlc_evidence::not_run(&adlc_evidence::NotRun {
                repo: &scenario.top,
                ticket: &scenario.run,
                step: "test-first",
                reason: "Synthetic fixed-table fixture requires tests",
                signals: &["behavior-change".into()],
                signer: &adlc_evidence::Signer::Unsigned,
            })
            .unwrap();
        }
        scenario
    }
    pub fn ask(&mut self, op: &str, extra: Value) -> Value {
        self.ask_as("builder-scenario", op, extra)
    }
    pub fn ask_as(&mut self, session: &str, op: &str, extra: Value) -> Value {
        self.sent += 1;
        let mut request = extra;
        request["id"] = json!(self.sent.to_string());
        request["session"] = json!(session);
        request["op"] = json!(op);
        self.serve
            .ask(&request.to_string(), Duration::from_secs(90))
            .unwrap()
    }
    pub fn done(&mut self) -> Value {
        self.ask("done", json!({}))
    }
    pub fn state(&self) -> PathBuf {
        self.top.join(".git/adlc-next/runs").join(&self.run)
    }
    pub fn spec(&self, first: &str, second: &str) {
        std::fs::write(self.top.join(format!(".adlc/changes/{}/spec.md", adlc_evidence::run_folder::name(&self.run, None))),
            format!("# Shipping\n\n## Intent\nKeep checks core-driven.\n\n## Done when\nTests pass.\nNotes exist.\n\n## Out of scope\n\n---\n\n## Appendix\n### Checks\nCheck 1: `{first}`\nCheck 2: `{second}`\n")).unwrap();
    }
}
