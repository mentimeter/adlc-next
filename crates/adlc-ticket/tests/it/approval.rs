use adlc_ticket::{
    approval::{self, Covered, Tests},
    spec,
    ticket::{self, Decision},
};
const SPEC: &str = include_str!("../fixtures/specs/good.md");

fn gaps_covered(gaps: &str, appendix: &str) -> Covered {
    let text = SPEC
        .replace("\n---", &format!("\n## Known gaps\n{gaps}\n\n---"))
        .replace("Add a text writer.", appendix);
    approval::covered_ticket(
        &spec::parse(&text).unwrap(),
        &serde_json::json!({
            "decisions":[], "retroactive":{"base":"a".repeat(40), "head":"b".repeat(40),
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
    let state = adlc_conformance::target_scratch!("known-gaps-approval");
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
fn older_approval_digests_are_unchanged() {
    // Schema 2 digests stay the same, so chains certified under it still verify.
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
        assert_eq!(approval::covered(&spec, &ds).hash_v2(), expected);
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
        confirms: false,
    }]
}
fn covered(text: &str) -> Covered {
    approval::covered(&spec::parse(text).unwrap(), &decisions())
}
#[test]
fn agreed_decisions_count_for_the_level_only_with_a_spec_link() {
    for (name, decisions, owner_decision, linked, allowed) in [
        (
            "linked agreed decision",
            serde_json::json!([{
                "id": "D1",
                "question": "Which format?",
                "answer": "plain text",
                "by": "context",
                "specSection": "Behavior choices"
            }]),
            false,
            true,
            true,
        ),
        (
            "unlinked agreed decision",
            serde_json::json!([{
                "id": "D1",
                "question": "Which format?",
                "answer": "plain text",
                "by": "context",
                "specSection": null,
                "noChange": true
            }]),
            false,
            false,
            true,
        ),
        (
            "linked agreed decision with owner-decision",
            serde_json::json!([{
                "id": "D1",
                "question": "Which format?",
                "answer": "plain text",
                "by": "context",
                "specSection": "Behavior choices"
            }]),
            true,
            true,
            true,
        ),
        (
            "mixed linked agreed and owner answer",
            serde_json::json!([
                {
                    "id": "D1",
                    "question": "Which format?",
                    "answer": "plain text",
                    "by": "context",
                    "specSection": "Behavior choices"
                },
                {
                    "id": "D2",
                    "question": "Does empty input work?",
                    "answer": "yes",
                    "by": "owner",
                    "specSection": "Done when"
                }
            ]),
            false,
            true,
            false,
        ),
        (
            "mixed with owner-decision",
            serde_json::json!([
                {
                    "id": "D1",
                    "question": "Which format?",
                    "answer": "plain text",
                    "by": "context",
                    "specSection": "Behavior choices"
                },
                {
                    "id": "D2",
                    "question": "Does empty input work?",
                    "answer": "yes",
                    "by": "owner",
                    "specSection": "Done when"
                }
            ]),
            true,
            true,
            true,
        ),
        (
            "owner answer only",
            serde_json::json!([{
                "id": "D1",
                "question": "Which format?",
                "answer": "plain text",
                "by": "owner",
                "specSection": "Behavior choices"
            }]),
            false,
            false,
            false,
        ),
        (
            "owner answer with owner-decision",
            serde_json::json!([{
                "id": "D1",
                "question": "Which format?",
                "answer": "plain text",
                "by": "owner",
                "specSection": "Behavior choices"
            }]),
            true,
            false,
            true,
        ),
        ("no decisions", serde_json::json!([]), false, false, true),
    ] {
        let ticket = serde_json::json!({"decisions": decisions});
        let got = approval::light_decisions(&ticket::decisions(&ticket), owner_decision);
        assert_eq!(got.linked_agreed, linked, "{name}");
        assert_eq!(got.allowed, allowed, "{name}");
    }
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
    // The question is shown text, outside the digest.
    let mut asked = before.clone();
    asked.questions = vec![("D1".into(), "Which file format do exports use?".into())];
    assert_eq!(before.hash(), asked.hash());
}
/// The approval reply text shows each decision with its question and the outcomes that the
/// planner added under their own heading, without the mark.
#[test]
fn reply_text_is_written_for_the_owner() {
    let marked = SPEC.replace(
        "Empty input works.",
        "Empty input works.\nOld files still open (added by the planning agent)",
    );
    for (row, text, decisions, expected) in [
        (
            "question and answer",
            SPEC.to_string(),
            decisions(),
            "## Done when\nRows are exported.\nEmpty input works.\n\n## Behavior choices\n- Rows export as plain text.\n\n## Out of scope\nRemote storage.\n\n## Decisions\n- Format?: **CSV**",
        ),
        (
            "decision without a question",
            SPEC.to_string(),
            vec![Decision {
                question: " ".into(),
                ..decisions().remove(0)
            }],
            "## Decisions\n- CSV",
        ),
        (
            "planner outcome",
            marked,
            Vec::new(),
            "## Done when\n- Rows are exported.\n- Empty input works.\n\n## Added by the planning agent, not in your request\n- Old files still open\n\n## Behavior choices",
        ),
    ] {
        let reply = approval::covered(&spec::parse(&text).unwrap(), &decisions).reply_text();
        assert!(reply.contains(expected), "{row}: {reply}");
        assert!(
            !reply.contains(spec::ADDED_BY_PLANNING_AGENT),
            "{row}: {reply}"
        );
        assert!(reply.ends_with(approval::NOT_SHOWN_NOTE), "{row}: {reply}");
    }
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
        quality_repairs: None,
        changed_tests: None,
        outside_states: None,
        decisions: vec![("D1".into(), "CSV".into())],
        linked_agreed: false,
        // The question is shown text only: the pinned digests below stay the same.
        questions: vec![("D1".into(), "Which format?".into())],
        retroactive: None,
        tests: None,
        retractions: Vec::new(),
        evidence: Vec::new(),
        measures: Vec::new(),
        practices: Vec::new(),
    };
    assert_eq!(
        value.hash_v2(),
        "sha256:05b023874263408b66938da57da49a375f6d0304008bcd3d9761dcfe5c53e32d"
    );
    assert_eq!(
        value.hash(),
        "sha256:f266f73a6c2516a08592ed6b9977925f49339a5c0497991eb0257775ccc8bd2e"
    );
    let required = Covered {
        tests: Some(Tests {
            required: true,
            skip_reason: None,
        }),
        ..value.clone()
    };
    assert_eq!(
        required.hash(),
        "sha256:d8748ebd8849512dd928b11253cca801dff42cbea1a83569842770e8284c5048"
    );
    let skipped = Covered {
        tests: Some(Tests {
            required: false,
            skip_reason: Some("Copy change only.".into()),
        }),
        ..value.clone()
    };
    assert_eq!(
        skipped.hash(),
        "sha256:fee3ccd7ca65d24eb9b08a8aff020ee06ae384ae419de933dfbf43318f1f40d2"
    );
    // Schema 2 leaves the tests out, so all three share one schema 2 digest.
    assert_eq!(required.hash_v2(), value.hash_v2());
    assert_eq!(skipped.hash_v2(), value.hash_v2());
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
fn approval_freezes_the_appendix_checks() {
    let approved = spec::parse(SPEC).unwrap();
    assert!(approval::changed_checks(&approved, &approved).is_empty());

    let edited = SPEC.replace(
        "Check 2: `EMPTY_INPUT=1 cargo test`",
        "Check 2: `grep -q \"text writer\" README.md`",
    );
    let edited = spec::parse(&edited).unwrap();
    assert_eq!(
        approval::covered(&edited, &[]).hash(),
        approval::covered(&approved, &[]).hash()
    );
    let problems = approval::changed_checks(&approved, &edited);
    assert_eq!(problems.len(), 1, "{problems:?}");
    assert_eq!(problems[0].line, Some(edited.checks()[1].line));
    assert_eq!(
        problems[0].message,
        "Check 2 changed after the owner approved the plan. The approved check is `EMPTY_INPUT=1 cargo test`."
    );
    assert_eq!(
        problems[0].next,
        "Restore Check 2: `EMPTY_INPUT=1 cargo test` under ### Checks in the Appendix, then call done."
    );

    // A swap to an evidence check changes both digests: the approval shows the evidence.
    let swapped = spec::parse(&SPEC.replace(
        "Check 2: `EMPTY_INPUT=1 cargo test`",
        "Check 2: pull-request: Rows of an empty export",
    ))
    .unwrap();
    assert_ne!(
        approval::checks_hash(&swapped),
        approval::checks_hash(&approved)
    );
    // The evidence part of the checks digest is pinned (contract §9.3, "The checks digest").
    assert_eq!(
        approval::checks_hash(&swapped),
        "sha256:6839e28a0e479c8e6c30f2a5c656fe22a9b1ee608c90fe41eecb246e2c0e7cde"
    );
    assert_ne!(
        approval::covered(&swapped, &[]).hash(),
        approval::covered(&approved, &[]).hash()
    );
    let reworded = spec::parse(&SPEC.replace(
        "Check 2: `EMPTY_INPUT=1 cargo test`",
        "Check 2: pull-request: Rows of an export with no input",
    ))
    .unwrap();
    assert_ne!(
        approval::checks_hash(&swapped),
        approval::checks_hash(&reworded)
    );
    assert_ne!(
        approval::covered(&swapped, &[]).hash(),
        approval::covered(&reworded, &[]).hash()
    );
    assert!(approval::covered(&swapped, &[]).text().contains(
        "## Checked in the pull request, not by a command\n- Done when 2: Rows of an empty export"
    ),);

    // A swap to a measurement check changes both digests, and the approval shows the practice.
    let measured = spec::parse(&SPEC.replace(
        "Check 2: `EMPTY_INPUT=1 cargo test`",
        "Check 2: measure: sample/behaviour",
    ))
    .unwrap();
    let other = spec::parse(&SPEC.replace(
        "Check 2: `EMPTY_INPUT=1 cargo test`",
        "Check 2: measure: sample/other",
    ))
    .unwrap();
    for (a, b) in [
        (&measured, &approved),
        (&measured, &swapped),
        (&measured, &other),
    ] {
        assert_ne!(approval::checks_hash(a), approval::checks_hash(b));
        assert_ne!(
            approval::covered(a, &[]).hash(),
            approval::covered(b, &[]).hash()
        );
    }
    assert!(approval::covered(&measured, &[]).text().contains(
        "## Checked by a measurement, not by a command\n- Done when 2: measure sample/behaviour"
    ));

    let removed = spec::parse(&SPEC.replace("Check 2: `EMPTY_INPUT=1 cargo test`\n", "")).unwrap();
    let problems = approval::changed_checks(&approved, &removed);
    assert_eq!(problems.len(), 1, "{problems:?}");
    assert_eq!(
        problems[0].message,
        "Check 2 was removed after the owner approved the plan."
    );
    let problems = approval::changed_checks(&removed, &approved);
    assert_eq!(problems.len(), 1, "{problems:?}");
    assert_eq!(
        problems[0].next,
        "Remove Check 2 from ### Checks in the Appendix, then call done."
    );
}

fn tests_covered(required: bool, skip_reason: Option<&str>) -> Covered {
    approval::covered_ticket(
        &spec::parse(SPEC).unwrap(),
        &serde_json::json!({
            "decisions": [],
            "tests": {"required": required, "skipReason": skip_reason}
        }),
    )
}

#[test]
fn tests_fields_are_covered_by_the_approval_digest() {
    let approved = tests_covered(true, None);
    let state = adlc_conformance::target_scratch!("tests-fields-approval");
    let approval::State::Ask { id, .. } = approval::decide(&state, &approved, &[]).unwrap() else {
        panic!("expected approval request");
    };
    let answers = [(id.as_str(), "approve")];
    assert!(approval::holds(&state, &approved, &answers));
    for changed in [
        tests_covered(false, None),
        tests_covered(false, Some("Copy change only.")),
        tests_covered(true, Some("Copy change only.")),
    ] {
        assert_ne!(approved.hash(), changed.hash(), "{changed:?}");
        assert!(!approval::holds(&state, &changed, &answers), "{changed:?}");
    }
    let skipped = tests_covered(false, Some("Copy change only."));
    let reason = tests_covered(false, Some("Config change only."));
    assert_ne!(skipped.hash(), reason.hash());
    let approval::State::Ask { text, .. } = approval::decide(&state, &skipped, &answers).unwrap()
    else {
        panic!("expected a fresh approval request");
    };
    assert!(text.contains("## Tests"), "{text}");
    assert!(
        text.contains("- Failing test required: yes")
            && text.contains("+ Failing test required: no"),
        "{text}"
    );
    assert!(
        text.contains("- Skip reason: none") && text.contains("+ Skip reason: Copy change only."),
        "{text}"
    );
}

#[test]
fn tests_fields_show_in_the_approval_request() {
    let text = tests_covered(false, Some("Copy change only.")).text();
    assert!(
        text.contains("## Tests\nFailing test required: no\nSkip reason: Copy change only."),
        "{text}"
    );
    let text = tests_covered(true, None).text();
    assert!(
        text.contains("## Tests\nFailing test required: yes\nSkip reason: none"),
        "{text}"
    );
}

#[test]
fn a_schema_2_request_approves_nothing_and_shows_what_changed() {
    let state = adlc_conformance::target_scratch!("schema-2-request");
    let old = covered(SPEC);
    let hash = old.hash_v2();
    let suffix = &hash[7..19];
    std::fs::create_dir_all(state.join("approvals")).unwrap();
    let mut saved = serde_json::json!({"intent":old.intent,"doneWhen":old.done_when,"behaviorChoices":old.behavior_choices,"outOfScope":old.out_of_scope,"decisions":old.decisions});
    saved = serde_json::json!({"hash": hash, "covered": saved});
    std::fs::write(
        state.join(format!("approvals/{suffix}.json")),
        serde_json::to_vec(&saved).unwrap(),
    )
    .unwrap();
    let old_id = format!("approval-{suffix}");
    let answers = [(old_id.as_str(), "approve")];
    assert!(!approval::holds(&state, &old, &answers));
    // The older request is still read, so it can be compared with the new one.
    assert!(approval::any_other_request(&state, "approval-000000000000", |_| true).unwrap());
    let now = approval::covered_ticket(
        &spec::parse(SPEC).unwrap(),
        &serde_json::json!({
            "decisions": [{"id":"D1","question":"Format?","answer":"CSV","by":"owner","specSection":"Behavior choices"}],
            "tests": {"required": false, "skipReason": "Copy change only."}
        }),
    );
    assert!(!approval::holds(&state, &now, &answers));
    let approval::State::Ask { id, text } = approval::decide(&state, &now, &answers).unwrap()
    else {
        panic!("expected a new approval request");
    };
    assert_ne!(id, old_id);
    assert!(text.contains("+ Failing test required: no"), "{text}");
    assert!(text.contains("Unchanged: Intent"), "{text}");
}

/// Each vector digests the same covered plan under one schema, with the
/// vector's ticket `tests` field.
#[test]
fn approval_digest_vectors_contract() {
    let text = include_str!("../../../../conformance/vectors/signing/approval-digest.jsonl");
    let mut seen = 0;
    for line in text.lines().filter(|line| !line.trim().is_empty()) {
        let case: serde_json::Value = serde_json::from_str(line).unwrap();
        let mut ticket = serde_json::json!({"decisions":[]});
        if !case["tests"].is_null() {
            ticket["tests"] = case["tests"].clone();
        }
        let base = approval::covered_ticket(&spec::parse(SPEC).unwrap(), &ticket);
        let value = Covered {
            intent: "Export rows.".into(),
            done_when: "Rows work.".into(),
            behavior_choices: "- Rows keep their order.".into(),
            out_of_scope: "".into(),
            known_gaps: None,
            quality_repairs: case["qualityRepairs"].as_str().map(str::to_owned),
            changed_tests: None,
            outside_states: None,
            decisions: vec![("D1".into(), "CSV".into())],
            linked_agreed: false,
            questions: Vec::new(),
            retroactive: None,
            tests: base.tests,
            retractions: Vec::new(),
            evidence: case["evidence"]
                .as_array()
                .into_iter()
                .flatten()
                .enumerate()
                .map(|(n, record)| (n + 1, record.as_str().unwrap().to_owned()))
                .collect(),
            measures: Vec::new(),
            practices: case["practices"]
                .as_array()
                .into_iter()
                .flatten()
                .map(|pair| {
                    (
                        pair[0].as_str().unwrap().to_owned(),
                        pair[1].as_str().unwrap().to_owned(),
                    )
                })
                .collect(),
        };
        let digest = match case["schema"].as_str().unwrap() {
            approval::SCHEMA => value.hash(),
            approval::SCHEMA_V2 => value.hash_v2(),
            other => panic!("unknown schema {other}"),
        };
        assert_eq!(digest, case["expect"].as_str().unwrap(), "{}", case["id"]);
        seen += 1;
    }
    assert_eq!(seen, 16);
}

/// Each case in the approval evidence vectors: an evidence shape, old or new,
/// and what it says about the sample plan (contract §9.3 and §10).
#[test]
fn approval_evidence_vectors_contract() {
    use approval::PlanVerdict;
    let text = include_str!("../../../../conformance/vectors/signing/approval-evidence.jsonl");
    let covered = Covered {
        intent: "Export rows.".into(),
        done_when: "Rows work.".into(),
        behavior_choices: "- Rows keep their order.".into(),
        out_of_scope: "".into(),
        known_gaps: None,
        quality_repairs: None,
        changed_tests: None,
        outside_states: None,
        decisions: vec![("D1".into(), "CSV".into())],
        linked_agreed: false,
        questions: Vec::new(),
        retroactive: None,
        tests: Some(Tests {
            required: true,
            skip_reason: None,
        }),
        retractions: Vec::new(),
        evidence: Vec::new(),
        measures: Vec::new(),
        practices: Vec::new(),
    };
    assert_ne!(covered.hash(), covered.hash_v2());
    let mut seen = 0;
    for line in text.lines().filter(|line| !line.trim().is_empty()) {
        let case: serde_json::Value = serde_json::from_str(line).unwrap();
        let id = case["id"].as_str().unwrap();
        let evidence: Vec<adlc_base::EvidenceRef> = case["evidence"]
            .as_array()
            .unwrap()
            .iter()
            .map(|entry| adlc_base::EvidenceRef {
                name: entry["name"].as_str().unwrap().into(),
                digest: match entry["digest"].as_str().unwrap() {
                    "$v3" => covered.hash(),
                    "$v2" => covered.hash_v2(),
                    "$checks" => format!("sha256:{}", "c".repeat(64)),
                    digest => digest.into(),
                },
            })
            .collect();
        let legacy = case["beforeCutoff"].as_bool().unwrap();
        let got = match adlc_base::approval_evidence(&evidence) {
            None => "not-an-approval",
            Some(evidence) => match approval::plan_verdict(&evidence, legacy, &covered) {
                PlanVerdict::Covers => "covers",
                PlanVerdict::NotCovered => "not-covered",
                PlanVerdict::NewerSchema(schema) => {
                    assert_eq!(Some(schema.as_str()), evidence.schema, "{id}");
                    "newer-schema"
                }
            },
        };
        assert_eq!(got, case["expect"], "{id}");
        seen += 1;
    }
    assert_eq!(seen, 25);
}

/// Each case in the approval record vectors: the `current-approval.json` that an approval
/// from a source writes, and that the record keeps its source until the agent is told
/// (contract §13).
#[test]
fn approval_record_vectors_pass() {
    let text = include_str!("../../../../conformance/vectors/run-state/approval-record.jsonl");
    let covered = gaps_covered("None.", "One writer.");
    let mut seen = 0;
    for line in text.lines().filter(|line| !line.trim().is_empty()) {
        let case: serde_json::Value = serde_json::from_str(line).unwrap();
        let id = case["id"].as_str().unwrap();
        let source = case["source"].as_str().unwrap();
        seen += 1;
        let Some(record) = case["expect"].get("record") else {
            assert_eq!(case["expect"]["unknown"], true, "{id}");
            assert_eq!(approval::Origin::parse(source), None, "{id}");
            continue;
        };
        let origin = approval::Origin::parse(source).unwrap_or_else(|| panic!("{id}"));
        assert_eq!(origin.as_str(), source, "{id}");
        let state = adlc_conformance::target_scratch!(&format!("approval-record-{id}"));
        let approval::State::Ask { id: question, .. } =
            approval::decide(&state, &covered, &[]).unwrap()
        else {
            panic!("{id}: expected an approval request");
        };
        approval::record_approval(&state, &covered, origin).unwrap();
        if case["ownerCheck"] == "not-verified" {
            approval::mark_not_verified(&state).unwrap();
        }
        // The core's later check of the approved plan keeps the record and its source.
        assert!(matches!(
            approval::decide(&state, &covered, &[(question.as_str(), "approve")]).unwrap(),
            approval::State::Approved
        ));
        let path = state.join("current-approval.json");
        let mut written: serde_json::Value =
            serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
        assert_eq!(written["id"], question.as_str(), "{id}");
        written.as_object_mut().unwrap().remove("id");
        assert_eq!(&written, record, "{id}");
        assert_eq!(
            approval::untold(&state),
            Some(approval::Untold {
                id: question.clone(),
                origin
            }),
            "{id}"
        );
        approval::mark_told(&state, &question).unwrap();
        assert_eq!(approval::untold(&state), None, "{id}");
        let told: serde_json::Value =
            serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
        assert_eq!(told["source"], source, "{id}");
        assert_eq!(told["told"], true, "{id}");
    }
    assert_eq!(seen, 12);
}
