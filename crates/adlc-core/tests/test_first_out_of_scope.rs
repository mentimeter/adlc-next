mod support;
use adlc_conformance::core::Serve;
use adlc_core::engine::FLAIL_LIMIT;
use adlc_models::stub::{Response, Stub};
use serde_json::{Value, json};
use std::{path::PathBuf, time::Duration};

struct Fixture {
    repo: PathBuf,
    run: String,
    serve: Serve,
    _stub: Stub,
}
impl Fixture {
    fn new(label: &str) -> Self {
        Self::setup(label, false, false)
    }
    fn setup(label: &str, rust: bool, generated: bool) -> Self {
        let repo = support::scratch_repo(label);
        if rust {
            let source = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
                .join("../../conformance/packs/rust/test-repo");
            for file in ["Cargo.toml", "Cargo.lock", "src/lib.rs"] {
                let dest = repo.join(file);
                std::fs::create_dir_all(dest.parent().unwrap()).unwrap();
                std::fs::copy(source.join(file), dest).unwrap();
            }
            std::fs::write(repo.join(".gitignore"), "/target/\n").unwrap();
        }
        if generated {
            support::write_executable(
                &repo.join("make-dirt"),
                &format!(
                    "#!/bin/sh\nprintf generated > '{}'\nexit 1\n",
                    repo.join("generated.txt").display()
                ),
                0o755,
            );
        }
        std::fs::create_dir_all(repo.join(".adlc")).unwrap();
        std::fs::write(
            repo.join(".adlc/config.json"),
            if generated { r#"{"signing":{"mode":"unsigned"},"test":{"command":"./make-dirt"}}"# } else if rust { r#"{"signing":{"mode":"unsigned"},"test":{"command":"cargo test --offline --test new"}}"# } else { r#"{"signing":{"mode":"unsigned"},"test":{"command":"git status --short"}}"# },
        )
        .unwrap();
        std::fs::write(repo.join("outside.txt"), "original\n").unwrap();
        support::planning::commit(&repo, ".");
        let verdict = json!({"verdicts":[
            {"signal":"behavior-change","verdict":"add","reason":"Synthetic behavior change"},
            {"signal":"unclear-request","verdict":"none","reason":"Synthetic request is clear"}
        ]});
        let stub = Stub::start(vec![Response::json(
            200,
            json!({"model":"synthetic/judge","choices":[{"message":{"content":verdict.to_string()}}],"usage":{"prompt_tokens":1,"completion_tokens":1}}),
        )]);
        let key = ["synthetic", "key"].join("-");
        let serve = Serve::start_with_env(
            std::path::Path::new(support::BIN),
            &repo,
            &[
                ("ADLC_NEXT_STEP_TABLE", "builtin"),
                (adlc_models::GatewayProvider::BASE_ENV, &stub.url()),
                (adlc_models::ApiKey::ENV, &key),
            ],
        )
        .unwrap();
        let mut f = Self {
            repo,
            run: String::new(),
            serve,
            _stub: stub,
        };
        let started = f.ask("start", json!({"request":"Export synthetic rows"}));
        assert_eq!(started["step"], "plan", "{started}");
        f.run = started["run"].as_str().unwrap().into();
        support::planning::write_plan(&f.repo, &f.run);
        if rust {
            std::fs::write(
                f.repo.join(format!(".adlc/changes/{}/spec.md", f.run)),
                support::planning::SPEC.replace(
                    "cargo test",
                    "cargo test --offline --test new fees_at_every_boundary",
                ),
            )
            .unwrap();
        }
        let first = f.ask("done", json!({}));
        assert!(
            support::planning::commit_after_refusal(&f.repo, &first),
            "{first}"
        );
        let planned = f.ask("done", json!({}));
        assert_eq!(planned["step"], "test-first", "{planned}");
        f
    }
    fn ask(&mut self, op: &str, mut extra: Value) -> Value {
        extra["id"] = json!(op);
        extra["session"] = json!("synthetic");
        extra["op"] = json!(op);
        self.serve
            .ask(&extra.to_string(), Duration::from_secs(90))
            .unwrap()
    }
    fn count(&mut self) -> Value {
        self.ask("status", json!({}))["flail"]["count"].clone()
    }
}

#[cfg(unix)]
#[test]
fn test_command_generated_file_is_refused_after_check() {
    let mut f = Fixture::setup("out-scope-generated", true, true);
    std::fs::create_dir_all(f.repo.join("tests")).unwrap();
    std::fs::write(f.repo.join("tests/new.rs"), "#[test]\nfn synthetic() {}\n").unwrap();
    support::planning::commit(&f.repo, "tests/new.rs");
    let reply = f.ask("done", json!({}));
    assert!(
        f.repo.join("generated.txt").exists(),
        "test command did not run: {reply}"
    );
    assert_eq!(
        reply["refusal"]["message"],
        "Cannot record `test-first`: changes outside this step's commit scope: generated.txt.",
        "{reply}"
    );
    assert_eq!(reply["refusal"]["next"], NEXT, "{reply}");
    assert_eq!(f.count(), 0);
    let repeated = f.ask("done", json!({}));
    assert_eq!(
        repeated["refusal"]["message"], reply["refusal"]["message"],
        "{repeated}"
    );
    assert_eq!(f.count(), 1);
}

fn at_mutation() -> Fixture {
    let mut f = Fixture::setup("out-scope-mutation", true, false);
    let source = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../conformance/packs/rust/test-repo/tests/strong.rs");
    let test = std::fs::read_to_string(source)
        .unwrap()
        .replace(
            "shipping_fee(30, false), 800",
            "shipping_fee(30, false), 9900",
        )
        .replace(
            "shipping_fee(3, false), 800);",
            "shipping_fee(3, false), 800);\n    assert_eq!(shipping_fee(29, false), 800);",
        );
    std::fs::create_dir_all(f.repo.join("tests")).unwrap();
    std::fs::write(f.repo.join("tests/new.rs"), test).unwrap();
    support::planning::commit(&f.repo, "tests/new.rs");
    let red = f.ask("done", json!({}));
    assert_eq!(red["step"], "build", "{red}");
    let source = f.repo.join("src/lib.rs");
    let original = std::fs::read_to_string(&source).unwrap();
    std::fs::write(
        source,
        original.replace("weight_kg > 30", "weight_kg >= 30"),
    )
    .unwrap();
    support::planning::commit(&f.repo, "src/lib.rs");
    for step in ["static-checks", "mutation"] {
        let reply = f.ask("done", json!({}));
        assert_eq!(reply["step"], step, "{reply}");
    }
    f
}

#[test]
fn mutation_out_of_scope_first_and_repeat_handover() {
    let mut f = at_mutation();
    std::fs::write(f.repo.join("generated.txt"), "generated\n").unwrap();
    let first = f.ask("done", json!({}));
    assert_eq!(first["refusal"]["code"], "uncommitted-changes", "{first}");
    assert_eq!(
        first["refusal"]["message"],
        "Cannot record `mutation`: changes outside this step's commit scope: generated.txt.",
        "{first}"
    );
    assert_eq!(first["refusal"]["next"], NEXT, "{first}");
    assert_eq!(f.count(), 0);
    for count in 1..=FLAIL_LIMIT {
        let reply = f.ask("done", json!({}));
        assert_eq!(
            reply["refusal"]["message"], first["refusal"]["message"],
            "{reply}"
        );
        assert_eq!(f.count(), count);
    }
    let packet = f.ask("next", json!({}));
    assert_eq!(
        packet["questions"][0]["id"], "handover-mutation",
        "{packet}"
    );
    let text = packet["questions"][0]["text"].as_str().unwrap();
    assert!(
        text.contains(first["refusal"]["message"].as_str().unwrap()),
        "{text}"
    );
    assert!(text.contains(RETRY), "{text}");
}

const NEXT: &str = "This step cannot commit these paths, and done may create them again. Tell the owner: stop the run, then on the base branch commit these files or add them to a committed .gitignore, and start again.";
const RETRY: &str = "Retry will not help until these paths are committed or ignored on the base branch; reply stop.";

#[test]
fn out_of_scope_first_refusal_is_free() {
    let mut f = Fixture::new("out-scope-first");
    std::fs::write(f.repo.join(".git/info/exclude"), "Cargo.lock\n").unwrap();
    std::fs::write(f.repo.join("Cargo.lock"), "generated\n").unwrap();
    let reply = f.ask("done", json!({}));
    assert_eq!(reply["refusal"]["code"], "uncommitted-changes", "{reply}");
    assert_eq!(
        reply["refusal"]["message"],
        "Cannot record `test-first`: changes outside this step's commit scope: Cargo.lock.",
        "{reply}"
    );
    assert_eq!(reply["refusal"]["next"], NEXT, "{reply}");
    assert_eq!(f.count(), 0);
}

#[test]
fn repeat_hands_over_with_stop_guidance() {
    let mut f = Fixture::new("out-scope-repeat");
    std::fs::write(f.repo.join("Cargo.lock"), "generated\n").unwrap();
    let first = f.ask("done", json!({}));
    assert_eq!(f.count(), 0);
    for count in 1..=FLAIL_LIMIT {
        let reply = f.ask("done", json!({}));
        assert_eq!(
            reply["refusal"]["message"], first["refusal"]["message"],
            "{reply}"
        );
        assert_eq!(f.count(), count);
    }
    let packet = f.ask("next", json!({}));
    assert_eq!(
        packet["questions"][0]["id"], "handover-test-first",
        "{packet}"
    );
    let text = packet["questions"][0]["text"].as_str().unwrap();
    assert!(
        text.contains(first["refusal"]["message"].as_str().unwrap()),
        "{text}"
    );
    assert!(text.contains(RETRY), "{text}");
}

#[test]
fn in_scope_dirt_keeps_existing_refusal_and_never_counts() {
    let mut f = Fixture::new("in-scope-dirt");
    std::fs::create_dir_all(f.repo.join("tests")).unwrap();
    std::fs::write(f.repo.join("tests/new.rs"), "// synthetic test\n").unwrap();
    for _ in 0..=FLAIL_LIMIT {
        let reply = f.ask("done", json!({}));
        assert_eq!(reply["refusal"]["code"], "uncommitted-changes", "{reply}");
        assert_eq!(
            reply["refusal"]["next"], "Commit or remove these changes, then retry done.",
            "{reply}"
        );
        assert_eq!(f.count(), 0);
    }
}

#[test]
fn hidden_index_flags_take_precedence_and_never_count() {
    let mut f = Fixture::new("out-scope-hidden");
    let status = std::process::Command::new("git")
        .current_dir(&f.repo)
        .args(["update-index", "--skip-worktree", "outside.txt"])
        .status()
        .unwrap();
    assert!(status.success());
    std::fs::write(f.repo.join("outside.txt"), "changed\n").unwrap();
    std::fs::write(f.repo.join("Cargo.lock"), "generated\n").unwrap();
    for _ in 0..=FLAIL_LIMIT {
        let reply = f.ask("done", json!({}));
        assert_eq!(reply["refusal"]["code"], "uncommitted-changes", "{reply}");
        assert!(
            reply["refusal"]["message"]
                .as_str()
                .unwrap()
                .contains("index flags hide tracked paths: outside.txt"),
            "{reply}"
        );
        assert_eq!(
            reply["refusal"]["next"],
            "Run git update-index --no-skip-worktree / --no-assume-unchanged on them, commit or remove the changes, then retry done.",
            "{reply}"
        );
        assert_eq!(f.count(), 0);
    }
}

#[test]
fn clean_check_clears_marker() {
    let mut f = Fixture::new("out-scope-clean");
    std::fs::write(f.repo.join("outside.txt"), "changed\n").unwrap();
    let first = f.ask("done", json!({}));
    assert_eq!(first["refusal"]["code"], "uncommitted-changes", "{first}");
    let state = f
        .repo
        .join(format!(".git/adlc-next/runs/{}/state.json", f.run));
    let saved: Value = serde_json::from_slice(&std::fs::read(&state).unwrap()).unwrap();
    assert_eq!(saved["planning_dirty"]["step"], "test-first", "{saved}");
    std::fs::write(f.repo.join("outside.txt"), "original\n").unwrap();
    let _ = f.ask("done", json!({}));
    let saved: Value = serde_json::from_slice(&std::fs::read(&state).unwrap()).unwrap();
    assert!(saved["planning_dirty"].is_null(), "{saved}");
}
