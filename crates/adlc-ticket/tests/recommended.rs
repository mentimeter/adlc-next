use adlc_ticket::{plan, program::Lookup};
use serde_json::{Value, json};
use std::sync::atomic::{AtomicUsize, Ordering};

fn check(question: Value) -> Result<plan::Progress, plan::CheckError> {
    static NEXT: AtomicUsize = AtomicUsize::new(0);
    let top = std::path::PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join(format!(
        "recommended-{}-{}",
        std::process::id(),
        NEXT.fetch_add(1, Ordering::Relaxed)
    ));
    let run = "T-01M9ZK3V7Q4X8N2B6D0R5WJ1YH";
    let change = top.join(format!(".adlc/changes/{run}"));
    let state = top.join("state");
    std::fs::create_dir_all(&change).unwrap();
    std::fs::create_dir_all(&state).unwrap();
    let mut ticket: Value =
        serde_json::from_str(include_str!("fixtures/tickets/good/basic.json")).unwrap();
    ticket["decisions"] = json!([]);
    std::fs::write(change.join("ticket.json"), ticket.to_string()).unwrap();
    std::fs::write(
        change.join("spec.md"),
        include_str!("fixtures/specs/listed.md"),
    )
    .unwrap();
    std::fs::write(change.join("questions.json"), json!([question]).to_string()).unwrap();
    plan::check_step(
        &top,
        run,
        &state,
        &[],
        &Lookup::from_env(&top),
        plan::Stage::Questions,
        &mut |_| Ok(None),
    )
}

fn question() -> Value {
    json!({"id":"D1","text":"Which format?","options":["CSV","TSV"],"recommended":"CSV","reason":"Keeps rows portable."})
}

fn refused(value: Value, expected: &str) {
    let Err(plan::CheckError::Problems(problems)) = check(value) else {
        panic!("expected question refusal");
    };
    assert!(
        problems
            .iter()
            .any(|p| p.message.contains("D1") && p.message.contains(expected)),
        "{problems:?}"
    );
    assert!(
        problems
            .iter()
            .all(|p| p.next.contains("D1") && p.next.contains("recommended"))
    );
}

#[test]
fn question_without_recommended_is_refused() {
    let mut q = question();
    q.as_object_mut().unwrap().remove("recommended");
    refused(q, "recommended is missing");
}

#[test]
fn recommended_must_match_exactly_one_option() {
    for (options, recommended, reason) in [
        (
            json!(["CSV", "TSV"]),
            "csv",
            "recommended must match exactly one option, byte for byte.",
        ),
        (
            json!(["CSV", "CSV"]),
            "CSV",
            "recommended must match exactly one option, byte for byte.",
        ),
        (json!(["CSV", "TSV", "TSV"]), "CSV", "options repeat."),
    ] {
        let mut q = question();
        q["options"] = options;
        q["recommended"] = json!(recommended);
        refused(q, reason);
    }
    assert!(matches!(check(question()), Ok(plan::Progress::Ask(_))));
}

#[test]
fn two_recommended_options_are_refused() {
    let mut q = question();
    q["recommended"] = json!(["CSV", "TSV"]);
    refused(q, "more than one");
}

#[test]
fn free_text_question_needs_a_recommended_answer() {
    let mut q = question();
    q["options"] = json!([]);
    assert!(matches!(check(q.clone()), Ok(plan::Progress::Ask(_))));
    q["recommended"] = json!("");
    refused(q, "non-empty string");
}

#[test]
fn reason_is_one_non_empty_line() {
    for reason in ["", " ", "first\nsecond", "first\rsecond"] {
        let mut q = question();
        q["reason"] = json!(reason);
        refused(q, "reason");
    }
}
