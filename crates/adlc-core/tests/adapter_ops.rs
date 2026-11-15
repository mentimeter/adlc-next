mod support;
use adlc_conformance::core;
use adlc_core::{engine::Engine, steps};
use serde_json::{Value, json};
use std::path::Path;
use support::{BIN, scratch_repo};

fn engine() -> (std::path::PathBuf, Engine) {
    let repo = scratch_repo("adapter-ops");
    let engine = Engine::new(repo.clone(), steps::builtin());
    (repo, engine)
}
fn ask(e: &Engine, session: &str, op: &str, extra: Value) -> Value {
    let mut req = extra;
    req["session"] = json!(session);
    req["op"] = json!(op);
    support::handle(e, &req)
}
fn turn(e: &Engine, session: &str) -> Value {
    ask(e, session, "turn-ended", json!({}))
}
fn started(e: &Engine) -> Value {
    let r = ask(e, "s-1", "start", json!({"request":"Synthetic change"}));
    assert_eq!(r["ok"], true, "{r}");
    r
}

#[test]
fn dispatch_vectors_include_explicit_model_settings() {
    for line in include_str!("../../../conformance/vectors/adapter/dispatch.jsonl").lines() {
        let v: Value = serde_json::from_str(line).unwrap();
        assert!(v["models"].is_object(), "{} needs models inputs", v["id"]);
        let config = json!({"models":v["models"]});
        adlc_models::ModelsConfig::from_config_json(Some(&config.to_string())).unwrap();
    }
}

#[test]
fn dispatch_vectors_pass() {
    let vectors = include_str!("../../../conformance/vectors/adapter/dispatch.jsonl");
    for line in vectors.lines() {
        let v: Value = serde_json::from_str(line).unwrap();
        let repo = scratch_repo(v["id"].as_str().unwrap());
        // Match the old fixture's fixed planning table, without a Serve process.
        let e = Engine::new(repo.clone(), steps::planning());
        std::fs::create_dir_all(repo.join(".adlc")).unwrap();
        std::fs::write(
            repo.join(".adlc/config.json"),
            json!({"models":v["models"]}).to_string(),
        )
        .unwrap();
        let mut request = json!({"request":"Synthetic change","capabilities":{"modelPerDispatch":v["modelPerDispatch"]}});
        if let Some(harness) = v.get("harness") {
            request["harness"] = harness.clone();
        }
        let reply = ask(&e, "s-1", "start", request);
        assert_eq!(reply["ok"], true, "{v}: {reply}");
        let dispatch = &reply["dispatch"];
        let expected = &v["expect"];
        for field in ["gatewayModel", "role", "model", "agent", "effort"] {
            assert!(
                dispatch.get(field).is_some(),
                "{v}: missing {field}: {reply}"
            );
            assert_eq!(dispatch[field], expected[field], "{v}: {field}: {reply}");
        }
        assert_eq!(
            dispatch["brief"]
                .as_str()
                .unwrap()
                .starts_with("Act as the planner for this run. "),
            expected["rolePrompt"].as_bool().unwrap(),
            "{v}: {reply}"
        );
        let unmapped = dispatch["unmapped"].as_array();
        let fields: Vec<_> = unmapped
            .into_iter()
            .flatten()
            .map(|entry| {
                for field in ["reason", "next"] {
                    assert!(
                        !entry[field].as_str().unwrap().trim().is_empty(),
                        "{v}: {reply}"
                    );
                }
                entry["field"].clone()
            })
            .collect();
        assert_eq!(json!(fields), expected["unmappedFields"], "{v}: {reply}");
        if fields.is_empty() {
            assert!(dispatch["unmapped"].is_null(), "{v}: {reply}");
        }
    }
}

#[test]
fn serve_adapter_vectors_pass() {
    core::run_serve_vectors(Path::new(BIN), Path::new(env!("CARGO_TARGET_TMPDIR")));
}
#[test]
fn command_text_with_arguments_starts_a_run() {
    let (_, e) = engine();
    let text = "Keep  two spaces\nand a newline";
    let r = ask(&e, "s-1", "command", json!({"arguments": text}));
    assert_eq!(r["ok"], true, "{r}");
    let text_out = r["text"].as_str().unwrap();
    assert!(
        text_out.contains(text) && text_out.contains("adlc_next") && text_out.contains("start"),
        "{r}"
    );
    for command in ["settings", "bug-report"] {
        assert!(
            ask(&e, "s-1", "command", json!({"arguments":command}))["text"]
                .as_str()
                .unwrap()
                .contains("not built yet")
        );
    }
}
#[test]
fn command_text_without_arguments_resumes() {
    let (_, e) = engine();
    let r = ask(&e, "s-1", "command", json!({}));
    assert_eq!(r["ok"], true, "{r}");
    assert!(r["text"].as_str().unwrap().contains("next"));
}
#[test]
fn turn_ended_nudges_only_the_owner() {
    let (_, e) = engine();
    let started = started(&e);
    assert_eq!(started["step"], "plan");
    assert_eq!(turn(&e, "other"), json!({"ok":true,"nudge":null}));
    let r = turn(&e, "s-1");
    assert_eq!(r["ok"], true, "{r}");
    assert!(
        r["nudge"].as_str().is_some_and(|s| s.contains("`plan`")),
        "{r}"
    );
    assert_eq!(turn(&e, "other"), json!({"ok":true,"nudge":null}));
}
#[test]
fn turn_ended_stops_after_three_nudges_per_step() {
    let (repo, e) = engine();
    let r = started(&e);
    assert_eq!(r["step"], "plan");
    for _ in 0..3 {
        let reply = turn(&e, "s-1");
        assert_eq!(reply["ok"], true, "{reply}");
        assert!(
            reply["nudge"].as_str().unwrap().contains("`plan`"),
            "{reply}"
        );
    }
    assert!(turn(&e, "s-1")["nudge"].is_null());
    support::planning::write_plan(&repo, r["run"].as_str().unwrap());
    let first = ask(&e, "s-1", "done", json!({}));
    assert!(
        support::planning::commit_after_refusal(&repo, &first),
        "{first}"
    );
    let advanced = ask(&e, "s-1", "done", json!({}));
    assert_eq!(advanced["ok"], true, "{advanced}");
    assert_eq!(advanced["step"], "questions", "{advanced}");
    assert_eq!(advanced["waitingFor"], "agent", "{advanced}");
    for _ in 0..3 {
        let reply = turn(&e, "s-1");
        assert_eq!(reply["ok"], true, "{reply}");
        assert!(
            reply["nudge"].as_str().unwrap().contains("`questions`"),
            "{reply}"
        );
    }
    assert!(turn(&e, "s-1")["nudge"].is_null());
}
#[test]
fn turn_ended_nudges_again_after_a_counted_try() {
    let (_, e) = engine();
    started(&e);
    for _ in 0..3 {
        let reply = turn(&e, "s-1");
        assert!(
            reply["nudge"].as_str().unwrap().contains("`plan`"),
            "{reply}"
        );
    }
    assert!(turn(&e, "s-1")["nudge"].is_null());
    let refused = ask(&e, "s-1", "done", json!({}));
    support::model::assert_refusal(&refused, "not-ready");
    let status = ask(&e, "s-1", "status", json!({}));
    assert_eq!(status["flail"], json!({"count":1,"limit":3}), "{status}");
    for _ in 0..3 {
        let reply = turn(&e, "s-1");
        assert!(
            reply["nudge"]
                .as_str()
                .is_some_and(|s| s.contains("`plan`")),
            "{reply}"
        );
    }
    assert!(turn(&e, "s-1")["nudge"].is_null());
}
#[test]
fn turn_ended_nudges_again_after_owner_retry() {
    let (_, e) = engine();
    started(&e);
    for _ in 0..3 {
        let reply = turn(&e, "s-1");
        assert!(
            reply["nudge"].as_str().unwrap().contains("`plan`"),
            "{reply}"
        );
    }
    for _ in 0..3 {
        let refused = ask(&e, "s-1", "done", json!({}));
        support::model::assert_refusal(&refused, "not-ready");
    }
    let status = ask(&e, "s-1", "status", json!({}));
    assert_eq!(status["waitingFor"], "owner", "{status}");
    assert_eq!(status["flail"], json!({"count":3,"limit":3}), "{status}");
    let packet = ask(&e, "s-1", "next", json!({}));
    assert_eq!(packet["questions"][0]["id"], "handover-plan", "{packet}");
    assert!(turn(&e, "s-1")["nudge"].is_null());
    let answer = ask(
        &e,
        "s-1",
        "answer",
        json!({"question":"handover-plan","text":"retry"}),
    );
    assert_eq!(answer["ok"], true, "{answer}");
    let reply = turn(&e, "s-1");
    assert!(
        reply["nudge"]
            .as_str()
            .is_some_and(|s| s.contains("`plan`")),
        "{reply}"
    );
}
#[test]
fn turn_ended_keeps_count_after_uncommitted_changes() {
    let (repo, e) = engine();
    let run = started(&e);
    for _ in 0..3 {
        let reply = turn(&e, "s-1");
        assert!(
            reply["nudge"].as_str().unwrap().contains("`plan`"),
            "{reply}"
        );
    }
    support::planning::write_plan(&repo, run["run"].as_str().unwrap());
    let refused = ask(&e, "s-1", "done", json!({}));
    support::model::assert_refusal(&refused, "uncommitted-changes");
    assert!(turn(&e, "s-1")["nudge"].is_null());
}
#[test]
fn turn_ended_after_resume_nudges_the_new_session() {
    let (_, e) = engine();
    started(&e);
    ask(&e, "s-2", "next", json!({}));
    assert!(turn(&e, "s-1")["nudge"].is_null());
    assert!(turn(&e, "s-2")["nudge"].is_string());
}
#[test]
fn turn_ended_while_waiting_for_owner_is_silent() {
    let (_, e) = engine();
    started(&e);
    for _ in 0..3 {
        ask(&e, "s-1", "done", json!({}));
    }
    assert_eq!(turn(&e, "s-1"), json!({"ok":true,"nudge":null}));
}
#[test]
#[cfg(unix)]
fn failed_start_leaves_no_run_directory() {
    use std::collections::BTreeSet;
    use std::os::unix::fs::PermissionsExt;

    let repo = scratch_repo("failed-start");
    let committed = std::process::Command::new("git")
        .args(["commit", "--quiet", "--allow-empty", "-m", "Synthetic base"])
        .current_dir(&repo)
        .status()
        .unwrap();
    assert!(committed.success());
    let runs = repo.join(".git/adlc-next/runs");
    std::fs::create_dir_all(runs.join("existing")).unwrap();
    let entries = || -> BTreeSet<_> {
        std::fs::read_dir(&runs)
            .unwrap()
            .map(|entry| entry.unwrap().file_name())
            .collect()
    };
    let before = entries();
    // Mask writes only in the child: new_run_dir succeeds, but recording the
    // base inside its new directory fails. Other test threads keep their umask.
    let output = core::isolated_command("sh")
        .args(["-c", "umask 0222; exec \"$@\"", "failed-start", BIN])
        .args(["start", "Synthetic change"])
        .current_dir(&repo)
        .output()
        .unwrap();
    let after = entries();
    // Restore permissions before assertions, including on the failing path.
    for entry in &after {
        std::fs::set_permissions(runs.join(entry), std::fs::Permissions::from_mode(0o755)).unwrap();
    }
    std::fs::remove_dir_all(&repo).unwrap();

    let reply: Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(output.status.code(), Some(1), "{output:?}");
    support::model::assert_refusal(&reply, "state-io");
    assert!(
        reply["refusal"]["message"]
            .as_str()
            .unwrap()
            .contains("Cannot record the run base"),
        "{reply}"
    );
    assert_eq!(after, before, "failed start left a new run directory");
}
#[test]
fn start_records_capabilities() {
    let (repo, e) = engine();
    let caps = json!({"toolHook":true,"subagents":true,"modelPerDispatch":true,"turnEnded":true,"questions":true,"notifications":false,"commandExpansion":true});
    let r = ask(
        &e,
        "s-1",
        "start",
        json!({"request":"Synthetic change","capabilities":caps}),
    );
    assert_eq!(r["ok"], true, "{r}");
    let path = repo
        .join(".git/adlc-next/runs")
        .join(r["run"].as_str().unwrap())
        .join("state.json");
    let state: Value = serde_json::from_str(&std::fs::read_to_string(path).unwrap()).unwrap();
    assert_eq!(state["capabilities"], caps);
}
#[test]
fn harness_report_maps_start_and_is_replaced_on_next() {
    let (repo, e) = engine();
    let harness = json!({"modelProvider":"bridge","modelNaming":"provider-prefix","agents":["general"],"defaultAgent":"general"});
    let r = ask(
        &e,
        "s-1",
        "start",
        json!({"request":"Synthetic change","capabilities":{"modelPerDispatch":true},"harness":harness}),
    );
    assert_eq!(r["ok"], true, "{r}");
    assert_eq!(r["dispatch"]["agent"], "general", "{r}");
    assert_eq!(
        r["dispatch"]["model"],
        format!("bridge/{}", r["dispatch"]["gatewayModel"].as_str().unwrap()),
        "{r}"
    );
    let replacement =
        json!({"modelNaming":"gateway","agents":["planner"],"defaultAgent":"planner"});
    let next = ask(&e, "s-1", "next", json!({"harness":replacement}));
    assert_eq!(next["dispatch"]["agent"], "planner", "{next}");
    assert_eq!(next["dispatch"]["model"], r["dispatch"]["gatewayModel"]);
    let path = repo
        .join(".git/adlc-next/runs")
        .join(r["run"].as_str().unwrap())
        .join("state.json");
    let saved: Value = serde_json::from_slice(&std::fs::read(path).unwrap()).unwrap();
    assert_eq!(saved["harness"], replacement);
    assert_eq!(
        ask(&e, "s-1", "next", json!({}))["dispatch"],
        next["dispatch"]
    );
}

#[test]
fn next_repairs_a_run_without_a_harness_report() {
    let (_, e) = engine();
    let r = ask(
        &e,
        "s-1",
        "start",
        json!({"request":"Synthetic change","capabilities":{"modelPerDispatch":true}}),
    );
    assert!(r["dispatch"]["model"].is_null(), "{r}");
    assert!(r["dispatch"]["agent"].is_null(), "{r}");
    assert_eq!(r["dispatch"]["unmapped"].as_array().unwrap().len(), 2);
    let r = ask(
        &e,
        "s-1",
        "next",
        json!({"harness":{"modelNaming":"gateway","agents":["general"],"defaultAgent":"general"}}),
    );
    assert_eq!(r["dispatch"]["model"], r["dispatch"]["gatewayModel"]);
    assert_eq!(r["dispatch"]["agent"], "general");
    assert!(r["dispatch"]["unmapped"].is_null());
}

#[test]
fn bad_harness_reports_refuse_without_changing_state() {
    for harness in [
        json!(null),
        json!([]),
        json!({"modelNaming":"unknown","agents":[]}),
        json!({"modelNaming":"gateway","agents":[false]}),
        json!({"modelNaming":"gateway","agents":["general"],"defaultAgent":"missing"}),
        json!({"modelNaming":"provider-prefix","modelProvider":" ","agents":[]}),
        json!({"modelNaming":"gateway","agents":[],"typo":true}),
    ] {
        let (repo, e) = engine();
        let refused = ask(
            &e,
            "s-1",
            "start",
            json!({"request":"Synthetic change","harness":harness}),
        );
        support::model::assert_refusal(&refused, "bad-request");
        assert!(
            refused["refusal"]["next"]
                .as_str()
                .unwrap()
                .contains("harness")
        );
        let r = started(&e);
        let path = repo
            .join(".git/adlc-next/runs")
            .join(r["run"].as_str().unwrap())
            .join("state.json");
        let before = std::fs::read(&path).unwrap();
        let refused = ask(&e, "s-2", "next", json!({"harness":harness}));
        support::model::assert_refusal(&refused, "bad-request");
        assert_eq!(std::fs::read(&path).unwrap(), before);
    }
}
#[test]
fn start_refuses_capabilities_that_are_not_booleans() {
    let (_, e) = engine();
    let r = ask(
        &e,
        "s-1",
        "start",
        json!({"request":"x","capabilities":{"toolHook":"yes"}}),
    );
    support::model::assert_refusal(&r, "bad-request");
}
#[test]
fn start_refuses_unknown_capabilities_and_non_objects() {
    for caps in [json!({"invented":true}), json!([]), json!(null)] {
        let (_, e) = engine();
        let r = ask(
            &e,
            "s-1",
            "start",
            json!({"request":"x","capabilities":caps}),
        );
        support::model::assert_refusal(&r, "bad-request");
    }
}
#[test]
fn turn_ended_outside_a_repository_is_silent() {
    // Cargo's target folder is inside the checkout, so it is not outside git.
    let scratch = adlc_conformance::fixture::Scratch::new(
        &std::env::temp_dir().join("opencode"),
        "turn-outside-repository",
    )
    .unwrap();
    assert!(adlc_core::git::discover(&scratch.path).is_err());
    let e = Engine::new(scratch.path.clone(), steps::builtin());
    assert_eq!(turn(&e, "s-1"), json!({"ok":true,"nudge":null}));
}
