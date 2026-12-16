use crate::planning_hygiene_vectors;
use crate::support;

use serde_json::{Value, json};
use std::fs;
use support::model::{Call, Model};

#[test]
fn active_locked_approval_revision_allows_only_scoped_git_commands() {
    let case = planning_hygiene_vectors::case("planning/locked-approval.jsonl", "active-revision");
    assert_eq!(case.get("expect")["recovery"], "agent");
    let mut model = Model::builtin("plan-hygiene-locked-change");
    let started = model.one(Call::send_with("start", json!({"request":"Export rows"})));
    let run = started["run"].as_str().unwrap().to_owned();
    let run_folder = adlc_evidence::run_folder::name(&run, None);
    let folder = format!(".adlc/changes/{run_folder}");
    support::planning::write_plan(&model.repo, &run);
    support::planning::commit(&model.repo, &folder);
    assert_eq!(model.one(Call::send("done"))["step"], "questions");
    let approval = model.one(Call::send("done"));
    let state_dir = model.repo.join(format!(".git/adlc-next/runs/{run}"));
    adlc_packs::test_record::lock_ticket(
        &model.repo,
        &adlc_evidence::run_folder::name(&run, None),
        &state_dir,
    )
    .unwrap();
    let change = model.one(Call::send_with(
        "answer",
        json!({"question":approval["questions"][0]["id"],"text":"change"}),
    ));
    let dispatch = model.one(Call::send_with(
        "answer",
        json!({"question":change["questions"][0]["id"],"text":"Keep local caching out of scope."}),
    ));
    assert_eq!(dispatch["dispatch"]["role"], "planner", "{dispatch}");
    let spec = format!("{folder}/spec.md");
    for (command, expected, kind) in [
        (format!("git add -- {spec}"), "allow", "scoped"),
        (
            format!("git commit -m \"chore(plan): update plan files\" -- {spec}"),
            "allow",
            "scoped",
        ),
        (format!("git add -- {folder}"), "deny", "folder"),
        (
            format!("git commit -m \"chore(plan): update plan files\" -- {folder}"),
            "deny",
            "folder",
        ),
    ] {
        let guard = model.one(Call::send_with(
            "tool-before",
            json!({"tool":"bash","args":{"command":command,"workdir":model.repo}}),
        ));
        assert_eq!(guard["decision"], expected, "{command}: {guard}");
        assert_eq!(
            guard["decision"],
            case.get("expect")[kind],
            "{command}: {guard}"
        );
    }
    fs::write(
        model.repo.join(&spec),
        support::planning::SPEC.replace("Remote storage.", "Local caching."),
    )
    .unwrap();
    support::planning::commit(&model.repo, &spec);
    let revised = model.one(Call::send("done"));
    assert_eq!(revised["step"], "plan-approval", "{revised}");
    assert_eq!(revised["waitingFor"], "owner", "{revised}");
}

#[test]
fn locked_approval_dirty_spec_refusal_requires_owner_to_commit_only_spec() {
    let case = planning_hygiene_vectors::case("planning/locked-approval.jsonl", "signed-dirty");
    assert_eq!(case.get("expect")["recovery"], "owner-terminal");
    let mut model = Model::builtin("plan-hygiene-locked");
    let started = model.one(Call::send_with("start", json!({"request":"Export rows"})));
    let run = started["run"].as_str().unwrap().to_owned();
    let run_folder = adlc_evidence::run_folder::name(&run, None);
    let folder = format!(".adlc/changes/{run_folder}");
    support::planning::write_plan(&model.repo, &run);
    support::planning::commit(&model.repo, &folder);
    assert_eq!(model.one(Call::send("done"))["step"], "questions");
    let approval = model.one(Call::send("done"));
    assert_eq!(approval["step"], "plan-approval", "{approval}");
    let state_dir = model.repo.join(format!(".git/adlc-next/runs/{run}"));
    adlc_packs::test_record::lock_ticket(
        &model.repo,
        &adlc_evidence::run_folder::name(&run, None),
        &state_dir,
    )
    .unwrap();
    assert!(state_dir.join("ticket-lock.json").exists());
    struct Yes;
    impl adlc_core::approve::Confirm for Yes {
        fn confirm(&mut self, _: &str, _: &str) -> bool {
            true
        }
    }
    adlc_core::approve::approve(
        &adlc_core::git::discover(&model.repo).unwrap(),
        &run,
        &mut Yes,
    )
    .unwrap();
    let spec = format!("{folder}/spec.md");
    fs::write(
        model.repo.join(&spec),
        support::planning::SPEC.replace("Reuse the existing line writer.", "Write a TSV writer."),
    )
    .unwrap();
    let refusal = model.one(Call::send("done"));
    assert_eq!(
        refusal["refusal"]["code"], "uncommitted-changes",
        "{refusal}"
    );
    let next = refusal["refusal"]["next"].as_str().unwrap();
    assert!(next.contains(&format!("git add -- {spec}")), "{next}");
    assert!(
        next.contains(&format!(
            "git commit -m \"chore(plan): update plan files\" -- {spec}"
        )),
        "{next}"
    );
    assert!(next.contains("owner"), "{next}");
    for (command, kind) in [
        (format!("git add -- {spec}"), "scoped"),
        (
            format!("git commit -m \"chore(plan): update plan files\" -- {spec}"),
            "scoped",
        ),
        (format!("git add -- {folder}"), "folder"),
        (
            format!("git commit -m \"chore(plan): update plan files\" -- {folder}"),
            "folder",
        ),
    ] {
        let guard = model.one(Call::send_with(
            "tool-before",
            json!({"tool":"bash","args":{"command":command,"workdir":model.repo}}),
        ));
        assert_eq!(guard["decision"], "deny", "{guard}");
        assert_eq!(
            guard["decision"],
            case.get("expect")[kind],
            "{command}: {guard}"
        );
    }
    // The terminal is the owner's action, not an agent tool call.
    support::planning::commit(&model.repo, &spec);
    let reply: Value = model.one(Call::send("done"));
    assert_ne!(reply["step"], "plan-approval", "{reply}");
}
