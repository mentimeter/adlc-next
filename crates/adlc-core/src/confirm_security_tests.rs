use super::*;
use crate::{engine::Engine, steps, testutil};

fn fixture() -> (Repo, String) {
    let top = testutil::temp_repo("confirmation-security");
    let engine = Engine::new(top.clone(), steps::stubs());
    let started = engine.handle(&json!({"op":"start","session":"owner","request":"Add a note"}));
    let run = started["run"]
        .as_str()
        .unwrap_or_else(|| panic!("{started}"))
        .to_owned();
    (crate::git::discover(&top).unwrap(), run)
}

fn setting(repo: &Repo) -> Value {
    let list = crate::settings::list(&repo.top).unwrap();
    let current = list["settings"]
        .as_array()
        .unwrap()
        .iter()
        .find(|s| s["key"] == "approval.express")
        .unwrap()["current"]
        .clone();
    json!({"kind":"setting","params":{"key":"approval.express","value":current},"reason":"Keep the setting"})
}

fn ask(repo: &Repo, value: Value) -> Value {
    request(repo, value.as_object().unwrap(), "owner").unwrap()
}

fn click(repo: &Repo, prompt: &Value, button: &str) -> Value {
    chat(
        repo,
        &json!({"session":"owner","tool":"openchamber_render","input":prompt["confirmPage"],"data":{"button":button}}),
    )
}

fn replace_after_consumption(repo: &Repo) {
    let repo = repo.clone();
    install_after_consume_hook(Box::new(move || {
        std::fs::remove_file(folder(&repo).unwrap().join(generation_name("owner"))).unwrap();
        let newer = ask(&repo, setting(&repo));
        assert_eq!(newer["ok"], true, "{newer}");
    }));
}

fn assert_superseded(reply: &Value) {
    assert_eq!(
        reply["refusal"]["code"], "confirmation-superseded",
        "{reply}"
    );
}

#[test]
fn security_setting_counter_reset_refuses_without_changing_the_setting() {
    let (repo, _) = fixture();
    let before = crate::settings::list(&repo.top).unwrap();
    let prompt = ask(&repo, setting(&repo));
    replace_after_consumption(&repo);
    assert_superseded(&click(&repo, &prompt, CHANGE));
    assert_eq!(crate::settings::list(&repo.top).unwrap(), before);
}

#[test]
fn security_archive_counter_reset_refuses_without_creating_folders() {
    let (repo, run) = fixture();
    let dir = state::run_dir(&repo.common_dir, &run);
    let mut st = state::load(&repo.common_dir, &run).unwrap();
    st.status = RunStatus::Stopped;
    state::save_atomic(&dir, &st).unwrap();
    let before = std::fs::read(dir.join("state.json")).unwrap();
    let prompt = ask(
        &repo,
        json!({"kind":"archive","params":{"run":run},"reason":"Archive"}),
    );
    replace_after_consumption(&repo);
    assert_superseded(&click(&repo, &prompt, ARCHIVE));
    assert_eq!(std::fs::read(dir.join("state.json")).unwrap(), before);
    assert!(!repo.common_dir.join("adlc-next/archive").exists());
}

fn prepare_review(repo: &Repo, run: &str) {
    let dir = state::run_dir(&repo.common_dir, run);
    let plan = repo.top.join(".adlc/changes").join(run);
    std::fs::create_dir_all(&plan).unwrap();
    let mut ticket: Value = serde_json::from_str(include_str!(
        "../../adlc-ticket/tests/fixtures/tickets/good/basic.json"
    ))
    .unwrap();
    ticket["id"] = json!(run);
    ticket["decisions"] = json!([]);
    std::fs::write(plan.join("ticket.json"), ticket.to_string()).unwrap();
    std::fs::write(
        plan.join("spec.md"),
        include_str!("../../adlc-ticket/tests/fixtures/specs/good.md"),
    )
    .unwrap();
    let digest = crate::planning::covered_plan(&repo.top, run)
        .unwrap()
        .hash();
    let mut st = state::load(&repo.common_dir, run).unwrap();
    st.open = 0;
    st.questions = vec![state::Question {
        id: format!("approval-{}", &digest[7..19]),
        text: "Approve?".into(),
        options: vec![],
        recommended: None,
        reason: None,
    }];
    state::save_atomic(&dir, &st).unwrap();
    std::fs::write(
        dir.join("step-table.json"),
        json!({"steps":["plan-approval"]}).to_string(),
    )
    .unwrap();
    std::fs::write(dir.join("plan-review.json"), json!({"schema":"adlc.plan-review/1","digest":digest,"commit":null,"number":null,"url":null,"reviewers":[],"state":"waiting","openedAt":null,"checkedAt":null}).to_string()).unwrap();
}

#[test]
fn security_team_review_counter_reset_refuses_without_writing_state() {
    let (repo, run) = fixture();
    prepare_review(&repo, &run);
    let dir = state::run_dir(&repo.common_dir, &run);
    let before = std::fs::read(dir.join("state.json")).unwrap();
    let prompt = ask(
        &repo,
        json!({"kind":"skip-team-review","params":{"run":run},"reason":"Skip"}),
    );
    replace_after_consumption(&repo);
    assert_superseded(&click(&repo, &prompt, SKIP_TEAM));
    assert_eq!(std::fs::read(dir.join("state.json")).unwrap(), before);
}

#[test]
fn security_deleted_counter_at_late_check_refuses() {
    let (repo, _) = fixture();
    let prompt = ask(&repo, setting(&repo));
    let dir = folder(&repo).unwrap();
    install_after_consume_hook(Box::new(move || {
        std::fs::remove_file(dir.join(generation_name("owner"))).unwrap()
    }));
    assert_eq!(click(&repo, &prompt, CHANGE)["ok"], false);
}

#[test]
fn security_missing_counter_recovers_existing_pending_generation() {
    let (repo, _) = fixture();
    ask(&repo, setting(&repo));
    let dir = folder(&repo).unwrap();
    let pending = dir.join(name("owner"));
    let before: Value = serde_json::from_slice(&std::fs::read(&pending).unwrap()).unwrap();
    std::fs::remove_file(dir.join(generation_name("owner"))).unwrap();
    ask(&repo, setting(&repo));
    let after: Value = serde_json::from_slice(&std::fs::read(pending).unwrap()).unwrap();
    assert_eq!(
        after["generation"].as_u64().unwrap(),
        before["generation"].as_u64().unwrap() + 1
    );
}

#[cfg(unix)]
#[test]
fn security_counter_link_is_refused() {
    use std::os::unix::fs::symlink;
    let (repo, _) = fixture();
    let dir = folder(&repo).unwrap();
    let outside = repo.top.join("counter");
    std::fs::write(&outside, "1").unwrap();
    symlink(&outside, dir.join(generation_name("owner"))).unwrap();
    assert!(read_generation(&dir, "owner").is_err());
}

#[cfg(unix)]
#[test]
fn security_pending_link_is_refused() {
    use std::os::unix::fs::symlink;
    let (repo, _) = fixture();
    let prompt = ask(&repo, setting(&repo));
    let pending = folder(&repo).unwrap().join(name("owner"));
    let outside = repo.top.join("pending");
    std::fs::copy(&pending, &outside).unwrap();
    std::fs::remove_file(&pending).unwrap();
    symlink(&outside, &pending).unwrap();
    let reply = click(&repo, &prompt, CHANGE);
    assert_eq!(reply["refusal"]["code"], "confirmation-io", "{reply}");
    assert!(
        std::fs::symlink_metadata(pending)
            .unwrap()
            .file_type()
            .is_symlink()
    );
}

#[cfg(unix)]
#[test]
fn security_counter_tmp_link_is_refused_without_truncation() {
    use std::os::unix::fs::symlink;
    let (repo, _) = fixture();
    let dir = folder(&repo).unwrap();
    let outside = repo.top.join("sentinel");
    std::fs::write(&outside, "unchanged").unwrap();
    symlink(
        &outside,
        dir.join(format!("{}.tmp", generation_name("owner"))),
    )
    .unwrap();
    let result = request(&repo, setting(&repo).as_object().unwrap(), "owner");
    assert!(result.is_err());
    assert_eq!(std::fs::read_to_string(outside).unwrap(), "unchanged");
}

#[test]
fn security_failed_temp_write_is_cleaned_and_request_can_retry() {
    let (repo, _) = fixture();
    let dir = folder(&repo).unwrap();
    let temporary = dir.join(format!("{}.tmp", generation_name("owner")));
    install_after_temp_create_hook(Box::new(|_| {
        Err(std::io::Error::other("synthetic write failure"))
    }));
    let result = request(&repo, setting(&repo).as_object().unwrap(), "owner");
    assert!(result.is_err());
    assert!(
        !temporary.exists(),
        "failed write left its temporary file behind"
    );
    assert_eq!(ask(&repo, setting(&repo))["ok"], true);
}

#[test]
fn security_preexisting_temp_file_is_refused_and_preserved() {
    let (repo, _) = fixture();
    let dir = folder(&repo).unwrap();
    let temporary = dir.join(format!("{}.tmp", generation_name("owner")));
    std::fs::write(&temporary, "unchanged").unwrap();
    let result = request(&repo, setting(&repo).as_object().unwrap(), "owner");
    assert!(result.is_err());
    assert_eq!(std::fs::read_to_string(temporary).unwrap(), "unchanged");
}

#[cfg(unix)]
#[test]
fn security_failed_temp_write_preserves_replaced_link() {
    use std::os::unix::fs::symlink;
    let (repo, _) = fixture();
    let dir = folder(&repo).unwrap();
    let temporary = dir.join(format!("{}.tmp", generation_name("owner")));
    let outside = repo.top.join("sentinel");
    std::fs::write(&outside, "unchanged").unwrap();
    let target = outside.clone();
    install_after_temp_create_hook(Box::new(move |path| {
        std::fs::remove_file(path).unwrap();
        symlink(&target, path).unwrap();
        Err(std::io::Error::other("synthetic write failure"))
    }));
    let result = request(&repo, setting(&repo).as_object().unwrap(), "owner");
    assert!(result.is_err());
    assert!(
        std::fs::symlink_metadata(temporary)
            .unwrap()
            .file_type()
            .is_symlink()
    );
    assert_eq!(std::fs::read_to_string(outside).unwrap(), "unchanged");
}

#[cfg(unix)]
#[test]
fn security_linked_adlc_parent_is_refused() {
    use std::os::unix::fs::symlink;
    let top = testutil::temp_repo("confirmation-parent-link");
    let repo = crate::git::discover(&top).unwrap();
    let outside = repo.top.join("outside");
    std::fs::create_dir(&outside).unwrap();
    symlink(&outside, repo.common_dir.join("adlc-next")).unwrap();
    assert!(folder(&repo).is_err());
    assert!(!outside.join("confirmations").exists());
}
