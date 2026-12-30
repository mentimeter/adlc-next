//! The `ADLC run report` pull request artifact (contract §6, "`pull-request`: artifacts").
//!
//! ADLC renders one self-contained HTML page from run data only: the ticket at a commit,
//! the diff from the run base, its certificate chain and its review and mutation records. It
//! links the spec and copies none of it, except the planned quality repairs as one line. No
//! model writes any of it.
//! Every value is scrubbed and escaped, and the page loads nothing from outside.
use adlc_review::findings::Severity;
use serde_json::Value;
use std::fmt::Write as _;
use std::path::Path;

/// The artifact name.
pub(crate) const NAME: &str = "ADLC run report";
/// The most files that the page lists. It counts the rest.
pub(crate) const MAX_FILES: usize = 300;

/// One changed file.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct ChangedFile {
    pub path: String,
    /// Added and deleted lines; `None` for a binary file.
    pub lines: Option<(u64, u64)>,
    /// Whether the ticket's scope names the file, or it is in the run's own folder.
    pub planned: bool,
}

/// The note above the list of tool-owned folders.
const TOOL_OWNED: &str = "These folders did not count as the run's changes, because a tool owns them. Committed code that needs a file from them fails in CI.";

/// The data of one page.
#[derive(Debug, Default, Clone)]
pub(crate) struct Report {
    pub title: String,
    /// The commit that the page describes.
    pub commit: String,
    pub commit_url: Option<String>,
    pub spec_url: Option<String>,
    /// The planned quality repairs of a retroactive spec, when the section lists any.
    pub quality_repairs: Option<String>,
    pub issue: Option<(String, Option<String>)>,
    /// The current core-derived size, not the size sealed in the ticket.
    pub size: Option<&'static str>,
    /// The glob of the repository floor that sets the current size, when one does.
    pub level_rule: Option<String>,
    pub scope: Vec<String>,
    /// The ticket or its scope could not be read.
    pub scope_missing: bool,
    pub files: Vec<ChangedFile>,
    /// Whether the diff was read, including an empty diff.
    pub diff_available: bool,
    /// The recorded visual check, when its evidence could be read and validated.
    pub visual: Option<adlc_evidence::visual::VisualEvidence>,
    /// Added registry package versions from supported changed lockfiles, when readable.
    pub added_packages: Option<Vec<crate::advisories::lockfiles::Package>>,
    /// The questions that the run asked and their answers, in the order of the answers.
    pub questions: Vec<QuestionRow>,
    /// The rows of the "Done when" table: what backs each Done-when line, each outside state
    /// and the premortem. Empty without a readable spec (see [`super::evidence_table::rows`]).
    pub evidence: Vec<super::evidence_table::EvidenceRow>,
    /// The follow-ups list: the follow-ups and the not-fixed findings that are not design
    /// changes, highest severity first (see [`super::follow_ups::follow_up_entries`]).
    pub follow_ups: Vec<FollowUpRow>,
    /// The "Run time" and "Added after approval" sections from the run record's stats (see
    /// [`crate::run_stats::block`]), or empty without stats.
    pub stats: String,
    /// The "Review" section from the run record's stats (see [`crate::run_stats::review`]),
    /// or empty without stats. It comes right after Follow-ups.
    pub review: String,
    /// The planned scope line from the run record's stats (see [`crate::run_stats::scope_line`]),
    /// shown in the summary when the page has no detail. Empty without stats scope.
    pub scope_line: String,
    /// The line that ends the page, from the run record's stats.
    pub version: Option<super::version_line::VersionLine>,
    /// Whether the page holds the detail sections after the summary: the change statistics,
    /// what is unusual, the evidence, the files and the other records. The
    /// artifacts level decides (see [`super::artifacts::wants_run_report`]).
    pub detail: bool,
    /// The run's own values of settings and models, from run state (contract §7.2, "Models for
    /// one run", and §12, "Settings for one run").
    pub overrides: Vec<crate::state::RunOverride>,
    /// `(step, result)`, in chain order.
    pub steps: Vec<(String, String)>,
    /// The feedback round of each entry of `steps`: 0 for the main run, 1 for the first
    /// feedback round. An entry without a round counts as the main run.
    pub step_rounds: Vec<u32>,
    /// The notice that mutation testing had nothing to test, from the run's caveats.
    pub mutation_notice: Option<String>,
    /// The review findings that the run did not fix, by group.
    pub findings: Option<Value>,
    pub mutants: Vec<Value>,
    /// The advisory note on large source files that the change makes longer.
    pub large_files: Option<adlc_review::large_files::Advisory>,
    /// The machine was under heavy load at the start of a step: a load of at least 1.0 for
    /// each CPU (contract §7.2, "Run conditions"). A note, not an exception.
    pub heavy_load: bool,
    /// The tool-owned folders that the run's clean checks dropped (contract §9.2, "Folders
    /// that tools own").
    pub tool_owned: Vec<String>,
    /// The flaky passes and the failures that fail the same way on the run base, one line each
    /// (contract §7.2, "Tests outside the change").
    pub tests_outside_change: Vec<String>,
    /// The branch tests at the recorded head that the change after it changed or removed, one
    /// line each, with the restore blob or the removal record (contract §6, "Retroactive mode").
    pub branch_tests: Vec<String>,
    /// The failed checks that ADLC flagged and continued under `test.onFailure: "flag"`,
    /// with their failed tests, commands and failure detail.
    pub flagged_failures: Vec<adlc_evidence::ContinuedFailure>,
    /// The last `build` or `static-checks` check that resolved `test.selection: "auto"`, from
    /// its `test-selection` evidence (contract §6, "`pull-request`: artifacts"). `None` without
    /// the entry; `Some(None)` when the entry cannot be read; `Some(Some((mode, reason)))`
    /// otherwise.
    pub test_selection: Option<Option<(String, Option<String>)>>,
    /// The Test proof summary from the latest passing `base-proof` statement (see
    /// [`super::test_proof::for_run`]).
    pub test_proof: Option<super::test_proof::Summary>,
}

/// How a question got its answer.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum AnswerKind {
    /// The recommended option.
    Recommended,
    /// Another option.
    Option,
    /// Words that are not an option.
    TextInput,
}

/// One answered question of the run.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct QuestionRow {
    /// The phase that asked it, such as `P1 Plan`.
    pub phase: String,
    pub id: String,
    pub text: String,
    pub answer: String,
    /// The owner answered. Any other answer, such as the agent's or a recommended answer
    /// that ADLC recorded, is the agent's.
    pub by_user: bool,
    pub kind: AnswerKind,
}

/// One entry of a findings list: a review finding that the run did not fix.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct FollowUpRow {
    pub id: String,
    /// The severity with its emoji, such as `🟡 low`.
    pub severity: String,
    /// `path:line`, shown when the host has no link.
    pub at: String,
    /// The file name and line, such as `a.rs:3`: the label of the link.
    pub name: String,
    pub url: Option<String>,
    /// Text after the place, such as ` (not in the certified commit)`.
    pub note: String,
    /// The full text, folded under the card.
    pub text: String,
    /// The card's problem: the reviewer's short sentence, else a best-effort short form of
    /// `text`.
    pub problem: String,
    /// The card's "Why it matters" sentence, when the reviewer wrote one.
    pub impact: Option<String>,
    /// The card's "Fix" sentence, when the reviewer wrote one.
    pub fix: Option<String>,
    /// The reason that the run did not fix it.
    pub reason: Option<String>,
}

/// How many of `steps` passed, failed or had another result.
fn step_counts(steps: &[&(String, String)]) -> (usize, usize, usize) {
    let passed = steps
        .iter()
        .filter(|(_, result)| result.starts_with("pass"))
        .count();
    let failed = steps.iter().filter(|(_, result)| result == "fail").count();
    (passed, failed, steps.len() - passed - failed)
}

/// The tag of one step result in the validation overview. An icon gives the result, so it does
/// not depend on color alone: `✓ build`, `✗ review` or `– mutation · off`. Text follows the
/// name only when the result says more than pass.
fn step_tag((step, result): &(String, String), e: &dyn Fn(&str) -> String) -> String {
    let label = e(&step.replace('-', " "));
    if let Some(rest) = result.strip_prefix("pass") {
        let more = rest.trim_start_matches([',', ' ']);
        if more.is_empty() {
            format!("<span class=\"pill ok\">✓ {label}</span>")
        } else {
            format!("<span class=\"pill ok\">✓ {label} · {}</span>", e(more))
        }
    } else if result == "fail" {
        format!("<span class=\"pill bad\">✗ {label}</span>")
    } else {
        let tone = if result == "off" { "off" } else { "warn" };
        format!(
            "<span class=\"pill {tone}\">– {label} · {}</span>",
            e(result)
        )
    }
}

/// The phase label of `step`, such as `P1 Plan`.
fn phase_label(step: &str) -> String {
    adlc_signals::steps::phase(step)
        .and_then(|number| adlc_signals::steps::phase_name(number).map(|name| (number, name)))
        .map_or_else(
            || step.to_owned(),
            |(number, name)| format!("P{number} {name}"),
        )
}

/// The answered questions of `state`, each with the question as the run asked it: the
/// planner's questions, ADLC's planning questions and the settle question. Approval
/// requests are not questions. The last answer to a question counts.
pub(crate) fn questions(state: &crate::state::RunState) -> Vec<QuestionRow> {
    use crate::settle_question as settle;
    let mut rows: Vec<QuestionRow> = Vec::new();
    for answer in &state.answers {
        let id = answer.question.as_str();
        let known = state
            .planning_questions
            .get(id)
            .or_else(|| state.questions.iter().find(|q| q.id == id))
            .map(|q| {
                (
                    q.text.clone(),
                    q.options.clone(),
                    q.recommended.clone(),
                    "plan",
                )
            });
        let settle_question = (id == settle::QUESTION).then(|| {
            (
                "Settle what is still undecided before the approval request, or go on?".to_owned(),
                vec![settle::SETTLE.to_owned(), settle::GO_ON.to_owned()],
                Some(settle::SETTLE.to_owned()),
                "plan-approval",
            )
        });
        let Some((text, options, recommended, step)) = known.or(settle_question) else {
            continue;
        };
        let kind = if recommended.as_deref() == Some(answer.text.as_str()) {
            AnswerKind::Recommended
        } else if options.contains(&answer.text) {
            AnswerKind::Option
        } else {
            AnswerKind::TextInput
        };
        let row = QuestionRow {
            phase: phase_label(step),
            id: id.to_owned(),
            text,
            answer: answer.text.clone(),
            by_user: answer.by == crate::state::AnswerBy::Owner,
            kind,
        };
        match rows.iter_mut().find(|known| known.id == row.id) {
            Some(known) => *known = row,
            None => rows.push(row),
        }
    }
    rows
}

/// Keep in `stats` only the settings that added work to the run: `pullRequest.artifacts` when
/// the run made a code tour (`tour`), and `planReview.diagram` only at `every`. Below `every`
/// the planner decides whether to draw a diagram, and ADLC cannot tell.
pub(crate) fn keep_settings_that_added_work(stats: &mut Value, tour: bool) {
    if let Some(settings) = stats["slowSettings"].as_array_mut() {
        settings.retain(|setting| match setting["key"].as_str() {
            Some("pullRequest.artifacts") => tour,
            Some("planReview.diagram") => setting["level"] == "every",
            _ => true,
        });
    }
}

/// The note on the page when the machine was under heavy load during the run.
/// The note of the "Tests outside the change" section.
const TESTS_OUTSIDE_CHANGE: &str = "These tests failed outside the change. The build passed: each one passed on one rerun, or fails the same way on the run base. The run spent no try on them.";

pub(crate) const HEAVY_LOAD: &str =
    "⚠️ The machine was under heavy load during this run. Timings may be slower than usual.";

/// Whether `path` is planned: the run's own folder, or a file that a `scope` entry names. An
/// entry is a path, a folder or a glob; `.` names the whole repository.
pub(crate) fn planned(path: &str, scope: &[String], folder: &str) -> bool {
    if path.starts_with(&format!(".adlc/changes/{folder}/")) {
        return true;
    }
    scope.iter().any(|entry| {
        let entry = entry.trim().trim_start_matches("./");
        if entry.contains(['*', '?', '[', '{']) {
            return adlc_paths::glob::matches(entry, path);
        }
        let folder = entry.trim_end_matches('/');
        folder.is_empty()
            || folder == "."
            || path == folder
            || path
                .strip_prefix(folder)
                .is_some_and(|rest| rest.starts_with('/'))
    })
}

/// The run's current derived level. Older runs may not have readable signals.
pub(crate) fn current_size(dir: &Path) -> Option<&'static str> {
    let run = crate::signals::load(dir).ok()??;
    adlc_ticket::canonical_size(&run.derived.size)
}

/// The repository floor that sets the current size, when the floor and not the signals set it
/// (contract §5, "Level floors").
pub(crate) fn current_rule(dir: &Path) -> Option<adlc_signals::LevelRule> {
    let run = crate::signals::load(dir).ok()??;
    let size = adlc_ticket::canonical_size(&run.derived.size)?;
    run.level_rule.filter(|rule| rule.level == size)
}

/// The run sizes from the lightest to the heaviest.
const SIZES: [&str; 4] = ["quick", "light", "full", "deep"];

/// The size and a meter of four dots, one more filled for each step up, such as `full ●●●○`.
/// The page, the tour and the description show the size this way. A name that is not a size
/// has no meter.
pub(crate) fn size_meter(size: &str) -> String {
    match SIZES.iter().position(|known| *known == size) {
        Some(index) => format!(
            "{size} {}{}",
            "●".repeat(index + 1),
            "○".repeat(SIZES.len() - index - 1)
        ),
        None => size.to_owned(),
    }
}

/// The size meter with the rule that set it, such as ``deep ●●●● (repo rule: `db/migrations/**`)``,
/// for Markdown. Only the meter when no rule set the size.
pub(crate) fn current_level(dir: &Path) -> Option<String> {
    let meter = size_meter(current_size(dir)?);
    Some(current_rule(dir).map_or_else(
        || meter.clone(),
        |rule| format!("{meter} (repo rule: `{}`)", rule.glob),
    ))
}

pub(super) fn git(top: &Path, args: &[&str]) -> Option<Vec<u8>> {
    let output =
        adlc_evidence::git_output(adlc_evidence::git_read_command(top).ok()?.args(args), &[])
            .ok()?;
    output.status.success().then_some(output.stdout)
}

/// Added and deleted lines of one file; `None` for a binary file.
type Lines = Option<(u64, u64)>;

/// Check each supported changed lockfile can be read on both sides before comparing it.
/// `added_packages` treats a failed blob read as an absent file, so distinguish the two here.
fn added_packages(
    top: &Path,
    base: &str,
    commit: &str,
    files: &[ChangedFile],
) -> Option<Vec<crate::advisories::lockfiles::Package>> {
    let lockfiles: Vec<_> = files
        .iter()
        .filter(|file| crate::advisories::lockfiles::kind(&file.path).is_some())
        .collect();
    if lockfiles.is_empty() {
        return None;
    }
    for file in lockfiles {
        for revision in [base, commit] {
            let tree = git(
                top,
                &[
                    "--literal-pathspecs",
                    "ls-tree",
                    "-z",
                    "--full-tree",
                    revision,
                    "--",
                    &file.path,
                ],
            )?;
            let suffix = format!("\t{}", file.path);
            let exists = tree
                .split(|byte| *byte == 0)
                .any(|entry| entry.ends_with(suffix.as_bytes()));
            if exists {
                git(
                    top,
                    &["cat-file", "blob", &format!("{revision}:{}", file.path)],
                )?;
            }
        }
    }
    crate::advisories::added_packages(top, base, commit).ok()
}

/// The changed files of `base..commit`, from `git diff --numstat -z`.
fn changed_files(top: &Path, base: &str, commit: &str) -> Option<Vec<(String, Lines)>> {
    let raw = git(
        top,
        &[
            "diff",
            "--numstat",
            "-z",
            "--no-renames",
            base,
            commit,
            "--",
        ],
    )?;
    let text = String::from_utf8(raw).ok()?;
    let mut files = Vec::new();
    for entry in text.split_terminator('\0') {
        let mut parts = entry.splitn(3, '\t');
        let (added, deleted, path) = (parts.next()?, parts.next()?, parts.next()?);
        let lines = added.parse().ok().zip(deleted.parse().ok());
        files.push((path.to_owned(), lines));
    }
    Some(files)
}

/// One run report line for a recorded and confirmed branch test removal, with all fields of
/// its record.
fn removal_description_line(
    recorded: &str,
    record: &adlc_packs::test_removal::Removal,
    confirmation: &adlc_packs::test_removal::Confirmation,
) -> String {
    let one_line = |text: &str| {
        text.split_whitespace()
            .collect::<Vec<_>>()
            .join(" ")
            .replace('`', "'")
    };
    let reason = match record.reason.kind {
        adlc_packs::test_removal::ReasonKind::Duplicate => "duplicate",
        adlc_packs::test_removal::ReasonKind::Incorrect => "incorrect against the approved spec",
    };
    let replacement = record
        .replacement
        .as_ref()
        .map(|test| {
            format!(
                "; replacement `{}::{}`",
                one_line(&test.path),
                one_line(&test.test)
            )
        })
        .unwrap_or_default();
    let spec = record
        .reason
        .spec
        .as_deref()
        .map(|quote| format!("; spec \"{}\"", one_line(quote)))
        .unwrap_or_default();
    format!(
        "🗑️ Removed branch test `{}` in `{}` after the recorded head `{recorded}`: blob `{}`, commit `{}`, base {} (`{}`), HEAD {} (`{}`); reason {reason}: {}{spec}{replacement}; confirmed by `tests`: {}.",
        one_line(&record.test),
        one_line(&record.path),
        one_line(&record.blob),
        one_line(&record.commit),
        one_line(&record.base.result),
        one_line(&record.base.log),
        one_line(&record.head.result),
        one_line(&record.head.log),
        one_line(&record.reason.detail),
        one_line(&confirmation.reason),
    )
}

/// The tests reviewer's confirmations of branch test removals, from the latest tests result
/// of the run's review state.
fn confirmed_removals(dir: &Path) -> Vec<adlc_packs::test_removal::Confirmation> {
    let Ok(Some(review)) = adlc_review::state::load(dir) else {
        return Vec::new();
    };
    review
        .results
        .iter()
        .rev()
        .find(|result| result.id == "tests")
        .or_else(|| {
            review
                .history
                .iter()
                .rev()
                .find(|result| result.id == "tests")
        })
        .map(|result| result.removal_confirmations.clone())
        .unwrap_or_default()
}

/// The branch test notices of a retroactive run at `head`: each test at the recorded head that
/// the change after it changed or removed, with its blob id at the recorded head so that it can
/// be restored (contract §6, "Retroactive mode"). A recorded and confirmed removal is listed
/// with its record.
fn branch_tests(top: &Path, dir: &Path, st: &crate::state::RunState, head: &str) -> Vec<String> {
    let mut lines = Vec::new();
    let mut removed_paths = std::collections::BTreeSet::new();
    if let Ok(tests) = crate::signals::TestFiles::of_run(top, dir)
        && let Ok(Some((recorded, records, _removed))) =
            crate::signals::retroactive_removals(top, st, head, &tests)
    {
        let confirmations = confirmed_removals(dir);
        for record in &records.removals {
            let Some(confirmation) = confirmations.iter().find(|confirmation| {
                confirmation.path == record.path
                    && adlc_packs::test_removal::names_test(&record.test, &confirmation.test)
                    && confirmation.confirmed
            }) else {
                continue;
            };
            removed_paths.insert(record.path.clone());
            lines.push(removal_description_line(&recorded, record, confirmation));
        }
    }
    if let Ok((recorded, changes)) = crate::signals::retroactive_test_changes(top, dir, st, head) {
        for (path, blob) in changes {
            if removed_paths.contains(&path) {
                continue;
            }
            let path = path.replace('`', "'");
            lines.push(format!(
                "The run changed branch test `{path}` after the recorded head `{recorded}`: restore blob `{blob}`."
            ));
        }
    }
    lines
}

impl Report {
    /// Read the page of the run in `dir` at `commit`. A part that cannot be read stays empty.
    pub(crate) fn read(top: &Path, dir: &Path, run: &str, commit: &str) -> Self {
        let folder = crate::state::folder_in_dir(dir, run);
        let state = crate::state::load_from_dir(dir, run).ok();
        let branch_tests = state
            .as_ref()
            .map(|state| branch_tests(top, dir, state, commit))
            .unwrap_or_default();
        let show = |name: &str| {
            git(
                top,
                &["show", &format!("{commit}:.adlc/changes/{folder}/{name}")],
            )
            .and_then(|bytes| String::from_utf8(bytes).ok())
        };
        let mut report = Self {
            commit: commit.into(),
            size: current_size(dir),
            level_rule: current_rule(dir).map(|rule| rule.glob),
            scope_missing: true,
            commit_url: commit_url(top, commit),
            issue: state
                .as_ref()
                .and_then(|state| state.named_issue.clone())
                .map(|issue| (issue.reference, issue.url)),
            questions: state.as_ref().map(questions).unwrap_or_default(),
            tests_outside_change: state
                .as_ref()
                .map(|state| {
                    let mut lines = crate::run_record::flaky_lines(state);
                    lines.extend(crate::run_record::unrelated_lines(state));
                    lines
                })
                .unwrap_or_default(),
            branch_tests,
            overrides: state.map(|state| state.overrides).unwrap_or_default(),
            flagged_failures: crate::statements::current_continued_failures(top, run)
                .into_iter()
                .filter(|record| record.flagged)
                .collect(),
            ..Self::default()
        };
        let spec_path = super::guide::spec_path(&folder);
        if super::commit_has(top, commit, &spec_path) {
            report.spec_url = super::blob_url(top, commit, &spec_path);
        }
        let spec_text = show("spec.md");
        if let Some(spec) = spec_text
            .as_deref()
            .and_then(|text| adlc_ticket::spec::parse(text).ok())
        {
            report.quality_repairs = spec
                .section(adlc_ticket::spec::Section::QualityRepairs)
                .map(|text| text.split_whitespace().collect::<Vec<_>>().join(" "))
                .filter(|text| !text.is_empty() && text != "None.");
        }
        if let Some(ticket) =
            show("ticket.json").and_then(|text| serde_json::from_str::<Value>(&text).ok())
        {
            report.title = ticket["title"].as_str().unwrap_or_default().into();
            report.scope_missing = ticket["scope"]
                .as_array()
                .is_none_or(|scope| scope.iter().any(|item| !item.is_string()));
            report.scope = ticket["scope"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(Value::as_str)
                .map(str::to_owned)
                .collect();
        }
        if let Ok(base) = adlc_packs::changes::base(dir) {
            report.large_files = adlc_review::large_files::advisory(top, &base, &base, commit);
            if let Some(files) = changed_files(top, &base, commit) {
                report.diff_available = true;
                report.files = files
                    .into_iter()
                    .map(|(path, lines)| ChangedFile {
                        planned: planned(&path, &report.scope, &folder),
                        path,
                        lines,
                    })
                    .collect();
                report.added_packages = added_packages(top, &base, commit, &report.files);
            }
        }
        let statements: Vec<adlc_evidence::Statement> = adlc_evidence::read_chain(top, run)
            .unwrap_or_default()
            .into_iter()
            .filter_map(|(_, bytes)| serde_json::from_slice(&bytes).ok())
            .collect();
        let boundary = adlc_evidence::after_base_move(
            statements
                .iter()
                .map(|statement| statement.predicate.step.as_str()),
        );
        let latest_mutation = statements
            .iter()
            .enumerate()
            .skip(boundary)
            .rfind(|(_, statement)| statement.predicate.step == "mutation")
            .map(|(index, _)| index);
        let mut round = 0u32;
        for (index, statement) in statements.into_iter().enumerate() {
            if statement.predicate.step == adlc_evidence::FEEDBACK_ROUND_STEP {
                round += 1;
            }
            if report.visual.is_none()
                && statement.predicate.step == adlc_evidence::visual::VISUAL_EVIDENCE
            {
                report.visual = statement
                    .predicate
                    .evidence
                    .iter()
                    .find(|entry| entry.name == adlc_evidence::visual::VISUAL_EVIDENCE)
                    .and_then(|entry| adlc_evidence::read_evidence(top, run, entry).ok()?)
                    .and_then(|bytes| {
                        serde_json::from_slice::<adlc_evidence::visual::VisualEvidence>(&bytes).ok()
                    })
                    .filter(|record| record.shape_problem().is_none());
            }
            if index >= boundary
                && matches!(statement.predicate.step.as_str(), "build" | "static-checks")
                && let Some(entry) = statement
                    .predicate
                    .evidence
                    .iter()
                    .find(|entry| entry.name == adlc_evidence::TEST_SELECTION_EVIDENCE)
            {
                let parsed = adlc_evidence::read_evidence(top, run, entry)
                    .ok()
                    .flatten()
                    .and_then(|bytes| serde_json::from_slice::<Value>(&bytes).ok())
                    .and_then(|value| adlc_packs::auto_selection::read(&value))
                    .map(|(mode, _, _)| (mode.id().to_owned(), mode.reason().map(str::to_owned)));
                report.test_selection = Some(parsed);
            }
            // A `test-first` that passed without a failing test says so (contract §6,
            // "`test-first` after `build`").
            let no_proof = statement
                .predicate
                .evidence
                .iter()
                .any(|entry| entry.name == "no-test-proof");
            let tool_error = statement
                .predicate
                .evidence
                .iter()
                .any(|entry| entry.name == adlc_evidence::MUTATION_TOOL_ERROR_EVIDENCE);
            let result = match statement.predicate.result {
                adlc_evidence::StepResult::Pass if no_proof => "pass, no failing test needed",
                adlc_evidence::StepResult::Pass => "pass",
                adlc_evidence::StepResult::Fail => "fail",
                adlc_evidence::StepResult::NeedsAttention => "needs attention",
                adlc_evidence::StepResult::NotRun { .. }
                    if tool_error && latest_mutation == Some(index) =>
                {
                    "incomplete (ADLC tool error)"
                }
                adlc_evidence::StepResult::NotRun { .. } if tool_error => {
                    "incomplete in an earlier attempt (ADLC tool error)"
                }
                adlc_evidence::StepResult::NotRun { ref reason }
                    if reason == adlc_evidence::MUTATION_OFF_REASON =>
                {
                    "off"
                }
                adlc_evidence::StepResult::NotRun { .. }
                    if statement.predicate.step == "mutation" && latest_mutation == Some(index) =>
                {
                    "incomplete"
                }
                adlc_evidence::StepResult::NotRun { .. }
                    if statement.predicate.step == "mutation" =>
                {
                    "incomplete in an earlier attempt"
                }
                adlc_evidence::StepResult::NotRun { .. } => "not run",
            };
            report.steps.push((statement.predicate.step, result.into()));
            report.step_rounds.push(round);
        }
        if let Some(spec) = &spec_text {
            use super::evidence_table::{rows, state_json};
            report.evidence = rows(
                spec,
                &report.steps,
                state_json(dir, crate::premortem_step::ITEMS_FILE).as_ref(),
                state_json(dir, crate::premortem_step::COVER_FILE).as_ref(),
                state_json(dir, adlc_packs::done_when::BASE_FILE).as_ref(),
            );
        }
        report.heavy_load = crate::run_stats::heavy_load(dir);
        report.mutation_notice = super::guide::check_caveats(top, dir, run, true)
            .into_iter()
            .find(|line| line.starts_with(NOTHING_TO_TEST));
        report.findings = crate::review_findings::groups(dir);
        let certified = super::valid_commit(commit).then_some(commit);
        let groups = crate::review_findings::shown(dir);
        let row = |entry: adlc_review::state::Unfixed| {
            let at = super::follow_ups::located(top, certified, &entry);
            FollowUpRow {
                severity: crate::review_findings::severity_label(entry.finding.severity),
                at: at.label,
                name: at.name,
                url: at.url,
                note: at.note,
                problem: crate::review_findings::card_problem(&entry.finding),
                impact: entry.finding.impact.clone(),
                fix: entry.finding.fix.clone(),
                text: entry.finding.text.clone(),
                reason: entry.reason,
                id: entry.id,
            }
        };
        report.follow_ups = super::follow_ups::follow_up_entries(&groups)
            .into_iter()
            .map(|(_, entry)| row(entry))
            .collect();
        if let Some(mut stats) = crate::run_record::committed_stats(top, run, &folder) {
            report.version = super::version_line::VersionLine::read(&stats);
            let tour = super::tour::render_for_run(top, dir, run, commit).is_some();
            keep_settings_that_added_work(&mut stats, tour);
            // A file that a signal after the approval names links to its page at the commit.
            let note = report.heavy_load.then_some(HEAVY_LOAD);
            report.stats = crate::run_stats::block_linked(
                &stats,
                &|path| certified.and_then(|commit| super::view_url(top, commit, path)),
                note,
            );
            report.review = crate::run_stats::review(&stats);
            report.scope_line = crate::run_stats::scope_line(&stats);
        }
        report.mutants = crate::mutation_explanations::list(dir);
        report.tool_owned = crate::tool_ignore::recorded(dir);
        report.test_proof = super::test_proof::for_run(top, dir, run, commit);
        report
    }

    /// What is unusual in the run, one line each: an unplanned file, a step that did not pass,
    /// a review finding that the run did not fix, and a mutant
    /// that survived. Below `every`, ADLC publishes the report only when this is not empty.
    pub(crate) fn exceptions(&self) -> Vec<String> {
        let mut out = Vec::new();
        let unplanned = self.files.iter().filter(|f| !f.planned).count();
        if unplanned > 0 && !self.scope_missing {
            out.push(format!(
                "{} changed files are outside the planned scope.",
                number(unplanned as u64)
            ));
        }
        // A step that the owner or a setting turned off is a choice, not an exception. A step
        // with several statements, such as `mutation`, names each result once.
        for (step, result) in &self.steps {
            let line = format!("Step `{step}`: {result}.");
            if !result.starts_with("pass") && result != "off" && !out.contains(&line) {
                out.push(line);
            }
        }
        let not_fixed = self
            .findings
            .as_ref()
            .and_then(|groups| groups["notFixed"].as_array())
            .map_or(0, Vec::len);
        if not_fixed > 0 {
            out.push(format!(
                "{} review findings not fixed.",
                number(not_fixed as u64)
            ));
        }
        if !self.mutants.is_empty() {
            out.push(format!(
                "{} mutants survived.",
                number(self.mutants.len() as u64)
            ));
        }
        if let Some(large) = &self.large_files {
            out.push(format!(
                "{} large source files grew past {} non-blank lines.",
                number(large.files.len() as u64),
                number(large.limit)
            ));
        }
        out
    }

    /// The page as one self-contained HTML document.
    pub(crate) fn render(&self) -> String {
        let known = adlc_evidence::known_from_env();
        let known: Vec<&str> = known.iter().map(String::as_str).collect();
        let e = |text: &str| escape(&adlc_evidence::scrub(text, &known));
        let mut out = String::with_capacity(16 * 1024);
        let title = if self.title.is_empty() {
            "Run report".to_owned()
        } else {
            self.title.clone()
        };
        let _ = write!(
            out,
            "<!doctype html><html lang=\"en\"><head><meta charset=\"utf-8\"><meta name=\"viewport\" content=\"width=device-width,initial-scale=1\"><title>{}</title><style>{STYLE}</style></head><body><main>",
            e(&title)
        );
        let _ = write!(
            out,
            "<header><p class=\"kicker\">Run report</p><h1>{}</h1><p class=\"meta\">",
            e(&title)
        );
        let reference = |label: &str, url: Option<&str>| {
            if let Some(url) = url.filter(|url| web_url(url)) {
                format!("<a href=\"{}\">{}</a>", e(url), e(label))
            } else {
                format!("<code>{}</code>", e(label))
            }
        };
        // The parts of the line, in this order: the size, the issue, the spec and the commit.
        let mut parts: Vec<String> = Vec::new();
        if let Some(size) = self.size {
            parts.push(format!(
                "Level: {}{}",
                e(&size_meter(size)),
                self.rule_note(&e)
            ));
        }
        if let Some((issue, url)) = &self.issue {
            parts.push(format!("Issue {}", reference(issue, url.as_deref())));
        }
        if let Some(url) = self.spec_url.as_deref().filter(|url| web_url(url)) {
            parts.push(format!("<a href=\"{}\">Spec</a>", e(url)));
        }
        if !self.commit.is_empty() {
            parts.push(format!(
                "Commit {}",
                reference(short(&self.commit), self.commit_url.as_deref())
            ));
        }
        out.push_str(&parts.join(" · "));
        out.push_str("</p></header>");

        // The note sits below the duration line of the run time section. A page with no such
        // section shows it here.
        if self.heavy_load && !self.stats.contains(&escape(HEAVY_LOAD)) {
            let _ = write!(out, "<p class=\"note\">{}</p>", e(HEAVY_LOAD));
        }
        self.render_summary(&mut out, &e);
        if let Some(notice) = &self.mutation_notice {
            let _ = write!(out, "<p>{}</p>", e(notice));
        }
        if self.detail {
            self.render_detail(&mut out, &e);
        }
        if let Some(version) = &self.version {
            out.push_str(&version.html());
        }
        out.push_str("</main></body></html>\n");
        out
    }

    /// The "Done when" table: one row for each Done-when line, each outside state and the
    /// premortem. It is folded by default. A page without a readable spec has none.
    fn render_evidence(&self, out: &mut String, e: &dyn Fn(&str) -> String) {
        let lines = self
            .evidence
            .iter()
            .filter(|row| !row.number.is_empty())
            .count();
        if lines == 0 {
            return;
        }
        let _ = write!(
            out,
            "<section><details><summary>🧾 Done when ({})</summary><div class=\"details-body\"><div class=\"table\"><table><thead><tr><th>#</th><th>Promise</th><th>Backed by</th><th>Record</th></tr></thead><tbody>",
            number(lines as u64)
        );
        for row in &self.evidence {
            let _ = write!(
                out,
                "<tr><td>{}</td><td>{}</td><td>{}</td><td>{}</td></tr>",
                e(&row.number),
                super::report_markdown::inline_links(&e(&row.promise)),
                e(row.backed_by),
                super::report_markdown::inline_links(&e(&row.record))
            );
        }
        out.push_str("</tbody></table></div></div></details></section>");
    }

    /// The sections that every page holds: the follow-ups, the review, the questions and the
    /// stats. With detail, the change statistics and What is unusual come before Follow-ups,
    /// and Visual evidence comes after Review. Without detail, a muted line shows the planned
    /// scope counts from the stats after Review.
    fn render_summary(&self, out: &mut String, e: &dyn Fn(&str) -> String) {
        if self.detail {
            self.render_change_statistics(out, e);
            self.render_what_is_unusual(out, e);
        }
        if let Some(first) = self.follow_ups.first() {
            let severities: Vec<Severity> = self
                .follow_ups
                .iter()
                .filter_map(|row| {
                    // The severity reads `<emoji> <word>`; the word is the last part.
                    match row.severity.rsplit(' ').next().unwrap_or_default() {
                        "critical" => Some(Severity::Critical),
                        "high" => Some(Severity::High),
                        "medium" => Some(Severity::Medium),
                        "low" => Some(Severity::Low),
                        _ => None,
                    }
                })
                .collect();
            let counts = super::follow_ups::kind_counts(&severities, false);
            let _ = write!(
                out,
                "<section><h2>Follow-ups ({})</h2><p class=\"muted\">Nothing is needed from you. To act on one, ask your agent to \"fix {}\".</p>",
                e(&counts),
                e(&first.id)
            );
            findings_list(out, e, &self.follow_ups);
            out.push_str("</section>");
        }
        out.push_str(&self.review);
        if !self.detail {
            out.push_str(&self.scope_line);
        }
        if self.detail {
            self.render_visual_evidence(out, e);
        }
        if !self.flagged_failures.is_empty() {
            let _ = write!(
                out,
                "<section class=\"warning\"><h2>⚠️ Flagged failures ({})</h2><p class=\"muted\">ADLC flagged these failed checks and continued. The gate stays red and CI decides.</p>",
                number(self.flagged_failures.len() as u64)
            );
            for record in &self.flagged_failures {
                let _ = write!(
                    out,
                    "<details><summary><b>{}</b>{}{}</summary><div class=\"details-body\">",
                    e(&record.step),
                    record
                        .cause
                        .as_deref()
                        .map(|cause| format!(" · <code>{}</code>", e(cause)))
                        .unwrap_or_default(),
                    if record.tests.is_empty() {
                        String::new()
                    } else {
                        format!(" · {}", number(record.tests.len() as u64))
                    }
                );
                if !record.tests.is_empty() {
                    out.push_str("<p><strong>Failed tests:</strong> ");
                    let tests: Vec<String> = record
                        .tests
                        .iter()
                        .map(|name| format!("<code>{}</code>", e(name)))
                        .collect();
                    out.push_str(&tests.join(", "));
                    out.push_str("</p>");
                }
                if let Some(command) = record.command.as_deref() {
                    let _ = write!(
                        out,
                        "<p><strong>Command:</strong> <code>{}</code></p>",
                        e(command)
                    );
                }
                let _ = write!(
                    out,
                    "<pre style=\"white-space:pre-wrap\">{}</pre></div></details>",
                    e(&record.summary)
                );
            }
            out.push_str("</section>");
        }
        if !self.questions.is_empty() {
            let _ = write!(
                out,
                "<section><h2>❓ Questions ({})</h2>",
                number(self.questions.len() as u64)
            );
            // A phase heading only when the questions came from more than one phase.
            let phases = self
                .questions
                .iter()
                .map(|q| q.phase.as_str())
                .collect::<std::collections::BTreeSet<_>>()
                .len();
            let mut phase = None;
            for q in &self.questions {
                if phases > 1 && phase != Some(q.phase.as_str()) {
                    let _ = write!(out, "<h3>{}</h3>", e(&q.phase));
                    phase = Some(q.phase.as_str());
                }
                let who = if q.by_user { "User" } else { "Agent" };
                let (how, suffix) = match q.kind {
                    AnswerKind::Recommended => ("choice", " (recommended)"),
                    AnswerKind::Option => ("choice", ""),
                    AnswerKind::TextInput => ("input", ""),
                };
                let _ = write!(
                    out,
                    "<details><summary><b>{}.</b> {}</summary><ul><li><strong>{who} {how}:</strong> {}{suffix}</li></ul></details>",
                    e(&q.id),
                    super::report_markdown::inline(&e(&q.text)),
                    super::report_markdown::inline(&e(&q.answer))
                );
            }
            out.push_str("</section>");
        }
        self.render_evidence(out, e);
        if let Some(summary) = &self.test_proof {
            out.push_str(&summary.html());
        }
        if !self.tests_outside_change.is_empty() {
            let _ = write!(
                out,
                "<section class=\"warning\"><h2>⚠️ Tests outside the change ({})</h2><p class=\"muted\">{}</p><ul>",
                number(self.tests_outside_change.len() as u64),
                e(TESTS_OUTSIDE_CHANGE)
            );
            for line in &self.tests_outside_change {
                let _ = write!(out, "<li>{}</li>", super::report_markdown::inline(&e(line)));
            }
            out.push_str("</ul></section>");
        }
        if !self.branch_tests.is_empty() {
            let _ = write!(
                out,
                "<section><h2>Branch tests changed after the recorded head ({})</h2><ul>",
                number(self.branch_tests.len() as u64)
            );
            for line in &self.branch_tests {
                let _ = write!(out, "<li>{}</li>", super::report_markdown::inline(&e(line)));
            }
            out.push_str("</ul></section>");
        }
        if !self.tool_owned.is_empty() {
            let _ = write!(
                out,
                "<section><h2>Folders that tools own ({})</h2><p class=\"muted\">{}</p><ul>",
                number(self.tool_owned.len() as u64),
                e(TOOL_OWNED)
            );
            for folder in &self.tool_owned {
                let _ = write!(out, "<li><code>{}</code></li>", e(folder));
            }
            out.push_str("</ul></section>");
        }
        out.push_str(&self.stats);
        if let Some(line) = self.test_selection_line() {
            let _ = write!(out, "<p class=\"muted\">{}</p>", e(&line));
        }
    }

    /// One line for the last `build` or `static-checks` check that resolved `"auto"`
    /// (contract §6, "`pull-request`: artifacts"), or nothing without its evidence.
    fn test_selection_line(&self) -> Option<String> {
        let text = match &self.test_selection {
            None => return None,
            Some(None) => "Test selection: unavailable.".to_owned(),
            Some(Some((mode, _))) if mode == "related" => {
                "Test selection: auto ran the related tests that ADLC picked.".to_owned()
            }
            Some(Some((mode, reason))) if mode == "configured" => {
                let sentence = reason
                    .as_deref()
                    .and_then(adlc_packs::auto_selection::Fallback::parse)
                    .map(adlc_packs::auto_selection::Fallback::sentence);
                match sentence {
                    Some(sentence) => format!(
                        "Test selection: auto ran the configured test commands: {sentence}."
                    ),
                    None => "Test selection: unavailable.".to_owned(),
                }
            }
            _ => "Test selection: unavailable.".to_owned(),
        };
        Some(text)
    }

    /// A statistics value, or `Unavailable` when the diff could not be read.
    fn stat_text(&self, value: String) -> String {
        if self.diff_available || !self.files.is_empty() {
            value
        } else {
            "Unavailable".into()
        }
    }

    /// The note after the size that names the repository floor that set it, or nothing.
    fn rule_note(&self, e: &dyn Fn(&str) -> String) -> String {
        self.level_rule.as_deref().map_or_else(String::new, |glob| {
            format!(" <span>(repo rule: <code>{}</code>)</span>", e(glob))
        })
    }

    /// The change statistics strip: the size of the change, so scope growth shows at a glance.
    fn render_change_statistics(&self, out: &mut String, e: &dyn Fn(&str) -> String) {
        let unplanned = self.files.iter().filter(|f| !f.planned).count();
        let (added, deleted) = self.files.iter().fold((0, 0), |(a, d), f| {
            let (fa, fd) = f.lines.unwrap_or((0, 0));
            (a + fa, d + fd)
        });
        out.push_str("<section class=\"stats\" aria-label=\"Change statistics\">");
        for (label, value, tone) in [
            (
                "Files changed",
                self.stat_text(number(self.files.len() as u64)),
                "",
            ),
            (
                "Text lines added",
                self.stat_text(format!("+{}", number(added))),
                "add",
            ),
            (
                "Text lines deleted",
                self.stat_text(format!("−{}", number(deleted))),
                "del",
            ),
            (
                "Outside the planned scope",
                if self.scope_missing {
                    "Unavailable".into()
                } else {
                    self.stat_text(number(unplanned as u64))
                },
                if unplanned > 0 && !self.scope_missing {
                    "warn"
                } else {
                    ""
                },
            ),
        ] {
            let _ = write!(
                out,
                "<div class=\"stat {tone}\"><span>{}</span><strong>{}</strong></div>",
                e(label),
                e(&value)
            );
        }
        out.push_str("</section>");
    }

    /// The "What is unusual" section: the exceptions, the spec link and the quality repairs.
    fn render_what_is_unusual(&self, out: &mut String, e: &dyn Fn(&str) -> String) {
        out.push_str("<section class=\"exceptions-panel\"><h2>What is unusual</h2>");
        let exceptions = self.exceptions();
        if exceptions.is_empty() {
            out.push_str("<p class=\"muted\">No exceptions recorded in the available data.</p>");
        } else {
            out.push_str("<ul class=\"exceptions\">");
            for line in &exceptions {
                let _ = write!(out, "<li>{}</li>", e(line));
            }
            out.push_str("</ul>");
        }
        match self.spec_url.as_deref().filter(|url| web_url(url)) {
            Some(url) => {
                let _ = write!(
                    out,
                    "<p class=\"muted\">The <a href=\"{}\">spec</a> holds the intent, the done-when checks and the scope.</p>",
                    e(url)
                );
            }
            None => out.push_str("<p class=\"muted\">Spec link unavailable.</p>"),
        }
        if let Some(repairs) = &self.quality_repairs {
            let _ = write!(
                out,
                "<p class=\"muted\"><strong>Quality repairs:</strong> {}</p>",
                e(repairs)
            );
        }
        out.push_str("</section>");
    }

    /// The "Visual evidence" section: the shots and their outcomes, or the short unavailable line.
    fn render_visual_evidence(&self, out: &mut String, e: &dyn Fn(&str) -> String) {
        out.push_str("<section><div class=\"section-heading\"><div><p class=\"eyebrow\">Recorded evidence</p><h2>Visual evidence</h2></div></div>");
        if let Some(visual) = &self.visual {
            if visual.shots.is_empty() {
                out.push_str("<p class=\"muted\">The visual check recorded no shots.</p>");
            } else {
                out.push_str("<div class=\"shot-grid\">");
                for shot in &visual.shots {
                    use adlc_evidence::visual::ShotOutcome;
                    let (outcome, tone) = match shot.outcome {
                        ShotOutcome::Same => ("same", "ok"),
                        ShotOutcome::Changed => ("changed", "warn"),
                        ShotOutcome::Added => ("added", "warn"),
                        ShotOutcome::Removed => ("removed", "warn"),
                        ShotOutcome::Flaky => ("flaky", "warn"),
                    };
                    let _ = write!(
                        out,
                        "<article class=\"shot\"><div><code>{}</code> <span class=\"badge {tone}\">{outcome}</span></div>",
                        e(&shot.name)
                    );
                    match shot.changed_pixels {
                        Some(pixels) => {
                            let _ = write!(out, "<p>{} changed pixels</p>", number(pixels));
                        }
                        None => out.push_str("<p>Changed pixels unavailable</p>"),
                    }
                    let (base, head) = visual.shot_links(shot);
                    for (label, link) in [("base image", base), ("head image", head)] {
                        if let Some(url) = link.as_deref().filter(|url| web_url(url)) {
                            let _ = write!(out, "<a href=\"{}\">{label}</a> ", e(url));
                        }
                    }
                    out.push_str("</article>");
                }
                out.push_str("</div><p class=\"note\">Image links are shown when they are available in the record. Flaky shots are warnings.</p>");
            }
        } else {
            out.push_str("<p class=\"muted\">Visual evidence unavailable.</p>");
        }
        out.push_str("</section>");
    }

    /// The detail sections that stay after the summary.
    fn render_detail(&self, out: &mut String, e: &dyn Fn(&str) -> String) {
        let diff_available = self.diff_available || !self.files.is_empty();
        out.push_str(
            "<section><p class=\"eyebrow\">Certificate chain</p><h2>Validation overview</h2>",
        );
        if self.steps.is_empty() {
            out.push_str("<p class=\"muted\">Validation unavailable: the certificate holds no readable statement.</p>");
        } else {
            // The steps of each round, in chain order: round 0 is the main run. The statement
            // that opens a feedback round is its folded line, not a step of its own.
            let mut rounds: Vec<(u32, Vec<&(String, String)>)> = Vec::new();
            for (index, entry) in self.steps.iter().enumerate() {
                let round = self.step_rounds.get(index).copied().unwrap_or(0);
                if rounds.last().is_none_or(|(last, _)| *last != round) {
                    rounds.push((round, Vec::new()));
                }
                if entry.0 != adlc_evidence::FEEDBACK_ROUND_STEP
                    && let Some((_, steps)) = rounds.last_mut()
                {
                    steps.push(entry);
                }
            }
            let main: Vec<&(String, String)> = rounds
                .iter()
                .filter(|(round, _)| *round == 0)
                .flat_map(|(_, steps)| steps.iter().copied())
                .collect();
            let (passed, failed, other) = step_counts(&main);
            let failed_tone = if failed > 0 { "bad" } else { "muted" };
            let other_tone = if other > 0 { "warn" } else { "muted" };
            let _ = write!(
                out,
                "<p class=\"inline\"><span class=\"ok count\">✓ {} passed</span><span class=\"muted\">·</span><span class=\"{failed_tone} count\">{} failed</span><span class=\"muted\">·</span><span class=\"{other_tone} count\">{} other</span></p><p class=\"lbl\">Steps</p>",
                number(passed as u64),
                number(failed as u64),
                number(other as u64)
            );
            for step in &main {
                out.push_str(&step_tag(step, e));
            }
            for (round, steps) in rounds.iter().filter(|(round, _)| *round > 0) {
                let (passed, failed, other) = step_counts(steps);
                let mut summary = format!(
                    "Feedback round {round} · ✓ {} passed",
                    number(passed as u64)
                );
                for (count, label) in [(failed, "failed"), (other, "other")] {
                    if count > 0 {
                        let _ = write!(summary, " · {} {label}", number(count as u64));
                    }
                }
                let _ = write!(
                    out,
                    "<details class=\"round\"><summary>{}</summary><div class=\"details-body\">",
                    e(&summary)
                );
                for step in steps {
                    out.push_str(&step_tag(step, e));
                }
                out.push_str("</div></details>");
            }
            out.push_str(
                "<p class=\"note\">Statement results, not individual test or check counts.</p>",
            );
        }
        out.push_str("</section>");

        out.push_str("<section><details class=\"package-summary\"><summary>Changed packages and dependencies</summary><div class=\"details-body\"><p class=\"muted\">Changed workspace packages and dependency relationships are unavailable in this report.</p>");
        if let Some(packages) = &self.added_packages {
            out.push_str("<h3>Added registry package versions</h3><p class=\"note\">From changed Cargo, npm, pnpm and yarn lockfiles. This includes version changes and transitive packages; path, git, link and workspace entries are excluded.</p>");
            if packages.is_empty() {
                out.push_str("<p class=\"muted\">No added registry package versions found in the supported changed lockfiles.</p>");
            } else {
                out.push_str("<ul class=\"package-list\">");
                for package in packages {
                    let _ = write!(
                        out,
                        "<li><span class=\"badge warn\">added version</span> <code>{}</code> <strong>{}</strong> <span class=\"muted\">{}</span></li>",
                        e(&package.name),
                        e(&package.version),
                        e(package.ecosystem.osv())
                    );
                }
                out.push_str("</ul>");
            }
        } else {
            out.push_str("<p class=\"muted\">Added registry package versions unavailable: no readable supported changed lockfile was compared.</p>");
        }
        out.push_str("</div></details></section>");

        let _ = write!(
            out,
            "<section><details><summary>Files changed ({})</summary><div class=\"details-body\">",
            self.stat_text(number(self.files.len() as u64))
        );
        if self.scope_missing {
            out.push_str("<p class=\"muted\">Planned scope unavailable.</p>");
        }
        if !diff_available {
            out.push_str(
                "<p class=\"muted\">Changed files unavailable: the diff could not be read.</p>",
            );
        } else if self.files.is_empty() {
            out.push_str("<p class=\"muted\">No changed files.</p>");
        } else {
            out.push_str("<div class=\"table\"><table><thead><tr><th>File</th><th class=\"num\">Added</th><th class=\"num\">Deleted</th><th>Plan</th></tr></thead><tbody>");
            let mut files: Vec<&ChangedFile> = self.files.iter().collect();
            // Unplanned files first, then by path.
            files.sort_by(|a, b| a.planned.cmp(&b.planned).then(a.path.cmp(&b.path)));
            for file in files.iter().take(MAX_FILES) {
                let (a, d) = match file.lines {
                    Some((a, d)) => (format!("+{}", number(a)), format!("−{}", number(d))),
                    None => ("binary".into(), String::new()),
                };
                let (plan, class) = if file.planned {
                    ("<span class=\"badge\">planned</span>", "planned")
                } else if self.scope_missing {
                    ("<span class=\"badge\">unavailable</span>", "unknown")
                } else {
                    ("<span class=\"badge warn\">unplanned</span>", "unplanned")
                };
                let _ = write!(
                    out,
                    "<tr class=\"{}\"><td><code>{}</code></td><td class=\"num add\">{}</td><td class=\"num del\">{}</td><td>{plan}</td></tr>",
                    class,
                    e(&file.path),
                    e(&a),
                    e(&d)
                );
            }
            out.push_str("</tbody></table></div>");
            if files.len() > MAX_FILES {
                let _ = write!(
                    out,
                    "<p class=\"muted\">And {} more files.</p>",
                    number((files.len() - MAX_FILES) as u64)
                );
            }
        }
        out.push_str("</div></details></section>");

        if !self.overrides.is_empty() {
            out.push_str("<section><h2>Settings for this run</h2><div class=\"table\"><table><thead><tr><th>Setting</th><th>Value</th><th>Asked as</th><th>Step</th></tr></thead><tbody>");
            for o in &self.overrides {
                let asked = match (&o.quote, o.source.as_str()) {
                    (Some(quote), _) => format!("“{quote}”"),
                    (None, "flag") => "--set".to_string(),
                    (None, source) => source.to_string(),
                };
                let _ = write!(
                    out,
                    "<tr><td><code>{}</code></td><td><code>{}</code></td><td>{}</td><td>{}</td></tr>",
                    e(&o.key),
                    e(&o.value),
                    e(&asked),
                    e(&o.step)
                );
            }
            out.push_str("</tbody></table></div></section>");
        }

        if let Some(large) = &self.large_files {
            let _ = write!(
                out,
                "<section><h2>Large files that grew</h2><p class=\"muted\">{} Limit: {} non-blank lines.</p><ul>",
                e(&large.note),
                number(large.limit)
            );
            for file in &large.files {
                let _ = write!(
                    out,
                    "<li><code>{}</code> — {} → {} non-blank lines</li>",
                    e(&file.path),
                    number(file.before),
                    number(file.after)
                );
            }
            out.push_str("</ul></section>");
        }

        if !self.mutants.is_empty() {
            out.push_str("<section><h2>Mutants that survived, with a reason</h2><ul>");
            for mutant in &self.mutants {
                let text = |k: &str| mutant[k].as_str().unwrap_or_default();
                let _ = write!(
                    out,
                    "<li><code>{}:{}</code> <code>{}</code> → <code>{}</code> — {}</li>",
                    e(text("path")),
                    mutant["line"].as_u64().unwrap_or(0),
                    e(text("original")),
                    e(text("replacement")),
                    e(text("reason"))
                );
            }
            out.push_str("</ul></section>");
        }
    }
}

/// The start of the caveat that says that mutation testing had nothing to test. The page keeps
/// it at every level.
const NOTHING_TO_TEST: &str = "Mutation testing had nothing to test in ";

/// `rows` as cards: a heading line with the id, the severity badge and the place, a list of
/// the short fields ("Problem", "Why it matters", "Fix" and a reason when there is one), and the
/// full text folded below.
fn findings_list(out: &mut String, e: &dyn Fn(&str) -> String, rows: &[FollowUpRow]) {
    out.push_str("<div class=\"fcards\">");
    for row in rows {
        let at = match row.url.as_deref().filter(|url| web_url(url)) {
            Some(url) => format!(
                "<a href=\"{}\" target=\"_blank\" rel=\"noopener noreferrer\">{}</a>",
                e(url),
                e(&row.name)
            ),
            None => format!("<code>{}</code>", e(&row.at)),
        };
        // The severity reads `<emoji> <word>`.
        let _ = write!(
            out,
            "<article class=\"fcard\"><h3><strong>{}</strong><span class=\"badge\">{}</span>{at}{}</h3><dl>",
            e(&row.id),
            e(&row.severity),
            e(&row.note),
        );
        let fields = [
            ("Problem", Some(row.problem.as_str())),
            ("Why it matters", row.impact.as_deref()),
            ("Fix", row.fix.as_deref()),
            ("Reason", row.reason.as_deref()),
        ];
        for (name, text) in fields {
            if let Some(text) = text.filter(|text| !text.is_empty()) {
                let _ = write!(
                    out,
                    "<dt>{name}</dt><dd>{}</dd>",
                    super::report_markdown::inline(&e(text))
                );
            }
        }
        let _ = write!(
            out,
            "</dl><details><summary>Full reviewer text</summary>{}</details></article>",
            super::report_markdown::render(&e(&row.text))
        );
    }
    out.push_str("</div>");
}

fn commit_url(top: &Path, commit: &str) -> Option<String> {
    if !super::valid_commit(commit) {
        return None;
    }
    let blob = super::blob_url(top, commit, "")?;
    let repository = blob.strip_suffix(&format!("/blob/{commit}/"))?;
    Some(format!("{repository}/commit/{commit}"))
}

fn web_url(url: &str) -> bool {
    url.starts_with("https://") || url.starts_with("http://")
}

fn number(value: u64) -> String {
    let digits = value.to_string();
    let mut formatted = String::with_capacity(digits.len() + digits.len() / 3);
    for (index, digit) in digits.chars().enumerate() {
        if index > 0 && (digits.len() - index).is_multiple_of(3) {
            formatted.push(',');
        }
        formatted.push(digit);
    }
    formatted
}

/// The last 6 digits of `commit`, the label of its link.
fn short(commit: &str) -> &str {
    commit
        .len()
        .checked_sub(6)
        .and_then(|start| commit.get(start..))
        .unwrap_or(commit)
}

/// Escape text for HTML content and quoted attribute values.
pub(crate) fn escape(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for c in text.chars() {
        match c {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&#39;"),
            // Markdown reads `[text](url)`, `![` and `[id]:` as links, also in HTML. GitHub's
            // content filter refuses an artifact that holds them.
            '[' => out.push_str("&#91;"),
            ']' => out.push_str("&#93;"),
            c if c.is_control() && !matches!(c, '\n' | '\t') => {
                let _ = write!(out, "&#x{:x};", c as u32);
            }
            c => out.push(c),
        }
    }
    out
}

const STYLE: &str = r#"
:root{color-scheme:light dark;--bg:#fff;--fg:#1f2328;--muted:#59636e;--line:#d1d9e0;--card:#f6f8fa;--add:#1a7f37;--del:#cf222e;--warn:#9a6700;--warnbg:#fff8c5;--ok:#1a7f37;--link:#0969da}
@media (prefers-color-scheme:dark){:root{--bg:#0d1117;--fg:#e6edf3;--muted:#9198a1;--line:#3d444d;--card:#151b23;--add:#3fb950;--del:#f85149;--warn:#d29922;--warnbg:#2e2512;--ok:#3fb950;--link:#58a6ff}}
*{box-sizing:border-box}body{margin:0;background:var(--bg);color:var(--fg);font:15px/1.5 -apple-system,BlinkMacSystemFont,"Segoe UI",Helvetica,Arial,sans-serif}main{max-width:960px;margin:0 auto;padding:32px 20px 64px}header{padding-bottom:12px}h1{font-size:1.7em;line-height:1.2;margin:.25em 0 .45em;overflow-wrap:anywhere}h2{font-size:1.15em;margin:.2em 0 .7em}h3{font-size:1em;margin:1.2em 0 .4em}section:not(.stats){margin-top:28px}code{font:12.5px ui-monospace,SFMono-Regular,Menlo,monospace;background:var(--card);padding:.1em .35em;border-radius:6px;overflow-wrap:anywhere}a{color:var(--link)}.kicker,.eyebrow{margin:0;color:var(--muted);font-size:.75em;font-weight:600;text-transform:uppercase;letter-spacing:.08em}.meta,.muted,.note{color:var(--muted)}.meta{overflow-wrap:anywhere}.note{font-size:.85em}.stats{display:flex;flex-wrap:wrap;gap:8px 24px;border-block:1px solid var(--line);padding:12px 0}.stat{display:flex;gap:7px;align-items:baseline;font-size:.84em}.stat span{color:var(--muted)}.stat strong{font-size:1em;font-variant-numeric:tabular-nums}.stat.add strong,.add{color:var(--add)}.stat.del strong,.del{color:var(--del)}.stat.warn strong{color:var(--warn)}.exceptions-panel{border:1px solid var(--line);border-left:3px solid var(--warn);border-radius:8px;padding:16px 18px;background:var(--card)}.exceptions-panel h2{margin-top:0}.exceptions{padding-left:1.3em}.shot-grid{display:grid;grid-template-columns:repeat(auto-fit,minmax(min(100%,210px),1fr));gap:10px}.shot{border:1px solid var(--line);border-radius:8px;padding:14px;background:var(--card);min-width:0}.shot p{font-variant-numeric:tabular-nums;margin:.7em 0;color:var(--muted);font-size:.9em}.shot a{font-size:.85em;margin-right:8px}.funnel{display:flex;gap:4px;align-items:stretch;margin:4px 0 10px}.stage{flex:1;border-radius:6px;padding:7px 10px;background:var(--card);border:1px solid var(--line);text-align:center}.stage b{display:block;font-size:1.25em}.stage span{font-size:.76em;color:var(--muted)}.stage .ok{color:var(--ok)}.stage .warn{color:var(--warn)}.stage .bad{color:var(--del)}.stage .muted{color:var(--muted)}.arrow{align-self:center;color:var(--muted)}.lbl{font-size:.7em;text-transform:uppercase;letter-spacing:.08em;color:var(--muted);margin:12px 0 5px}.pill{display:inline-flex;align-items:center;gap:5px;border:1px solid var(--line);color:var(--fg);border-radius:999px;padding:2px 10px;font-size:.82em;margin:0 6px 6px 0}.pill.ok{border-color:var(--ok);color:var(--ok)}.pill.warn{border-color:var(--warn);color:var(--warn)}.pill.bad{border-color:var(--del);color:var(--del)}.pill.off{color:var(--muted)}.pill .c,.count{font-weight:600}.pill .r{font-size:.75em;color:var(--muted);border:1px solid var(--line);border-radius:4px;padding:0 4px}.round{margin-top:10px}.round summary{cursor:pointer;color:var(--muted)}.round .details-body{border-top:0;padding:8px 0 0}.inline{display:flex;flex-wrap:wrap;align-items:center;gap:6px 12px;margin:0}.inline .ok{color:var(--ok)}.inline .warn{color:var(--warn)}.inline .bad{color:var(--del)}.inline .muted{color:var(--muted)}.package-summary{border:1px solid var(--line);border-radius:8px}.package-summary summary{cursor:pointer;font-weight:600;padding:14px 16px}.details-body{border-top:1px solid var(--line);padding:0 16px 12px}.package-list li{margin:.4em 0}.table{overflow-x:auto}table{border-collapse:collapse;width:100%;font-size:.92em}th,td{text-align:left;padding:6px 8px;border-bottom:1px solid var(--line);vertical-align:top}.num{text-align:right;white-space:nowrap;font-variant-numeric:tabular-nums}
tfoot td{font-weight:600;border-bottom:0}tr.unplanned td{background:var(--warnbg)}.badge{display:inline-block;font-size:.75em;padding:.05em .55em;border:1px solid var(--line);border-radius:2em;color:var(--muted)}.badge.warn{color:var(--warn);border-color:var(--warn)}.badge.ok{color:var(--ok);border-color:var(--ok)}.badge.bad{color:var(--del);border-color:var(--del)}@media (max-width:480px){main{padding:22px 16px 48px}.stats{gap:8px 16px}}@media (prefers-reduced-motion:reduce){*,*::before,*::after{animation:none!important;transition:none!important}}.fcards{display:grid;gap:12px;margin:12px 0}.fcard{border:1px solid var(--line);border-radius:8px;background:var(--card);padding:14px 16px}.fcard h3{margin:0 0 10px;font-size:1em;font-weight:600;display:flex;flex-wrap:wrap;gap:6px 8px;align-items:baseline}.fcard dl{margin:0;display:grid;grid-template-columns:max-content 1fr;gap:6px 14px;line-height:1.5}.fcard dt{font-weight:600}.fcard dd{margin:0}.fcard details{margin-top:10px;font-size:.9em}.fcard summary{cursor:pointer;color:var(--muted)}.fcard details p{color:var(--muted);margin:.6em 0 0}@media (max-width:720px){.fcard dl{grid-template-columns:1fr}.fcard dd{margin-bottom:6px}}
"#;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_run_report_lists_a_confirmed_removal_with_every_record_field() {
        let repo = crate::testutil::temp_repo("report-confirmed-removal");
        let git = |args: &[&str]| crate::testutil::git(&repo, args).unwrap();
        std::fs::create_dir_all(repo.join("tests")).unwrap();
        std::fs::write(
            repo.join("tests/behavior.rs"),
            "#[test]\nfn answer() {}\n#[test]\nfn stays() {}\n",
        )
        .unwrap();
        git(&["add", "."]);
        git(&["commit", "--quiet", "--no-gpg-sign", "-m", "base"]);
        let recorded = git(&["rev-parse", "HEAD"]).trim().to_owned();
        let blob = git(&["rev-parse", &format!("{recorded}:tests/behavior.rs")])
            .trim()
            .to_owned();
        let run = "T-0000000000000000000000000E";
        let dir = repo.join(".git/adlc-next/runs").join(run);
        std::fs::create_dir_all(&dir).unwrap();
        adlc_packs::changes::record_base(&repo, &dir).unwrap();
        std::fs::write(repo.join("tests/behavior.rs"), "#[test]\nfn stays() {}\n").unwrap();
        git(&["add", "tests/behavior.rs"]);
        git(&[
            "commit",
            "--quiet",
            "--no-gpg-sign",
            "-m",
            "remove duplicate test",
        ]);
        let head = git(&["rev-parse", "HEAD"]).trim().to_owned();
        // adlc-lint-ignore run-data-reference -- The test builds a synthetic run folder for its removal record.
        let folder = repo.join(".adlc/changes").join(run);
        std::fs::create_dir_all(&folder).unwrap();
        std::fs::write(
            folder.join("test-removals.json"),
            serde_json::json!({
                "schema": "adlc.test-removals/1",
                "removals": [{
                    "path": "tests/behavior.rs",
                    "test": "answer",
                    "blob": blob.clone(),
                    "commit": head.clone(),
                    "base": {"result": "passed", "log": "test answer ... ok"},
                    "head": {"result": "absent", "log": "no test named answer"},
                    "reason": {
                        "kind": "duplicate",
                        "detail": "It duplicates the test that stays.",
                    },
                    "replacement": {"path": "tests/behavior.rs", "test": "stays"},
                }],
            })
            .to_string(),
        )
        .unwrap();
        let state: crate::state::RunState = serde_json::from_value(serde_json::json!({
            "run": run,
            "request": "Synthetic request",
            "session": "s-1",
            "open": 0,
            "status": "open",
            "flail": {},
            "waiting_for": "agent",
            "questions": [],
            "answers": [],
            "retroactive": {"head": recorded.clone()},
        }))
        .unwrap();
        crate::state::save_atomic(&dir, &state).unwrap();
        std::fs::write(
            dir.join("review.json"),
            serde_json::json!({
                "schema": "adlc.review/1",
                "round": 1,
                "phase": "passed",
                "from": recorded.clone(),
                "to": head.clone(),
                "documents_from": head.clone(),
                "reviewers": ["tests"],
                "may_write": [],
                "frozen": [],
                "results": [{
                    "id": "tests",
                    "model": "synthetic/reviewer",
                    "same_family": false,
                    "status": "passed",
                    "findings": [],
                    "error": null,
                    "removalConfirmations": [{
                        "path": "tests/behavior.rs",
                        "test": "answer",
                        "confirmed": true,
                        "reason": "The other test checks the same answer.",
                    }],
                }],
                "history": [],
                "verdicts": [],
                "follow_ups": [],
                "confirmed": [],
                "evidence": [],
                "last_id": 1,
            })
            .to_string(),
        )
        .unwrap();
        let report = Report::read(&repo, &dir, run, &head);
        assert_eq!(report.branch_tests.len(), 1, "{:?}", report.branch_tests);
        let line = &report.branch_tests[0];
        for wanted in [
            "Removed branch test `answer` in `tests/behavior.rs`",
            &format!("blob `{blob}`"),
            &format!("commit `{head}`"),
            "base passed (`test answer ... ok`)",
            "HEAD absent (`no test named answer`)",
            "reason duplicate: It duplicates the test that stays.",
            "replacement `tests/behavior.rs::stays`",
            "confirmed by `tests`: The other test checks the same answer.",
        ] {
            assert!(line.contains(wanted), "{wanted}: {line}");
        }
        let html = report.render();
        assert!(
            html.contains("<h2>Branch tests changed after the recorded head (1)</h2>")
                && html.contains(
                    "Removed branch test <code>answer</code> in <code>tests/behavior.rs</code>"
                )
                && html.contains(&format!("blob <code>{blob}</code>")),
            "{html}"
        );
        let body = super::super::guide::body_with_footer(
            &repo,
            &dir,
            run,
            Some(&head),
            "Synthetic change.\n",
            false,
            &[],
            None,
            &[],
        )
        .unwrap();
        assert!(
            !body.contains("Removed branch test")
                && !body.contains(&blob)
                && !body.contains("tests/behavior.rs"),
            "the pull request body leaves out the confirmed removal: {body}"
        );
    }

    #[test]
    fn a_size_shows_a_meter_of_four_dots() {
        for (size, expected) in [
            ("quick", "quick ●○○○"),
            ("light", "light ●●○○"),
            ("full", "full ●●●○"),
            ("deep", "deep ●●●●"),
            ("unknown", "unknown"),
        ] {
            assert_eq!(size_meter(size), expected, "{size}");
        }
    }

    #[test]
    fn a_file_is_planned_by_a_path_a_folder_a_glob_or_the_run_folder() {
        let scope: Vec<String> = ["src/slides/**", "docs/a.md", "crates/core/"]
            .map(str::to_owned)
            .to_vec();
        for (path, expected) in [
            ("src/slides/text.ts", true),
            ("src/slides/deep/text.ts", true),
            ("docs/a.md", true),
            ("crates/core/src/lib.rs", true),
            (".adlc/changes/T-1/spec.md", true),
            (".adlc/changes/T-2/spec.md", false),
            ("docs/a.mdx", false),
            ("crates/core-extra/lib.rs", false),
            ("src/other.ts", false),
        ] {
            assert_eq!(planned(path, &scope, "T-1"), expected, "{path}");
        }
        assert!(planned("anything", &[".".into()], "T-1"));
        assert!(!planned("anything", &[], "T-1"));
    }

    #[test]
    fn a_setting_shows_only_when_it_added_work() {
        let setting = |key: &str, level: &str| serde_json::json!({"key": key, "level": level});
        // (key, level, tour made, shown)
        for (key, level, tour, shown) in [
            ("pullRequest.artifacts", "complex", true, true),
            ("pullRequest.artifacts", "every", false, false),
            ("planReview.diagram", "every", false, true),
            ("planReview.diagram", "most", true, false),
        ] {
            let mut stats = serde_json::json!({"slowSettings": [setting(key, level)]});
            keep_settings_that_added_work(&mut stats, tour);
            assert_eq!(
                stats["slowSettings"].as_array().unwrap().len(),
                usize::from(shown),
                "{key} {level} tour {tour}"
            );
        }
    }

    #[test]
    fn an_answer_names_who_gave_it_and_how() {
        use crate::state::{Answer, AnswerBy, Question, RunState};
        let question = |id: &str| Question {
            id: id.into(),
            text: format!("Question {id}?"),
            options: vec!["Keep".into(), "Drop".into()],
            recommended: Some("Keep".into()),
            ..Question::default()
        };
        let answer = |id: &str, text: &str, by: AnswerBy| Answer {
            question: id.into(),
            text: text.into(),
            reply: None,
            by,
            at: 1,
        };
        let mut state: RunState = serde_json::from_value(serde_json::json!({
            "run": "T-1", "request": "Synthetic request", "session": "s-1", "open": 0,
            "status": "open", "flail": {}, "waiting_for": "agent", "questions": [], "answers": []
        }))
        .unwrap();
        for id in ["D1", "D2", "D3", "D4"] {
            state.planning_questions.insert(id.into(), question(id));
        }
        state.questions = vec![question("test-command")];
        state.answers = vec![
            answer("D1", "Keep", AnswerBy::Owner),
            answer("D2", "Drop", AnswerBy::Owner),
            answer("D3", "Only on main.", AnswerBy::Owner),
            answer("D4", "Keep", AnswerBy::Away),
            answer("approval-1", "approve", AnswerBy::Owner),
            answer("test-command", "Keep", AnswerBy::Proxy),
            answer("settle-first", "Go on", AnswerBy::Owner),
            // A later answer to the same question replaces the earlier one in place.
            answer("D2", "Keep", AnswerBy::Agent),
        ];
        let rows: Vec<(String, String, bool, AnswerKind)> = questions(&state)
            .into_iter()
            .map(|row| (row.id, row.phase, row.by_user, row.kind))
            .collect();
        let plan = phase_label("plan");
        let approval = phase_label("plan-approval");
        let row = |id: &str, phase: &str, user, kind| (id.to_owned(), phase.to_owned(), user, kind);
        assert_eq!(
            rows,
            [
                row("D1", &plan, true, AnswerKind::Recommended),
                row("D2", &plan, false, AnswerKind::Recommended),
                row("D3", &plan, true, AnswerKind::TextInput),
                row("D4", &plan, false, AnswerKind::Recommended),
                row("test-command", &plan, false, AnswerKind::Recommended),
                row("settle-first", &approval, true, AnswerKind::Option),
            ]
        );
        // Questions from one phase show no phase heading; from two, each phase gets one.
        let mut rows = questions(&state);
        let page = |rows: &[QuestionRow]| {
            Report {
                questions: rows.to_vec(),
                ..Report::default()
            }
            .render()
        };
        let one = page(&rows);
        assert!(one.contains("<h2>❓ Questions (6)</h2>"), "{one}");
        assert!(!one.contains("<h3>"), "{one}");
        // A page without a spec has no Done-when table; a page with one has it in the summary.
        assert!(!one.contains("Done when"), "{one}");
        let spec = "# T\n\n## Intent\nKeep rows.\n\n## Done when\n1. **Rows are kept.** [`rows.rs`](https://example.com/rows.rs#L1-L2) calls [`keep`](https://example.com/keep.rs), not `[skip](https://example.com/skip.rs)` or [ftp](ftp://example.com), and not ![diagram](https://example.com/diagram.png). See [Rust](https://en.wikipedia.org/wiki/Rust_(programming_language)) and ![See [guide](https://example.com)](https://example.com/a.png).\n\n## Out of scope\n- None.\n\n---\n\n## Appendix\n### Checks\nCheck 1: `cargo test rows`\n";
        let backed = Report {
            evidence: super::super::evidence_table::rows(
                spec,
                &[("build".into(), "pass".into())],
                None,
                None,
                None,
            ),
            ..Report::default()
        }
        .render();
        assert!(
            backed.contains("<details><summary>🧾 Done when (1)</summary>"),
            "{backed}"
        );
        assert!(!backed.contains("<details open"), "{backed}");
        // A promise reads inline Markdown: bold, code and links to web addresses, also with
        // balanced parentheses. A code span, an image with its text and a link to another scheme
        // stay text.
        assert!(
            backed.contains("<td><strong>Rows are kept.</strong> <a href=\"https://example.com/rows.rs#L1-L2\"><code>rows.rs</code></a> calls <a href=\"https://example.com/keep.rs\"><code>keep</code></a>, not <code>&#91;skip&#93;(https://example.com/skip.rs)</code> or &#91;ftp&#93;(ftp://example.com), and not !&#91;diagram&#93;(https://example.com/diagram.png). See <a href=\"https://en.wikipedia.org/wiki/Rust_(programming_language)\">Rust</a> and !&#91;See &#91;guide&#93;(https://example.com)&#93;(https://example.com/a.png).</td>"),
            "{backed}"
        );
        assert_eq!(super::super::artifacts::host_filter_problem(&backed), None);
        rows[5].phase = "P5 Review".into();
        let two = page(&rows);
        for heading in [plan.as_str(), "P5 Review"] {
            assert_eq!(
                two.matches(&format!("<h3>{heading}</h3>")).count(),
                1,
                "{two}"
            );
        }
    }

    #[test]
    fn the_page_escapes_every_value_and_marks_unplanned_files() {
        let hostile = "<script>alert(1)</script>\"'&";
        let secret = ["ghp", "_", &"a".repeat(36)].concat();
        let report = Report {
            commit: "a".repeat(40),
            spec_url: Some(format!(
                "https://github.com/example/project/blob/c/{hostile}"
            )),
            title: format!("{hostile} {secret}"),
            quality_repairs: Some(format!("Repair {hostile}")),
            scope: vec!["src/**".into()],
            files: vec![
                ChangedFile {
                    path: "src/a.rs".into(),
                    lines: Some((3, 1)),
                    planned: true,
                },
                ChangedFile {
                    path: format!("other/{hostile}.rs"),
                    lines: Some((40, 0)),
                    planned: false,
                },
                ChangedFile {
                    path: "img.png".into(),
                    lines: None,
                    planned: false,
                },
            ],
            detail: true,
            size: Some("deep"),
            review: crate::run_stats::review(&serde_json::json!({
                "findings": [{"step": "review", "reviewers": [{"id": "correctness", "raised": 1}]}],
                "scope": {"changed": 3, "unplanned": 2}
            })),
            questions: vec![
                QuestionRow {
                    phase: "P1 Plan".into(),
                    id: "D1".into(),
                    text: hostile.into(),
                    answer: hostile.into(),
                    by_user: true,
                    kind: AnswerKind::TextInput,
                },
                QuestionRow {
                    phase: "P1 Plan".into(),
                    id: "D2".into(),
                    text: "Keep it?".into(),
                    answer: "Keep".into(),
                    by_user: false,
                    kind: AnswerKind::Recommended,
                },
            ],
            follow_ups: vec![
                FollowUpRow {
                    id: "R1".into(),
                    severity: "🔴 high".into(),
                    at: "src/deep/Chart.tsx:102".into(),
                    name: "Chart.tsx:102".into(),
                    url: Some(
                        "https://github.com/example/project/blob/c/src/deep/Chart.tsx#L102".into(),
                    ),
                    note: String::new(),
                    text: "Retry the call.".into(),
                    problem: "A failed call is not tried again.".into(),
                    impact: Some("One network error stops the save.".into()),
                    fix: Some("Try the call once more.".into()),
                    reason: Some("needs-owner: The plan has no retry setting.".into()),
                },
                FollowUpRow {
                    id: "R2".into(),
                    severity: "🟡 low".into(),
                    at: format!("{hostile}:3"),
                    name: format!("{hostile}:3"),
                    url: Some(format!(
                        "https://github.com/example/project/blob/c/{hostile}"
                    )),
                    note: String::new(),
                    text: format!("{hostile} [spec](docs/spec.md) ![logo] [1]: x"),
                    problem: format!("{hostile} [spec](docs/spec.md)"),
                    impact: None,
                    fix: None,
                    reason: None,
                },
            ],
            overrides: vec![
                crate::state::RunOverride {
                    key: "questions.level".into(),
                    value: "every-choice".into(),
                    source: "owner".into(),
                    quote: Some(hostile.into()),
                    step: "start".into(),
                },
                crate::state::RunOverride {
                    key: "pullRequest.draft".into(),
                    value: "true".into(),
                    source: "flag".into(),
                    quote: None,
                    step: "build".into(),
                },
            ],
            steps: vec![
                ("build".into(), "pass".into()),
                ("test-first".into(), "pass, no failing test needed".into()),
            ],
            findings: Some(
                serde_json::json!({"notFixed":[{"id":"R1","severity":"high","path":hostile,"line":3,"text":hostile}]}),
            ),
            mutants: vec![
                serde_json::json!({"path":"src/a.rs","line":2,"original":"<","replacement":"<=","reason":hostile}),
            ],
            large_files: Some(adlc_review::large_files::Advisory {
                note: adlc_review::large_files::NOTE.into(),
                limit: 1000,
                files: vec![adlc_review::large_files::Grown {
                    path: format!("src/{hostile}.rs"),
                    before: 1200,
                    after: 1250,
                }],
            }),
            tool_owned: vec![".husky/_/".into(), format!("{hostile}/")],
            tests_outside_change: vec![format!("⚠️ Flaky pass at `build`: `{hostile}` failed.")],
            flagged_failures: vec![adlc_evidence::ContinuedFailure {
                schema: adlc_evidence::CONTINUED_FAILURE_SCHEMA.into(),
                step: "build".into(),
                tree: "a".repeat(40),
                base: "b".repeat(40),
                cause: Some("test-failed".into()),
                tests: vec![hostile.into()],
                summary: format!("Failed: {hostile}"),
                owner_reply: None,
                command: Some("./cargo test".into()),
                flagged: true,
            }],
            ..Report::default()
        };
        let html = report.render();
        // A flagged failure shows its failed tests, command and detail in the report artifact.
        assert!(
            html.contains("<h2>⚠️ Flagged failures (1)</h2>")
                && html.contains("&lt;script&gt;alert(1)&lt;/script&gt;&quot;&#39;&amp;")
                && html.contains("<strong>Failed tests:</strong>")
                && html.contains("<strong>Command:</strong> <code>./cargo test</code>")
                && html.contains("Failed: &lt;script&gt;alert(1)&lt;/script&gt;&quot;&#39;&amp;"),
            "{html}"
        );
        // The tests outside the change show in the summary as a warning, escaped.
        assert!(
            html.contains("<h2>⚠️ Tests outside the change (1)</h2>")
                && html.contains("<code>&lt;script&gt;alert(1)&lt;/script&gt;&quot;&#39;&amp;</code> failed.</li>"),
            "{html}"
        );
        assert!(!html.contains("ABC-12"), "the title has no handle");
        // The tool-owned folders show in the summary, escaped.
        assert!(
            html.contains("<h2>Folders that tools own (2)</h2>")
                && html.contains("<li><code>.husky/_/</code></li>")
                && html.contains(
                    "<li><code>&lt;script&gt;alert(1)&lt;/script&gt;&quot;&#39;&amp;/</code></li>"
                ),
            "{html}"
        );
        // GitHub's content filter takes the page as published.
        let published = super::super::artifacts::space_after_links(&html);
        assert_eq!(
            super::super::artifacts::host_filter_problem(&published),
            None
        );
        // Each answer names who gave it, then how. One phase shows no phase heading.
        assert!(
            html.contains("<li><strong>User input:</strong> &lt;script&gt;alert(1)&lt;/script&gt;&quot;&#39;&amp;</li>"),
            "{html}"
        );
        assert!(
            html.contains("<li><strong>Agent choice:</strong> Keep (recommended)</li>"),
            "{html}"
        );
        assert!(!html.contains("<h3>P1 Plan</h3>"), "{html}");
        // One follow-ups list of cards, highest severity first, with the hint for its first id.
        // Each card has the short fields, and its link shows the file name. The full text is
        // folded under it, with no reason in the short fields' place.
        assert!(
            html.contains("<h2>Follow-ups (defects: 1 high · suggestions: 1 low)</h2>"),
            "{html}"
        );
        // The detail sections move: the change statistics and What is unusual come before
        // Follow-ups, then Review, then Visual evidence, then the other sections in their order.
        let statistics = html.find("aria-label=\"Change statistics\"").unwrap();
        let unusual = html.find("<h2>What is unusual</h2>").unwrap();
        let follow_ups = html.find("<h2>Follow-ups").unwrap();
        let review = html.find("<h2>🔍 Review</h2>").unwrap();
        let visual = html.find("<h2>Visual evidence</h2>").unwrap();
        let flagged = html.find("<h2>⚠️ Flagged failures").unwrap();
        assert!(
            statistics < unusual
                && unusual < follow_ups
                && follow_ups < review
                && review < visual
                && visual < flagged,
            "{html}"
        );
        assert_eq!(html.matches("<h2>🔍 Review</h2>").count(), 1, "{html}");
        // Review shows a funnel and a tag per reviewer, and no repeated scope line.
        assert!(
            html.contains(
                "<div class=\"funnel\"><div class=\"stage\"><b>1</b><span>raised</span></div><div class=\"arrow\">→</div><div class=\"stage\"><b class=\"muted\">0</b><span>fixed</span></div></div><div class=\"lbl\">Reviewed by</div><span class=\"pill\">correctness <span class=\"c\">1</span></span>"
            ),
            "{html}"
        );
        assert!(!html.contains("Changed files: 3"), "{html}");
        // Review has no table: each reviewer tag carries its own outcome.
        assert!(!html.contains("By step and reviewer"), "{html}");
        // The level shows only in the header, and the change statistics have no level.
        assert!(
            html.contains("<p class=\"meta\">Level: deep ●●●●"),
            "{html}"
        );
        assert!(
            !html.contains("<span>Run:</span>") && !html.contains("<span>Level:</span>"),
            "{html}"
        );
        assert!(
            html.contains(
                "Nothing is needed from you. To act on one, ask your agent to \"fix R1\"."
            ),
            "{html}"
        );
        assert!(
            html.contains("<article class=\"fcard\"><h3><strong>R1</strong><span class=\"badge\">🔴 high</span><a href=\"https://github.com/example/project/blob/c/src/deep/Chart.tsx#L102\" target=\"_blank\" rel=\"noopener noreferrer\">Chart.tsx:102</a></h3><dl><dt>Problem</dt><dd>A failed call is not tried again.</dd><dt>Why it matters</dt><dd>One network error stops the save.</dd><dt>Fix</dt><dd>Try the call once more.</dd><dt>Reason</dt><dd>needs-owner: The plan has no retry setting.</dd></dl><details><summary>Full reviewer text</summary>Retry the call.</details></article>"),
            "{html}"
        );
        // A finding from before the short fields has a problem line and no other field.
        assert!(!html.contains("<dt>Why it matters</dt><dd></dd>"), "{html}");
        // Disputed findings never show.
        assert!(!html.contains("Disputed"), "{html}");
        assert!(!html.contains("Verifier reason"), "{html}");
        // The files are folded, and no section repeats the findings or lists signals or
        // caveats.
        assert!(
            html.contains("<details><summary>Files changed (3)</summary>"),
            "{html}"
        );
        for gone in [
            "Planned scope:",
            "<h2>Signals",
            "<h2>Caveats",
            "Review findings the run did not fix",
        ] {
            assert!(!html.contains(gone), "{gone}: {html}");
        }
        assert!(!html.contains("<script"), "raw markup leaked");
        assert!(!html.contains(&secret), "a credential-shaped value leaked");
        assert!(html.contains("&lt;script&gt;"));
        // Validation overview shows one-line counts and a tag per step with a result icon.
        // A passing tag names only the step, unless the result says more than pass.
        assert!(
            html.contains(
                "<p class=\"inline\"><span class=\"ok count\">✓ 2 passed</span><span class=\"muted\">·</span><span class=\"muted count\">0 failed</span><span class=\"muted\">·</span><span class=\"muted count\">0 other</span></p><p class=\"lbl\">Steps</p><span class=\"pill ok\">✓ build</span><span class=\"pill ok\">✓ test first · no failing test needed</span>"
            ),
            "{html}"
        );
        assert_eq!(html.matches("class=\"unplanned\"").count(), 2);
        assert_eq!(html.matches("class=\"planned\"").count(), 1);
        // The totals count text lines only.
        assert!(html.contains("<strong>+43</strong>"), "{html}");
        // Unplanned files come first.
        assert!(html.find("img.png").unwrap() < html.find("src/a.rs").unwrap());
        // The exceptions lead the page, and the spec is a link.
        assert!(
            html.contains("<li>2 changed files are outside the planned scope.</li>"),
            "{html}"
        );
        assert!(
            html.contains("<li>1 review findings not fixed.</li>"),
            "{html}"
        );
        // A large file that grew is an exception, so the owner sees the note.
        assert!(
            report
                .exceptions()
                .contains(&"1 large source files grew past 1,000 non-blank lines.".to_string()),
            "{html}"
        );
        assert!(html.contains("\">spec</a> holds the intent"), "{html}");
        assert!(
            html.contains(
                "<strong>Quality repairs:</strong> Repair &lt;script&gt;alert(1)&lt;/script&gt;&quot;&#39;&amp;"
            ),
            "{html}"
        );
        // The run's own settings show with the owner's words, or the flag that set them.
        assert!(
            html.contains("<td><code>questions.level</code></td><td><code>every-choice</code></td><td>“&lt;script&gt;"),
            "{html}"
        );
        assert!(
            html.contains("<td><code>pullRequest.draft</code></td><td><code>true</code></td><td>--set</td><td>build</td>"),
            "{html}"
        );
        // Nothing loads from outside the page.
        for attribute in ["src=", "<link", "@import", "url("] {
            assert!(!html.contains(attribute), "{attribute}");
        }
        assert_eq!(html, report.render(), "rendering must be deterministic");

        for (value, expected) in [
            (0, "0"),
            (999, "999"),
            (1_000, "1,000"),
            (1_234_567, "1,234,567"),
            (u64::MAX, "18,446,744,073,709,551,615"),
        ] {
            assert_eq!(number(value), expected);
        }
        // Below the level's detail, the page holds the summary only: no change statistics,
        // no What is unusual and no Visual evidence.
        let summary_only = Report::default().render();
        assert!(
            !summary_only.contains("Change statistics"),
            "{summary_only}"
        );
        assert!(!summary_only.contains("What is unusual"), "{summary_only}");
        assert!(!summary_only.contains("Visual evidence"), "{summary_only}");
        // Without detail, the planned scope counts stay in the summary when the stats hold
        // scope; with detail, the change statistics strip shows them instead.
        assert_eq!(crate::run_stats::scope_line(&serde_json::json!({})), "");
        let scope_line = crate::run_stats::scope_line(&serde_json::json!({
            "scope": {"changed": 3, "unplanned": 1}
        }));
        let summary_with_scope = Report {
            scope_line: scope_line.clone(),
            ..Report::default()
        }
        .render();
        assert!(
            summary_with_scope
                .contains("<p class=\"muted\">Changed files: 3, outside the planned scope: 1.</p>"),
            "{summary_with_scope}"
        );
        let detailed_with_scope = Report {
            detail: true,
            scope_line,
            ..Report::default()
        }
        .render();
        assert!(
            !detailed_with_scope.contains("Changed files: 3"),
            "{detailed_with_scope}"
        );
        let empty = Report {
            detail: true,
            ..Report::default()
        }
        .render();
        assert!(empty.contains("Changed files unavailable"));
        assert!(empty.contains("Validation unavailable"));
        assert!(empty.contains("<p class=\"muted\">Visual evidence unavailable.</p>"));
        assert!(!empty.contains("No readable visual-check record was found"));
        assert!(empty.contains("Added registry package versions unavailable"));
        assert!(!empty.contains("every step passed"));
        assert!(!empty.contains("No changed files."));
        let empty_diff = Report {
            diff_available: true,
            detail: true,
            ..Report::default()
        }
        .render();
        assert!(empty_diff.contains("No changed files."));

        let mut detailed = report.clone();
        detailed.commit_url = Some("https://example.com/commit/123".into());
        detailed.issue = Some((hostile.into(), Some("https://example.com/issue/1".into())));
        detailed.files[0].lines = Some((1_234, 5_678));
        detailed
            .steps
            .push(("visual-check".into(), "not run".into()));
        detailed.steps.push(("review".into(), "fail".into()));
        // A feedback round folds into one line after the main run's steps.
        for (step, result) in [
            ("feedback-round", "pass"),
            ("build", "pass"),
            ("mutation", "off"),
        ] {
            detailed.steps.push((step.into(), result.into()));
        }
        detailed.step_rounds = vec![0, 0, 0, 0, 1, 1, 1];
        detailed.added_packages = Some(vec![crate::advisories::lockfiles::Package {
            ecosystem: crate::advisories::lockfiles::Ecosystem::Npm,
            name: hostile.into(),
            version: "1.2.3".into(),
        }]);
        detailed.visual = Some(adlc_evidence::visual::VisualEvidence {
            schema: adlc_evidence::visual::VISUAL_SCHEMA.into(),
            rung: "preview".into(),
            tree: "a".repeat(40),
            retakes: 1,
            tolerance: adlc_evidence::visual::Tolerance {
                pixels: 0,
                channel: 0,
            },
            shots: vec![adlc_evidence::visual::Shot {
                name: hostile.into(),
                outcome: adlc_evidence::visual::ShotOutcome::Changed,
                changed_pixels: Some(1234),
                base: vec![],
                head: vec![],
            }],
            links: None,
        });
        let html = detailed.render();
        for expected in [
            "<strong>+1,274</strong>",
            "−5,678",
            "1,234 changed pixels",
            "<span class=\"ok count\">✓ 2 passed</span>",
            "<span class=\"bad count\">1 failed</span>",
            "<span class=\"warn count\">1 other</span>",
            "<span class=\"pill warn\">– visual check · not run</span>",
            "<span class=\"pill bad\">✗ review</span><details class=\"round\">",
            "<details class=\"round\"><summary>Feedback round 1 · ✓ 1 passed · 1 other</summary><div class=\"details-body\"><span class=\"pill ok\">✓ build</span><span class=\"pill off\">– mutation · off</span></div></details>",
            "added version",
            "href=\"https://example.com/commit/123\"",
            "href=\"https://example.com/issue/1\"",
        ] {
            assert!(html.contains(expected), "missing {expected}: {html}");
        }
        assert!(!html.contains("<script"));
        // The header names the run and links the commit, the issue and the spec only.
        assert!(!html.contains(" · base ") && !html.contains(">pull request</a>"));
        assert!(!html.contains("No model wrote it"));
        detailed.commit_url = Some("javascript:alert(1)".into());
        detailed.issue = Some(("ISSUE-1".into(), Some("javascript:alert(1)".into())));
        let html = detailed.render();
        assert!(!html.contains("href=\"javascript:"));
        assert!(html.contains("Issue <code>ISSUE-1</code>"));

        let missing_scope = Report {
            scope_missing: true,
            ..report.clone()
        };
        let html = missing_scope.render();
        assert!(html.contains("Planned scope unavailable"));
        assert!(html.contains("class=\"unknown\""));
        assert!(!html.contains("changed files are outside the planned scope"));
        assert!(
            !missing_scope
                .exceptions()
                .iter()
                .any(|line| line.contains("outside the planned scope"))
        );

        let repo = crate::testutil::temp_repo("report-lockfiles");
        let command = |args: &[&str]| crate::testutil::git(&repo, args).unwrap();
        std::fs::write(repo.join("readme.txt"), "base").unwrap();
        command(&["add", "."]);
        command(&["commit", "-m", "base"]);
        let base = command(&["rev-parse", "HEAD"]).trim().to_owned();
        std::fs::create_dir(repo.join("web")).unwrap();
        std::fs::write(
            repo.join("web/package-lock.json"),
            r#"{"lockfileVersion":1,"dependencies":{"widget":{"version":"2.0.0"}}}"#,
        )
        .unwrap();
        command(&["add", "."]);
        command(&["commit", "-m", "add lockfile"]);
        let head = command(&["rev-parse", "HEAD"]).trim().to_owned();
        let files = vec![ChangedFile {
            path: "web/package-lock.json".into(),
            lines: Some((1, 0)),
            planned: true,
        }];
        let packages = added_packages(&repo, &base, &head, &files).unwrap();
        assert_eq!(packages.len(), 1);
        assert_eq!(
            (&*packages[0].name, &*packages[0].version),
            ("widget", "2.0.0")
        );
        assert!(added_packages(&repo, "missing", &head, &files).is_none());
        assert!(added_packages(&repo, &base, &head, &[]).is_none());
        std::fs::write(repo.join("web/package-lock.json"), "not json").unwrap();
        command(&["add", "."]);
        command(&["commit", "-m", "bad lockfile"]);
        let broken = command(&["rev-parse", "HEAD"]).trim().to_owned();
        assert!(added_packages(&repo, &base, &broken, &files).is_none());
        test_selection_rows();
        quality_repairs_rows();
    }

    /// The page reads the planned quality repairs from the spec at the commit, as one line,
    /// and leaves out `None.`.
    fn quality_repairs_rows() {
        let repo = crate::testutil::temp_repo("report-quality-repairs");
        let git = |args: &[&str]| crate::testutil::git(&repo, args).unwrap();
        std::fs::write(repo.join("base.txt"), "base").unwrap();
        git(&["add", "."]);
        git(&["commit", "--quiet", "--no-gpg-sign", "-m", "base"]);
        let run = "T-0000000000000000000000000D";
        let dir = repo.join(".git/adlc-next/runs").join(run);
        std::fs::create_dir_all(&dir).unwrap();
        let folder = repo.join(".adlc/changes").join(run);
        std::fs::create_dir_all(&folder).unwrap();
        let spec = |repairs: &str| {
            format!(
                "# Synthetic change\n\n## Intent\nKeep rows readable.\n\n## Done when\n1. Rows are readable.\n\n## Behavior choices\nNone.\n\n## Out of scope\nNone.\n\n## Known gaps\nNone.\n\n## Quality repairs\n{repairs}\n\n---\n\n## Appendix\n\n### Changes\n- `src/a.rs`: change.\n\n### Checks\nCheck 1: `cargo test`\n"
            )
        };
        for (name, repairs, want) in [
            (
                "listed",
                "Repair `tests/rows.rs`.\n\nAdd the missing test.",
                Some("Repair `tests/rows.rs`. Add the missing test."),
            ),
            ("none", "None.", None),
        ] {
            std::fs::write(folder.join("spec.md"), spec(repairs)).unwrap();
            git(&["add", "."]);
            git(&["commit", "--quiet", "--no-gpg-sign", "-m", name]);
            let mut report = Report::read(&repo, &dir, run, "HEAD");
            assert_eq!(report.quality_repairs.as_deref(), want, "{name}");
            report.detail = true;
            let html = report.render();
            if let Some(want) = want {
                assert!(
                    html.contains(&format!(
                        "<p class=\"muted\"><strong>Quality repairs:</strong> {want}</p>"
                    )),
                    "{name}: {html}"
                );
            } else {
                assert!(!html.contains("Quality repairs:"), "{name}: {html}");
            }
        }
        std::fs::write(
            folder.join("run-record.json"),
            format!(
                "{{\"schema\":\"{}\",\"stats\":{{\"scope\":{{\"changed\":3,\"unplanned\":1}}}}}}",
                crate::run_record::SCHEMA
            ),
        )
        .unwrap();
        git(&["add", "."]);
        git(&["commit", "--quiet", "--no-gpg-sign", "-m", "record"]);
        let report = Report::read(&repo, &dir, run, "HEAD");
        assert_eq!(
            report.scope_line,
            "<p class=\"muted\">Changed files: 3, outside the planned scope: 1.</p>"
        );
        assert!(report.render().contains(&report.scope_line));
    }

    /// The summary line of the last check that resolved `test.selection: "auto"` (contract §6,
    /// "`pull-request`: artifacts").
    fn test_selection_rows() {
        let page = |selection| {
            Report {
                test_selection: selection,
                ..Report::default()
            }
            .render()
        };
        let absent = page(None);
        assert!(!absent.contains("Test selection:"), "{absent}");
        let related = page(Some(Some(("related".into(), None))));
        assert!(
            related.contains("Test selection: auto ran the related tests that ADLC picked."),
            "{related}"
        );
        let configured = page(Some(Some((
            "configured".into(),
            Some("broad-tests-ci".into()),
        ))));
        assert!(
            configured.contains(
                "Test selection: auto ran the configured test commands: test.broadTests is &quot;ci&quot;."
            ),
            "{configured}"
        );
        let unreadable = page(Some(None));
        assert!(
            unreadable.contains("Test selection: unavailable."),
            "{unreadable}"
        );
        let invalid = page(Some(Some((
            "configured".into(),
            Some("<script>alert(1)</script>".into()),
        ))));
        assert!(
            invalid.contains("Test selection: unavailable."),
            "{invalid}"
        );
        assert!(!invalid.contains("<script"), "{invalid}");
        let report = Report {
            test_selection: Some(Some(("related".into(), None))),
            ..Report::default()
        };
        assert!(report.exceptions().is_empty());
        test_selection_read_rows();
    }

    /// The report reads the last post-base-move `test-selection` entry of a `build` or
    /// `static-checks` statement and skips statements from before a base move.
    fn test_selection_read_rows() {
        use adlc_evidence::{
            EvidenceKind, Predicate, Signer, Statement, StepResult, Subject, Tool,
        };
        use adlc_packs::auto_selection::{Fallback, Mode};
        let repo = crate::testutil::temp_repo("report-test-selection");
        std::fs::write(repo.join("base.txt"), "base\n").unwrap();
        let git = |args: &[&str]| crate::testutil::git(&repo, args);
        git(&["add", "."]).unwrap();
        git(&["commit", "--quiet", "--no-gpg-sign", "-m", "base"]).unwrap();
        let digest = adlc_evidence::subject(&repo, "HEAD", None).unwrap();
        let run = "T-0000000000000000000000000C";
        let dir = repo.join(".git/adlc-next/runs").join(run);
        std::fs::create_dir_all(&dir).unwrap();
        let statement = |step: &str, evidence: Vec<adlc_evidence::EvidenceRef>| Statement {
            _type: adlc_evidence::STATEMENT_TYPE.into(),
            subject: vec![Subject {
                name: "change".into(),
                digest: digest.clone(),
            }],
            predicate_type: adlc_evidence::PREDICATE_TYPE.into(),
            predicate: Predicate {
                ticket: run.into(),
                step: step.into(),
                eval: false,
                result: StepResult::Pass,
                signals: vec![],
                reviewers: vec![],
                missing_capabilities: vec![],
                evidence,
                tool: Tool {
                    version: "0.0.0".into(),
                    policy: None,
                    build: None,
                },
                previous: None,
                time: "2026-01-01T00:00:00Z".into(),
            },
        };
        let entry = |step: &str, mode: Mode| {
            let value = adlc_packs::auto_selection::record(step, &digest.git_tree, mode);
            let mut entry = adlc_evidence::put_evidence(
                &repo,
                run,
                EvidenceKind::TestOutput,
                value.to_string().as_bytes(),
            )
            .unwrap();
            entry.name = adlc_evidence::TEST_SELECTION_EVIDENCE.into();
            entry
        };
        adlc_evidence::append_local(
            &repo,
            run,
            statement("build", vec![entry("build", Mode::Related)]),
            &Signer::Unsigned,
        )
        .unwrap();
        let report = Report::read(&repo, &dir, run, "HEAD");
        assert_eq!(
            report.test_selection,
            Some(Some(("related".into(), None))),
            "build"
        );
        adlc_evidence::append_local(
            &repo,
            run,
            statement(
                "static-checks",
                vec![entry(
                    "static-checks",
                    Mode::Configured(Fallback::parse("broad-tests-ci").unwrap()),
                )],
            ),
            &Signer::Unsigned,
        )
        .unwrap();
        let report = Report::read(&repo, &dir, run, "HEAD");
        assert_eq!(
            report.test_selection,
            Some(Some(("configured".into(), Some("broad-tests-ci".into())))),
            "last statement wins and static-checks is included"
        );
        adlc_evidence::append_person_local(
            &repo,
            run,
            statement("plan-approval", vec![]),
            &Signer::Unsigned,
            adlc_evidence::ApprovalSource::Terminal,
        )
        .unwrap();
        let move_evidence = crate::statements::structured_evidence(
            &repo,
            run,
            adlc_evidence::BASE_MOVE_EVIDENCE,
            b"{}",
        )
        .unwrap();
        adlc_evidence::append_base_move(
            &repo,
            run,
            statement(adlc_evidence::BASE_MOVE_STEP, vec![move_evidence]),
            &Signer::Unsigned,
        )
        .unwrap();
        let report = Report::read(&repo, &dir, run, "HEAD");
        assert_eq!(report.test_selection, None, "pre-base-move skipped");
        adlc_evidence::append_local(
            &repo,
            run,
            statement(
                "build",
                vec![entry("build", Mode::Configured(Fallback::LeavesOutNothing))],
            ),
            &Signer::Unsigned,
        )
        .unwrap();
        let report = Report::read(&repo, &dir, run, "HEAD");
        assert_eq!(
            report.test_selection,
            Some(Some((
                "configured".into(),
                Some("leaves-out-nothing".into())
            ))),
            "post-base-move statement"
        );
    }

    #[test]
    fn heavy_load_at_a_step_start_shows_a_note_and_publishes_nothing_alone() {
        use crate::settings::ArtifactsLevel;
        use serde_json::json;
        let repo = crate::testutil::temp_repo("run-report-load");
        let run = "T-0000000000000000000000000B";
        let dir = repo.join(".git/adlc-next/runs").join(run);
        std::fs::create_dir_all(&dir).unwrap();
        let line = |ts: u64, op: &str, step: Option<&str>| match step {
            Some(step) => {
                json!({"ts":ts,"request":{"op":op},"reply":{"ok":true,"step":step},"ms":1})
            }
            None => {
                json!({"ts":ts,"request":{"op":op},"reply":{"ok":true,"status":"finished"},"ms":1})
            }
        };
        let first = vec![
            line(1000, "start", Some("build")),
            line(2000, "done", Some("review")),
            line(3000, "done", None),
        ];
        let mut with_round = first.clone();
        with_round.extend([
            json!({"ts":4000,"event":"feedback-round","source":"chat","round":1,"items":["R1"]}),
            line(4100, "next", Some("build")),
            line(5000, "done", Some("review")),
            line(6000, "done", None),
        ]);
        let sample = |ts: u64, step: &str, load: f64| json!({"ts":ts,"op":"start","step":step,"load1":load,"cpus":4});
        for (name, log, host, heavy) in [
            (
                "a ratio of 0.95",
                &first,
                vec![sample(1000, "build", 3.8)],
                false,
            ),
            (
                "a ratio of 1.0",
                &first,
                vec![sample(2000, "review", 4.0)],
                true,
            ),
            ("a missing sample", &first, vec![], false),
            (
                "high load only in a feedback round",
                &with_round,
                vec![sample(1000, "build", 0.4), sample(4100, "build", 8.0)],
                true,
            ),
        ] {
            let text = |lines: &[serde_json::Value]| -> String {
                lines.iter().map(|line| format!("{line}\n")).collect()
            };
            std::fs::write(dir.join("log.jsonl"), text(log)).unwrap();
            std::fs::write(dir.join(crate::host_load::FILE), text(&host)).unwrap();
            let report = Report::read(&repo, &dir, run, "HEAD");
            assert_eq!(report.heavy_load, heavy, "{name}");
            assert_eq!(
                report.render().contains(&escape(HEAVY_LOAD)),
                heavy,
                "{name}"
            );
            // The note is not an exception, so it alone adds no detail below `every`.
            assert!(report.exceptions().is_empty(), "{name}");
            for (level, publish) in [
                (ArtifactsLevel::Complex, false),
                (ArtifactsLevel::Most, false),
                (ArtifactsLevel::Every, true),
            ] {
                assert_eq!(
                    super::super::artifacts::wants_run_report(level, &report),
                    publish,
                    "{name}"
                );
            }
        }
    }

    #[test]
    fn a_step_that_is_off_is_no_exception_and_a_result_shows_once() {
        let report = Report {
            files: Vec::new(),
            steps: vec![
                ("mutation".into(), "off".into()),
                ("mutation".into(), "off".into()),
                ("build".into(), "fail".into()),
                ("build".into(), "fail".into()),
                ("review".into(), "pass".into()),
            ],
            ..Report::default()
        };
        assert_eq!(report.exceptions(), ["Step `build`: fail."]);
    }
}
