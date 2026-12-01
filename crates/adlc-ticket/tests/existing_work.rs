use adlc_ticket::{schema, set_run_fields};
use serde_json::{Value, json};

fn record() -> Value {
    json!({"base":"a".repeat(40),"baseRef":"refs/remotes/origin/HEAD","head":"b".repeat(40),"patchId":"c".repeat(40),"commitCount":1,"commits":[{"sha":"b".repeat(40),"subject":"Export invoice rows"}],"owner":{"kind":"pr-approvers","head":"b".repeat(40),"readAt":"2026-11-16T10:00:00Z","pullRequest":{"number":12,"url":"https://github.com/example/project/pull/12","headSha":"b".repeat(40),"draft":false},"approvers":[{"login":"reviewer-one","reviewId":101,"commit":"b".repeat(40)}],"approverCount":1,"staleApprovers":[],"staleApproverCount":0,"changesRequested":[],"changesRequestedCount":0},"intent":{"source":"pull-request"}})
}
fn ticket() -> Value {
    let mut value: Value =
        serde_json::from_str(include_str!("fixtures/tickets/good/basic.json")).unwrap();
    value["existingWork"] = record();
    value["request"]["source"]["kind"] = json!("existing-work");
    value["signals"] = json!([{"id":"existing-work","from":"branch","reason":"Commits ahead"}]);
    value
}
#[test]
fn existing_work_ticket_is_optional_and_validated() {
    let valid = ticket();
    assert!(
        schema::ticket().validate(&valid).is_empty(),
        "{:?}",
        schema::ticket().validate(&valid)
    );
    let mut runner = valid.clone();
    runner["existingWork"]["owner"]["kind"] = json!("runner");
    runner["existingWork"]["owner"]["reason"] = json!("no-approval-of-head");
    runner["existingWork"]["owner"]
        .as_object_mut()
        .unwrap()
        .remove("approvers");
    runner["existingWork"]["intent"] = json!({"source":"answer","decision":"D1"});
    assert!(schema::ticket().validate(&runner).is_empty());
    for (pointer, bad) in [
        (
            "/existingWork/commits",
            json!(vec![json!({"sha":"b".repeat(40),"subject":"Export"}); 51]),
        ),
        ("/existingWork/commits/0/subject", json!("x".repeat(121))),
        (
            "/existingWork/owner/approvers",
            json!(vec![
                json!({"login":"reader","reviewId":1,"commit":"b".repeat(40)});
                21
            ]),
        ),
        ("/existingWork/owner/approvers/0/login", json!("bad/login")),
        ("/existingWork/owner/reason", json!("no-token")),
        ("/existingWork/intent/source", json!("unknown")),
        ("/existingWork/intent/decision", json!("D1")),
        ("/existingWork/base", json!("not-a-commit")),
        ("/existingWork/commitCount", json!(-1)),
    ] {
        let mut value = valid.clone();
        // Insert optional fields too, so the conditional rules are exercised.
        let (parent, key) = pointer.rsplit_once('/').unwrap();
        value.pointer_mut(parent).unwrap()[key] = bad;
        assert!(
            !schema::ticket().validate(&value).is_empty(),
            "{pointer}: {value}"
        );
    }
    runner["existingWork"]["owner"]
        .as_object_mut()
        .unwrap()
        .remove("reason");
    assert!(!schema::ticket().validate(&runner).is_empty());
}

#[test]
fn planner_cannot_add_change_or_remove_existing_work() {
    for existing in [None, Some(record())] {
        for draft in [None, Some(record()), Some(json!({"forged":true}))] {
            let dir = std::path::PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join(format!(
                "existing-work-{}-{}-{}",
                std::process::id(),
                existing.is_some(),
                draft
                    .as_ref()
                    .map_or(0, |v| if v.get("forged").is_some() { 2 } else { 1 })
            ));
            std::fs::create_dir_all(&dir).unwrap();
            let path = dir.join("ticket.json");
            let mut baseline = ticket();
            baseline.as_object_mut().unwrap().remove("existingWork");
            if let Some(record) = &existing {
                baseline["existingWork"] = record.clone();
            }
            let mut value = baseline.clone();
            value.as_object_mut().unwrap().remove("existingWork");
            if let Some(record) = draft {
                value["existingWork"] = record;
            }
            std::fs::write(&path, value.to_string()).unwrap();
            let steps = baseline["steps"]
                .as_array()
                .unwrap()
                .iter()
                .map(|s| s.as_str().unwrap().to_string())
                .collect::<Vec<_>>();
            let written = set_run_fields(
                &path,
                &baseline["signals"],
                &steps,
                "standard",
                true,
                Some(&baseline),
                None,
            )
            .unwrap()
            .unwrap();
            let actual: Value = serde_json::from_slice(written.bytes()).unwrap();
            assert_eq!(actual.get("existingWork"), existing.as_ref());
            assert_eq!(
                written.run_fields().unwrap().get("existingWork"),
                existing.as_ref()
            );
        }
    }
}

fn approval_request(value: &Value) -> (String, String) {
    use adlc_ticket::{plan, program};
    use std::sync::atomic::{AtomicUsize, Ordering};
    static NEXT: AtomicUsize = AtomicUsize::new(0);
    let top = std::path::PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join(format!(
        "existing-approval-{}-{}",
        std::process::id(),
        NEXT.fetch_add(1, Ordering::Relaxed)
    ));
    let run = value["id"].as_str().unwrap();
    let change = top.join(".adlc/changes").join(run);
    std::fs::create_dir_all(&change).unwrap();
    std::fs::create_dir_all(top.join("state")).unwrap();
    let mut value = value.clone();
    value["decisions"] = json!([]);
    std::fs::write(change.join("ticket.json"), value.to_string()).unwrap();
    std::fs::write(
        change.join("spec.md"),
        include_str!("fixtures/specs/listed.md").replace("\n---", "\n## Known gaps\nNone.\n\n---"),
    )
    .unwrap();
    match plan::check_step(
        &top,
        run,
        &top.join("state"),
        &[],
        &program::Lookup::from_env(&top),
        plan::Stage::Approval,
        &mut |_| Ok(None),
    ) {
        Ok(plan::Progress::Ask(mut questions)) => {
            let q = questions.remove(0);
            (q.id, q.text)
        }
        _ => panic!("expected approval request"),
    }
}

#[test]
fn approval_covers_base_head_patch_id_owner_and_intent_source() {
    let value = ticket();
    let (before, text) = approval_request(&value);
    for (path, replacement) in [
        ("/existingWork/base", json!("d".repeat(40))),
        ("/existingWork/head", json!("d".repeat(40))),
        ("/existingWork/patchId", json!("d".repeat(40))),
        (
            "/existingWork/owner/approvers/0/login",
            json!("another-reader"),
        ),
        ("/existingWork/intent/source", json!("commits")),
    ] {
        let mut changed = value.clone();
        *changed.pointer_mut(path).unwrap() = replacement;
        assert_ne!(before, approval_request(&changed).0, "{path}");
    }
    let mut runner = value.clone();
    runner["existingWork"]["owner"]["kind"] = json!("runner");
    runner["existingWork"]["owner"]["reason"] = json!("no-token");
    runner["existingWork"]["owner"]
        .as_object_mut()
        .unwrap()
        .remove("approvers");
    assert_ne!(before, approval_request(&runner).0);
    for line in [
        "Base: aaaaaaaaaaaa",
        "Head: bbbbbbbbbbbb",
        "Commits: 1",
        "Owner: approved on GitHub by",
        "reviewer-one",
        "Intent: from the pull request description",
    ] {
        assert!(text.contains(line), "{line}: {text}");
    }
    let mut pair = value.clone();
    pair["existingWork"]["owner"]["approvers"]
        .as_array_mut()
        .unwrap()
        .push(json!({"login":"another-reader","reviewId":102,"commit":"b".repeat(40)}));
    pair["existingWork"]["owner"]["approverCount"] = json!(2);
    let sorted = approval_request(&pair).0;
    pair["existingWork"]["owner"]["approvers"]
        .as_array_mut()
        .unwrap()
        .reverse();
    assert_eq!(sorted, approval_request(&pair).0);
}

#[test]
fn approval_binds_existing_work_displayed_fields() {
    let value = ticket();
    let before = approval_request(&value).0;
    for (path, replacement) in [
        ("/existingWork/commitCount", json!(2)),
        ("/existingWork/owner/pullRequest/number", json!(13)),
    ] {
        let mut changed = value.clone();
        *changed.pointer_mut(path).unwrap() = replacement;
        assert_ne!(before, approval_request(&changed).0, "{path}");
    }
    let mut runner = value;
    runner["existingWork"]["owner"]["kind"] = json!("runner");
    runner["existingWork"]["owner"]["reason"] = json!("no-token");
    runner["existingWork"]["owner"]
        .as_object_mut()
        .unwrap()
        .remove("approvers");
    let before = approval_request(&runner).0;
    runner["existingWork"]["owner"]["reason"] = json!("host-error");
    assert_ne!(before, approval_request(&runner).0);
}

#[test]
fn request_intent_is_valid_and_covered_by_approval() {
    let mut value = ticket();
    value["existingWork"]["intent"] = json!({"source":"request"});
    assert!(schema::ticket().validate(&value).is_empty());
    let (request, text) = approval_request(&value);
    assert!(text.contains("Intent: from your request."), "{text}");
    for source in ["pull-request", "commits", "answer"] {
        value["existingWork"]["intent"] = json!({"source":source});
        if source == "answer" {
            value["existingWork"]["intent"]["decision"] = json!("D1");
        }
        assert_ne!(request, approval_request(&value).0);
    }
    value["existingWork"]["intent"] = json!({"source":"request","decision":"D1"});
    assert!(!schema::ticket().validate(&value).is_empty());
}
