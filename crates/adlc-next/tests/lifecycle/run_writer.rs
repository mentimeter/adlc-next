//! Each save records the adlc-next build in `state.json`, and an older core refuses
//! a run that a newer core saved (contract 13, "The run's writer").

use crate::support;

use adlc_conformance::fixture::Scratch;
use serde_json::{Value, json};
use std::path::{Path, PathBuf};
use support::scratch_repo;

fn run(repo: &Path, args: &[&str]) -> (i32, Value) {
    let out = support::command()
        .env("ADLC_NEXT_STEP_TABLE", "stubs")
        .args(args)
        .current_dir(repo)
        .output()
        .expect("cannot run adlc-next");
    let reply = serde_json::from_slice(&out.stdout).unwrap_or(Value::Null);
    (out.status.code().expect("exit code"), reply)
}

fn note(repo: &Path, run: &str, step: &str) {
    let run_folder = adlc_evidence::run_folder::name(run, None);
    let path = repo.join(format!(".adlc/changes/{run_folder}/{step}.md"));
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(path, "Synthetic note\n").unwrap();
}

/// Starts a stubs run. Returns the repository, the run id and its state folder.
fn started(name: &str) -> (Scratch, String, PathBuf) {
    let repo = scratch_repo(name);
    let (code, started) = run(&repo, &["start", "Export rows"]);
    assert_eq!(code, 0, "{started}");
    let id = started["run"].as_str().unwrap().to_owned();
    let dir = repo.join(".git/adlc-next/runs").join(&id);
    (repo, id, dir)
}

fn state(dir: &Path) -> Value {
    serde_json::from_slice(&std::fs::read(dir.join("state.json")).unwrap()).unwrap()
}

fn set_writer(dir: &Path, writer: Value) {
    let mut value = state(dir);
    value["writer"] = writer;
    std::fs::write(dir.join("state.json"), value.to_string()).unwrap();
}

#[test]
fn each_save_records_the_core_version_and_build_contract() {
    let (repo, id, dir) = started("writer-recorded");
    let version = env!("CARGO_PKG_VERSION");
    let writer = &state(&dir)["writer"];
    assert_eq!(writer["version"], version, "{writer}");
    let build = writer["build"].as_str().unwrap();
    assert!(
        build.starts_with(&format!("{version}+commit."))
            || build.starts_with(&format!("{version}+binary.")),
        "{build}"
    );

    // An older writer is replaced by this core at the next save, which logs the change once.
    let old = json!({"version": "0.0.1", "build": "0.0.1+commit.0"});
    set_writer(&dir, old.clone());
    note(&repo, &id, "stub-one");
    let (code, done) = run(&repo, &["done", "--step", "stub-one"]);
    assert_eq!(code, 0, "{done}");
    let current = state(&dir)["writer"].clone();
    assert_eq!(current["build"], build);
    let log = std::fs::read_to_string(dir.join("log.jsonl")).unwrap();
    let changes: Vec<Value> = log
        .lines()
        .map(|line| serde_json::from_str::<Value>(line).unwrap())
        .filter(|entry| entry["event"] == "core-changed")
        .map(|entry| json!([entry["from"], entry["to"]]))
        .collect();
    assert_eq!(changes, [json!([old, current])], "{log}");
}

#[test]
fn a_core_older_than_the_run_writer_refuses_contract() {
    let (repo, _, dir) = started("writer-newer");
    set_writer(
        &dir,
        json!({"version": "999.0.0", "build": "999.0.0+commit.0123abc"}),
    );
    let before = std::fs::read(dir.join("state.json")).unwrap();
    let table = std::fs::read(dir.join("step-table.json")).unwrap();
    for op in [&["next"][..], &["status"], &["done", "--step", "stub-one"]] {
        let (code, reply) = run(&repo, op);
        assert_eq!(code, 1, "{reply}");
        assert_eq!(reply["refusal"]["code"], "core-too-old", "{reply}");
        let message = reply["refusal"]["message"].as_str().unwrap();
        assert!(message.contains("999.0.0+commit.0123abc"), "{message}");
        let next = reply["refusal"]["next"].as_str().unwrap();
        assert!(next.starts_with("Update adlc-next to ≥ 999.0.0,"), "{next}");
    }
    // The refusal changes neither the state nor the step table.
    assert_eq!(std::fs::read(dir.join("state.json")).unwrap(), before);
    assert_eq!(std::fs::read(dir.join("step-table.json")).unwrap(), table);

    // The guard cannot judge a call for a newer core's run, so the call passes with a warning
    // (contract 8, "A core older than the run"). The rows are a state that this core reads, one
    // that it cannot read, and an eval core, which denies the call.
    let folder = Scratch::under(repo.parent().unwrap(), "writer-eval");
    let config = folder.canonicalize().unwrap().join("config.json");
    std::fs::write(&config, json!({"schema": "adlc.eval/1"}).to_string()).unwrap();
    let engine = adlc_core::engine::Engine::new(repo.path.clone(), adlc_core::steps::stubs());
    let eval = adlc_core::engine::Engine::new(repo.path.clone(), adlc_core::steps::stubs())
        .with_eval(Some(
            adlc_core::eval::EvalMode::load(&repo, &config).unwrap(),
        ));
    let write = json!({"session": state(&dir)["session"], "op": "tool-before", "tool": "write",
        "args": {"filePath": "src/lib.rs", "content": "x"}});
    for (name, status, engine, decision) in [
        ("readable", "open", &engine, "allow"),
        ("unreadable", "a-future-status", &engine, "allow"),
        ("eval", "open", &eval, "deny"),
    ] {
        let mut value = state(&dir);
        value["status"] = json!(status);
        std::fs::write(dir.join("state.json"), value.to_string()).unwrap();
        let reply = support::handle(engine, &write);
        assert_eq!(reply["ok"], true, "{name}: {reply}");
        assert_eq!(reply["decision"], decision, "{name}: {reply}");
        let text = reply["warning"].as_str().or(reply["reason"].as_str());
        let text = text.unwrap_or_else(|| panic!("{name}: {reply}"));
        assert!(text.contains("999.0.0+commit.0123abc"), "{name}: {text}");
        if decision == "allow" {
            assert!(text.contains("adlc-next update"), "{name}: {text}");
        }
    }

    // Another governing run still decides the call, whether the newer state loads or not.
    let other = "T-0000000000000000000000000A";
    let other_dir = dir.parent().unwrap().join(other);
    std::fs::create_dir_all(&other_dir).unwrap();
    let mut healthy = state(&dir);
    healthy["run"] = json!(other);
    healthy["status"] = json!("open");
    healthy["writer"] = json!({"version": "0.0.1", "build": "0.0.1+commit.0"});
    std::fs::write(other_dir.join("state.json"), healthy.to_string()).unwrap();
    std::fs::copy(
        dir.join("step-table.json"),
        other_dir.join("step-table.json"),
    )
    .unwrap();
    let read = json!({"session": healthy["session"], "op": "tool-before", "tool": "read", "args": {"filePath": "src/lib.rs"}});
    for status in ["open", "a-future-status"] {
        let mut newer = state(&dir);
        newer["status"] = json!(status);
        std::fs::write(dir.join("state.json"), newer.to_string()).unwrap();
        for (tool, args, expected) in [
            (
                "write",
                json!({"filePath": "src/lib.rs", "content": "x"}),
                "deny",
            ),
            ("read", json!({"filePath": "src/lib.rs"}), "allow"),
        ] {
            let request = json!({"session": newer["session"], "op": "tool-before", "tool": tool, "args": args});
            let reply = support::handle(&engine, &request);
            assert_eq!(reply["decision"], expected, "{status} {tool}: {reply}");
            if expected == "allow" {
                assert!(
                    reply["warning"].as_str().unwrap().contains("999.0.0"),
                    "{reply}"
                );
            }
        }
        // A damaged known run must deny even a read that its healthy state permits.
        std::fs::write(other_dir.join("step-table.json"), "not json").unwrap();
        let reply = support::handle(&engine, &read);
        assert_eq!(reply["decision"], "deny", "{status}: {reply}");
        assert!(
            reply["reason"].as_str().unwrap().contains("step-table"),
            "{reply}"
        );
        std::fs::copy(
            dir.join("step-table.json"),
            other_dir.join("step-table.json"),
        )
        .unwrap();
        let mut damaged = healthy.clone();
        damaged["status"] = json!("unknown");
        std::fs::write(other_dir.join("state.json"), damaged.to_string()).unwrap();
        let reply = support::handle(&engine, &read);
        assert_eq!(reply["decision"], "deny", "{status}: {reply}");
        std::fs::write(other_dir.join("state.json"), healthy.to_string()).unwrap();
    }
    let mut cycle = read.clone();
    cycle["parentSession"] = cycle["session"].clone();
    let reply = support::handle(&engine, &cycle);
    assert_eq!(reply["decision"], "deny", "{reply}");
}
