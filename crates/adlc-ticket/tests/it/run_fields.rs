use adlc_conformance::fixture::Scratch;
use serde_json::{Value, json};
use std::path::PathBuf;

/// A ticket file in a new folder. Keep the folder alive until the test ends.
fn ticket() -> (Scratch, PathBuf) {
    let dir = adlc_conformance::target_scratch!("run-fields");
    let path = dir.join("ticket.json");
    let mut value: Value =
        serde_json::from_str(include_str!("../fixtures/tickets/good/basic.json")).unwrap();
    value["steps"] = json!(["plan", "test-first", "build", "static-checks", "mutation"]);
    std::fs::write(&path, value.to_string()).unwrap();
    (dir, path)
}
fn strings(value: &Value) -> Vec<String> {
    value
        .as_array()
        .unwrap()
        .iter()
        .map(|v| v.as_str().unwrap().into())
        .collect()
}

#[test]
fn duplicate_keys_are_refused_without_rewriting() {
    for (key, prefix) in [
        ("signals", r#""signals":[],"#),
        (
            "required",
            r#""extra":[{"required":false,"required":true}],"#,
        ),
        ("signals", r#""sig\u006eals":[],"#),
    ] {
        let (_dir, path) = ticket();
        let value: Value = serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
        let steps = strings(&value["steps"]);
        adlc_ticket::set_run_fields(
            &path,
            &value["signals"],
            &steps,
            "standard",
            true,
            None,
            None,
        )
        .unwrap();
        let canonical = std::fs::read_to_string(&path).unwrap();
        let bytes = format!("{{{prefix}{}", &canonical[1..]).into_bytes();
        std::fs::write(&path, &bytes).unwrap();
        let error = adlc_ticket::set_run_fields(
            &path,
            &value["signals"],
            &steps,
            "standard",
            true,
            None,
            None,
        )
        .unwrap_err();
        assert!(
            error.to_string().contains(&format!(
                "Remove the duplicate `{key}` key from ticket.json, then call done."
            )),
            "{error}"
        );
        assert_eq!(std::fs::read(&path).unwrap(), bytes);
        assert!(!path.with_extension("json.tmp").exists());
    }
}

#[test]
fn equal_run_fields_in_other_formatting_are_not_rewritten() {
    let (_dir, path) = ticket();
    let value: Value = serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
    let steps = strings(&value["steps"]);
    adlc_ticket::set_run_fields(
        &path,
        &value["signals"],
        &steps,
        "standard",
        true,
        None,
        None,
    )
    .unwrap();
    let value: Value = serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
    let mut entries: Vec<_> = value.as_object().unwrap().iter().collect();
    entries.reverse();
    let bytes = format!(
        "{{{}}}",
        entries
            .iter()
            .map(|(key, value)| format!("{}:{value}", json!(key)))
            .collect::<Vec<_>>()
            .join(",")
    )
    .into_bytes();
    std::fs::write(&path, &bytes).unwrap();
    let written = adlc_ticket::set_run_fields(
        &path,
        &value["signals"],
        &steps,
        "standard",
        true,
        Some(&value),
        None,
    )
    .unwrap()
    .unwrap();
    assert_eq!(std::fs::read(&path).unwrap(), bytes);
    assert_eq!(written.bytes(), bytes);
    assert_eq!(written.previous_sha256(), written.sha256());
    assert_eq!(written.run_fields().unwrap()["signals"], value["signals"]);
    assert!(!path.with_extension("json.tmp").exists());
}

#[test]
fn one_differing_field_rewrites() {
    let (_dir, path) = ticket();
    let mut value: Value = serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
    let steps = strings(&value["steps"]);
    adlc_ticket::set_run_fields(
        &path,
        &value["signals"],
        &steps,
        "standard",
        true,
        None,
        None,
    )
    .unwrap();
    value = serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
    value["tests"]["skipReason"] = json!("A different reason");
    let before = value.to_string().into_bytes();
    std::fs::write(&path, &before).unwrap();
    let written = adlc_ticket::set_run_fields(
        &path,
        &value["signals"],
        &steps,
        "standard",
        true,
        Some(&value),
        None,
    )
    .unwrap()
    .unwrap();
    assert_ne!(written.previous_sha256(), written.sha256());
    assert_ne!(std::fs::read(&path).unwrap(), before);
    value["tests"]["skipReason"] = Value::Null;
    assert_eq!(
        serde_json::from_slice::<Value>(written.bytes()).unwrap(),
        value
    );
}
fn core_baseline(path: &std::path::Path) -> Value {
    let value: Value = serde_json::from_slice(&std::fs::read(path).unwrap()).unwrap();
    let state = path.parent().unwrap().join("core-run-fields.json");
    std::fs::write(
        &state,
        json!({"signals":value["signals"],"steps":value["steps"],"tests":value["tests"]})
            .to_string(),
    )
    .unwrap();
    serde_json::from_slice(&std::fs::read(state).unwrap()).unwrap()
}

#[test]
fn core_rewrite_cannot_drop_scheduled_mutation() {
    let (_dir, path) = ticket();
    let core = core_baseline(&path);
    let mut value: Value = serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
    let steps = ["plan", "test-first", "build", "static-checks"].map(String::from);
    value["steps"] = json!(steps);
    std::fs::write(&path, value.to_string()).unwrap();
    let before = std::fs::read(&path).unwrap();
    assert!(
        core["steps"]
            .as_array()
            .unwrap()
            .contains(&json!("mutation"))
    );
    let error = adlc_ticket::set_run_fields(
        &path,
        &core["signals"],
        &steps,
        "standard",
        true,
        Some(&core),
        None,
    )
    .unwrap_err();
    assert!(
        error.to_string().contains("mutation") && error.to_string().contains("Restore"),
        "{error}"
    );
    assert_eq!(std::fs::read(path).unwrap(), before);
}

#[test]
fn core_rewrite_cannot_drop_a_signal_or_disable_required_tests() {
    for drop_signal in [true, false] {
        let (_dir, path) = ticket();
        let core = core_baseline(&path);
        let mut value: Value = serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
        if drop_signal {
            value["signals"] = json!([]);
        } else {
            value["tests"]["required"] = json!(false);
        }
        std::fs::write(&path, value.to_string()).unwrap();
        let before = std::fs::read(&path).unwrap();
        let signals = if drop_signal {
            json!([])
        } else {
            core["signals"].clone()
        };
        let error = adlc_ticket::set_run_fields(
            &path,
            &signals,
            &strings(&core["steps"]),
            "standard",
            drop_signal,
            Some(&core),
            None,
        )
        .unwrap_err();
        let expected = if drop_signal {
            "behavior-change"
        } else {
            "tests.required"
        };
        assert!(
            error.to_string().contains(expected) && error.to_string().contains("Restore"),
            "{error}"
        );
        assert_eq!(std::fs::read(path).unwrap(), before);
    }
}

#[test]
fn core_rewrite_cannot_drop_a_repeated_scheduled_build() {
    let (_dir, path) = ticket();
    let mut value: Value = serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
    value["steps"] = json!([
        "plan",
        "build",
        "plan-approval",
        "build",
        "static-checks",
        "mutation"
    ]);
    std::fs::write(&path, value.to_string()).unwrap();
    let core = core_baseline(&path);
    value["steps"] = json!([
        "plan",
        "plan-approval",
        "build",
        "static-checks",
        "mutation"
    ]);
    std::fs::write(&path, value.to_string()).unwrap();
    let before = std::fs::read(&path).unwrap();
    let error = adlc_ticket::set_run_fields(
        &path,
        &core["signals"],
        &[
            "plan",
            "plan-approval",
            "build",
            "static-checks",
            "mutation",
        ]
        .map(String::from),
        "deep",
        true,
        Some(&core),
        None,
    )
    .unwrap_err();
    assert!(error.to_string().contains("build"), "{error}");
    assert_eq!(std::fs::read(path).unwrap(), before);
}

#[test]
fn core_rewrite_can_add_requirements_and_preserves_planning_prose() {
    let (_dir, path) = ticket();
    let mut value: Value = serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
    value["signals"] = json!([]);
    value["steps"] = json!(["plan"]);
    value["tests"] = json!({"required":false,"skipReason":"No behavior signal yet"});
    std::fs::write(&path, value.to_string()).unwrap();
    let signals = json!([{"id":"behavior-change","from":"diff","reason":"Changed result"}]);
    let steps = ["plan", "test-first", "build", "static-checks", "mutation"].map(String::from);
    adlc_ticket::set_run_fields(&path, &signals, &steps, "standard", true, None, None).unwrap();
    let after: Value = serde_json::from_slice(&std::fs::read(path).unwrap()).unwrap();
    assert_eq!(after["signals"], signals);
    assert_eq!(after["steps"], json!(steps));
    assert_eq!(after["tests"]["required"], true);
    for field in ["title", "request", "scope", "decisions", "links"] {
        assert_eq!(after[field], value[field]);
    }
}

#[test]
fn core_rewrite_refuses_bytes_that_differ_from_the_expected_digest() {
    use sha2::{Digest, Sha256};
    let (_dir, path) = ticket();
    let before = std::fs::read(&path).unwrap();
    let expected = adlc_evidence::lower_hex(&Sha256::digest(&before));
    // A malformed edit must be refused before even trying to parse it.
    let edit = b"unsealed edit";
    std::fs::write(&path, edit).unwrap();
    let error = adlc_ticket::set_run_fields(
        &path,
        &json!([]),
        &[],
        "small",
        false,
        None,
        Some(&expected),
    )
    .unwrap_err();
    let changed = error
        .get_ref()
        .unwrap()
        .downcast_ref::<adlc_ticket::Changed>()
        .unwrap();
    assert_eq!(changed.expected, expected);
    assert_eq!(
        changed.actual,
        adlc_evidence::lower_hex(&Sha256::digest(edit))
    );
    assert_eq!(std::fs::read(path).unwrap(), edit);
}

#[test]
fn core_rewrite_does_not_treat_a_deleted_sealed_ticket_as_a_first_write() {
    use sha2::{Digest, Sha256};
    let (_dir, path) = ticket();
    let expected = adlc_evidence::lower_hex(&Sha256::digest(std::fs::read(&path).unwrap()));
    std::fs::remove_file(&path).unwrap();
    let error = adlc_ticket::set_run_fields(
        &path,
        &json!([]),
        &[],
        "small",
        false,
        None,
        Some(&expected),
    )
    .unwrap_err();
    assert_eq!(error.kind(), std::io::ErrorKind::NotFound);
    assert!(!path.exists());
    assert!(
        adlc_ticket::set_run_fields(&path, &json!([]), &[], "small", false, None, None)
            .unwrap()
            .is_none()
    );
}

#[test]
fn record_answer_refuses_an_edit_after_the_check() {
    use sha2::{Digest, Sha256};
    let (_dir, path) = ticket();
    let expected = adlc_evidence::lower_hex(&Sha256::digest(std::fs::read(&path).unwrap()));
    let edit = b"unsealed answer edit";
    std::fs::write(&path, edit).unwrap();
    let error = adlc_ticket::ticket::record_answer(
        &path,
        "D2",
        "Keep the boundary?",
        "Yes",
        Some(&expected),
    )
    .unwrap_err();
    let changed = error
        .get_ref()
        .unwrap()
        .downcast_ref::<adlc_ticket::Changed>()
        .unwrap();
    assert_eq!(changed.expected, expected);
    assert_eq!(
        changed.actual,
        adlc_evidence::lower_hex(&Sha256::digest(edit))
    );
    assert_eq!(std::fs::read(path).unwrap(), edit);
}

#[test]
fn answer_sync_uses_the_before_hooks_digest_and_keeps_the_typed_refusal() {
    use adlc_ticket::plan::{CheckError, Stage, TicketWrite};
    use sha2::{Digest, Sha256};
    let (_dir, original) = ticket();
    let top = original.parent().unwrap();
    let run = "T-00000000000000000000000000";
    let change = top.join(format!(".adlc/changes/{run}"));
    let state = top.join("state");
    std::fs::create_dir_all(&change).unwrap();
    std::fs::create_dir_all(&state).unwrap();
    let path = change.join("ticket.json");
    let mut value: Value = serde_json::from_slice(&std::fs::read(&original).unwrap()).unwrap();
    value["id"] = json!(run);
    value["decisions"] = json!([]);
    std::fs::write(&path, value.to_string()).unwrap();
    std::fs::write(
        change.join("spec.md"),
        include_str!("../fixtures/specs/listed.md"),
    )
    .unwrap();
    std::fs::write(
        change.join("questions.json"),
        json!([{"id":"D1","text":"Keep the plan?","options":[],"recommended":"yes","reason":"Meets the request."}]).to_string(),
    )
    .unwrap();
    let expected = adlc_evidence::lower_hex(&Sha256::digest(std::fs::read(&path).unwrap()));
    let edit = b"unsealed edit after the before hook";
    let error = adlc_ticket::plan::check_step(
        top,
        run,
        &state,
        &[("D1", "Yes")],
        &adlc_ticket::program::Lookup::from_env(top),
        Stage::Questions,
        &mut |write| match write {
            TicketWrite::Before => {
                std::fs::write(&path, edit).unwrap();
                Ok(Some(expected.clone()))
            }
            TicketWrite::After(_) => panic!("a refused write must never reach the after hook"),
        },
    )
    .err()
    .expect("the intervening edit must refuse the answer write");
    let CheckError::Write(error) = error else {
        panic!("the writer error must keep its type")
    };
    assert!(error.get_ref().unwrap().is::<adlc_ticket::Changed>());
    assert_eq!(std::fs::read(path).unwrap(), edit);
}

#[test]
fn an_answer_can_link_to_a_new_changed_tests_section() {
    use adlc_ticket::plan::{CheckError, Stage, check_decisions, check_plan, check_step};
    let (_dir, original) = ticket();
    let top = original.parent().unwrap();
    let run = "T-00000000000000000000000000";
    let change = top.join(".adlc/changes").join(run);
    let state = top.join("state");
    std::fs::create_dir_all(&change).unwrap();
    std::fs::create_dir_all(&state).unwrap();
    let path = change.join("ticket.json");
    let mut ticket: Value = serde_json::from_slice(&std::fs::read(&original).unwrap()).unwrap();
    ticket["id"] = json!(run);
    ticket["decisions"] = json!([]);
    std::fs::write(&path, ticket.to_string()).unwrap();
    let spec = include_str!("../fixtures/specs/listed.md");
    std::fs::write(change.join("spec.md"), spec).unwrap();
    std::fs::write(change.join("questions.json"), json!([{"id":"D1","text":"Change the expected count?","options":[],"recommended":"Yes","reason":"Count all rows."}]).to_string()).unwrap();
    let lookup = adlc_ticket::program::Lookup::from_env(top);
    let answers = [("D1", "Yes")];
    // Sync D1 before the planner links the answer to a spec change.
    assert!(matches!(
        check_step(
            top,
            run,
            &state,
            &answers,
            &lookup,
            Stage::Questions,
            &mut |_| Ok(None)
        ),
        Err(CheckError::Problems(_))
    ));
    let mut ticket: Value = serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
    assert_eq!(ticket["decisions"][0]["answer"], "Yes");
    ticket["decisions"][0]["specSection"] = json!("Changed tests");
    std::fs::write(path, ticket.to_string()).unwrap();
    std::fs::write(
        change.join("spec.md"),
        spec.replace(
            "\n---",
            "\n## Changed tests\n- `tests/count.rs`: Count all rows.\n\n---",
        ),
    )
    .unwrap();
    let plan = check_plan(top, run, &lookup).unwrap();
    let problems = check_decisions(&plan, &state, &answers);
    assert!(problems.is_empty(), "{problems:?}");
}

#[test]
fn the_core_stack_parent_replaces_the_planner_value() {
    let (_dir, path) = ticket();
    let mut value: Value = serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
    let steps = strings(&value["steps"]);
    value["links"]["stack"]["parent"] = json!("T-PLANNER-GUESS");
    std::fs::write(&path, value.to_string()).unwrap();
    for (recorded, expected) in [
        (
            json!("T-01M9ZK3V7Q4X8N2B6D0R5WJ1YA"),
            json!("T-01M9ZK3V7Q4X8N2B6D0R5WJ1YA"),
        ),
        (Value::Null, Value::Null),
    ] {
        let baseline =
            json!({"signals": value["signals"], "steps": steps, "stackParent": recorded});
        adlc_ticket::set_run_fields(
            &path,
            &value["signals"],
            &steps,
            "standard",
            true,
            Some(&baseline),
            None,
        )
        .unwrap();
        let written: Value = serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
        assert_eq!(written["links"]["stack"], json!({"parent": expected}));
        assert_eq!(written["links"]["issue"], value["links"]["issue"]);
    }
}

#[test]
fn without_a_recorded_stack_parent_the_link_stays() {
    let (_dir, path) = ticket();
    let mut value: Value = serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
    let steps = strings(&value["steps"]);
    value["links"]["stack"]["parent"] = json!("T-KEPT");
    std::fs::write(&path, value.to_string()).unwrap();
    adlc_ticket::set_run_fields(
        &path,
        &value["signals"],
        &steps,
        "standard",
        true,
        None,
        None,
    )
    .unwrap();
    let written: Value = serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
    assert_eq!(written["links"]["stack"]["parent"], json!("T-KEPT"));
}
