use crate::support;

use std::{fs, path::Path};
use support::model::{Call, Model};

fn git(repo: &Path, args: &[&str]) {
    let output = adlc_conformance::test_env::git()
        .current_dir(repo)
        .args(args)
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "git {args:?}: {}",
        String::from_utf8_lossy(&output.stderr)
    );
}

#[test]
fn done_refuses_committed_untracked_and_ignored_extras_then_can_resume() {
    let mut model = Model::builtin("plan-hygiene-done");
    let started = model.one(Call::send_with(
        "start",
        serde_json::json!({"request":"Export rows"}),
    ));
    assert_eq!(started["step"], "plan", "{started}");
    let run = started["run"].as_str().unwrap();
    let run_folder = adlc_evidence::run_folder::name(&run, None);
    let folder = format!(".adlc/changes/{run_folder}");
    let dir = model.repo.join(&folder);
    support::planning::write_plan(&model.repo, run);
    fs::write(dir.join("questions.json"), "[]").unwrap();
    fs::write(dir.join("tracked.txt"), "tracked").unwrap();
    support::planning::commit(&model.repo, &folder);
    fs::write(model.repo.join(".git/info/exclude"), "ignored-dir/\n").unwrap();
    fs::create_dir_all(dir.join("ignored-dir/nested")).unwrap();
    fs::write(dir.join("ignored-dir/nested/ignored.txt"), "ignored").unwrap();
    fs::write(dir.join("untracked.txt"), "untracked").unwrap();
    let documents =
        ["ticket.json", "spec.md", "questions.json"].map(|name| fs::read(dir.join(name)).unwrap());

    // Probing the step does not run the DONE-only hygiene check.
    let next = model.one(Call::send("next"));
    assert_eq!(next["step"], "plan", "{next}");
    let reply = model.one(Call::send("done"));
    assert_eq!(reply["refusal"]["code"], "plan-extra-files", "{reply}");
    assert_eq!(reply["refusal"]["audience"], "agent", "{reply}");
    let message = reply["refusal"]["message"].as_str().unwrap();
    for name in [
        "ignored-dir/nested/ignored.txt",
        "tracked.txt",
        "untracked.txt",
    ] {
        assert!(message.contains(&format!("{folder}/{name}")), "{message}");
    }
    assert!(
        reply["refusal"]["next"]
            .as_str()
            .unwrap()
            .contains("call done")
    );
    for (name, contents) in ["ticket.json", "spec.md", "questions.json"]
        .iter()
        .zip(documents)
    {
        assert_eq!(fs::read(dir.join(name)).unwrap(), contents);
    }
    assert_eq!(
        fs::read_to_string(dir.join("tracked.txt")).unwrap(),
        "tracked"
    );
    assert_eq!(
        fs::read_to_string(dir.join("untracked.txt")).unwrap(),
        "untracked"
    );
    assert_eq!(
        fs::read_to_string(dir.join("ignored-dir/nested/ignored.txt")).unwrap(),
        "ignored"
    );

    git(&model.repo, &["rm", "--", &format!("{folder}/tracked.txt")]);
    git(&model.repo, &["commit", "-m", "Remove extra file"]);
    fs::remove_file(dir.join("untracked.txt")).unwrap();
    fs::remove_dir_all(dir.join("ignored-dir")).unwrap();
    let reply = model.one(Call::send("done"));
    assert_eq!(reply["ok"], true, "{reply}");
    assert_ne!(reply["step"], "plan", "{reply}");
}

#[test]
fn done_accepts_real_run_artifacts_and_separate_core_state() {
    let mut model = Model::builtin("plan-hygiene-real-artifacts");
    let started = model.one(Call::send_with(
        "start",
        serde_json::json!({"request":"Export rows"}),
    ));
    let run = started["run"].as_str().unwrap();
    let run_folder = adlc_evidence::run_folder::name(&run, None);
    let dir = model.repo.join(format!(".adlc/changes/{run_folder}"));
    support::planning::write_plan(&model.repo, run);
    for (name, text) in [
        ("questions.json", "[]"),
        ("mutation.json", "{}"),
        ("review-verdicts.json", "{}"),
        ("second-opinion-verdicts.json", "{}"),
        ("review-r1-tests.json", "{}"),
    ] {
        fs::write(dir.join(name), text).unwrap();
    }
    let folder = format!(".adlc/changes/{run_folder}");
    support::planning::commit(&model.repo, &folder);
    let state = model.repo.join(format!(".git/adlc-next/runs/{run}"));
    assert!(state.join("request.txt").exists());
    assert!(state.join("state.json").exists());
    let reply = model.one(Call::send("done"));
    assert_eq!(reply["ok"], true, "{reply}");
    assert_ne!(reply["step"], "plan", "{reply}");
    assert!(state.join("ticket-sealed.json").exists());
    assert!(dir.join("mutation.json").exists());
}
