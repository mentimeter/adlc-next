use crate::support;
use adlc_packs::freeze;
use serde_json::json;
use std::path::PathBuf;

const RUN: &str = "T-00000000000000000000000000";

fn equal_fields_draft(
    label: &str,
) -> (
    adlc_conformance::fixture::Scratch,
    PathBuf,
    PathBuf,
    Vec<u8>,
) {
    let (top, state, path) = setup(label);
    let bytes = br#"{"tests":{"skipReason":"No behavior-change signal","required":false},"size":"small","steps":["plan"],"signals":[],"decisions":[],"title":"Synthetic plan"}"#.to_vec();
    std::fs::write(&path, &bytes).unwrap();
    freeze::accept_planner_ticket(&top, RUN, &state).unwrap();
    (top, state, path, bytes)
}

#[test]
fn unchanged_run_fields_seal_the_planner_bytes() {
    let (top, state, path, bytes) = equal_fields_draft("unchanged-planner-bytes");
    let digest = freeze::sealed_ticket_digest(&state).unwrap();
    let written = adlc_ticket::set_run_fields(
        &path,
        &json!([]),
        &["plan".into()],
        "small",
        false,
        None,
        digest.as_deref(),
    )
    .unwrap()
    .unwrap();
    assert_eq!(written.previous_sha256(), written.sha256());
    freeze::seal_ticket(&top, RUN, &state, &written).unwrap();
    assert_eq!(std::fs::read(&path).unwrap(), bytes);
    assert_eq!(
        std::fs::read(state.join("ticket-sealed.json")).unwrap(),
        bytes
    );
    assert_eq!(
        freeze::core_run_fields(&state).unwrap(),
        written.run_fields().cloned()
    );
    for dir in [state.as_path(), path.parent().unwrap()] {
        assert!(std::fs::read_dir(dir).unwrap().all(|entry| {
            !entry
                .unwrap()
                .file_name()
                .to_string_lossy()
                .ends_with(".tmp")
        }));
    }
    freeze::verify_ticket(&top, RUN, &state).unwrap();
}

#[test]
fn unchanged_write_cannot_bless_an_unsealed_edit() {
    let (top, state, path, bytes) = equal_fields_draft("unchanged-unsealed-edit");
    let seal = std::fs::read(state.join("ticket-seal.json")).unwrap();
    let copy = std::fs::read(state.join("ticket-sealed.json")).unwrap();
    let value: serde_json::Value = serde_json::from_slice(&bytes).unwrap();
    let edit = serde_json::to_vec_pretty(&value).unwrap();
    std::fs::write(&path, &edit).unwrap();
    let written = adlc_ticket::set_run_fields(
        &path,
        &json!([]),
        &["plan".into()],
        "small",
        false,
        None,
        None,
    )
    .unwrap()
    .unwrap();
    assert_eq!(written.previous_sha256(), written.sha256());
    assert!(freeze::seal_ticket(&top, RUN, &state, &written).is_err());
    assert_eq!(std::fs::read(&path).unwrap(), edit);
    assert_eq!(std::fs::read(state.join("ticket-seal.json")).unwrap(), seal);
    assert_eq!(
        std::fs::read(state.join("ticket-sealed.json")).unwrap(),
        copy
    );
}

fn setup(label: &str) -> (adlc_conformance::fixture::Scratch, PathBuf, PathBuf) {
    let top = support::scratch(label);
    let path = top.join(format!(".adlc/changes/{RUN}/ticket.json"));
    let state = top.join(".git/run");
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::create_dir_all(&state).unwrap();
    std::fs::write(&path, b"{\"decisions\":[],\"title\":\"Synthetic plan\"}\n").unwrap();
    freeze::accept_planner_ticket(&top, RUN, &state).unwrap();
    (top, state, path)
}

#[test]
fn edit_between_check_and_core_rewrite_is_refused_and_restorable() {
    let (top, state, path) = setup("rewrite-race");
    freeze::verify_ticket(&top, RUN, &state).unwrap();
    let digest = freeze::sealed_ticket_digest(&state).unwrap().unwrap();
    let seal = std::fs::read(state.join("ticket-seal.json")).unwrap();
    let copy = std::fs::read(state.join("ticket-sealed.json")).unwrap();
    let edit = b"{\"decisions\":[],\"title\":\"Unsealed edit\"}";
    std::fs::write(&path, edit).unwrap();
    let error =
        adlc_ticket::set_run_fields(&path, &json!([]), &[], "small", false, None, Some(&digest))
            .unwrap_err();
    assert!(
        error
            .get_ref()
            .unwrap()
            .downcast_ref::<adlc_ticket::Changed>()
            .is_some()
    );
    assert_eq!(std::fs::read(&path).unwrap(), edit);
    assert_eq!(std::fs::read(state.join("ticket-seal.json")).unwrap(), seal);
    assert_eq!(
        std::fs::read(state.join("ticket-sealed.json")).unwrap(),
        copy
    );
    std::fs::copy(state.join("ticket-sealed.json"), &path).unwrap();
    freeze::verify_ticket(&top, RUN, &state).unwrap();
}

#[test]
fn sealed_copy_tracks_every_seal() {
    let (top, state, path) = setup("seal-copy");
    assert_eq!(
        std::fs::read(state.join("ticket-sealed.json")).unwrap(),
        std::fs::read(&path).unwrap()
    );
    let digest = freeze::sealed_ticket_digest(&state).unwrap();
    let written = adlc_ticket::set_run_fields(
        &path,
        &json!([]),
        &["plan".into()],
        "small",
        false,
        None,
        digest.as_deref(),
    )
    .unwrap()
    .unwrap();
    assert_eq!(written.bytes(), std::fs::read(&path).unwrap());
    freeze::seal_ticket(&top, RUN, &state, &written).unwrap();
    assert_eq!(
        std::fs::read(state.join("ticket-sealed.json")).unwrap(),
        written.bytes()
    );
    let written = adlc_ticket::ticket::record_answer(
        &path,
        "D1",
        "Keep this plan?",
        "Yes",
        Some(written.sha256()),
    )
    .unwrap()
    .unwrap();
    freeze::seal_ticket(&top, RUN, &state, &written).unwrap();
    assert_eq!(
        std::fs::read(state.join("ticket-sealed.json")).unwrap(),
        written.bytes()
    );
    freeze::freeze(&top, &[format!(".adlc/changes/{RUN}/ticket.json")])
        .unwrap()
        .save(&top, &state)
        .unwrap();
    let seal = std::fs::read(state.join("ticket-seal.json")).unwrap();
    let copy = std::fs::read(state.join("ticket-sealed.json")).unwrap();
    assert_eq!(copy, written.bytes());
    assert!(freeze::accept_planner_ticket(&top, RUN, &state).is_err());
    assert!(freeze::seal_ticket(&top, RUN, &state, &written).is_err());
    assert_eq!(std::fs::read(state.join("ticket-seal.json")).unwrap(), seal);
    assert_eq!(
        std::fs::read(state.join("ticket-sealed.json")).unwrap(),
        copy
    );
}

#[test]
fn seal_ticket_cannot_bless_a_write_over_an_unsealed_edit() {
    let (top, state, path) = setup("no-blessing");
    let seal = std::fs::read(state.join("ticket-seal.json")).unwrap();
    let copy = std::fs::read(state.join("ticket-sealed.json")).unwrap();
    std::fs::write(&path, b"{\"decisions\":[],\"title\":\"Unsealed edit\"}").unwrap();
    // Even a caller that omits the pre-write digest cannot seal a laundered edit.
    let written = adlc_ticket::set_run_fields(&path, &json!([]), &[], "small", false, None, None)
        .unwrap()
        .unwrap();
    assert!(freeze::seal_ticket(&top, RUN, &state, &written).is_err());
    assert_eq!(std::fs::read(state.join("ticket-seal.json")).unwrap(), seal);
    assert_eq!(
        std::fs::read(state.join("ticket-sealed.json")).unwrap(),
        copy
    );
}

#[test]
fn torn_copy_falls_back_to_restart() {
    for missing in [false, true] {
        let (top, state, path) = setup("torn-sealed-copy");
        if missing {
            std::fs::remove_file(state.join("ticket-sealed.json")).unwrap();
        } else {
            std::fs::write(state.join("ticket-sealed.json"), b"torn copy").unwrap();
        }
        std::fs::write(&path, b"unsealed edit").unwrap();
        let error = freeze::verify_ticket(&top, RUN, &state).unwrap_err();
        assert!(
            error.next.contains("restore run state or start a new run"),
            "{error}"
        );
        assert!(!error.next.contains("cp "), "{error}");
        assert_eq!(
            error.next,
            "Ask the owner to restore run state or start a new run."
        );
    }
}

#[test]
fn copy_failure_does_not_record_the_freeze_boundary() {
    let (top, state, _) = setup("freeze-copy-failure");
    let seal = std::fs::read(state.join("ticket-seal.json")).unwrap();
    let copy = std::fs::read(state.join("ticket-sealed.json")).unwrap();
    std::fs::create_dir(state.join("ticket-sealed.json.tmp")).unwrap();
    let frozen = freeze::freeze(&top, &[format!(".adlc/changes/{RUN}/ticket.json")]).unwrap();
    let error = frozen.save(&top, &state).unwrap_err();
    assert!(
        error
            .message
            .contains("Cannot save the core's sealed ticket copy")
    );
    assert!(!state.join("ticket-lock.json").exists());
    assert_eq!(std::fs::read(state.join("ticket-seal.json")).unwrap(), seal);
    assert_eq!(
        std::fs::read(state.join("ticket-sealed.json")).unwrap(),
        copy
    );
}

#[test]
fn restore_is_one_action_with_absolute_shell_quoted_paths() {
    let (top, state, path) = setup("restore paths with 'quotes'");
    let relative = format!(".adlc/changes/{RUN}/ticket.json");
    let quoted = |path: &std::path::Path| format!("'{}'", user_path(path).replace('\'', "'\\''"));
    let expected = format!(
        "Restore {relative} from the core's sealed copy, in a POSIX shell: cp {} {}, then call done again.",
        quoted(&state.join("ticket-sealed.json")),
        quoted(&path),
    );
    std::fs::write(&path, b"unsealed edit").unwrap();
    assert_eq!(
        freeze::verify_ticket(&top, RUN, &state).unwrap_err().next,
        expected
    );
    std::fs::copy(state.join("ticket-sealed.json"), &path).unwrap();
    freeze::freeze(&top, &[relative])
        .unwrap()
        .save(&top, &state)
        .unwrap();
    std::fs::write(&path, b"unsealed edit").unwrap();
    assert_eq!(
        freeze::verify_ticket(&top, RUN, &state).unwrap_err().next,
        format!(
            "{}; the whole ticket is frozen after test-first, including core and planner writes.",
            expected.trim_end_matches('.')
        )
    );
}

#[test]
fn frozen_ticket_with_invalid_copy_keeps_freeze_guidance() {
    for missing in [false, true] {
        let (top, state, path) = setup("frozen-invalid-copy");
        freeze::freeze(&top, &[format!(".adlc/changes/{RUN}/ticket.json")])
            .unwrap()
            .save(&top, &state)
            .unwrap();
        if missing {
            std::fs::remove_file(state.join("ticket-sealed.json")).unwrap();
        } else {
            std::fs::write(state.join("ticket-sealed.json"), b"torn copy").unwrap();
        }
        std::fs::write(&path, b"unsealed edit").unwrap();
        assert_eq!(
            freeze::verify_ticket(&top, RUN, &state).unwrap_err().next,
            "Ask the owner to restore run state or start a new run; the whole ticket is frozen after test-first, including core and planner writes."
        );
    }
}

fn user_path(p: &std::path::Path) -> String {
    #[cfg(windows)]
    {
        let path = p.to_string_lossy().replace('\\', "/");
        if let Some(path) = path.strip_prefix("//?/UNC/") {
            format!("//{path}")
        } else {
            path.strip_prefix("//?/").unwrap_or(&path).to_owned()
        }
    }
    #[cfg(not(windows))]
    p.to_string_lossy().into_owned()
}

#[test]
fn freeze_save_refuses_ticket_drift_without_changing_either_seal_file() {
    let (top, state, path) = setup("freeze-save-race");
    let frozen = freeze::freeze(&top, &[format!(".adlc/changes/{RUN}/ticket.json")]).unwrap();
    let seal = std::fs::read(state.join("ticket-seal.json")).unwrap();
    let copy = std::fs::read(state.join("ticket-sealed.json")).unwrap();
    let edit = b"unsealed edit before saving the freeze";
    std::fs::write(&path, edit).unwrap();
    assert!(frozen.save(&top, &state).is_err());
    assert!(!state.join("frozen.json").exists());
    assert!(!state.join("ticket-lock.json").exists());
    assert_eq!(std::fs::read(path).unwrap(), edit);
    assert_eq!(std::fs::read(state.join("ticket-seal.json")).unwrap(), seal);
    assert_eq!(
        std::fs::read(state.join("ticket-sealed.json")).unwrap(),
        copy
    );
}
