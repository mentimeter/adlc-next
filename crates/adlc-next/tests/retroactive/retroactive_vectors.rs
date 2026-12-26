use crate::fixture::{Repo, git};
use adlc_core::{
    engine::Engine,
    retroactive::{entry, intent, owner, repairs},
    steps::signals_fixture,
};
use serde_json::{Value, json};

fn vectors(name: &str) -> Vec<Value> {
    std::fs::read_to_string(format!(
        "{}/../../conformance/vectors/retroactive/{name}.jsonl",
        env!("CARGO_MANIFEST_DIR")
    ))
    .unwrap()
    .lines()
    .map(|line| serde_json::from_str(line).unwrap())
    .collect()
}

#[test]
fn entry_vectors_pass() {
    for v in vectors("entry") {
        let facts = serde_json::from_value(v["facts"].clone()).unwrap();
        let result = entry::decide(&facts);
        assert_eq!(
            result.as_ref().err().map_or("ok", |error| error.code),
            v["expect"],
            "{}",
            v["id"]
        );
        if let Err(error) = result {
            if let Some(message) = v.get("message") {
                assert_eq!(error.message, *message, "{}", v["id"]);
            }
            if let Some(next) = v.get("next") {
                assert_eq!(error.next, *next, "{}", v["id"]);
            }
        }
    }
}

#[test]
fn owner_vectors_pass() {
    for v in vectors("owner") {
        let result = owner::decide(&v["host"], "head", "topic", "2026-01-01T00:00:00Z");
        for (key, expected) in v["expect"].as_object().unwrap() {
            let actual = if ["approvers", "staleApprovers", "changesRequested"]
                .contains(&key.as_str())
            {
                Value::Array(
                    result[key]
                        .as_array()
                        .into_iter()
                        .flatten()
                        .map(|review| review["login"].clone())
                        .collect(),
                )
            } else if key == "author" {
                result["pullRequest"]["author"].clone()
            } else if key == "pushes" {
                owner::push_line(&result, v["runner"].as_str()).map_or(Value::Null, Value::String)
            } else {
                result[key].clone()
            };
            assert_eq!(&actual, expected, "{}: {key}", v["id"]);
        }
    }
}

#[test]
fn intent_vectors_pass() {
    for v in vectors("intent") {
        let commits: Vec<intent::Commit> = serde_json::from_value(v["commits"].clone()).unwrap();
        let result = intent::decide(
            v["title"].as_str().unwrap(),
            v["body"].as_str().unwrap(),
            &commits,
        );
        assert_eq!(
            serde_json::to_value(result).unwrap(),
            v["expect"],
            "{}",
            v["id"]
        );
    }
}

fn string_list(value: &Value, key: &str) -> Vec<String> {
    serde_json::from_value(
        value
            .get(key)
            .cloned()
            .unwrap_or_else(|| serde_json::json!([])),
    )
    .unwrap()
}

#[test]
fn quality_repairs_vectors_pass() {
    for v in vectors("quality-repairs") {
        let id = &v["id"];
        if adlc_conformance::schema::check_vector("retroactive/quality-repairs.jsonl", &v).is_err()
        {
            panic!("{id}: schema check failed");
        }
        let expect = &v["expect"];
        match v["step"].as_str().unwrap() {
            "plan" => {
                let input: repairs::PlanInput = serde_json::from_value(v.clone()).unwrap();
                let outcome = repairs::plan_outcome(&input);
                assert_eq!(outcome.pass, expect["result"] == "pass", "{id}");
                assert_eq!(
                    outcome.missing,
                    expect["result"] == "retro-repair-tests-missing",
                    "{id}"
                );
                if expect.get("repairTests").is_some() {
                    assert_eq!(
                        outcome.repair_tests,
                        string_list(expect, "repairTests"),
                        "{id}"
                    );
                }
            }
            "base-proof" => {
                let head_regular = string_list(&v, "headRegularFiles");
                let missing = adlc_packs::base_proof::repair_missing(
                    &string_list(&v, "repairTests"),
                    &string_list(&v, "repairEdits"),
                    &head_regular,
                    &string_list(&v, "changedInRange"),
                    &string_list(&v, "changedAfterHead"),
                );
                let run_c = v["runC"].as_bool().unwrap_or(false);
                let after = string_list(&v, "changedAfterHead");
                let head_run = adlc_packs::base_proof::repair_head_run(run_c, &after);
                let failed = v["headFailed"].as_bool().unwrap_or(false);
                let red = adlc_packs::base_proof::repair_red_at_head(run_c, &after, failed);
                let result = if !missing.is_empty() {
                    "base-proof-repair-missing"
                } else if red {
                    "base-proof-repair-red-at-head"
                } else {
                    "base-proof-proceed"
                };
                assert_eq!(result, expect["result"], "{id}");
                if expect.get("missing").is_some() {
                    assert_eq!(missing, string_list(expect, "missing"), "{id}");
                }
                if let Some(expected) = expect.get("headRun") {
                    assert_eq!(head_run, *expected, "{id}");
                }
            }
            "practice" => {
                let input: repairs::PracticeInput =
                    serde_json::from_value(v["practice"].clone()).unwrap();
                let repair = repairs::practice_repair(&input);
                assert_eq!(repair.enforced, expect["enforced"], "{id}");
                match expect.get("hintContains").and_then(Value::as_str) {
                    Some(part) => assert!(
                        repair
                            .hint
                            .as_deref()
                            .is_some_and(|hint| hint.contains(part)),
                        "{id}: {:?}",
                        repair.hint
                    ),
                    None => assert!(repair.hint.is_none(), "{id}: {:?}", repair.hint),
                }
            }
            other => panic!("{id}: unknown step {other}"),
        }
    }
}

struct NoConfirm;
impl adlc_core::base_move::Confirm for NoConfirm {
    fn confirm(&mut self, _: &str) -> bool {
        panic!("a retroactive move refuses before it asks the owner")
    }
}

fn retroactive_run() -> (Repo, Engine, String) {
    let repo = Repo::new();
    std::fs::create_dir_all(repo.0.join(".adlc")).unwrap();
    repo.commit(
        ".adlc/config.json",
        r#"{"signing":{"mode":"unsigned"},"test":{"command":"git status --short"}}"#,
    );
    let _remote = repo.bare();
    git(
        &repo.0,
        &["push", "--quiet", "origin", "HEAD:refs/heads/main"],
    );
    git(&repo.0, &["fetch", "--quiet", "origin"]);
    git(&repo.0, &["remote", "set-head", "origin", "main"]);
    git(&repo.0, &["switch", "--quiet", "-c", "work"]);
    repo.commit("work.md", "Synthetic finished work\n");
    let engine = Engine::new(repo.0.clone(), signals_fixture());
    let started = engine.handle(&json!({"session":"refusal-test","op":"start"}));
    assert_eq!(started["ok"], true, "{started}");
    assert_eq!(started["step"], "plan", "{started}");
    let run = started["run"].as_str().unwrap().to_owned();
    (repo, engine, run)
}

#[test]
fn refusal_vectors_pass() {
    for v in vectors("refusal") {
        let id = v["id"].as_str().unwrap();
        if let Err(problem) =
            adlc_conformance::schema::check_vector("retroactive/refusal.jsonl", &v)
        {
            panic!("{id}: {problem}");
        }
        match v["case"].as_str().unwrap() {
            "move" => {
                let (repo, _engine, run) = retroactive_run();
                let reply = adlc_core::base_move::run(&repo.0, Some(&run), &mut NoConfirm)
                    .unwrap_or_else(|refusal| refusal.to_json());
                assert_eq!(
                    reply["refusal"]["code"], v["expect"]["code"],
                    "{id}: {reply}"
                );
                assert_eq!(
                    reply["refusal"]["next"], v["expect"]["next"],
                    "{id}: {reply}"
                );
            }
            other => panic!("{id}: unknown case {other}"),
        }
    }
}
