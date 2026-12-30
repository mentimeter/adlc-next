//! Text that ADLC writes must pass each check that reads it later.
//!
//! Each family below calls the real writer, then the real reader. A row that fails is a defect
//! in ADLC: it wrote text that ADLC itself refuses.
//!
//! Left out, because no ADLC check reads the text: the plan approval question. The harness
//! shows it, and ADLC reads no part of it later. ADLC's own commit subjects are covered by the
//! step walk test, because a refused subject shows as a refusal at the next `done`.

use crate::pull_request_step::{body, follow_ups, guide};
use serde_json::{Value, json};
use std::path::Path;

const RUN: &str = "T-01M9ZK3V7Q4X8N2B6D0R5WJ1YH";

#[test]
fn text_that_adlc_writes_passes_the_checks_that_read_it() {
    let mut failures = Vec::new();
    failures.extend(footer_rows());
    failures.extend(run_record_rows());
    failures.extend(premortem_cover_rows());
    failures.extend(fixer_brief_rows());
    failures.extend(run_field_rows());
    assert!(
        failures.is_empty(),
        "ADLC wrote text that a later ADLC check refuses:\n{}",
        failures.join("\n")
    );
}

/// The footer that ADLC adds to the pull request description, in each combination of the
/// findings it lists, the status lines it adds and the mutation state, against the description
/// check that reads the whole description when ADLC saves it.
///
/// Each of the seven switches is a fact that ADLC reads from the run. Every subset is a row.
/// The mutation switches only change the rules: ADLC's footer says nothing about mutation, and
/// the check must not mistake any line of it for a claim.
fn footer_rows() -> Vec<String> {
    const SWITCHES: [&str; 7] = [
        "disputed finding",
        "design change",
        "follow-up",
        "status lines",
        "mutation off",
        "mutation incomplete",
        "mutation error superseded",
    ];
    let top = crate::testutil::temp_repo("round-trip-footer");
    let runs = crate::testutil::temp_dir("round-trip-footer-runs");
    let mut failures = Vec::new();
    for subset in 0..(1_u32 << SWITCHES.len()) {
        let on = |index: usize| subset & (1 << index) != 0;
        let name = match SWITCHES
            .iter()
            .enumerate()
            .filter(|(index, _)| on(*index))
            .map(|(_, name)| *name)
            .collect::<Vec<_>>()
        {
            names if names.is_empty() => "footer: nothing to list".to_owned(),
            names => format!("footer: {}", names.join(" + ")),
        };
        let dir = runs.join(format!("run-{subset}"));
        std::fs::create_dir_all(&dir).unwrap();

        let mut findings: Vec<(&str, &str, &str, &str, Option<&str>)> = Vec::new();
        if on(0) {
            findings.push((
                "R1",
                "disputed",
                "high",
                "Overflow.",
                Some("The value is capped."),
            ));
        }
        if on(1) {
            findings.push((
                "R2",
                "not-fixed",
                "high",
                "The export times out.",
                Some("design-change: The export runs in the request."),
            ));
        }
        if on(2) {
            findings.push(("R3", "follow-up", "low", "Name the limit.", None));
        }
        if !findings.is_empty() {
            crate::review_findings::tests::write_state(&dir, "review", &findings);
        }

        let mut st: crate::state::RunState = serde_json::from_value(json!({
            "run": RUN, "request": "Synthetic request", "session": "s-1", "open": 0,
            "status": "open", "flail": {}, "waiting_for": "agent", "questions": [],
            "answers": [],
        }))
        .unwrap();
        let mut checks = Vec::new();
        let mut status_lines = Vec::new();
        if on(3) {
            st.flaky_tests.insert(
                0,
                vec![json!({
                    "step": "build", "failed": ["tests::one"], "command": "cargo test",
                    "rerun": "cargo test",
                })],
            );
            st.leader_decisions = vec![crate::state::LeaderDecision {
                wait: "D1".into(),
                action: "answer".into(),
                choice: "CSV".into(),
                session: "lead-1".into(),
                reason: "The owner wants CSV.".into(),
                at: 10,
            }];
            std::fs::write(
                dir.join("signals.json"),
                json!({"base":null,"signals":[],"steps":[],"notRun":[],"reviewers":[],"size":"full"})
                    .to_string(),
            )
            .unwrap();
            checks.push(crate::build_steps::HeldCheck {
                line: "Check 1 changed after the owner approved the plan. The approved check is `true`."
                    .into(),
                key: "check 1: a".into(),
            });
            status_lines.extend(crate::run_record::flaky_lines(&st));
            status_lines.push(guide::LEADER_DECIDED.to_owned());
        }
        crate::state::save_atomic(&dir, &st).unwrap();

        let author = "Synthetic change.\n";
        let full =
            match guide::body_with_footer(&top, &dir, RUN, None, author, false, &checks, None, &[])
            {
                Ok(full) => full,
                Err(refusal) => {
                    failures.push(format!(
                        "{name}: ADLC could not build the footer: {} {}",
                        refusal.message, refusal.next
                    ));
                    continue;
                }
            };
        // The row must hold what it names, or it proves nothing.
        let ids = crate::review_findings::ids(&dir);
        let mut missing: Vec<&str> = status_lines
            .iter()
            .map(String::as_str)
            .filter(|line| !full.contains(line))
            .collect();
        // A disputed finding is in the run records and never in the footer.
        let shown = findings.iter().filter(|f| f.1 != "disputed").count();
        if shown != ids.len() || !full.contains(follow_ups::FOOTER_START) && !ids.is_empty() {
            missing.push("the findings or the footer start");
        }
        if full.contains("Overflow.") || full.contains("R1") {
            failures.push(format!(
                "{name}: the footer shows a disputed finding: {full}"
            ));
            continue;
        }
        if !missing.is_empty() {
            failures.push(format!("{name}: the footer lacks {missing:?}: {full}"));
            continue;
        }

        let rules = body::Rules {
            finding_ids: ids,
            mutation_off: on(4),
            mutation_incomplete: on(5),
            mutation_error_superseded: on(6),
            ..body::Rules::default()
        };
        let report = body::check(&full, &rules);
        if !report.refusals.is_empty() {
            failures.push(format!(
                "{name}: the check refuses {}. The description:\n{full}",
                body::list(&report.refusals)
            ));
        }
    }
    // A changed test file that passes on the base and is not proof is listed in the footer.
    let dir = runs.join("run-passes-on-base");
    std::fs::create_dir_all(&dir).unwrap();
    let st: crate::state::RunState = serde_json::from_value(json!({
        "run": RUN, "request": "Synthetic request", "session": "s-1", "open": 0,
        "status": "open", "flail": {}, "waiting_for": "agent", "questions": [],
        "answers": [],
    }))
    .unwrap();
    crate::state::save_atomic(&dir, &st).unwrap();
    std::fs::write(
        dir.join("base-proof.json"),
        json!({
            "schema": "adlc.base-proof/1",
            "kind": "test-report",
            "baseResults": [
                {"path": "tests/a.rs", "result": "passes", "label": "passes on base, not proof"},
                {"path": "tests/b.rs", "result": "fails"}
            ]
        })
        .to_string(),
    )
    .unwrap();
    match guide::body_with_footer(
        &top,
        &dir,
        RUN,
        None,
        "Synthetic change.\n",
        false,
        &[],
        None,
        &[],
    ) {
        Ok(full) => {
            let line = "`tests/a.rs` (passes on base, not proof)";
            if !full.contains(line) {
                failures.push(format!("passes on base: the footer lacks {line}: {full}"));
            }
            let report = body::check(&full, &body::Rules::default());
            if !report.refusals.is_empty() {
                failures.push(format!(
                    "passes on base: the check refuses {}. The description:\n{full}",
                    body::list(&report.refusals)
                ));
            }
        }
        Err(refusal) => failures.push(format!(
            "passes on base: ADLC could not build the footer: {} {}",
            refusal.message, refusal.next
        )),
    }
    failures
}

/// What the run record commit folds, read back by the checks that run after it: the readers of
/// the folded files, the run record check and the extra plan files check.
fn run_record_rows() -> Vec<String> {
    use crate::run_record;
    // (row name, the folded files of each record commit, in order)
    type Rows<'a> = &'a [(&'a str, &'a [&'a [(&'a str, &'a str)]])];
    let rows: Rows = &[
        (
            "every folded name in one record",
            &[&[
                (
                    "questions.json",
                    r#"[{"id":"D2","text":"Which name?","options":[]}]"#,
                ),
                (
                    "mutation.json",
                    r#"{"schema":"adlc.mutation/1","off":false}"#,
                ),
                ("review-verdicts.json", r#"{"verdicts":[{"id":"F1"}]}"#),
                ("second-opinion-verdicts.json", r#"{"verdicts":[]}"#),
                ("review-fixes.json", r#"{"fixes":[{"id":"F1"}]}"#),
                ("second-opinion-fixes.json", r#"{"fixes":[{"id":"S1"}]}"#),
                (
                    "premortem.json",
                    r#"{"items":[{"kind":"ambiguity","text":"A risk."}]}"#,
                ),
                (
                    "premortem-cover.json",
                    r#"{"schema":"adlc.premortem-cover/1","items":[{"item":1,"status":"covered","by":"A test."}]}"#,
                ),
                ("review-eval-1.json", r#"{"findings":[]}"#),
                ("review-r1-tests.json", r#"{"findings":[{"id":"F1"}]}"#),
                (
                    "review-r2-second-opinion.json",
                    r#"{"findings":[{"id":"S1"}]}"#,
                ),
                ("review-r1-review-fix1.json", r#"{"findings":[]}"#),
                (
                    "review-r1-rust.error-handling.json",
                    r#"{"findings":[{"id":"P1"}]}"#,
                ),
            ]],
        ),
        (
            "a second record keeps the first one's files",
            &[
                &[(
                    "questions.json",
                    r#"[{"id":"D2","text":"Which name?","options":[]}]"#,
                )],
                &[("review-r1-tests.json", r#"{"findings":[{"id":"F1"}]}"#)],
                &[("review-verdicts.json", r#"{"verdicts":[{"id":"F1"}]}"#)],
            ],
        ),
        (
            "an empty file is dropped, not kept",
            &[&[
                ("premortem.json", r#"{"items":[]}"#),
                ("review-r1-tests.json", r#"{"findings":[{"id":"F1"}]}"#),
            ]],
        ),
    ];
    let mut failures = Vec::new();
    for (name, records) in rows {
        let name = format!("run record: {name}");
        let repo = crate::testutil::temp_repo("round-trip-run-record");
        let top: &Path = &repo;
        let git = |args: &[&str]| crate::testutil::git(top, args).unwrap();
        let folder = top.join(".adlc/changes/T-1");
        std::fs::create_dir_all(&folder).unwrap();
        std::fs::write(folder.join("ticket.json"), r#"{"id":"T-1"}"#).unwrap();
        std::fs::write(folder.join("spec.md"), "Synthetic spec\n").unwrap();
        git(&["add", "-A"]);
        git(&["commit", "-q", "--no-gpg-sign", "-m", "Run files"]);
        let mut st: crate::state::RunState = serde_json::from_value(json!({
            "run": "T-1", "request": "Synthetic request", "session": "s-1", "open": 0,
            "status": "open", "flail": {}, "waiting_for": "agent", "questions": [],
            "answers": [],
        }))
        .unwrap();
        st.branch = Some("master".into());
        let mut expected: Vec<(&str, &str)> = Vec::new();
        for (index, files) in records.iter().enumerate() {
            for (file, text) in *files {
                std::fs::write(folder.join(file), text).unwrap();
                expected.push((file, text));
            }
            git(&["add", "-A"]);
            git(&["commit", "-q", "--no-gpg-sign", "-m", "Run files"]);
            if let Err(refusal) = run_record::write(top, &mut st) {
                failures.push(format!(
                    "{name}: record {}: ADLC could not write it: {} {}",
                    index + 1,
                    refusal.message,
                    refusal.next
                ));
                break;
            }
            let written = st.run_record.clone();
            // The checks that run at each later `done`.
            if let Err(refusal) = crate::plan_hygiene::check(top, "T-1", written.as_ref()) {
                failures.push(format!(
                    "{name}: record {}: the extra plan files check refuses: {}",
                    index + 1,
                    refusal.message
                ));
            }
            if let Err(refusal) = run_record::check_unwritten(top, "T-1", written.as_ref()) {
                failures.push(format!(
                    "{name}: record {}: the run record check refuses: {}",
                    index + 1,
                    refusal.message
                ));
            }
            // Every folded file reads back with the value that was written.
            for (file, text) in &expected {
                let Some(kept) = adlc_evidence::run_data::folded_value(text.as_bytes()) else {
                    continue;
                };
                let read = adlc_evidence::run_data::read_run_file(&folder, file)
                    .and_then(|bytes| serde_json::from_slice::<Value>(&bytes).ok());
                if read.as_ref() != Some(&kept) {
                    failures.push(format!(
                        "{name}: record {}: {file} reads back as {read:?}, not {kept}",
                        index + 1
                    ));
                }
            }
            // Writing again changes nothing: the record is stable.
            let tip = git(&["rev-parse", "HEAD"]);
            match run_record::write(top, &mut st) {
                Ok(None) => {}
                other => failures.push(format!(
                    "{name}: record {}: a second write made {other:?}",
                    index + 1
                )),
            }
            if git(&["rev-parse", "HEAD"]) != tip {
                failures.push(format!("{name}: record {}: HEAD moved", index + 1));
            }
        }
    }
    failures
}

/// The cover record of the premortem. The builder writes the file, so the text that ADLC writes
/// is the example in its instruction, and the copy it saves after the check.
fn premortem_cover_rows() -> Vec<String> {
    use crate::premortem_step::{COVER_FILE, ITEMS_FILE, acted_on, covered, require_cover};
    let mut failures = Vec::new();
    for (name, items) in [("one item", 1_usize), ("two items", 2), ("three items", 3)] {
        let name = format!("premortem cover: {name}");
        let repo = crate::testutil::temp_repo("round-trip-cover");
        let top: &Path = &repo;
        let state_dir = crate::testutil::temp_dir("round-trip-cover-state");
        let accepted: Vec<Value> = (1..=items)
            .map(|n| json!({"kind":"ambiguity","text":format!("Synthetic risk {n}.")}))
            .collect();
        std::fs::write(
            state_dir.join(ITEMS_FILE),
            json!({"schema":"adlc.premortem/1","source":"harness","items":accepted}).to_string(),
        )
        .unwrap();

        // With no cover record, the refusal teaches the format. Its example must pass.
        let refusal = require_cover(top, &state_dir, "T-1").unwrap_err();
        let example = refusal
            .next
            .find("{\"schema\"")
            .and_then(|start| {
                let text = &refusal.next[start..];
                text.find("}]}").map(|end| &text[..end + 3])
            })
            .and_then(|text| serde_json::from_str::<Value>(text).ok());
        let Some(mut example) = example else {
            failures.push(format!(
                "{name}: the refusal holds no example record: {}",
                refusal.next
            ));
            continue;
        };
        // The example shows two entries. A run with `items` items repeats its first entry.
        let entries = example["items"].as_array().cloned().unwrap_or_default();
        let shaped: Vec<Value> = (1..=items)
            .map(|n| {
                let mut entry = entries[(n - 1) % entries.len()].clone();
                entry["item"] = json!(n);
                entry
            })
            .collect();
        example["items"] = json!(shaped);
        if let Err(error) = covered(&example, items) {
            failures.push(format!("{name}: ADLC's own example is refused: {error}"));
            continue;
        }

        // The builder writes the record and leaves it uncommitted. ADLC checks it and keeps a
        // copy for the run stats.
        let folder = top.join(".adlc/changes/T-1");
        std::fs::create_dir_all(&folder).unwrap();
        std::fs::write(folder.join(COVER_FILE), example.to_string()).unwrap();
        if let Err(refusal) = require_cover(top, &state_dir, "T-1") {
            failures.push(format!(
                "{name}: the check refuses the example: {}",
                refusal.message
            ));
            continue;
        }
        match acted_on(&state_dir) {
            // The example covers items 1 and 3 and dismisses item 2.
            Ok(count) if count == items.div_ceil(2) as u64 => {}
            other => failures.push(format!("{name}: the saved copy reads back as {other:?}")),
        }

        // At the finish, ADLC takes the file into run state and writes the record. A feedback
        // round then reads the taken copy.
        std::fs::write(folder.join("ticket.json"), r#"{"id":"T-1"}"#).unwrap();
        crate::testutil::git(top, &["add", "--", ".adlc/changes/T-1/ticket.json"]).unwrap();
        crate::testutil::git(top, &["commit", "-q", "--no-gpg-sign", "-m", "Ticket"]).unwrap();
        let mut st: crate::state::RunState = serde_json::from_value(json!({
            "run": "T-1", "request": "Synthetic request", "session": "s-1", "open": 0,
            "status": "open", "flail": {}, "waiting_for": "agent", "questions": [],
            "answers": [],
        }))
        .unwrap();
        st.branch = Some("master".into());
        let taken = crate::git::discover(top)
            .map_err(|e| e.message)
            .and_then(|repo| {
                crate::engine::take_step_files(&repo, &state_dir, &mut st, "build")
                    .map_err(|refusal| refusal.message)
            });
        if let Err(message) = taken {
            failures.push(format!("{name}: ADLC could not take the file: {message}"));
            continue;
        }
        if let Err(refusal) = crate::run_record::write(top, &mut st) {
            failures.push(format!(
                "{name}: ADLC could not write the record: {}",
                refusal.message
            ));
            continue;
        }
        if folder.join(COVER_FILE).exists() {
            failures.push(format!("{name}: the finish left the cover record behind"));
            continue;
        }
        // A feedback round has the items and the taken copy, but not the copy of the first check.
        let again = crate::testutil::temp_dir("round-trip-cover-state-again");
        std::fs::copy(state_dir.join(ITEMS_FILE), again.join(ITEMS_FILE)).unwrap();
        std::fs::create_dir_all(again.join("run-files")).unwrap();
        std::fs::copy(
            state_dir.join("run-files").join(COVER_FILE),
            again.join("run-files").join(COVER_FILE),
        )
        .unwrap();
        if let Err(refusal) = require_cover(top, &again, "T-1") {
            failures.push(format!(
                "{name}: a build after the finish cannot read the taken record: {}",
                refusal.message
            ));
        }
    }
    failures
}

/// The fixer brief of each review kind. ADLC writes the reply example in the brief, the fixer
/// writes the reply file, and ADLC's reply check reads it.
fn fixer_brief_rows() -> Vec<String> {
    use adlc_review::{
        findings::{Finding, Severity},
        fix::{Left, parse_reply},
        state::{self, State},
        step::{self, Kind},
    };
    let mut failures = Vec::new();
    for kind in [Kind::Review, Kind::SecondOpinion] {
        let name = format!("fixer brief: {}", kind.id());
        let dir = crate::testutil::temp_dir("round-trip-fixer-brief");
        let tree = "0".repeat(40);
        let finding = Finding {
            id: format!("{}1-correctness-1", kind.id_prefix()),
            reviewer: "correctness".into(),
            severity: Severity::High,
            path: "src/a.rs".into(),
            line: 1,
            text: "Synthetic bug".into(),
            problem: None,
            impact: None,
            fix: None,
            risk: None,
            tag: None,
            merged: vec![],
        };
        let confirmed = vec![finding.clone()];
        let state: State = match serde_json::from_value(json!({
            "schema": "adlc.review/1",
            "round": 1,
            "phase": "fixing",
            "from": tree.clone(),
            "to": tree.clone(),
            "documents_from": tree,
            "snapshot_commit": null,
            "reviewers": [],
            "may_write": ["src/**"],
            "frozen": [],
            "results": [],
            "history": [],
            "verdicts": [],
            "follow_ups": [],
            "confirmed": confirmed.clone(),
            "evidence": [],
            "owner_reason": null,
            "final_fix": false,
        })) {
            Ok(state) => state,
            Err(error) => {
                failures.push(format!("{name}: the fixing state is invalid: {error}"));
                continue;
            }
        };
        if let Err(error) = state::save_kind(&dir, &state, kind) {
            failures.push(format!("{name}: ADLC could not save the state: {error}"));
            continue;
        }
        let handoff = match step::dispatch_kind(&dir, kind) {
            Ok(Some(handoff)) if handoff.role == "fixer" => handoff,
            Ok(Some(handoff)) => {
                failures.push(format!(
                    "{name}: ADLC dispatched {} instead of a fixer",
                    handoff.role
                ));
                continue;
            }
            Ok(None) => {
                failures.push(format!("{name}: ADLC dispatched no fixer"));
                continue;
            }
            Err(error) => {
                failures.push(format!("{name}: ADLC could not build the brief: {error}"));
                continue;
            }
        };
        let brief = handoff.brief;
        let fixes = kind.file("-fixes.json");
        for required in [
            fixes.as_str(),
            "only when you leave a finding",
            "When you fixed every finding, write no reply file.",
        ] {
            if !brief.contains(required) {
                failures.push(format!("{name}: the brief lacks {required:?}: {brief}"));
            }
        }
        let other = if kind == Kind::Review {
            "second-opinion-fixes.json"
        } else {
            "review-fixes.json"
        };
        if brief.contains(other) {
            failures.push(format!("{name}: the brief names {other}: {brief}"));
        }
        let example = brief
            .find("{\"notFixed\"")
            .and_then(|start| {
                let text = &brief[start..];
                text.find("}]}").map(|end| &text[..end + 3])
            })
            .map(|text| text.replace("the finding id", &finding.id));
        let Some(example) = example else {
            failures.push(format!("{name}: the brief holds no reply example: {brief}"));
            continue;
        };
        match parse_reply(example.as_bytes(), &confirmed, false) {
            Ok(left) => {
                let expected = vec![Left {
                    id: finding.id.clone(),
                    reason: "needs-owner: what the fix needs and why the plan does not cover it"
                        .into(),
                }];
                if left != expected {
                    failures.push(format!("{name}: the brief example reads back as {left:?}"));
                }
            }
            Err(error) => failures.push(format!(
                "{name}: ADLC refuses the reply example from its own brief: {error}"
            )),
        }
    }
    failures
}

const TICKET: &str = include_str!("../../adlc-ticket/tests/fixtures/tickets/good/basic.json");
const SPEC: &str = include_str!("../../adlc-ticket/tests/fixtures/specs/listed.md");

/// The run fields that ADLC writes into `ticket.json` after the step check. ADLC must not
/// refuse a plan that was clean before the write, and a second write with the same facts must
/// not change a byte.
fn run_field_rows() -> Vec<String> {
    struct Row {
        name: &'static str,
        signals: Value,
        steps: &'static [&'static str],
        size: &'static str,
        behavior: bool,
        baseline: Option<Value>,
    }
    let behavior =
        json!([{"id":"behavior-change","from":"request","reason":"Changes exported rows"}]);
    let rows = [
        Row {
            name: "first write after a behavior change",
            signals: behavior.clone(),
            steps: &["plan", "test-first", "build"],
            size: "full",
            behavior: true,
            baseline: None,
        },
        Row {
            name: "a light change without signals",
            signals: json!([]),
            steps: &["plan", "build"],
            size: "light",
            behavior: false,
            baseline: None,
        },
        Row {
            name: "a deep run with several signals",
            signals: json!([
                {"id":"behavior-change","from":"request","reason":"Changes exported rows"},
                {"id":"outside-dependency","from":"diff","reason":"Adds a package"},
            ]),
            steps: &["plan", "test-first", "build", "review"],
            size: "deep",
            behavior: true,
            baseline: Some(json!({"tests":{"required":true}})),
        },
        Row {
            name: "the judge was unavailable",
            signals: behavior.clone(),
            steps: &["plan", "test-first", "build"],
            size: "standard",
            behavior: true,
            baseline: Some(json!({"judge":"unavailable","tests":{"required":true}})),
        },
        Row {
            name: "a run on a named issue",
            signals: behavior.clone(),
            steps: &["plan", "test-first", "build"],
            size: "full",
            behavior: true,
            baseline: Some(json!({
                "namedIssue":{"ref":"example/project#7","url":"https://example.com/issues/7"},
                "tests":{"required":true},
            })),
        },
        Row {
            name: "a run stacked on another branch",
            signals: behavior.clone(),
            steps: &["plan", "test-first", "build"],
            size: "full",
            behavior: true,
            baseline: Some(json!({
                "stackParent":"feature-a",
                "stackBase":{"branch":"feature-a","tip":"a".repeat(40)},
                "tests":{"required":true},
            })),
        },
        Row {
            name: "a run that keeps its required tests",
            signals: behavior.clone(),
            steps: &["plan", "test-first", "build"],
            size: "full",
            behavior: true,
            baseline: Some(json!({
                "signals":behavior.clone(),
                "steps":["plan","test-first"],
                "tests":{"required":true},
            })),
        },
    ];
    let mut failures = Vec::new();
    for row in rows {
        let name = format!("run fields: {}", row.name);
        let repo = crate::testutil::temp_repo("round-trip-run-fields");
        let top: &Path = &repo;
        let folder = top.join(".adlc/changes").join(RUN);
        std::fs::create_dir_all(&folder).unwrap();
        std::fs::write(folder.join("ticket.json"), TICKET).unwrap();
        std::fs::write(folder.join("spec.md"), SPEC).unwrap();
        let check = || {
            adlc_ticket::plan::check_plan(
                top,
                RUN,
                RUN,
                &adlc_ticket::program::Lookup::from_env(top),
            )
            .map(|_| ())
            .map_err(|problems| {
                problems
                    .iter()
                    .map(|problem| format!("{} {}", problem.message, problem.next))
                    .collect::<Vec<_>>()
                    .join(" | ")
            })
        };
        if let Err(problems) = check() {
            failures.push(format!(
                "{name}: the plan was not clean to start: {problems}"
            ));
            continue;
        }
        let steps: Vec<String> = row.steps.iter().map(|step| (*step).to_owned()).collect();
        let path = folder.join("ticket.json");
        let write = |baseline: Option<&Value>, expected: Option<&str>| {
            adlc_ticket::set_run_fields(
                &path,
                &row.signals,
                &steps,
                row.size,
                row.behavior,
                baseline,
                expected,
            )
        };
        let first = match write(row.baseline.as_ref(), None) {
            Ok(Some(written)) => written,
            other => {
                failures.push(format!(
                    "{name}: ADLC could not write the fields: {other:?}"
                ));
                continue;
            }
        };
        if let Err(problems) = check() {
            failures.push(format!(
                "{name}: the plan was clean before the write and is refused after it: {problems}"
            ));
        }
        // The same facts again, against the baseline that ADLC keeps (its first facts, with the
        // fields it sealed), change no byte.
        let mut kept = row.baseline.clone().unwrap_or_else(|| json!({}));
        for (key, value) in first
            .run_fields()
            .and_then(Value::as_object)
            .into_iter()
            .flatten()
        {
            kept[key] = value.clone();
        }
        match write(Some(&kept), Some(first.sha256())) {
            Ok(Some(again)) if again.sha256() == first.sha256() => {}
            other => failures.push(format!(
                "{name}: a second write with the same facts changed the ticket: {other:?}"
            )),
        }
        if let Err(problems) = check() {
            failures.push(format!(
                "{name}: the plan is refused after the second write: {problems}"
            ));
        }
    }
    failures
}
