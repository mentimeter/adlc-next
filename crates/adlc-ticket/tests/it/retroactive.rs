use adlc_ticket::{schema, set_run_fields};
use serde_json::{Value, json};

fn record() -> Value {
    json!({"base":"a".repeat(40),"baseRef":"refs/remotes/origin/HEAD","head":"b".repeat(40),"patchId":"c".repeat(40),"commitCount":1,"commits":[{"sha":"b".repeat(40),"subject":"Export invoice rows"}],"owner":{"kind":"pr-approvers","head":"b".repeat(40),"readAt":"2026-11-16T10:00:00Z","pullRequest":{"number":12,"url":"https://github.com/example/project/pull/12","headSha":"b".repeat(40),"draft":false},"approvers":[{"login":"reviewer-one","reviewId":101,"commit":"b".repeat(40)}],"approverCount":1,"staleApprovers":[],"staleApproverCount":0,"changesRequested":[],"changesRequestedCount":0},"intent":{"source":"pull-request"}})
}
fn ticket() -> Value {
    let mut value: Value =
        serde_json::from_str(include_str!("../fixtures/tickets/good/basic.json")).unwrap();
    value["retroactive"] = record();
    value["request"]["source"]["kind"] = json!("retroactive");
    value["signals"] = json!([{"id":"retroactive","from":"branch","reason":"Commits ahead"}]);
    value
}
#[test]
fn retroactive_ticket_is_optional_and_validated() {
    let valid = ticket();
    assert!(
        schema::ticket().validate(&valid).is_empty(),
        "{:?}",
        schema::ticket().validate(&valid)
    );
    let mut runner = valid.clone();
    runner["retroactive"]["owner"]["kind"] = json!("runner");
    runner["retroactive"]["owner"]["reason"] = json!("no-approval-of-head");
    runner["retroactive"]["owner"]
        .as_object_mut()
        .unwrap()
        .remove("approvers");
    runner["retroactive"]["intent"] = json!({"source":"answer","decision":"D1"});
    assert!(schema::ticket().validate(&runner).is_empty());
    for (pointer, bad) in [
        (
            "/retroactive/commits",
            json!(vec![json!({"sha":"b".repeat(40),"subject":"Export"}); 51]),
        ),
        ("/retroactive/commits/0/subject", json!("x".repeat(121))),
        (
            "/retroactive/owner/approvers",
            json!(vec![
                json!({"login":"reader","reviewId":1,"commit":"b".repeat(40)});
                21
            ]),
        ),
        ("/retroactive/owner/approvers/0/login", json!("bad/login")),
        ("/retroactive/owner/reason", json!("no-token")),
        ("/retroactive/intent/source", json!("unknown")),
        ("/retroactive/intent/decision", json!("D1")),
        ("/retroactive/base", json!("not-a-commit")),
        ("/retroactive/commitCount", json!(-1)),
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
    runner["retroactive"]["owner"]
        .as_object_mut()
        .unwrap()
        .remove("reason");
    assert!(!schema::ticket().validate(&runner).is_empty());
}

#[test]
fn planner_cannot_add_change_or_remove_retroactive() {
    for existing in [None, Some(record())] {
        for draft in [None, Some(record()), Some(json!({"forged":true}))] {
            let dir = adlc_conformance::target_scratch!("retroactive");
            let path = dir.join("ticket.json");
            let mut baseline = ticket();
            baseline.as_object_mut().unwrap().remove("retroactive");
            if let Some(record) = &existing {
                baseline["retroactive"] = record.clone();
            }
            let mut value = baseline.clone();
            value.as_object_mut().unwrap().remove("retroactive");
            if let Some(record) = draft {
                value["retroactive"] = record;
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
                "full",
                true,
                Some(&baseline),
                None,
            )
            .unwrap()
            .unwrap();
            let actual: Value = serde_json::from_slice(written.bytes()).unwrap();
            assert_eq!(actual.get("retroactive"), existing.as_ref());
            assert_eq!(
                written.run_fields().unwrap().get("retroactive"),
                existing.as_ref()
            );
        }
    }
}

fn approval_request(value: &Value) -> (String, String) {
    use adlc_ticket::{plan, program};
    let top = adlc_conformance::target_scratch!("existing-approval");
    let run = value["id"].as_str().unwrap();
    let change = top.join(".adlc/changes").join(run);
    std::fs::create_dir_all(&change).unwrap();
    std::fs::create_dir_all(top.join("state")).unwrap();
    let mut value = value.clone();
    value["decisions"] = json!([]);
    std::fs::write(change.join("ticket.json"), value.to_string()).unwrap();
    std::fs::write(
        change.join("spec.md"),
        include_str!("../fixtures/specs/listed.md").replace(
            "\n---",
            "\n## Known gaps\nNone.\n\n## Quality repairs\nNone.\n\n---",
        ),
    )
    .unwrap();
    match plan::check_step(
        &top,
        (run, run),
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
        ("/retroactive/base", json!("d".repeat(40))),
        ("/retroactive/head", json!("d".repeat(40))),
        ("/retroactive/patchId", json!("d".repeat(40))),
        (
            "/retroactive/owner/approvers/0/login",
            json!("another-reader"),
        ),
        ("/retroactive/intent/source", json!("commits")),
    ] {
        let mut changed = value.clone();
        *changed.pointer_mut(path).unwrap() = replacement;
        assert_ne!(before, approval_request(&changed).0, "{path}");
    }
    let mut runner = value.clone();
    runner["retroactive"]["owner"]["kind"] = json!("runner");
    runner["retroactive"]["owner"]["reason"] = json!("no-token");
    runner["retroactive"]["owner"]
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
    pair["retroactive"]["owner"]["approvers"]
        .as_array_mut()
        .unwrap()
        .push(json!({"login":"another-reader","reviewId":102,"commit":"b".repeat(40)}));
    pair["retroactive"]["owner"]["approverCount"] = json!(2);
    let sorted = approval_request(&pair).0;
    pair["retroactive"]["owner"]["approvers"]
        .as_array_mut()
        .unwrap()
        .reverse();
    assert_eq!(sorted, approval_request(&pair).0);
}

#[test]
fn request_intent_is_valid_and_covered_by_approval() {
    let mut value = ticket();
    value["retroactive"]["intent"] = json!({"source":"request"});
    assert!(schema::ticket().validate(&value).is_empty());
    let (request, text) = approval_request(&value);
    assert!(text.contains("Intent: from your request."), "{text}");
    for source in ["pull-request", "commits", "answer"] {
        value["retroactive"]["intent"] = json!({"source":source});
        if source == "answer" {
            value["retroactive"]["intent"]["decision"] = json!("D1");
        }
        assert_ne!(request, approval_request(&value).0);
    }
    value["retroactive"]["intent"] = json!({"source":"request","decision":"D1"});
    assert!(!schema::ticket().validate(&value).is_empty());
}
