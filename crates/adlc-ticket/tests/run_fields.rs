use serde_json::{Value, json};
use std::{
    path::PathBuf,
    sync::atomic::{AtomicUsize, Ordering},
};

fn ticket() -> PathBuf {
    static NEXT: AtomicUsize = AtomicUsize::new(0);
    let dir = PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join(format!(
        "run-fields-{}-{}",
        std::process::id(),
        NEXT.fetch_add(1, Ordering::Relaxed)
    ));
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join("ticket.json");
    let mut value: Value =
        serde_json::from_str(include_str!("fixtures/tickets/good/basic.json")).unwrap();
    value["steps"] = json!(["plan", "test-first", "build", "static-checks", "mutation"]);
    std::fs::write(&path, value.to_string()).unwrap();
    path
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
fn core_rewrite_cannot_drop_scheduled_mutation() {
    let path = ticket();
    let before = std::fs::read(&path).unwrap();
    let value: Value = serde_json::from_slice(&before).unwrap();
    let steps = ["plan", "test-first", "build", "static-checks"].map(String::from);
    let error = adlc_ticket::set_run_fields(&path, &value["signals"], &steps, "standard", true)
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
        let path = ticket();
        let before = std::fs::read(&path).unwrap();
        let value: Value = serde_json::from_slice(&before).unwrap();
        let signals = if drop_signal {
            json!([])
        } else {
            value["signals"].clone()
        };
        let error = adlc_ticket::set_run_fields(
            &path,
            &signals,
            &strings(&value["steps"]),
            "standard",
            drop_signal,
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
    let path = ticket();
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
    let before = std::fs::read(&path).unwrap();
    let error = adlc_ticket::set_run_fields(
        &path,
        &value["signals"],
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
    )
    .unwrap_err();
    assert!(error.to_string().contains("build"), "{error}");
    assert_eq!(std::fs::read(path).unwrap(), before);
}

#[test]
fn core_rewrite_can_add_requirements_and_preserves_planning_prose() {
    let path = ticket();
    let mut value: Value = serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
    value["signals"] = json!([]);
    value["steps"] = json!(["plan"]);
    value["tests"] = json!({"required":false,"skipReason":"No behavior signal yet"});
    std::fs::write(&path, value.to_string()).unwrap();
    let signals = json!([{"id":"behavior-change","from":"diff","reason":"Changed result"}]);
    let steps = ["plan", "test-first", "build", "static-checks", "mutation"].map(String::from);
    adlc_ticket::set_run_fields(&path, &signals, &steps, "standard", true).unwrap();
    let after: Value = serde_json::from_slice(&std::fs::read(path).unwrap()).unwrap();
    assert_eq!(after["signals"], signals);
    assert_eq!(after["steps"], json!(steps));
    assert_eq!(after["tests"]["required"], true);
    for field in ["title", "request", "scope", "decisions", "links"] {
        assert_eq!(after[field], value[field]);
    }
}
