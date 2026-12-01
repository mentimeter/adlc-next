use adlc_ticket::{
    approval::{self, Covered},
    spec,
    ticket::Decision,
};
const SPEC: &str = include_str!("fixtures/specs/good.md");

fn gaps_covered(gaps: &str, appendix: &str) -> Covered {
    let text = SPEC
        .replace("\n---", &format!("\n## Known gaps\n{gaps}\n\n---"))
        .replace("Add a text writer.", appendix);
    approval::covered_ticket(
        &spec::parse(&text).unwrap(),
        &serde_json::json!({
            "decisions":[], "existingWork":{"base":"a".repeat(40), "head":"b".repeat(40),
            "patchId":"c".repeat(40), "owner":{"kind":"runner", "reason":"no-token"},
            "intent":{"source":"commits"}}
        }),
    )
}

#[test]
fn known_gaps_is_covered_by_the_approval_digest() {
    let before = gaps_covered(
        "Scheduled exports are not built in this run.",
        "One writer.",
    );
    let state = std::path::PathBuf::from(env!("CARGO_TARGET_TMPDIR"))
        .join(format!("known-gaps-approval-{}", std::process::id()));
    std::fs::create_dir_all(&state).unwrap();
    let approval::State::Ask { id, .. } = approval::decide(&state, &before, &[]).unwrap() else {
        panic!("expected approval request");
    };
    let answers = [(id.as_str(), "approve")];
    assert!(approval::holds(&state, &before, &answers));
    let appendix = gaps_covered(
        "Scheduled exports are not built in this run.",
        "Two writers.",
    );
    assert_eq!(before.hash(), appendix.hash());
    assert!(approval::holds(&state, &appendix, &answers));
    let changed = gaps_covered("None.", "One writer.");
    assert_ne!(before.hash(), changed.hash());
    assert!(!approval::holds(&state, &changed, &answers));
    let approval::State::Ask { text, .. } = approval::decide(&state, &changed, &answers).unwrap()
    else {
        panic!("expected a fresh approval request");
    };
    assert!(text.contains("## Known gaps"), "{text}");
    assert!(
        text.contains("- Scheduled exports") && text.contains("+ None."),
        "{text}"
    );
}

#[test]
fn known_gaps_shows_in_the_approval_request() {
    let covered = gaps_covered(
        "Scheduled exports are not built in this run.",
        "One writer.",
    );
    let text = covered.text();
    assert!(
        text.contains("## Known gaps\nScheduled exports are not built in this run."),
        "{text}"
    );
    assert!(text.find("## Out of scope").unwrap() < text.find("## Known gaps").unwrap());
    assert!(!text.contains("One writer."));
}
#[test]
fn older_approval_digests_are_unchanged() {
    let spec = spec::parse(SPEC).unwrap();
    for (ds, expected) in [
        (
            vec![],
            "sha256:74500476a1efea33edc3d2d67378d2354b9fc382fe7723d0988220fc800b99da",
        ),
        (
            decisions(),
            "sha256:eb51b9cdfd6348bb88150eabb3c53e765ebe090e5c1c19363308211386a7f360",
        ),
    ] {
        assert_eq!(approval::covered(&spec, &ds).hash(), expected);
    }
}
fn decisions() -> Vec<Decision> {
    vec![Decision {
        id: "D1".into(),
        question: "Format?".into(),
        answer: "CSV".into(),
        by: "owner".into(),
        spec_section: Some("Behavior choices".into()),
        no_change: false,
    }]
}
fn covered(text: &str) -> Covered {
    approval::covered(&spec::parse(text).unwrap(), &decisions())
}
#[test]
fn appendix_edits_keep_hash() {
    for (old, new) in [
        ("# Export rows", "# Save rows"),
        ("Add a text writer.", "Add a stream writer."),
        ("Reuse the existing line writer.", "Write a new one."),
        ("One test per outcome.", "Two tests."),
        ("cargo test", "cargo check"),
    ] {
        assert_eq!(
            covered(SPEC).hash(),
            covered(&SPEC.replace(old, new)).hash(),
            "{old}"
        );
    }
}
#[test]
fn edits_above_the_line_change_hash() {
    let before = covered(SPEC);
    for (old, new) in [
        ("Keep exported rows readable.", "Keep rows small."),
        ("Rows are exported.", "Rows are saved."),
        ("Rows export as plain text.", "Rows export as CSV."),
        ("Remote storage.", "Local storage."),
    ] {
        assert_ne!(
            before.hash(),
            covered(&SPEC.replace(old, new)).hash(),
            "{old}"
        );
    }
    let mut changed = before.clone();
    changed.decisions[0].1 = "TSV".into();
    assert_ne!(before.hash(), changed.hash());
}
#[test]
fn line_endings_do_not_change_hash() {
    let lf = SPEC.replace("\r\n", "\n");
    assert_eq!(
        covered(&lf).hash(),
        covered(&lf.replace('\n', "  \r\n")).hash()
    );
}
#[test]
fn hash_is_pinned() {
    let value = Covered {
        intent: "Export rows.".into(),
        done_when: "Rows work.".into(),
        behavior_choices: "- Rows keep their order.".into(),
        out_of_scope: "".into(),
        known_gaps: None,
        changed_tests: None,
        outside_states: None,
        decisions: vec![("D1".into(), "CSV".into())],
        existing_work: None,
    };
    assert_eq!(
        value.hash(),
        "sha256:05b023874263408b66938da57da49a375f6d0304008bcd3d9761dcfe5c53e32d"
    );
}
#[test]
fn request_shows_the_part_above_the_line_and_names_the_appendix() {
    let text = covered(SPEC).text();
    for shown in [
        "## Intent\nKeep exported rows readable.",
        "## Done when\nRows are exported.",
        "## Behavior choices\n- Rows export as plain text.",
        "## Out of scope\nRemote storage.",
        "Decision D1\nCSV",
        approval::APPENDIX_NOTE,
    ] {
        assert!(text.contains(shown), "{shown}: {text}");
    }
    for hidden in [
        "Add a text writer.",
        "Reuse the existing line writer.",
        "cargo test",
    ] {
        assert!(!text.contains(hidden), "{hidden}: {text}");
    }
    // An empty section is left out. No newline in the pattern: Windows checkouts may use CRLF.
    let without = covered(&SPEC.replace("- Rows export as plain text.", ""));
    assert!(
        !without.text().contains("Behavior choices"),
        "{}",
        without.text()
    );
}
#[test]
fn diff_shows_only_the_changed_section() {
    let text = approval::diff(
        &covered(SPEC),
        &covered(&SPEC.replace("Rows are exported.", "Rows are saved.")),
    );
    assert!(text.contains("## Done when"), "{text}");
    assert!(text.contains("- Rows are exported."), "{text}");
    assert!(text.contains("+ Rows are saved."), "{text}");
    for excluded in [
        "Remote storage.",
        "Keep exported rows readable.",
        "Rows export as plain text.",
        "CSV",
    ] {
        assert!(!text.contains(excluded), "{text}");
    }
}
#[test]
fn an_older_saved_request_shows_the_full_text() {
    let state = std::env::temp_dir().join(format!(
        "adlc-ticket-approval-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    std::fs::create_dir_all(state.join("approvals")).unwrap();
    // The covered format before #293 had no intent or behavior choices.
    std::fs::write(
        state.join("approvals/0123456789ab.json"),
        r#"{"hash":"sha256:00","covered":{"doneWhen":"Rows work.","outOfScope":"","decisions":[]}}"#,
    )
    .unwrap();
    let now = covered(SPEC);
    let state_now = approval::decide(&state, &now, &[("approval-0123456789ab", "approve")]);
    let Ok(approval::State::Ask { text, .. }) = state_now else {
        panic!("expected a new approval request, got {state_now:?}");
    };
    assert!(text.contains(&now.text()), "{text}");
}

#[test]
fn wrapped_done_when_keeps_its_digest_text() {
    let text = SPEC.replace(
        "Rows are exported.",
        "Rows are exported.\n   Even long ones.",
    );
    assert_eq!(
        covered(&text).done_when,
        "Rows are exported.\n   Even long ones.\nEmpty input works."
    );
}

fn frozen_checks_dir(name: &str) -> std::path::PathBuf {
    let state = std::path::PathBuf::from(env!("CARGO_TARGET_TMPDIR"))
        .join(format!("{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&state);
    std::fs::create_dir_all(&state).unwrap();
    state
}

#[test]
fn approval_freezes_the_appendix_checks() {
    let state = frozen_checks_dir("approved-checks");
    let approved = spec::parse(SPEC).unwrap();
    let covered = approval::covered(&approved, &[]);
    approval::record_checks(&state, &covered, &approved).unwrap();
    assert!(approval::changed_checks(&state, &approved).is_empty());

    let edited = SPEC.replace(
        "Check 2: `cargo test`",
        "Check 2: `grep -q \"text writer\" README.md`",
    );
    let edited = spec::parse(&edited).unwrap();
    assert_eq!(approval::covered(&edited, &[]).hash(), covered.hash());
    let problems = approval::changed_checks(&state, &edited);
    assert_eq!(problems.len(), 1, "{problems:?}");
    assert_eq!(problems[0].line, Some(edited.checks()[1].line));
    assert_eq!(
        problems[0].message,
        "Check 2 changed after the owner approved the plan. The approved check is `cargo test`."
    );
    assert_eq!(
        problems[0].next,
        "Restore Check 2: `cargo test` under ### Checks in the Appendix, then call done."
    );

    let removed = spec::parse(&SPEC.replace("Check 2: `cargo test`\n", "")).unwrap();
    let problems = approval::changed_checks(&state, &removed);
    assert_eq!(problems.len(), 1, "{problems:?}");
    assert_eq!(
        problems[0].message,
        "Check 2 was removed after the owner approved the plan."
    );

    // A new approval replaces the frozen checks.
    approval::record_checks(&state, &covered, &edited).unwrap();
    assert!(approval::changed_checks(&state, &edited).is_empty());
    assert_eq!(approval::changed_checks(&state, &approved).len(), 1);
}

#[test]
fn frozen_checks_compare_nothing_without_an_approval_and_refuse_a_bad_file() {
    let state = frozen_checks_dir("approved-checks-missing");
    let spec = spec::parse(SPEC).unwrap();
    assert!(approval::changed_checks(&state, &spec).is_empty());
    std::fs::write(state.join(approval::APPROVED_CHECKS), "{}").unwrap();
    let problems = approval::changed_checks(&state, &spec);
    assert_eq!(problems.len(), 1, "{problems:?}");
    assert_eq!(problems[0].file, approval::APPROVED_CHECKS);
    assert!(
        problems[0]
            .message
            .starts_with("Cannot read the checks frozen at approval"),
        "{problems:?}"
    );
}
