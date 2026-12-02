//! Contract 7.2, linked material: the core lists the links and asks the owner about each one that the planner
//! could not read. The core never fetches a link.
use adlc_conformance::core::{self, Serve};
use serde_json::{Value, json};
use std::time::Duration;
#[path = "../../adlc-evidence/tests/support/repo.rs"]
mod fixture;

const LINK: &str = "https://example.test/prototype/7";

fn ask(serve: &mut Serve, id: &mut u32, op: &str, mut extra: Value) -> Value {
    *id += 1;
    extra["id"] = json!(*id);
    extra["session"] = json!("owner");
    extra["op"] = json!(op);
    serve
        .ask(&extra.to_string(), Duration::from_secs(10))
        .unwrap()
}

#[test]
fn an_unreadable_link_reaches_the_owner_contract() {
    let Some(bin) = core::bin_or_skip("an_unreadable_link_reaches_the_owner_contract") else {
        return;
    };
    let repo = fixture::Repo::new();
    std::fs::create_dir_all(repo.0.join(".adlc")).unwrap();
    repo.commit(
        ".adlc/config.json",
        r#"{"signing":{"mode":"unsigned"},"test":{"command":"git status --short"}}"#,
    );
    let mut serve =
        Serve::start_with_env(&bin, &repo.0, &[("ADLC_NEXT_STEP_TABLE", "builtin")]).unwrap();
    let mut id = 0;
    let started = ask(
        &mut serve,
        &mut id,
        "start",
        json!({"request": format!("Export synthetic rows like the prototype at {LINK}")}),
    );
    let run = started["run"].as_str().unwrap().to_owned();
    let listed = repo.0.join(format!(".git/adlc-next/runs/{run}/links.txt"));
    let list = std::fs::read_to_string(&listed).unwrap();
    assert!(
        list.starts_with("# ") && list.contains("### Links"),
        "{list}"
    );
    assert!(list.ends_with(&format!("\n{LINK}\n")), "{list}");

    let mut ticket: Value = serde_json::from_str(include_str!(
        "../../adlc-ticket/tests/fixtures/tickets/good/basic.json"
    ))
    .unwrap();
    ticket["id"] = json!(run);
    ticket["decisions"] = json!([]);
    std::fs::create_dir_all(repo.0.join(format!(".adlc/changes/{run}"))).unwrap();
    repo.commit(
        &format!(".adlc/changes/{run}/ticket.json"),
        &ticket.to_string(),
    );
    let spec = include_str!("../../adlc-ticket/tests/fixtures/specs/listed.md").replacen(
        "## Appendix\n",
        &format!("## Appendix\n\n### Links\n- `{LINK}`: unreadable, it asks for a sign-in.\n\n"),
        1,
    );
    repo.commit(&format!(".adlc/changes/{run}/spec.md"), &spec);

    let asked = ask(&mut serve, &mut id, "done", json!({}));
    assert_eq!(asked["step"], "plan", "{asked}");
    assert_eq!(asked["waitingFor"], "owner", "{asked}");
    let question = &asked["questions"][0];
    let question_id = question["id"].as_str().unwrap().to_owned();
    assert!(question_id.starts_with("link-"), "{asked}");
    assert!(question["text"].as_str().unwrap().contains(LINK), "{asked}");
    assert_eq!(question["options"], json!(["retry", "continue"]));

    let answered = ask(
        &mut serve,
        &mut id,
        "answer",
        json!({"question": question_id, "text": "continue"}),
    );
    assert_eq!(answered["ok"], true, "{answered}");
    // The core updates the run fields in ticket.json; the agent commits them and calls done again.
    let dirty = ask(&mut serve, &mut id, "done", json!({}));
    assert_eq!(dirty["refusal"]["code"], "uncommitted-changes", "{dirty}");
    let change = format!(".adlc/changes/{run}");
    fixture::git(&repo.0, &["add", "--", &change]);
    fixture::git(
        &repo.0,
        &["commit", "--quiet", "--no-gpg-sign", "-m", "Plan files"],
    );
    let passed = ask(&mut serve, &mut id, "done", json!({}));
    assert_eq!(passed["step"], "questions", "{passed}");
    assert!(passed["questions"].is_null(), "{passed}");
}
