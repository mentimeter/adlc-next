//! A built-in mutator that fails to initialize the same way twice gives a tool error.
//! Every other failure keeps its refusal, and no tool error is a pass.
use super::{PLAIN, RUN, SIGNATURE, Scenario};
use crate::{
    PackError, changes, manifest,
    mutation::{Checked, MutationOutcome, checked_with_packs},
    steps::Verdict,
};
use adlc_evidence::{
    MUTATION_TOOL_ERROR_REASON, MUTATION_TOOL_ERROR_SCHEMA, MutationToolError,
    MutationToolErrorKind, MutationToolErrorStage,
};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{cell::Cell, fs, time::Duration};

/// The text of the synthetic asset failure.
const MISSING: &str = "Synthetic pack asset is missing.";

/// A pack with checks only. It has no rules and no grammar, so it has no mutator.
const CHECKS: &str = r#"{"schema":"adlc.pack/1","id":"checks","files":["**/*.unit"],"testFiles":["tests/**"],"test":{"command":null,"results":null},"staticChecks":[],"grammars":[]}"#;
/// A pack with rules and no grammar. It has no mutator.
const RULES_ONLY: &str = r#"{"schema":"adlc.pack/1","id":"rules-only","files":["**/*.unit"],"testFiles":["tests/**"],"test":{"command":null,"results":null},"staticChecks":[],"grammars":[],"rules":"rules.json"}"#;
/// A pack with a grammar and no rules. It has no mutator.
const GRAMMAR_ONLY: &str = r#"{"schema":"adlc.pack/1","id":"grammar-only","files":["**/*.unit"],"testFiles":["tests/**"],"test":{"command":null,"results":null},"staticChecks":[],"grammars":[{"files":["**/*.other"],"wasm":"syntax.wasm"}]}"#;
/// A pack with a mutator that owns no file of the change.
const UNRELATED: &str = r#"{"schema":"adlc.pack/1","id":"unrelated","files":["**/*.none"],"testFiles":["tests/**"],"test":{"command":null,"results":null},"staticChecks":[],"grammars":[{"files":["**/*.other"],"wasm":"syntax.wasm"}],"rules":"rules.json"}"#;
/// A pack with a mutator that owns only the tests of the change.
const TESTS_ONLY: &str = r#"{"schema":"adlc.pack/1","id":"tests-only","files":["tests/**"],"testFiles":["tests/**"],"test":{"command":null,"results":null},"staticChecks":[],"grammars":[{"files":["**/*.other"],"wasm":"syntax.wasm"}],"rules":"rules.json"}"#;
/// A pack that owns the source of the change as its tests. Listed first, it is the owner.
const CLAIMS: &str = r#"{"schema":"adlc.pack/1","id":"claims","files":["src/**"],"testFiles":["src/**"],"test":{"command":null,"results":null},"staticChecks":[],"grammars":[]}"#;

/// What one read of the failing asset gives.
enum Read {
    Healthy,
    Missing(&'static str),
    Garbage,
}

/// The time that the call has for a second attempt.
#[derive(PartialEq)]
enum Time {
    Left,
    Gone,
    /// The time ends while the second attempt reads the failing asset.
    EndsInRetry,
}

/// The longest that a call takes to reach its first read of the failing asset.
const RETRY_WINDOW: Duration = Duration::from_secs(3);

/// What the call does with explained.json, the list of the explained survivors.
#[derive(PartialEq)]
enum List {
    /// The call leaves the file as it was, byte for byte. Without a file, it writes none.
    Kept,
    /// The call leaves no file.
    Cleared,
}

/// The refusal that a row expects.
enum Refusal {
    /// The mutator's own failure, as before.
    Own,
    /// Another refusal, with this cause.
    Cause(&'static str),
    /// Another refusal, without a cause.
    Other,
}

enum Expect {
    /// A tool error at `stage`. `prior` gives the completed and the pending mutants that it
    /// records, from the count of mutants in the saved result.
    ToolError {
        stage: MutationToolErrorStage,
        prior: fn(u64) -> (u64, u64),
    },
    Passed,
    Refused(Refusal),
}

struct Row {
    name: &'static str,
    /// The run, and what an earlier call saved. Without one, the row leaves no trace, so it
    /// shares one run without mutants with the other such rows.
    scenario: Option<fn() -> Scenario>,
    /// The saved result of a shared run that passed without mutants, after this edit. The
    /// row leaves no other trace in that run.
    saved: Option<fn(&mut Value)>,
    /// mutation.json of the run during the call, when the row has one.
    notes: Option<fn() -> Value>,
    /// The text of explained.json before the call, when the row writes one. Without it, a
    /// shared run has no list, and a run of the row keeps its own.
    earlier: Option<fn() -> String>,
    list: List,
    /// What the run folder holds before the call, beside the fields above.
    before: fn(&Scenario),
    /// Whether the Rust pack checks the change too.
    mixed: bool,
    /// The synthetic packs in their order, each with its id and its manifest.
    packs: &'static [(&'static str, &'static str)],
    /// The pack and its asset whose reads `reads` decides.
    fails: (&'static str, &'static str),
    /// Whether the packs are the built-in packs.
    trusted: bool,
    time: Time,
    /// Whether the core requires tests for the run, beside the ticket.
    tests_required: bool,
    /// The count of calls. Each call gives the same result and leaves the same files.
    calls: usize,
    /// Whether test-first proved failing tests at HEAD, so changed code without mutants
    /// passes with a notice.
    proven: bool,
    /// What each read of the failing asset gives, by its zero-based number.
    reads: fn(usize) -> Read,
    /// What happens in the checkout during the first failed read.
    during: fn(&Scenario),
    /// The count of reads of the failing asset, when the row fixes it.
    reads_made: Option<usize>,
    expect: Expect,
}

fn unmatched() -> Scenario {
    Scenario::new(false)
}

fn mutants() -> Scenario {
    Scenario::new(true)
}

/// A run whose saved result holds survivors that mutation.json does not explain.
fn unexplained_survivors() -> Scenario {
    let scenario = Scenario::new(true);
    assert!(matches!(scenario.check(true), Verdict::NotReady { .. }));
    scenario
}

/// A run that passed on explained survivors. Its saved result is the edit of the result
/// of that pass.
fn passed_on_explanations(edit: fn(&mut Value)) -> Scenario {
    let scenario = unexplained_survivors();
    let report = scenario.report();
    let notes = json!({
        "schema":"adlc.mutation-notes/1",
        "explanations":report["mutants"].as_array().unwrap().iter().map(|m| json!({
            "mutant":m["id"],"reason":"Synthetic baseline accepts each supported mutant."
        })).collect::<Vec<_>>()
    });
    fs::write(
        scenario
            .scratch
            .path
            .join(".adlc/changes")
            .join(RUN)
            .join("mutation.json"),
        notes.to_string(),
    )
    .unwrap();
    assert_eq!(scenario.check(true), Verdict::Pass);
    assert!(!crate::mutation::explained_survivors(&scenario.state).is_empty());
    let mut report = scenario.report();
    edit(&mut report);
    fs::write(
        scenario.state.join("mutation/result.json"),
        report.to_string(),
    )
    .unwrap();
    scenario
}

/// A run that passed on explained survivors, with one more mutant that is pending.
fn explained_and_pending() -> Scenario {
    passed_on_explanations(|report| {
        let mut pending = report["mutants"][0].clone();
        pending["id"] = json!("pending");
        pending["outcome"] = json!("pending");
        report["mutants"].as_array_mut().unwrap().push(pending);
    })
}

/// A run that passed on explained survivors, with the first of them pending again.
fn listed_survivor_pending_again() -> Scenario {
    passed_on_explanations(|report| report["mutants"][0]["outcome"] = json!("pending"))
}

/// A run whose sealed ticket requires no tests.
fn no_tests_required() -> Scenario {
    let scenario = Scenario::new(false);
    let top = &scenario.scratch.path;
    let path = top.join(".adlc/changes").join(RUN).join("ticket.json");
    let mut ticket: Value = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
    ticket["tests"] = json!({"required":false,"skipReason":"Synthetic check-only change"});
    fs::write(path, ticket.to_string()).unwrap();
    crate::test_record::thaw(&scenario.state).unwrap();
    crate::test_record::accept_planner_ticket(top, RUN, &scenario.state).unwrap();
    // Model a build that checked this ticket, so mutation sees no change since build.
    changes::save_built(
        &scenario.state,
        &changes::snapshot(top, &scenario.state).unwrap(),
    )
    .unwrap();
    scenario
}

/// A run whose saved result passed with changed code without a mutant.
fn passed_without_mutants() -> Scenario {
    let added = format!("{SIGNATURE}    let _trusted = trusted;\n");
    let scenario =
        Scenario::with_lib_change(true, None, None, None, Some((SIGNATURE, added.as_str())));
    assert!(scenario.check_totals(true).unwrap()["nothingToMutate"].is_string());
    scenario
}

/// A run whose code uses a changed test file, with no saved result.
fn code_uses_a_test_file() -> Scenario {
    let added = format!("pub mod tests;\n{SIGNATURE}");
    let scenario =
        Scenario::with_lib_change(true, None, None, None, Some((SIGNATURE, added.as_str())));
    fs::write(
        scenario.scratch.path.join("src/tests.rs"),
        "pub fn doubled(value_cents: u32) -> u32 {\n    value_cents * 2\n}\n",
    )
    .unwrap();
    scenario
}

fn invalid_saved_result() -> Scenario {
    let scenario = Scenario::new(false);
    fs::create_dir_all(scenario.state.join("mutation")).unwrap();
    fs::write(scenario.state.join("mutation/result.json"), "{").unwrap();
    scenario
}

/// A run whose test command fails now, without the test run of build.
fn failing_test_command() -> Scenario {
    let scenario = Scenario::new(true);
    fs::remove_file(scenario.scratch.path.join(".git/green")).unwrap();
    fs::remove_file(scenario.state.join("build-baseline.json")).unwrap();
    scenario
}

fn nothing(_: &Scenario) {}

/// A journal of an interrupted mutant whose source already holds the original.
fn leave_a_restore_journal(scenario: &Scenario) {
    let state = scenario.state.join("mutation");
    fs::create_dir_all(&state).unwrap();
    let original = fs::read(scenario.scratch.path.join("src/value.unit")).unwrap();
    fs::write(state.join("restore.bin"), &original).unwrap();
    fs::write(
        state.join("restore.json"),
        json!({
            "file":"src/value.unit",
            "originalSha256":adlc_evidence::lower_hex(&Sha256::digest(&original)),
        })
        .to_string(),
    )
    .unwrap();
}

fn change_a_source_file(scenario: &Scenario) {
    fs::write(
        scenario.scratch.path.join("src/value.unit"),
        "edited source\n",
    )
    .unwrap();
}

fn change_a_watched_test(scenario: &Scenario) {
    fs::write(
        scenario.scratch.path.join("tests/new.rs"),
        "// Edited during the load.\n",
    )
    .unwrap();
}

/// A saved result as the first version of the check wrote it.
fn first_version(saved: &mut Value) {
    let fields = saved.as_object_mut().unwrap();
    fields.retain(|field, _| {
        [
            "schema",
            "key",
            "testCommand",
            "mutants",
            "skipped",
            "unmatched",
        ]
        .contains(&field.as_str())
    });
}

/// A saved result with `count` surviving mutants.
fn survivors(saved: &mut Value, count: usize) {
    saved["mutants"] = (0..count)
        .map(|n| {
            json!({
                "id":format!("survivor-{n}"),"file":"src/value.unit","line":n + 1,
                "original":"+","replacement":"-","outcome":"survived",
            })
        })
        .collect();
}

/// The entry that a passing check lists for mutant `n` of [`survivors`] with `reason`.
fn listed(n: usize, reason: &str) -> Value {
    json!({
        "mutant":format!("survivor-{n}"),"path":"src/value.unit","line":n + 1,
        "original":"+","replacement":"-","reason":reason,
    })
}

/// explained.json as a passing check writes it for the first `count` mutants of
/// [`survivors`], after `edit`.
fn listed_text(count: usize, edit: fn(&mut Value)) -> String {
    let mut list = json!((0..count).map(|n| listed(n, REASON)).collect::<Vec<_>>());
    edit(&mut list);
    list.to_string()
}

fn two_listed() -> String {
    listed_text(2, |_| {})
}

fn explained_file(scenario: &Scenario) -> std::path::PathBuf {
    scenario.state.join("mutation/explained.json")
}

/// A run that passed without mutants. The row then edits its saved result.
fn passed_run() -> Scenario {
    let scenario = Scenario::new(false);
    scenario.check_totals(false).unwrap();
    scenario
}

/// Two listed survivors and a pending mutant, so the next call loads the mutator again.
fn survivors_and_pending(saved: &mut Value) {
    survivors(saved, 2);
    saved["mutants"]
        .as_array_mut()
        .unwrap()
        .push(json!({"id":"pending","file":"src/value.unit","outcome":"pending"}));
}

/// The key of the assets reads the grammar. Then each load cannot read it.
fn load_cannot_read(n: usize) -> Read {
    if n == 0 { Read::Healthy } else { missing(n) }
}

fn line_base(scenario: &Scenario) -> std::path::PathBuf {
    scenario.state.join(crate::mutation::LINE_BASE_FILE)
}

/// A run whose changed file of the pack `plain` is a link to a file outside the repository.
#[cfg(unix)]
fn linked_source() -> Scenario {
    let scenario = Scenario::new(false);
    let top = &scenario.scratch.path;
    std::os::unix::fs::symlink(
        std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("Cargo.toml"),
        top.join("src/link.unit"),
    )
    .unwrap();
    // Model a build that checked the link, so mutation sees no change since build.
    changes::save_built(
        &scenario.state,
        &changes::snapshot(top, &scenario.state).unwrap(),
    )
    .unwrap();
    scenario
}

/// mutation.json with `reason` for the first `count` mutants of [`survivors`].
fn explain(count: usize, reason: &str) -> Value {
    json!({
        "schema":"adlc.mutation-notes/1",
        "explanations":(0..count)
            .map(|n| json!({"mutant":format!("survivor-{n}"),"reason":reason}))
            .collect::<Vec<_>>(),
    })
}

const REASON: &str = "Synthetic baseline accepts each supported mutant.";
/// [`REASON`] as mutation.json can hold it. The check lists it without the spaces.
const SPACED: &str = "  Synthetic baseline accepts each supported mutant. ";
/// The most survivors that a run can explain.
const CAP: usize = crate::mutation::MAX_EXPLAINED;

fn other_notes_schema() -> Value {
    json!({"schema":"adlc.mutation-notes/0","explanations":[]})
}

/// A saved result with one killed and one pending mutant.
fn killed_and_pending(saved: &mut Value) {
    saved["mutants"] = json!([
        {"id":"first","file":"src/value.unit","outcome":"killed"},
        {"id":"second","file":"src/value.unit","outcome":"pending"},
    ]);
}

/// [`killed_and_pending`], with the classic baseline that makes the kill count.
fn verified_kill_and_pending(saved: &mut Value) {
    killed_and_pending(saved);
    saved["baselineMs"] = json!(10);
}

/// The key of the assets reads the grammar. Then each load fails.
fn engine_refuses(n: usize) -> Read {
    if n == 0 { Read::Healthy } else { Read::Garbage }
}

fn none(_: u64) -> (u64, u64) {
    (0, 0)
}

fn healthy(_: usize) -> Read {
    Read::Healthy
}

fn missing(_: usize) -> Read {
    Read::Missing(MISSING)
}

/// A skip preflight keeps the prior result and explanations on both success and refusal.
pub(super) fn skip_preflight_rows() {
    for (name, make, edit, passes) in [
        (
            "no result",
            unmatched as fn() -> Scenario,
            nothing as fn(&Scenario),
            true,
        ),
        ("valid result", passed_without_mutants, nothing, true),
        (
            "valid explanations",
            || passed_on_explanations(|_| {}),
            nothing,
            true,
        ),
        (
            "explained and pending",
            explained_and_pending,
            nothing,
            true,
        ),
        ("invalid result", invalid_saved_result, nothing, false),
        (
            "malformed result",
            passed_without_mutants,
            |scenario| {
                let path = scenario.state.join("mutation/result.json");
                let mut result: Value = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
                result["key"] = Value::Null;
                fs::write(path, result.to_string()).unwrap();
            },
            false,
        ),
        (
            "unexplained survivors",
            unexplained_survivors,
            nothing,
            false,
        ),
        (
            "mismatched explanations",
            listed_survivor_pending_again,
            nothing,
            false,
        ),
        (
            "orphan explanations",
            unmatched,
            |scenario| {
                fs::create_dir_all(scenario.state.join("mutation")).unwrap();
                fs::write(explained_file(scenario), "[]").unwrap();
            },
            false,
        ),
        #[cfg(unix)]
        (
            "symlink result",
            passed_without_mutants,
            |scenario| {
                let state = scenario.state.join("mutation");
                fs::remove_file(state.join("result.json")).unwrap();
                std::os::unix::fs::symlink(state.join("summary.json"), state.join("result.json"))
                    .unwrap();
            },
            false,
        ),
        (
            "orphan restore backup",
            passed_without_mutants,
            |scenario| {
                fs::write(
                    scenario.state.join("mutation/restore.bin"),
                    "synthetic backup",
                )
                .unwrap();
            },
            false,
        ),
        #[cfg(unix)]
        (
            "symlink restore journal",
            passed_without_mutants,
            |scenario| {
                std::os::unix::fs::symlink(
                    "missing-synthetic-journal",
                    scenario.state.join("mutation/restore.json"),
                )
                .unwrap();
            },
            false,
        ),
        (
            "ordinary not-run",
            passed_without_mutants,
            |scenario| {
                let path = scenario.state.join("mutation/result.json");
                let mut result: Value = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
                result["skipped"].as_array_mut().unwrap().push(json!({
                "file":"tests/helper.rs","reason":"test file that code uses","usedBy":"src/lib.rs"
            }));
                fs::write(path, result.to_string()).unwrap();
            },
            false,
        ),
        (
            "changed test",
            passed_without_mutants,
            |scenario| {
                fs::write(
                    scenario.scratch.path.join("tests/new.rs"),
                    "// Changed synthetic test.\n",
                )
                .unwrap();
            },
            false,
        ),
        (
            "changed source",
            passed_without_mutants,
            |scenario| {
                fs::write(
                    scenario.scratch.path.join("src/lib.rs"),
                    "// Changed synthetic source.\n",
                )
                .unwrap();
            },
            false,
        ),
    ] {
        let scenario = make();
        edit(&scenario);
        let state = scenario.state.join("mutation");
        let files = [
            "result.json",
            "explained.json",
            "totals.json",
            "summary.json",
            "preview.json",
            "restore.json",
            "restore.bin",
        ];
        let before: Vec<_> = files
            .iter()
            .map(|name| fs::read(state.join(name)).ok())
            .collect();
        let source = changes::snapshot(&scenario.scratch.path, &scenario.state).unwrap();
        let actual = crate::mutation::check_skip_preflight(&scenario.ctx());
        assert_eq!(actual.is_ok(), passes, "{name}: {actual:?}");
        if name == "changed test" {
            assert!(
                matches!(&actual, Err(Verdict::NotReady { message, .. }) if message.contains("cannot be protected")),
                "{actual:?}"
            );
        }
        let after: Vec<_> = files
            .iter()
            .map(|name| fs::read(state.join(name)).ok())
            .collect();
        assert_eq!(after, before, "{name}: mutation records changed");
        #[cfg(unix)]
        if matches!(name, "symlink result" | "symlink restore journal") {
            let file = if name == "symlink result" {
                "result.json"
            } else {
                "restore.json"
            };
            assert!(
                fs::symlink_metadata(state.join(file))
                    .unwrap()
                    .file_type()
                    .is_symlink()
            );
        }
        assert_eq!(
            changes::snapshot(&scenario.scratch.path, &scenario.state).unwrap(),
            source,
            "{name}: checkout changed"
        );
    }
}

const ASSET: MutationToolErrorStage = MutationToolErrorStage::PackAsset;
const LOAD: MutationToolErrorStage = MutationToolErrorStage::MutatorLoad;

/// The rows of the tool error: a built-in mutator that fails to load twice is a tool error
/// and never a pass, and each other failure keeps its refusal.
pub(super) fn rows() {
    // A row that names only its own fields is a built-in pack with a mutator, which owns a
    // changed file, and whose grammar is missing at every read. Its run is the shared run
    // without mutants, with time left.
    let base = || Row {
        name: "",
        scenario: None,
        saved: None,
        notes: None,
        earlier: None,
        list: List::Kept,
        before: nothing,
        mixed: false,
        packs: &[("plain", PLAIN)],
        fails: ("plain", "syntax.wasm"),
        trusted: true,
        time: Time::Left,
        tests_required: true,
        calls: 1,
        proven: false,
        reads: missing,
        during: nothing,
        reads_made: None,
        expect: Expect::Refused(Refusal::Own),
    };
    let tool_error = |stage| Expect::ToolError { stage, prior: none };
    let rows = [
        Row {
            name: "the asset read fails twice",
            reads_made: Some(2),
            expect: tool_error(ASSET),
            ..base()
        },
        Row {
            name: "the engine refuses the grammar twice",
            reads: |_| Read::Garbage,
            // One read for the key of the assets, then one for each load.
            reads_made: Some(3),
            expect: tool_error(LOAD),
            ..base()
        },
        Row {
            name: "the asset read fails once",
            scenario: Some(unmatched),
            reads: |n| if n == 0 { missing(n) } else { Read::Healthy },
            expect: Expect::Passed,
            ..base()
        },
        Row {
            name: "the engine refuses the grammar once",
            scenario: Some(unmatched),
            reads: |n| if n == 1 { Read::Garbage } else { Read::Healthy },
            expect: Expect::Passed,
            ..base()
        },
        Row {
            name: "the second attempt fails in another way",
            reads: |n| {
                if n == 0 {
                    Read::Missing("Another synthetic failure.")
                } else {
                    missing(n)
                }
            },
            reads_made: Some(2),
            ..base()
        },
        Row {
            name: "the engine refuses the grammar, then its read fails",
            reads: |n| if n == 2 { missing(n) } else { Read::Garbage },
            reads_made: Some(3),
            ..base()
        },
        Row {
            name: "a pack that is not built in",
            trusted: false,
            reads_made: Some(1),
            ..base()
        },
        Row {
            name: "no time is left for a second attempt",
            time: Time::Gone,
            reads_made: Some(1),
            ..base()
        },
        Row {
            name: "the time of the call ends during the second attempt",
            time: Time::EndsInRetry,
            reads_made: Some(2),
            ..base()
        },
        Row {
            name: "a restore journal appears during the load",
            scenario: Some(unmatched),
            during: leave_a_restore_journal,
            ..base()
        },
        Row {
            name: "a source file changes during the load",
            scenario: Some(unmatched),
            during: change_a_source_file,
            expect: Expect::Refused(Refusal::Cause("code-changed")),
            ..base()
        },
        Row {
            name: "a watched test changes during the load",
            scenario: Some(unmatched),
            during: change_a_watched_test,
            expect: Expect::Refused(Refusal::Cause("tests-changed")),
            ..base()
        },
        Row {
            name: "the saved result holds an unexplained survivor",
            scenario: Some(unexplained_survivors),
            mixed: true,
            ..base()
        },
        Row {
            name: "the saved result passed without mutants",
            scenario: Some(passed_without_mutants),
            mixed: true,
            expect: tool_error(ASSET),
            ..base()
        },
        Row {
            name: "code uses a changed test file",
            scenario: Some(code_uses_a_test_file),
            mixed: true,
            ..base()
        },
        Row {
            name: "the saved result is not valid",
            scenario: Some(invalid_saved_result),
            expect: Expect::Refused(Refusal::Other),
            ..base()
        },
        Row {
            name: "a pass listed its explained survivors, and one more mutant is pending",
            scenario: Some(explained_and_pending),
            mixed: true,
            reads: engine_refuses,
            expect: Expect::ToolError {
                stage: LOAD,
                prior: |total| (total - 1, 1),
            },
            ..base()
        },
        Row {
            name: "a listed survivor is pending again in the saved result",
            scenario: Some(listed_survivor_pending_again),
            mixed: true,
            reads: load_cannot_read,
            ..base()
        },
        Row {
            name: "the list is the explained survivors of the saved result, twice",
            saved: Some(|saved| survivors(saved, 2)),
            notes: Some(|| explain(2, REASON)),
            earlier: Some(two_listed),
            calls: 2,
            expect: tool_error(ASSET),
            ..base()
        },
        Row {
            name: "mutation.json holds the listed reasons with spaces around them",
            saved: Some(|saved| survivors(saved, 2)),
            notes: Some(|| explain(2, SPACED)),
            earlier: Some(two_listed),
            expect: tool_error(ASSET),
            ..base()
        },
        Row {
            name: "explained survivors that no pass listed",
            saved: Some(|saved| survivors(saved, 2)),
            notes: Some(|| explain(2, REASON)),
            ..base()
        },
        Row {
            name: "the list holds a mutant that the saved result no longer holds",
            saved: Some(|saved| survivors(saved, 1)),
            notes: Some(|| explain(2, REASON)),
            earlier: Some(two_listed),
            ..base()
        },
        Row {
            name: "the list lacks an explained survivor of the saved result",
            saved: Some(|saved| survivors(saved, 2)),
            notes: Some(|| explain(2, REASON)),
            earlier: Some(|| listed_text(1, |_| {})),
            ..base()
        },
        Row {
            name: "a listed survivor has another reason now, twice",
            saved: Some(|saved| survivors(saved, 2)),
            notes: Some(|| {
                let mut notes = explain(2, REASON);
                notes["explanations"][1]["reason"] = json!("Another synthetic reason.");
                notes
            }),
            earlier: Some(two_listed),
            calls: 2,
            ..base()
        },
        Row {
            name: "a listed survivor has no reason now",
            saved: Some(|saved| survivors(saved, 2)),
            notes: Some(|| explain(1, REASON)),
            earlier: Some(two_listed),
            ..base()
        },
        Row {
            name: "the list is not JSON, twice",
            saved: Some(|_| {}),
            earlier: Some(|| "[".into()),
            calls: 2,
            ..base()
        },
        Row {
            name: "the list is not a list",
            saved: Some(|_| {}),
            earlier: Some(|| listed(0, REASON).to_string()),
            ..base()
        },
        Row {
            name: "the list is empty, which no check writes",
            saved: Some(|_| {}),
            earlier: Some(|| "[]".into()),
            ..base()
        },
        Row {
            name: "the list cannot be read",
            saved: Some(|_| {}),
            before: |scenario| fs::create_dir(explained_file(scenario)).unwrap(),
            ..base()
        },
        Row {
            name: "a listed entry has one more field",
            saved: Some(|saved| survivors(saved, 2)),
            notes: Some(|| explain(2, REASON)),
            earlier: Some(|| listed_text(2, |list| list[0]["note"] = json!("more"))),
            ..base()
        },
        Row {
            name: "a listed entry lacks a field",
            saved: Some(|saved| {
                survivors(saved, 2);
                saved["mutants"][1].as_object_mut().unwrap().remove("line");
            }),
            notes: Some(|| explain(2, REASON)),
            earlier: Some(|| {
                listed_text(2, |list| {
                    list[1].as_object_mut().unwrap().remove("line");
                })
            }),
            ..base()
        },
        Row {
            name: "a listed reason has spaces around it",
            saved: Some(|saved| survivors(saved, 2)),
            notes: Some(|| explain(2, SPACED)),
            earlier: Some(|| listed_text(2, |list| list[1]["reason"] = json!(SPACED))),
            ..base()
        },
        Row {
            name: "the list holds the same entries in other bytes",
            saved: Some(|saved| survivors(saved, 2)),
            notes: Some(|| explain(2, REASON)),
            earlier: Some(|| format!("{}\n", two_listed())),
            ..base()
        },
        Row {
            name: "a list without a saved result, twice",
            earlier: Some(two_listed),
            calls: 2,
            ..base()
        },
        Row {
            name: "an empty list without a saved result",
            earlier: Some(|| "[]".into()),
            ..base()
        },
        Row {
            name: "a restore journal appears, with explained survivors listed",
            scenario: Some(passed_run),
            saved: Some(|saved| survivors(saved, 2)),
            notes: Some(|| explain(2, REASON)),
            earlier: Some(two_listed),
            during: leave_a_restore_journal,
            ..base()
        },
        Row {
            name: "a source file changes, with explained survivors listed",
            scenario: Some(passed_run),
            saved: Some(|saved| survivors(saved, 2)),
            notes: Some(|| explain(2, REASON)),
            earlier: Some(two_listed),
            during: change_a_source_file,
            expect: Expect::Refused(Refusal::Cause("code-changed")),
            ..base()
        },
        Row {
            name: "a pack that is not built in, with explained survivors listed",
            saved: Some(|saved| survivors(saved, 2)),
            notes: Some(|| explain(2, REASON)),
            earlier: Some(two_listed),
            list: List::Cleared,
            trusted: false,
            ..base()
        },
        Row {
            name: "the ticket requires no tests, with explained survivors listed",
            scenario: Some(no_tests_required),
            earlier: Some(two_listed),
            list: List::Cleared,
            tests_required: false,
            reads_made: Some(0),
            expect: Expect::Passed,
            ..base()
        },
        Row {
            name: "the saved result is an empty object",
            saved: Some(|saved| *saved = json!({})),
            ..base()
        },
        Row {
            name: "the saved result has another schema",
            saved: Some(|saved| saved["schema"] = json!("adlc.mutation-result/0")),
            ..base()
        },
        Row {
            name: "the saved result has no key",
            saved: Some(|saved| saved["key"] = Value::Null),
            ..base()
        },
        Row {
            name: "the saved result has no list of mutants",
            saved: Some(|saved| {
                saved.as_object_mut().unwrap().remove("mutants");
            }),
            ..base()
        },
        Row {
            name: "the mutants of the saved result are not a list",
            saved: Some(|saved| saved["mutants"] = json!({})),
            ..base()
        },
        Row {
            name: "a saved mutant has an unknown outcome",
            saved: Some(|saved| {
                killed_and_pending(saved);
                saved["mutants"][0]["outcome"] = json!("decided");
            }),
            ..base()
        },
        Row {
            name: "a saved mutant has no outcome",
            saved: Some(|saved| {
                killed_and_pending(saved);
                saved["mutants"][1]
                    .as_object_mut()
                    .unwrap()
                    .remove("outcome");
            }),
            ..base()
        },
        Row {
            name: "a saved mutant has no id",
            saved: Some(|saved| {
                killed_and_pending(saved);
                saved["mutants"][0].as_object_mut().unwrap().remove("id");
            }),
            ..base()
        },
        Row {
            name: "a saved mutant has no file",
            saved: Some(|saved| {
                killed_and_pending(saved);
                saved["mutants"][1].as_object_mut().unwrap().remove("file");
            }),
            ..base()
        },
        Row {
            name: "a skipped file of the saved result has no reason",
            saved: Some(|saved| saved["skipped"] = json!([{"file":"tests/new.rs"}])),
            ..base()
        },
        Row {
            name: "a test file that code uses names no code file",
            saved: Some(|saved| {
                saved["skipped"] = json!([
                    {"file":"src/tests.rs","reason":crate::test_imports::USED_REASON}
                ]);
            }),
            ..base()
        },
        Row {
            name: "the skipped files of the saved result are not a list",
            saved: Some(|saved| saved["skipped"] = json!("none")),
            ..base()
        },
        Row {
            name: "the no-mutants reason of the saved result is not text",
            saved: Some(|saved| saved["noMutants"] = json!(true)),
            ..base()
        },
        Row {
            name: "a saved result without mutants",
            saved: Some(|_| {}),
            expect: tool_error(ASSET),
            ..base()
        },
        Row {
            name: "a saved result of an older binary",
            saved: Some(|saved| saved["binaryVersion"] = json!("0.0.1+older")),
            expect: tool_error(ASSET),
            ..base()
        },
        Row {
            name: "a saved result of the first version of the check",
            saved: Some(first_version),
            expect: tool_error(ASSET),
            ..base()
        },
        Row {
            name: "a verified kill and a pending mutant of this key",
            saved: Some(verified_kill_and_pending),
            reads: engine_refuses,
            expect: Expect::ToolError {
                stage: LOAD,
                prior: |_| (1, 1),
            },
            ..base()
        },
        Row {
            name: "a kill without the baseline of this key",
            saved: Some(killed_and_pending),
            reads: engine_refuses,
            expect: Expect::ToolError {
                stage: LOAD,
                prior: |_| (0, 2),
            },
            ..base()
        },
        Row {
            name: "a verified kill of another key",
            saved: Some(|saved| {
                verified_kill_and_pending(saved);
                saved["key"] = json!("sha256:other");
            }),
            reads: engine_refuses,
            expect: tool_error(LOAD),
            ..base()
        },
        Row {
            name: "a verified kill, and the asset read fails before the key is known",
            saved: Some(verified_kill_and_pending),
            expect: tool_error(ASSET),
            ..base()
        },
        Row {
            name: "the rules of a pack with a mutator cannot be read",
            fails: ("plain", "rules.json"),
            reads_made: Some(2),
            expect: tool_error(ASSET),
            ..base()
        },
        Row {
            name: "the manifest of a pack with a mutator cannot be read",
            fails: ("plain", "pack.json"),
            reads_made: Some(1),
            ..base()
        },
        Row {
            name: "the manifest of a pack without a mutator cannot be read",
            packs: &[("plain", PLAIN), ("checks", CHECKS)],
            fails: ("checks", "pack.json"),
            reads_made: Some(1),
            ..base()
        },
        Row {
            name: "the rules of a pack without a grammar cannot be read",
            packs: &[("plain", PLAIN), ("rules-only", RULES_ONLY)],
            fails: ("rules-only", "rules.json"),
            ..base()
        },
        Row {
            name: "the grammar of a pack without rules cannot be read",
            packs: &[("plain", PLAIN), ("grammar-only", GRAMMAR_ONLY)],
            fails: ("grammar-only", "syntax.wasm"),
            ..base()
        },
        Row {
            name: "a pack with a mutator that owns no changed file",
            packs: &[("plain", PLAIN), ("unrelated", UNRELATED)],
            fails: ("unrelated", "syntax.wasm"),
            ..base()
        },
        Row {
            name: "a pack with a mutator that owns only changed tests",
            packs: &[("plain", PLAIN), ("tests-only", TESTS_ONLY)],
            fails: ("tests-only", "syntax.wasm"),
            ..base()
        },
        Row {
            name: "another pack owns the changed file of the pack as its test",
            packs: &[("claims", CLAIMS), ("plain", PLAIN)],
            ..base()
        },
        Row {
            name: "the saved result holds more explained survivors than a run can explain",
            saved: Some(|saved| survivors(saved, CAP + 1)),
            notes: Some(|| explain(CAP + 1, REASON)),
            earlier: Some(|| listed_text(CAP + 1, |_| {})),
            expect: Expect::Refused(Refusal::Cause("mutants-survived")),
            ..base()
        },
        Row {
            name: "the saved result holds as many explained survivors as a run can explain",
            saved: Some(|saved| survivors(saved, CAP)),
            notes: Some(|| explain(CAP, REASON)),
            earlier: Some(|| listed_text(CAP, |_| {})),
            expect: tool_error(ASSET),
            ..base()
        },
        Row {
            name: "a saved survivor has a blank reason",
            saved: Some(|saved| survivors(saved, 1)),
            notes: Some(|| explain(1, "  ")),
            ..base()
        },
        Row {
            name: "mutation.json has another schema, with a saved result",
            saved: Some(|_| {}),
            notes: Some(other_notes_schema),
            expect: Expect::Refused(Refusal::Other),
            ..base()
        },
        Row {
            name: "mutation.json has another schema, without a saved result",
            notes: Some(other_notes_schema),
            expect: Expect::Refused(Refusal::Other),
            ..base()
        },
        Row {
            name: "the line base of the run names no git object",
            before: |scenario| fs::write(line_base(scenario), "not an object\n").unwrap(),
            expect: Expect::Refused(Refusal::Other),
            ..base()
        },
        Row {
            name: "the line base of the run cannot be read",
            before: |scenario| fs::create_dir(line_base(scenario)).unwrap(),
            expect: Expect::Refused(Refusal::Other),
            ..base()
        },
        Row {
            name: "the line base of the run names a tree",
            before: |scenario| {
                let tree = adlc_evidence::subject(&scenario.scratch.path, "HEAD", None)
                    .unwrap()
                    .git_tree;
                fs::write(line_base(scenario), tree).unwrap();
            },
            expect: tool_error(ASSET),
            ..base()
        },
        #[cfg(unix)]
        Row {
            name: "a changed file of the pack is a link out of the repository",
            scenario: Some(linked_source),
            expect: Expect::Refused(Refusal::Other),
            ..base()
        },
        Row {
            name: "the saved result has a no-mutants reason beside mutants",
            saved: Some(|saved| {
                killed_and_pending(saved);
                saved["noMutants"] = json!("No mutants on changed lines: src/value.unit:1.");
            }),
            ..base()
        },
        Row {
            name: "the no-mutants reason of the saved result is empty",
            saved: Some(|saved| saved["noMutants"] = json!("")),
            ..base()
        },
        Row {
            name: "the no-mutants reason of a saved result that passed with a notice is empty",
            saved: Some(|saved| {
                saved["noMutants"] = json!("");
                saved["noMutantLines"] = json!({"src/value.unit":[1]});
            }),
            proven: true,
            ..base()
        },
        Row {
            name: "a saved result that passed with a notice",
            saved: Some(|saved| {
                saved["noMutants"] = json!("No mutants on changed lines: src/value.unit:1.");
                saved["noMutantLines"] = json!({"src/value.unit":[1]});
            }),
            proven: true,
            expect: tool_error(ASSET),
            ..base()
        },
        Row {
            name: "the listed survivors of this key stay listed",
            saved: Some(survivors_and_pending),
            notes: Some(|| explain(2, REASON)),
            earlier: Some(two_listed),
            reads: load_cannot_read,
            expect: Expect::ToolError {
                stage: ASSET,
                prior: |_| (2, 1),
            },
            ..base()
        },
        Row {
            name: "the listed survivors are of another key",
            saved: Some(|saved| {
                survivors_and_pending(saved);
                saved["key"] = json!("sha256:other");
            }),
            notes: Some(|| explain(2, REASON)),
            earlier: Some(two_listed),
            reads: load_cannot_read,
            expect: tool_error(ASSET),
            ..base()
        },
        Row {
            name: "explained survivors of another key that no pass listed",
            saved: Some(|saved| {
                survivors_and_pending(saved);
                saved["key"] = json!("sha256:other");
            }),
            notes: Some(|| explain(2, REASON)),
            reads: load_cannot_read,
            ..base()
        },
        // A mutator that cannot load runs no baseline, so its tool error says nothing about
        // the tests. The same run refuses on its baseline when the mutator loads.
        Row {
            name: "the test command fails, and the mutator cannot load",
            scenario: Some(failing_test_command),
            mixed: true,
            expect: tool_error(ASSET),
            ..base()
        },
        Row {
            name: "the test command fails with a healthy mutator",
            scenario: Some(failing_test_command),
            mixed: true,
            reads: healthy,
            expect: Expect::Refused(Refusal::Cause("baseline-failed")),
            ..base()
        },
        Row {
            name: "mutants survive with a healthy mutator",
            scenario: Some(mutants),
            mixed: true,
            reads: healthy,
            expect: Expect::Refused(Refusal::Cause("mutants-survived")),
            ..base()
        },
    ];
    let shared = unmatched();
    let passed = unmatched();
    passed.check_totals(false).unwrap();
    let passed_result = passed.report();
    for row in rows {
        let name = row.name;
        let own = row.scenario.map(|scenario| scenario());
        let scenario = own.as_ref().unwrap_or(match row.saved {
            Some(_) => &passed,
            None => &shared,
        });
        let top = &scenario.scratch.path;
        let state = scenario.state.join("mutation");
        if let Some(edit) = row.saved {
            let mut result = match &own {
                Some(own) => own.report(),
                None => passed_result.clone(),
            };
            edit(&mut result);
            fs::write(state.join("result.json"), result.to_string()).unwrap();
        }
        let list = explained_file(scenario);
        // A shared run keeps no list of the row before.
        if own.is_none() {
            let _ = fs::remove_file(&list);
            let _ = fs::remove_dir(&list);
        }
        if let Some(text) = row.earlier {
            fs::create_dir_all(&state).unwrap();
            fs::write(&list, text()).unwrap();
        }
        (row.before)(scenario);
        let listed = || (fs::read(&list).ok(), list.exists());
        let earlier = listed();
        let notes = top.join(".adlc/changes").join(RUN).join("mutation.json");
        if let Some(text) = row.notes {
            fs::write(&notes, text().to_string()).unwrap();
        }
        let saved = fs::read(state.join("result.json")).ok();
        let summary = fs::read(state.join("summary.json")).ok();
        let source = changes::snapshot(top, &scenario.state).unwrap();
        let mut packs: Vec<_> = row
            .packs
            .iter()
            .map(|(id, text)| manifest::parse(id, text).unwrap())
            .collect();
        if row.mixed {
            packs.push(
                manifest::builtin()
                    .unwrap()
                    .iter()
                    .find(|pack| pack.id == "rust")
                    .unwrap()
                    .clone(),
            );
        }
        for call in 0..row.calls {
            let name = format!("{name}, call {call}");
            // A row that spends the time budget reads the manual clock, so setup time cannot
            // spend it before the row reaches the failing asset.
            let manual = (row.time != Time::Left).then(adlc_base::clock::Manual::new);
            let _manual_guard = manual.as_ref().map(adlc_base::clock::Manual::install);
            let mut ctx = scenario.ctx();
            match row.time {
                Time::Left => {}
                Time::Gone => ctx.deadline = adlc_base::clock::now(),
                Time::EndsInRetry => ctx.deadline = adlc_base::clock::now() + RETRY_WINDOW,
            }
            ctx.tests_required = row.tests_required;
            if row.proven {
                ctx.frozen_at = Some(
                    adlc_evidence::subject(top, "HEAD", None)
                        .unwrap()
                        .git_commit,
                );
            }
            let deadline = ctx.deadline;
            let reads = Cell::new(0);
            let read = |pack: &manifest::Pack, asset: &str| {
                let Some((_, manifest)) = row.packs.iter().find(|(id, _)| *id == pack.id) else {
                    return Ok(manifest::builtin_file(&pack.id, asset)
                        .expect("embedded fixture asset")
                        .to_vec());
                };
                if (pack.id.as_str(), asset) == row.fails {
                    let n = reads.get();
                    reads.set(n + 1);
                    match (row.reads)(n) {
                        Read::Healthy => {}
                        Read::Garbage => return Ok(b"not a module".to_vec()),
                        Read::Missing(text) => {
                            if n == 0 {
                                (row.during)(scenario);
                            } else if row.time == Time::EndsInRetry {
                                let left =
                                    deadline.saturating_duration_since(adlc_base::clock::now());
                                if let Some(clock) = &manual {
                                    clock.advance(left);
                                } else {
                                    std::thread::sleep(left);
                                }
                            }
                            return Err(PackError::new(text, "Synthetic next action."));
                        }
                    }
                }
                Ok(match asset {
                    "pack.json" => manifest.as_bytes().to_vec(),
                    "rules.json" => br#"{"schema":"adlc.rules/1","rules":[]}"#.to_vec(),
                    "syntax.wasm" => manifest::builtin_file("rust", "rust.wasm")
                        .unwrap()
                        .to_vec(),
                    _ => panic!("{name}: unexpected synthetic asset {asset}"),
                })
            };
            let (checked, trace) =
                crate::trace::recording(|| checked_with_packs(&ctx, &packs, row.trusted, read));
            if let Some(count) = row.reads_made {
                assert_eq!(reads.get(), count, "{name}");
            }
            match row.list {
                List::Kept => assert_eq!(listed(), earlier, "{name}"),
                List::Cleared => assert_eq!(listed(), (None, false), "{name}"),
            }
            match &row.expect {
                &Expect::ToolError { stage, prior } => {
                    let Ok(Checked::ToolError { evidence, error }) = checked else {
                        panic!("{name}: {checked:?}")
                    };
                    let total = saved
                        .as_ref()
                        .map(|bytes| serde_json::from_slice::<Value>(bytes).unwrap())
                        .map_or(0, |saved| saved["mutants"].as_array().unwrap().len() as u64);
                    let (completed, pending) = prior(total);
                    assert_eq!(
                        evidence,
                        MutationToolError {
                            schema: MUTATION_TOOL_ERROR_SCHEMA.into(),
                            kind: MutationToolErrorKind::BuiltinMutatorInit,
                            stage,
                            pack: row.fails.0.into(),
                            attempts: 2,
                            reason: MUTATION_TOOL_ERROR_REASON.into(),
                            tree: adlc_evidence::subject(top, "HEAD", None).unwrap().git_tree,
                            restoration_verified: true,
                            prior_completed: completed,
                            prior_pending: pending,
                        },
                        "{name}"
                    );
                    assert_eq!(evidence.shape_problem(), None, "{name}");
                    // The call left the saved result, the summary and the source as they were.
                    assert_eq!(fs::read(state.join("result.json")).ok(), saved, "{name}");
                    assert_eq!(fs::read(state.join("summary.json")).ok(), summary, "{name}");
                    assert!(!state.join("totals.json").exists(), "{name}");
                    assert!(!state.join("restore.json").exists(), "{name}");
                    assert_eq!(
                        changes::snapshot(top, &scenario.state).unwrap(),
                        source,
                        "{name}"
                    );
                    // A caller that reads only totals or a verdict gets the refusal, not a pass.
                    let again = || Checked::ToolError {
                        evidence: evidence.clone(),
                        error: error.clone(),
                    };
                    assert!(
                        matches!(
                            again().totals().map_err(Verdict::from),
                            Err(Verdict::NotReady { .. })
                        ),
                        "{name}"
                    );
                    assert!(
                        matches!(again().outcome(), MutationOutcome::ToolError(same) if same == evidence),
                        "{name}"
                    );
                }
                Expect::Passed => {
                    let Ok(Checked::Passed(totals)) = checked else {
                        panic!("{name}: {checked:?}")
                    };
                    assert!(totals.get("notRun").is_none(), "{name}: {totals}");
                }
                Expect::Refused(refusal) => {
                    let Err(Verdict::NotReady { message, .. }) = checked else {
                        panic!("{name}: {checked:?}")
                    };
                    match refusal {
                        Refusal::Own => assert!(message.contains(MISSING), "{name}: {message}"),
                        Refusal::Cause(cause) => {
                            assert!(trace.causes.contains(cause), "{name}: {message}")
                        }
                        Refusal::Other => assert!(!message.contains(MISSING), "{name}: {message}"),
                    }
                }
            }
        }
        if row.notes.is_some() {
            fs::remove_file(&notes).unwrap();
        }
        // A shared run keeps no line base of the row.
        if own.is_none() {
            let _ = fs::remove_file(line_base(scenario));
            let _ = fs::remove_dir(line_base(scenario));
            let _ = fs::remove_dir(&list);
        }
    }
}
