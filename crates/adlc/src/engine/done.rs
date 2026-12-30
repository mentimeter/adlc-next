//! The `done` verb: the step check, the advance and the finish of a run.

use super::{
    DISPATCH_DESCRIPTION, DONE_PROGRESS_LIMIT, DONE_REPLY_MARGIN, Engine, HOST_REPLY_LIMIT,
    ReplyBudget, WAIT_FOR_DISPATCH, WAIT_LIMIT, adapter, announce_publication, bad_request,
    clean_before_check, done_reply_budget, handover, now_millis, state_io,
};
use crate::git::Repo;
use crate::plan_route::Route;
use crate::pull_request_step::footer_summary;
use crate::refusal::Refusal;
use crate::state::{self, RunState, RunStatus, WaitingFor};
use crate::steps::{CheckCtx, Outcome};
use crate::timing;
use serde_json::{Map, Value, json};
use std::path::Path;

/// Puts back a run record that differs from ADLC's last write, and logs a `run-record`
/// event with `moment: restore`. A failed restore changes nothing: the agent-write check
/// refuses as before.
/// The owner's text of an agent blocker at `step` of run `run`. Its `stop` choice names the
/// resumption (contract §7.1, "Resume a stopped run").
pub(super) fn blocker_text(
    step: &str,
    report: &str,
    core_notice: &str,
    plan_line: &str,
    run: &str,
) -> String {
    let details = format!(
        "The agent cannot finish step `{step}` without a decision or action. Its report is below.\n\n{report}{core_notice}\n\nReply with one choice:\n\n- `retry`: let the agent continue after you resolve the blocker.{plan_line}\n- `stop`: {}",
        crate::resume::stop_effect(run)
    );
    let note = |line: String| {
        crate::owner_message::OwnerNote::new(crate::blocker_report::HEADLINE)
            .line(line)
            .line(crate::owner_message::safe_line())
            .reply("retry")
            .detail(details.clone())
    };
    // The chat line names the whole shown first sentence of the blocker report. A longer first
    // sentence is refused before the owner sees the question; if the line still cannot fit the
    // note, the note keeps the general line. The whole report stays in the details.
    blocker_summary(report)
        .map(|summary| {
            note(format!("{}{summary}", crate::blocker_report::LINE_LEAD)).allow_blocker_line()
        })
        .filter(crate::owner_message::OwnerNote::is_valid)
        .unwrap_or_else(|| note("The agent reported a blocker it cannot fix alone.".into()))
        .finish("done.blocker")
        .render()
}

/// The shown first sentence of the agent's report, in at most
/// [`crate::blocker_report::SENTENCE_WORDS_MAX`] words, for the blocker line. It ends with a
/// full stop. `None` when the report has no text or the shown sentence is too long.
fn blocker_summary(report: &str) -> Option<String> {
    let sentence = crate::blocker_report::shown_sentence(report)?;
    let words: Vec<&str> = sentence.split_whitespace().collect();
    if words.len() > crate::blocker_report::SENTENCE_WORDS_MAX {
        return None;
    }
    let first_word = *words.first()?;
    let mut text = format!("{}.", words.join(" "));
    // Lower the first letter of an ordinary word, so the sentence reads on after the lead.
    let mut chars = first_word.chars();
    if let (Some(head), Some(next)) = (chars.next(), chars.next())
        && head.is_uppercase()
        && next.is_lowercase()
    {
        text.replace_range(..head.len_utf8(), &head.to_lowercase().to_string());
    }
    Some(text)
}

fn restore_run_record(top: &Path, dir: &Path, st: &mut RunState, step: &str) {
    let mut event =
        json!({"ts": now_millis(), "event": "run-record", "moment": "restore", "step": step});
    match crate::run_record::restore(top, st) {
        Ok(None) => return,
        Ok(Some(crate::run_record::Restored::Checkout)) => {
            event["outcome"] = json!("restored");
        }
        Ok(Some(crate::run_record::Restored::Commit(commit))) => {
            event["outcome"] = json!("written");
            event["commit"] = json!(commit);
            if let Err(error) = state::save_atomic(dir, st) {
                event["outcome"] = json!("failed");
                event["reason"] = json!(format!(
                    "The record is committed, but the run state could not be saved: {error}."
                ));
            }
        }
        Err(refusal) => {
            event["outcome"] = json!("failed");
            event["reason"] = json!(refusal.message);
        }
    }
    let _ = state::append_log(dir, &event);
}

/// The paths under the run folder that `done` takes from the working tree, so the clean check
/// allows them while the step check reads them.
fn ignore_step_files(folder: &str) -> impl Fn(&str) -> bool + 'static {
    // adlc-lint-ignore run-data-reference -- The clean check exempts the run's own step files.
    let prefix = format!(".adlc/changes/{folder}/");
    move |path: &str| {
        path.strip_prefix(&prefix)
            .is_some_and(|rest| !rest.contains('/') && adlc_evidence::run_data::folds(rest))
    }
}

fn path_in_head(top: &Path, path: &str) -> bool {
    adlc_evidence::git_read_command(top)
        .ok()
        .and_then(|mut command| {
            command.args(["cat-file", "-e", &format!("HEAD:{path}")]);
            adlc_evidence::git_output(&mut command, &[]).ok()
        })
        .is_some_and(|out| out.status.success())
}

fn path_in_index(top: &Path, path: &str) -> bool {
    adlc_evidence::git_read_command(top)
        .ok()
        .and_then(|mut command| {
            command.args(["--literal-pathspecs", "ls-files", "--cached", "--", path]);
            adlc_evidence::git_output(&mut command, &[]).ok()
        })
        .is_some_and(|out| out.status.success() && !out.stdout.is_empty())
}

fn drop_from_index(top: &Path, path: &str) {
    if !path_in_index(top, path) {
        return;
    }
    if let Ok(mut command) = adlc_evidence::git_publish_command(top) {
        command.args(["update-index", "--force-remove", "--", path]);
        let _refs = adlc_evidence::git_runs(&command);
        let _ = command.output();
    }
}

/// Takes the folded step files of the run from the working tree: checks each through the
/// empty-file rule, stores its content in run state and on the evidence ref, and removes the
/// working copy. A file that the branch already committed by an older run stays as it is.
/// Returns whether it removed a working copy, so the caller saves run state only then.
pub(crate) fn take_step_files(
    repo: &Repo,
    dir: &Path,
    st: &mut RunState,
    step: &str,
) -> Result<bool, Refusal> {
    if matches!(step, "plan" | "questions") {
        return Ok(false);
    }
    let folder = st.folder().to_string();
    // adlc-lint-ignore run-data-reference -- The done check takes the run's own step files.
    let root = repo.top.join(".adlc/changes").join(&folder);
    let entries = match std::fs::read_dir(&root) {
        Ok(entries) => entries,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(false),
        Err(error) => {
            return Err(state_io(dir, &error));
        }
    };
    let mut took = false;
    let mut names: Vec<String> = entries
        .filter_map(|entry| entry.ok())
        .filter_map(|entry| entry.file_name().into_string().ok())
        .collect();
    names.sort();
    for name in names {
        if !adlc_evidence::run_data::folds(&name) {
            continue;
        }
        let path = root.join(&name);
        match std::fs::symlink_metadata(&path) {
            Ok(meta) if meta.is_file() => {}
            _ => continue,
        }
        // adlc-lint-ignore run-data-reference -- The done check takes the run's own step files.
        let relative = format!(".adlc/changes/{folder}/{name}");
        if path_in_head(&repo.top, &relative) {
            continue;
        }
        let bytes = std::fs::read(&path).map_err(|error| state_io(dir, &error))?;
        if let Some(value) = adlc_evidence::run_data::folded_value(&bytes) {
            let kind = if name.starts_with("review") || name.starts_with("second-opinion") {
                adlc_evidence::EvidenceKind::ReviewerAnswer
            } else {
                adlc_evidence::EvidenceKind::TestOutput
            };
            let entry = adlc_evidence::put_evidence(&repo.top, &st.run, kind, &bytes)
                .map_err(|error| Refusal::new("evidence", error.message, error.next))?;
            let copies = dir.join("run-files");
            std::fs::create_dir_all(&copies).map_err(|error| state_io(dir, &error))?;
            std::fs::write(copies.join(&name), &bytes).map_err(|error| state_io(dir, &error))?;
            if !adlc_evidence::run_data::clean_reviewer_answer(&name, &bytes) {
                st.run_files.insert(name.clone(), value);
            }
            st.run_file_digests.insert(name.clone(), entry.digest);
        }
        match std::fs::remove_file(&path) {
            Ok(()) => {}
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
            Err(error) => return Err(state_io(dir, &error)),
        }
        drop_from_index(&repo.top, &relative);
        took = true;
    }
    Ok(took)
}

fn closes_before_tail(steps: &[String], open: usize) -> bool {
    let left = steps.get(open + 1..).unwrap_or_default();
    left.is_empty() || left == ["pull-request"]
}

/// Whether the run is at a safe step after `build` while `handover-build` stays open.
fn build_handover_runs_on(dir: &Path, st: &RunState) -> bool {
    super::build_handover_outlives_step(dir, st)
}

/// Publishes the run's refs after announcing that the host call may run long.
fn publish_run(
    repo: &Repo,
    st: &mut RunState,
    announced: &mut bool,
    announce: &mut dyn FnMut(ReplyBudget),
) -> Result<(), Refusal> {
    if !*announced {
        *announced = super::announce_publication(repo, announce);
    }
    timing::phase("publish", || crate::publication::publish(repo, st))
}

/// A blocker preflight must not follow a linked restore journal or backup.
fn check_mutation_restore_files(dir: &Path) -> Result<(), Refusal> {
    let state = dir.join("mutation");
    match std::fs::symlink_metadata(&state) {
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(()),
        Ok(metadata) if metadata.file_type().is_dir() => {}
        _ => {
            return Err(Refusal::new(
                "mutant-leftover",
                "The mutation state is not a regular directory.",
                "Inspect and restore the mutation state before retrying done.",
            ));
        }
    }
    for name in ["restore.json", "restore.bin"] {
        match std::fs::symlink_metadata(state.join(name)) {
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
            Ok(metadata) if metadata.file_type().is_file() => {}
            _ => {
                return Err(Refusal::new(
                    "mutant-leftover",
                    format!("Mutation {name} is not a regular file or cannot be inspected."),
                    "Inspect the journal and backup without changing the source, then retry done.",
                ));
            }
        }
    }
    Ok(())
}

fn validate_mutation_tool_error(
    repo: &Repo,
    step: &str,
    error: &adlc_evidence::MutationToolError,
) -> Result<(), Refusal> {
    let packs = adlc_packs::manifest::builtin()
        .map_err(|error| Refusal::new("evidence", error.message, error.next))?;
    if step != "mutation"
        || error.shape_problem().is_some()
        || !packs
            .iter()
            .any(|pack| pack.id == error.pack && pack.rules.is_some() && !pack.grammars.is_empty())
    {
        return Err(Refusal::new(
            "evidence",
            "The mutation tool-error result has invalid fields or belongs to another step or pack.",
            "Rerun the mutation check and keep its original result.",
        ));
    }
    let subject = adlc_evidence::subject(&repo.top, "HEAD", None)
        .map_err(|error| Refusal::new("evidence", error.message, error.next))?;
    if error.tree != subject.git_tree {
        return Err(Refusal::new(
            "evidence",
            "The mutation tool-error result names another tree.",
            "Restore the checked tree and rerun mutation.",
        ));
    }
    Ok(())
}

fn interrupted_position(marker: &Value, steps: &[String]) -> Result<usize, Refusal> {
    let refusal = || {
        Refusal::new(
            "interrupted-check",
            "The interrupted check cannot be matched to one step position.",
            "Ask the owner to inspect the run state and interrupted marker before retrying done.",
        )
    };
    let step = marker
        .get("step")
        .and_then(Value::as_str)
        .ok_or_else(refusal)?;
    if let Some(index) = marker.get("stepIndex") {
        let index = index
            .as_u64()
            .and_then(|n| usize::try_from(n).ok())
            .ok_or_else(refusal)?;
        return (steps.get(index).map(String::as_str) == Some(step))
            .then_some(index)
            .ok_or_else(refusal);
    }
    let mut positions = steps
        .iter()
        .enumerate()
        .filter(|(_, id)| id.as_str() == step);
    let index = positions
        .next()
        .map(|(index, _)| index)
        .ok_or_else(refusal)?;
    if positions.next().is_some() {
        return Err(refusal());
    }
    Ok(index)
}

/// The builder's report on `done` that a test outside the change fails, from the `text` field.
fn test_report(obj: &Map<String, Value>) -> Result<Option<&str>, Refusal> {
    match obj.get("text") {
        None | Some(Value::Null) => Ok(None),
        Some(Value::String(text))
            if !text.trim().is_empty() && text.len() <= crate::test_report::REPORT_LIMIT =>
        {
            Ok(Some(text.trim()))
        }
        Some(_) => Err(bad_request(
            &format!(
                "On done, `text` must be a report of at most {} bytes that names the failing test outside the change and why.",
                crate::test_report::REPORT_LIMIT
            ),
            "Leave `text` out, or pass a short report.",
        )),
    }
}

/// Build the handoff from the same verified proof and base that the pack check uses.
fn related_binding(
    ctx: &CheckCtx,
    step: &str,
    position: usize,
) -> Result<(crate::related_handoff::Binding, Vec<String>), Outcome> {
    let pack = crate::build_steps::checked_pack_context(ctx).map_err(|outcome| match outcome {
        Outcome::NotReady { message, next } => Outcome::Setup { message, next },
        Outcome::Refused(refusal) => Outcome::Setup {
            message: refusal.message,
            next: refusal.next,
        },
        other => other,
    })?;
    let input = adlc_packs::related_preflight::build(&pack).map_err(|error| Outcome::Setup {
        message: error.message,
        next: error.next,
    })?;
    let invalid = || Outcome::Setup {
        message: "The related-test preflight is missing required inputs.".into(),
        next: "Restore the run state, then call done again. Do not run a broad test command."
            .into(),
    };
    if input["schema"] != "adlc.related-tests-preflight/1" {
        return Err(invalid());
    }
    let text = |key: &str| {
        input[key]
            .as_str()
            .filter(|s| !s.is_empty())
            .map(str::to_owned)
            .ok_or_else(invalid)
    };
    let tree = text("tree")?;
    let base = text("base")?;
    let config = match &input["runConfigSha256"] {
        Value::Null => String::new(),
        Value::String(value) if !value.is_empty() => value.clone(),
        _ => return Err(invalid()),
    };
    let frozen = match &input["frozenAt"] {
        Value::Null => None,
        Value::String(value) if !value.is_empty() => Some(value.clone()),
        _ => return Err(invalid()),
    };
    let paths = crate::related_handoff::required_frozen_paths(&input).ok_or_else(invalid)?;
    Ok((
        crate::related_handoff::Binding {
            step: step.into(),
            position,
            tree,
            base,
            config,
            frozen,
            input,
        },
        paths,
    ))
}

/// A step-tests record as the run record keeps it: each text scrubbed of known secrets, and
/// none when it is larger than one related-test entry may be (§11.1, "One selection per tree").
fn scrubbed_step_tests(mut record: Value) -> Option<Value> {
    fn scrub(value: &mut Value) {
        match value {
            Value::String(text) => *text = adlc_review::scrub::evidence_text(text),
            Value::Array(items) => items.iter_mut().for_each(scrub),
            Value::Object(map) => map.values_mut().for_each(scrub),
            _ => {}
        }
    }
    scrub(&mut record);
    (record.to_string().len() <= 512 * 1024).then_some(record)
}

/// Keep the flaky passes and the failures that fail the same way on the run base of the
/// statement just recorded at the open step, for the run record, and log each new entry
/// (contract §7.2, "Tests outside the change"). A repeat of the same statement logs nothing.
fn record_tests_outside_change(
    dir: &Path,
    st: &mut RunState,
    flaky: Vec<Value>,
    unrelated: Vec<Value>,
) -> Result<(), Refusal> {
    let scrub = |entries: Vec<Value>| -> Vec<Value> {
        entries
            .into_iter()
            .filter_map(scrubbed_step_tests)
            .collect()
    };
    let open = st.open;
    for (entries, event, unrelated) in [
        (scrub(flaky), "flaky-pass", false),
        (scrub(unrelated), "unrelated-failure", true),
    ] {
        let map = if unrelated {
            &mut st.unrelated_tests
        } else {
            &mut st.flaky_tests
        };
        if entries.is_empty() {
            map.remove(&open);
            continue;
        }
        if map.get(&open) == Some(&entries) {
            continue;
        }
        for entry in &entries {
            let mut line = json!({"ts": now_millis(), "event": event});
            if let (Some(line), Some(fields)) = (line.as_object_mut(), entry.as_object()) {
                line.extend(fields.clone());
            }
            state::append_log(dir, &line).map_err(|e| state_io(dir, &e))?;
        }
        map.insert(open, entries);
    }
    Ok(())
}

/// The picked item ids that the builder lists as left for the owner on `done` at a round's
/// `build`, from the `items` field.
fn done_items(obj: &Map<String, Value>) -> Result<Option<Vec<String>>, Refusal> {
    let next = "Send the picked item ids in `items` as a list of strings, or leave `items` out.";
    match obj.get("items") {
        None | Some(Value::Null) => Ok(None),
        Some(Value::Array(list)) => {
            let ids: Vec<String> = list
                .iter()
                .filter_map(Value::as_str)
                .map(|id| id.trim().to_owned())
                .filter(|id| !id.is_empty())
                .collect();
            if ids.len() != list.len() {
                return Err(bad_request(
                    "`items` must hold only nonempty strings.",
                    next,
                ));
            }
            Ok(Some(ids))
        }
        Some(Value::String(text)) => Ok(Some(
            text.split(|c: char| c == ',' || c.is_whitespace())
                .filter(|id| !id.is_empty())
                .map(str::to_owned)
                .collect(),
        )),
        Some(_) => Err(bad_request(
            "`items` must be a list of strings or space-separated text.",
            next,
        )),
    }
}

/// The description on `done` at `pull-request`, from the `text` field.
fn description(obj: &Map<String, Value>) -> Result<Option<&str>, Refusal> {
    use crate::pull_request_step::guide::MAX_DESCRIPTION_BYTES;
    match obj.get("text") {
        None | Some(Value::Null) => Ok(None),
        Some(Value::String(text))
            if !text.trim().is_empty() && text.len() <= MAX_DESCRIPTION_BYTES =>
        {
            Ok(Some(text))
        }
        Some(_) => Err(bad_request(
            &format!(
                "At pull-request, `text` on done must be the whole description, at most {MAX_DESCRIPTION_BYTES} bytes."
            ),
            "Pass the description in `text`, or leave `text` out to check the open pull request.",
        )),
    }
}

/// What the judges said about a blocker report (contract §7.2, "Refusals").
struct SortedBlocker {
    /// The checked verdict, or `None` when no judge gave a usable answer.
    verdict: Option<crate::decision_judge::Verdict>,
    /// Whether the cheap fallback judge gave a usable answer, when ADLC asked it.
    fallback: Option<bool>,
}

/// The per-call options of a `done` request.
#[derive(Clone, Copy)]
pub(super) struct DoneCall {
    pub may_settle_express: bool,
    pub progress: bool,
}

impl Engine {
    /// Records the process group of each check command in the run folder. A
    /// group that a killed core left behind ends before the check (§13).
    /// Commits the run record of a finishing run with decisions, and logs the write.
    /// Returns the new commit, if ADLC made one.
    fn write_run_record(
        st: &mut RunState,
        repo: &Repo,
        dir: &Path,
    ) -> Result<Option<crate::run_record::Commit>, Refusal> {
        if st.eval {
            return Ok(None);
        }
        crate::run_record::refresh_follow_ups(st, dir, true);
        st.plan_warnings = crate::planning::plan_warnings_for(&repo.top, &st.run, st.folder(), dir);
        // The settings that can add time are kept with the stats (contract §7.2, "Run stats").
        if st.stats.is_none() || st.run_record.is_none() {
            crate::run_stats::log_slow_settings(repo, st, dir);
        }
        // Harness usage reports that arrived during the finish count in this finish.
        crate::run_usage::drain(&repo.common_dir, dir, &st.run)?;
        crate::run_stats::refresh(st, dir, &repo.top);
        crate::level_history::take_final(repo, st, dir);
        // A record with no decision and no finding holds the run stats only. ADLC writes it
        // also on a branch without the run folder, such as a `minimal` run's, so every finished
        // run counts in the stats. A failed write of such a record never stops the finish.
        let essential = crate::run_record::has_entries_without_stats(st);
        let skip = |st: &mut RunState, reason: String, outcome: &str| {
            st.stats = None;
            state::append_log(
                dir,
                &json!({"ts":now_millis(),"event":"run-record","moment":"finish","outcome":outcome,"reason":reason}),
            )
            .map_err(|e| state_io(dir, &e))
        };
        if !essential && st.stats.is_none() {
            return Ok(None);
        }
        let made = match crate::run_record::write(&repo.top, st) {
            Err(refusal) if refusal.code == crate::run_record::SKIPPED_DEFAULT_BRANCH => {
                skip(st, refusal.message, "skipped")?;
                return Ok(None);
            }
            Err(refusal) if !essential => {
                skip(st, refusal.message, "failed")?;
                return Ok(None);
            }
            made => made?,
        };
        state::append_log(
            dir,
            &json!({"ts":now_millis(),"event":"run-record","moment":"finish","outcome":if made.is_some() {"written"} else {"unchanged"},"commit":st.run_record.as_ref().map(|w| &w.commit)}),
        )
        .map_err(|e| state_io(dir, &e))?;
        Ok(made)
    }

    /// Writes the closing certificate of the run at the checked HEAD. Returns the local
    /// close result and the learn notice, when the certificate was written.
    #[allow(clippy::too_many_arguments)]
    fn certify_closing(
        &self,
        st: &mut RunState,
        repo: &Repo,
        dir: &Path,
        open_id: &str,
        remaining: &[String],
        clean: Option<&crate::statements::CleanHead<'_>>,
        announced: &mut bool,
        announce: &mut dyn FnMut(ReplyBudget),
    ) -> Result<(Option<state::CloseResult>, Option<String>), Refusal> {
        // The schedule can change during the check and make this the closing step. A run that
        // closes during planning has no work commit, so its plan files get one plan commit.
        st.close = None;
        if matches!(open_id, "plan" | "questions" | "plan-approval") {
            crate::planning::commit_plan_files(repo, dir, open_id, st);
        }
        if self.table.signal_driven() {
            crate::statements::require_clean_or_head(repo, open_id, clean)?;
        }
        // The opt-in learn gate refuses before the certificate; the notice follows it.
        let unlearned = crate::learn::learned::before_certificate(repo, st)?;
        // A replace ref could swap the tree of the certified commit.
        crate::run_record::refuse_replace_refs(&repo.top)?;
        // The certified commit carries the run record (contract 7.2).
        let record_commit = Self::write_run_record(st, repo, dir)?;
        let mut evidence = crate::statements::retroactive_evidence(repo, st)?;
        evidence.extend(crate::statements::eval_record_evidence(
            repo,
            st,
            self.eval.as_ref(),
        )?);
        evidence.extend(crate::statements::gate_record_evidence(repo, st)?);
        evidence.extend(crate::grant::evidence(repo, st)?);
        evidence.extend(crate::run_models::evidence(repo, st)?);
        evidence.extend(crate::run_signer::evidence(repo, st)?);
        evidence.extend(crate::learn::evidence(repo, st)?);
        if let Some(size) = crate::signals::closing_size(&repo.top, dir, st, &self.table)? {
            let record = json!({"schema": adlc_signals::steps::RUN_SIZE_SCHEMA, "size": size});
            evidence.push(crate::statements::structured_evidence(
                &repo.top,
                &st.run,
                adlc_signals::steps::RUN_SIZE_EVIDENCE,
                record.to_string().as_bytes(),
            )?);
        }
        let signals = crate::signals::signal_ids(dir, &self.table)?;
        let signing = crate::signing::for_run(repo, st, self.eval.as_ref())?;
        let packs = crate::statements::rule_pack_records(repo, st)?;
        let usage = crate::statements::usage_evidence(repo, st);
        if !*announced {
            *announced = announce_publication(repo, announce);
        }
        let held = self.table.index_of("pull-request").is_some()
            && !remaining.iter().any(|step| step == "pull-request");
        let mut report = timing::phase("certificate", || {
            adlc_evidence::close_run_with_packs(
                &adlc_evidence::CloseRun {
                    repo: &repo.top,
                    ticket: &st.run,
                    branch: st.branch.as_deref(),
                    signals: &signals,
                    signer: &signing.signer,
                    namespace: st.publication,
                },
                &evidence,
                &packs,
                usage.as_deref(),
            )
        });
        if held && report.event == "certificate" && report.pushed {
            // The hold ends the run here, so no pull request follows.
            report.next = "The pull request is on hold, so the run finishes without one. Tell the owner the run is finished.".into();
        }
        // With no certificate, the record commit goes back, so that a retry
        // checks the same HEAD as this call.
        if report.commit.is_none()
            && let Some(made) = record_commit
        {
            crate::run_record::undo(&repo.top, st, made)?;
            state::append_log(
                dir,
                &json!({"ts":now_millis(),"event":"run-record","moment":"finish","outcome":"undone"}),
            )
            .map_err(|e| state_io(dir, &e))?;
        }
        let mut certificate = json!(report);
        certificate["ts"] = json!(now_millis());
        state::append_log(dir, &certificate).map_err(|e| state_io(dir, &e))?;
        if (self.table.signal_driven() && report.event == "certificate-failed")
            || report.event == "certificate-withdrawn"
            || (report.commit.is_some() && !report.pushed && crate::publication::has_origin(repo)?)
        {
            return Err(Refusal::new("evidence", report.message, report.next));
        }
        let mut learn_notice = None;
        if report.event == "certificate" {
            learn_notice = unlearned;
            // The findings that a feedback round picked leave the groups now.
            crate::review_findings::mark_fixed(dir).map_err(|e| state_io(dir, &e))?;
        }
        let mut closed = None;
        if !st.eval
            && report.event == "certificate"
            && let (Some(branch), Some(subject)) = (&st.branch, report.subject)
        {
            closed = Some(state::CloseResult::Pass {
                branch: branch.clone(),
                subject,
            });
        }
        if open_id != "pull-request" && st.open + 1 >= remaining.len() {
            st.status = RunStatus::Finished;
            // A signal-driven table schedules its pull-request tail unless held.
            st.pull_request_held = held;
            st.waiting_for = WaitingFor::Owner;
        }
        if report.pushed {
            crate::publication::remember(repo, st)?;
        }
        st.certificate_deferred = false;
        Ok((closed, learn_notice))
    }

    /// The judge's verdict on a blocker report at `step`, through the harness (contract §7.2,
    /// "Refusals"). `None` when the adapter reports no `judgeDispatch`. A verdict of `None`
    /// means that no judge gave a usable answer. When the first judge gives none, the cheap
    /// fallback judge gets one try, where the harness can choose the model of a dispatch. An
    /// error is a judge's dispatch refusal.
    fn sort_blocker(
        &self,
        st: &RunState,
        repo: &Repo,
        obj: &Map<String, Value>,
        step: &str,
        refusal: Option<&str>,
        report: &str,
    ) -> Result<Option<SortedBlocker>, Refusal> {
        use crate::signals::harness_judge;
        let replies = harness_judge::replies_from(obj)?;
        let harness = adapter::parse_harness(st.harness.as_ref())?;
        let Some(judge) = harness_judge::for_point(
            harness_judge::Point::Done(step),
            &st.session,
            &repo.common_dir,
            &repo.top,
            &st.capabilities,
            harness.clone(),
            replies.clone(),
        ) else {
            return Ok(None);
        };
        let ask = |judge: &harness_judge::HarnessJudge,
                   fallback: bool|
         -> Result<Option<crate::decision_judge::Verdict>, Refusal> {
            let packet = crate::decision_judge::blocker_packet(step, refusal, report, fallback);
            let (key, what) = if fallback {
                (
                    crate::session_title::BLOCKER_FALLBACK,
                    "Sorting the blocker report with the cheap fallback judge",
                )
            } else {
                (
                    crate::session_title::BLOCKER_JUDGE,
                    "Sorting the blocker report",
                )
            };
            Ok(
                match judge.ask(&packet, key, what, "ADLC then runs the step's checks.")? {
                    harness_judge::Asked::Reply(reply) => crate::decision_judge::parse(
                        &reply,
                        crate::decision_judge::BLOCKER_VERDICTS,
                    ),
                    harness_judge::Asked::Missing => None,
                },
            )
        };
        if let Some(verdict) = ask(&judge, false)? {
            return Ok(Some(SortedBlocker {
                verdict: Some(verdict),
                fallback: None,
            }));
        }
        let Some(cheap) = harness_judge::for_cheap_fallback(
            harness_judge::Point::Done(step),
            &st.session,
            &repo.common_dir,
            &repo.top,
            &st.capabilities,
            harness,
            replies,
        ) else {
            return Ok(Some(SortedBlocker {
                verdict: None,
                fallback: None,
            }));
        };
        let verdict = ask(&cheap, true)?;
        Ok(Some(SortedBlocker {
            fallback: Some(verdict.is_some()),
            verdict,
        }))
    }

    /// Settle the run's footer summary request once, after a `footer-summary-needed` refusal at
    /// `pull-request`. The cheap judge answers through the harness, with this done's judge
    /// replies. `Ok(true)` means the caller repeats its save or check once.
    fn settle_footer_summary(
        &self,
        st: &RunState,
        repo: &Repo,
        dir: &Path,
        obj: &Map<String, Value>,
    ) -> Result<bool, Refusal> {
        use crate::signals::harness_judge;
        let replies = harness_judge::replies_from(obj)?;
        let judge = harness_judge::for_point(
            harness_judge::Point::Done("pull-request"),
            &st.session,
            &repo.common_dir,
            &repo.top,
            &st.capabilities,
            adapter::parse_harness(st.harness.as_ref())?,
            replies,
        );
        footer_summary::settle(dir, judge.as_ref())
    }

    /// Settle the judgments that a measurement asked for, once, after a `measure-judgment-needed`
    /// refusal at `static-checks` or `measure`. The cheap judge answers through the harness, with
    /// this done's judge replies. A judge that does not answer keeps every target. An error is
    /// the judge's dispatch refusal.
    fn settle_measure_judgment(
        &self,
        st: &RunState,
        repo: &Repo,
        dir: &Path,
        open: &str,
        obj: &Map<String, Value>,
    ) -> Result<(), Refusal> {
        use crate::signals::harness_judge;
        let replies = harness_judge::replies_from(obj)?;
        let judge = harness_judge::for_point(
            harness_judge::Point::Done(open),
            &st.session,
            &repo.common_dir,
            &repo.top,
            &st.capabilities,
            adapter::parse_harness(st.harness.as_ref())?,
            replies,
        );
        crate::measure_step::settle_judgments(dir, judge.as_ref())
    }

    /// Resolve an uncertain test selection without counting a build refusal. The typed plan
    /// lives only in this call and goes straight to the selected pack check.
    fn select_related(
        &self,
        st: &RunState,
        repo: &Repo,
        ctx: &CheckCtx,
        step: &str,
        obj: &Map<String, Value>,
        invalid: Option<&str>,
    ) -> Result<Outcome, Refusal> {
        let (binding, paths) = match related_binding(ctx, step, st.open) {
            Ok(binding) => binding,
            Err(outcome) => return Ok(outcome),
        };
        let replies = crate::signals::harness_judge::replies_from(obj)?;
        let harness = adapter::parse_harness(st.harness.as_ref())?;
        let model = (st.capabilities.get("modelPerDispatch") == Some(&true))
            .then(|| crate::models::load(&repo.top).ok())
            .flatten();
        let dispatch = |brief: &str| {
            let mut value = match &model {
                Some(config) => adlc_models::resolve(config, &adlc_models::Role::Judge)
                    .dispatch(brief, harness.as_ref()),
                None => adlc_models::harness_dispatch(harness.as_ref(), "judge", None, None, brief),
            };
            value["title"] = json!(crate::session_title::dispatch_title(
                step,
                crate::session_title::RELATED_TESTS,
                crate::session_title::Marks::default(),
            ));
            value
        };
        let dispatch = (st.capabilities.get("subagents") == Some(&true))
            .then_some(&dispatch as &dyn Fn(&str) -> Value);
        let plan =
            crate::related_handoff::select(ctx.state_dir, &binding, &replies, dispatch, |reply| {
                let plan = adlc_packs::related_plan::parse(reply, &binding.tree, Some(&paths))?;
                adlc_packs::related_plan::keeps_failed(
                    &plan,
                    &crate::related_handoff::failed_commands(&binding.input),
                )?;
                Ok(plan)
            })
            .map_err(|mut refusal| {
                if let Some(reason) = invalid {
                    refusal.message =
                        format!("The selection was invalid: {reason} {}", refusal.message);
                }
                refusal
            })?;
        let (current, _) = match related_binding(ctx, step, st.open) {
            Ok(binding) => binding,
            Err(outcome) => return Ok(outcome),
        };
        if current != binding {
            // Create a new packet with a fresh ID; the old reply cannot authorize it.
            let refusal = crate::related_handoff::select::<adlc_packs::related_plan::Plan>(
                ctx.state_dir,
                &current,
                &Default::default(),
                dispatch,
                |_| Err("A fresh selection is required.".into()),
            )
            .expect_err("a new request has no reply");
            return Err(Refusal {
                message: format!(
                    "The related-test inputs changed after the reply. {}",
                    refusal.message
                ),
                ..refusal
            });
        }
        let outcome = adlc_evidence::check_boundary(|| match step {
            "build" => crate::build_steps::build_selected(ctx, &plan),
            "static-checks" => crate::build_steps::static_checks_selected(ctx, &plan),
            _ => unreachable!("only build checks select related tests"),
        });
        if let Outcome::Refused(refusal) = &outcome
            && refusal.code == "related-tests-invalid"
        {
            let (current, _) = match related_binding(ctx, step, st.open) {
                Ok(binding) => binding,
                Err(outcome) => return Ok(outcome),
            };
            let mut request = crate::related_handoff::select::<adlc_packs::related_plan::Plan>(
                ctx.state_dir,
                &current,
                &Default::default(),
                dispatch,
                |_| Err("A fresh selection is required.".into()),
            )
            .expect_err("a new request has no reply");
            request.message = format!(
                "The selection was invalid: {} {}",
                refusal.message, request.message
            );
            return Err(request);
        }
        Ok(outcome)
    }

    pub(super) fn done(
        &self,
        st: &mut RunState,
        repo: &Repo,
        obj: &Map<String, Value>,
        announce: &mut dyn FnMut(ReplyBudget),
        call: DoneCall,
    ) -> Result<Value, Refusal> {
        self.done_inner(st, repo, obj, announce, call, None)
    }

    /// A retry retains its old marker until the check is ready to start. The guard then lives
    /// in dispatch through state persistence, not just through the check itself.
    pub(super) fn done_retry(
        &self,
        st: &mut RunState,
        repo: &Repo,
        obj: &Map<String, Value>,
        announce: &mut dyn FnMut(ReplyBudget),
        call: DoneCall,
        marker: &mut Option<crate::done_running::Marker>,
    ) -> Result<Value, Refusal> {
        self.done_inner(st, repo, obj, announce, call, Some(marker))
    }

    fn done_inner(
        &self,
        st: &mut RunState,
        repo: &Repo,
        obj: &Map<String, Value>,
        announce: &mut dyn FnMut(ReplyBudget),
        call: DoneCall,
        marker: Option<&mut Option<crate::done_running::Marker>>,
    ) -> Result<Value, Refusal> {
        let dir = state::run_dir(&repo.common_dir, &st.run);
        if st.status == RunStatus::Open {
            // Saved usage reports apply before any check or certificate reads the run.
            crate::run_usage::drain(&repo.common_dir, &dir, &st.run)?;
            adlc_packs::command::end_recorded_groups(&dir);
        }
        // Heavy commands take turns with the other runs of the repository (contract §7.2,
        // "Heavy checks: slots").
        // A busy machine, by the host load that ADLC samples, gets fewer slots.
        let slots = adlc_packs::command::slots::Slots::for_run(
            &repo.common_dir,
            st.eval,
            crate::host_load::load_per_cpu_now(),
        );
        adlc_packs::command::slots::using(slots, || {
            adlc_packs::command::recording_groups_in(&dir, || {
                self.done_recorded(st, repo, obj, announce, call, marker)
            })
        })
    }

    fn done_recorded(
        &self,
        st: &mut RunState,
        repo: &Repo,
        obj: &Map<String, Value>,
        announce: &mut dyn FnMut(ReplyBudget),
        call: DoneCall,
        mut marker: Option<&mut Option<crate::done_running::Marker>>,
    ) -> Result<Value, Refusal> {
        let DoneCall {
            may_settle_express,
            progress,
        } = call;
        // The wait count of a step lasts until the step passes or the owner
        // answers. A done that returns early keeps it, so early returns cannot
        // reset the cap.
        let waits = st.waits.clone();
        let dir = state::run_dir(&repo.common_dir, &st.run);
        match st.status {
            RunStatus::Finished => {
                let packet = self.packet(st, repo)?;
                if let Some(marker) = marker {
                    let previous = crate::done_running::interrupted(&dir)
                        .map_err(|error| state_io(&dir, &error))?
                        .ok_or_else(|| {
                            Refusal::new(
                                "interrupted-check",
                                "The interrupted marker is missing.",
                                "Ask the owner to inspect the run before retrying.",
                            )
                        })?;
                    let previous_step = previous["step"].as_str();
                    let previous_index = if previous_step.is_some() {
                        Some(interrupted_position(
                            &previous,
                            &crate::signals::ids(&dir, &self.table)?,
                        )?)
                    } else {
                        None
                    };
                    if previous_index.is_some_and(|index| index >= st.open) {
                        return Err(Refusal::new(
                            "interrupted-check",
                            "The interrupted position is not recorded as complete.",
                            "Ask the owner to inspect the run state and interrupted marker before retrying done.",
                        ));
                    }
                    let same_step = match obj.get("step") {
                        None | Some(Value::Null) => true,
                        Some(Value::String(step)) => previous_step == Some(step.as_str()),
                        _ => false,
                    };
                    if same_step {
                        *marker = Some(
                            crate::done_running::Marker::retry_call(
                                &dir,
                                &st.session,
                                previous_step,
                                crate::done_running::call_id(obj.get("checkCallId")),
                                previous_index,
                            )
                            .map_err(|error| state_io(&dir, &error))?,
                        );
                    }
                }
                return Ok(packet);
            }
            RunStatus::Stopped => return Err(crate::resume::stopped_refusal(st)),
            RunStatus::Open => {}
        }
        // A pending revert that cannot finish stops `done` before its gates, also while the
        // owner handover is open: a wrong recovery commit must show its own refusal.
        if let Some(crate::review_revert::DonePending::Blocked {
            review,
            step,
            check,
            reason,
            action,
        }) = crate::review_revert::complete_pending_on_done(repo, st)?
        {
            let reverted = crate::review_revert::Reverted {
                review,
                check,
                revert: adlc_review::revert::Revert::Blocked { reason, action },
            };
            return Err(Self::reverted(
                st,
                &step,
                "not-ready",
                "The review fix failed its checks and ADLC could not revert it.".into(),
                reverted,
            ));
        }
        match st.waiting_for {
            WaitingFor::Agent => {}
            WaitingFor::Owner if build_handover_runs_on(&dir, st) => {}
            other => {
                let (code, who) = match other {
                    WaitingFor::Owner => ("waiting-for-owner", "the owner"),
                    WaitingFor::Ci => ("waiting-for-ci", "CI"),
                    _ => ("waiting-for-engineer", "an engineer"),
                };
                let marked_question = (other == WaitingFor::Owner)
                    .then(|| {
                        st.questions
                            .iter()
                            .find(|q| q.id.starts_with(super::HANDOVER_PREFIX))
                            .or_else(|| st.questions.first())
                            .filter(|q| crate::agent_question::marked(st, q))
                    })
                    .flatten();
                let next = if Self::is_subagent_holder(st) {
                    crate::build_steps::HAND_BACK.to_owned()
                } else if let Some(q) = marked_question {
                    match crate::next_step::ConfirmRoute::for_run(st) {
                        crate::next_step::ConfirmRoute::Prompt => format!(
                            "Call confirm with kind agent-question, params.question set to `{}` and a short reason, then call the question tool with confirmPrompt.args unchanged. Do not call answer.",
                            q.id
                        ),
                        crate::next_step::ConfirmRoute::Page => format!(
                            "Call confirm with kind agent-question, params.question set to `{}` and a short reason, then show confirmPage unchanged. Do not call answer.",
                            q.id
                        ),
                        crate::next_step::ConfirmRoute::None => {
                            if super::no_approve_action(st) {
                                crate::agent_question::NATIVE_UNAVAILABLE.to_owned()
                            } else {
                                "No confirmation tool or page is available for this marked question. Wait for the owner; do not call answer.".to_owned()
                            }
                        }
                    }
                } else {
                    "Call next to see the open question, ask it, and submit the reply with answer <question id> <text>.".to_owned()
                };
                return Err(Refusal::new(
                    code,
                    format!("The run is waiting for {who}, so done is not accepted."),
                    next,
                ));
            }
        }
        // Another `done` clears the saved refusal. An unchanged repeat below still reads it.
        let last_refusal = st.counted_refusal.take();
        // A crash during mutation can leave a mutant in a source file. Restore it before any
        // check reads the working tree, so the clean-tree check never names the mutant.
        if st.pending_mutation_skip.is_some()
            || (obj.contains_key("reason")
                && self.table.signal_driven()
                && self
                    .open_step(st, repo)
                    .is_some_and(|step| step.id == "mutation"))
        {
            check_mutation_restore_files(&dir)?;
        }
        crate::mutant_leftover::recover_for_done(repo, st, &dir)?;
        crate::signals::check_state(&repo.top, &dir, st, &self.table)?;
        let steps = crate::signals::ids(&dir, &self.table)?;
        let open = crate::signals::step_at(&dir, &self.table, st.open).ok_or_else(|| {
            Refusal::new(
                "signals-state",
                "The open step is missing.",
                "Restore signals.json and use the original step table.",
            )
        })?;
        // Whether this `done` repeats the last counted refusal on an unchanged checkout.
        let repeated_checkout = last_refusal
            .as_ref()
            .filter(|saved| saved.step == open.id)
            .and_then(|saved| saved.facts.as_ref())
            .is_some_and(|facts| {
                let current = adlc_packs::changes::checkout_fingerprint_in(&repo.top, Some(&dir));
                let ignored = handover::ignored_digest(&repo.top, &dir);
                current.is_some()
                    && facts.tree.as_deref() == current.as_deref()
                    && facts.ignored.is_some()
                    && facts.ignored == ignored
            });
        let left_items = done_items(obj)?;
        let named = match obj.get("step") {
            None | Some(Value::Null) => None,
            Some(Value::String(id)) => Some(id.as_str()),
            Some(_) => {
                return Err(bad_request(
                    "`step` must be a step id.",
                    "Leave `step` out, or pass the id of the step you finished.",
                ));
            }
        };
        if let Some(retry) = marker.as_deref_mut() {
            let previous = crate::done_running::interrupted(&dir)
                .map_err(|error| state_io(&dir, &error))?
                .ok_or_else(|| {
                    Refusal::new(
                        "interrupted-check",
                        "The interrupted marker is missing.",
                        "Ask the owner to inspect the run before retrying.",
                    )
                })?;
            let previous_step = previous["step"].as_str();
            let previous_index = interrupted_position(&previous, &steps)?;
            match previous_index {
                index if index < st.open => {
                    // Even a retry naming the current step must first receive its packet and
                    // any dispatch: the interrupted call may already have advanced to it.
                    if named.is_none() || named == previous_step || named == Some(open.id) {
                        let packet = self.packet(st, repo)?;
                        *retry = Some(
                            crate::done_running::Marker::retry_call(
                                &dir,
                                &st.session,
                                previous_step,
                                crate::done_running::call_id(obj.get("checkCallId")),
                                Some(index),
                            )
                            .map_err(|error| state_io(&dir, &error))?,
                        );
                        return Ok(packet);
                    }
                }
                index if index == st.open => {}
                _ => {
                    return Err(Refusal::new(
                        "interrupted-check",
                        "The interrupted check cannot be matched to the current step.",
                        "Ask the owner to inspect the run state and interrupted marker before retrying done.",
                    ));
                }
            }
        }
        if let Some(id) = named {
            let position = if open.id == id {
                Some(st.open)
            } else {
                steps.iter().position(|step| step == id)
            };
            match position {
                None => {
                    return Err(self.flail(
                        st,
                        repo,
                        open.id,
                        "unknown-step",
                        format!("`{id}` is not a step."),
                        format!(
                            "Call done without a step, or with one of: {}.",
                            steps.join(", ")
                        ),
                    ));
                }
                Some(index) if index < st.open => {
                    let packet = self.packet(st, repo)?;
                    if let Some(marker) = marker {
                        let previous = crate::done_running::interrupted(&dir)
                            .map_err(|error| state_io(&dir, &error))?;
                        if let Some(previous) = previous
                            .as_ref()
                            .filter(|value| value["step"].as_str() == Some(id))
                        {
                            let position = interrupted_position(previous, &steps)?;
                            *marker = Some(
                                crate::done_running::Marker::retry_call(
                                    &dir,
                                    &st.session,
                                    Some(id),
                                    crate::done_running::call_id(obj.get("checkCallId")),
                                    Some(position),
                                )
                                .map_err(|error| state_io(&dir, &error))?,
                            );
                        }
                    }
                    return Ok(packet);
                }
                Some(index) if index > st.open => {
                    return Err(self.flail(
                        st,
                        repo,
                        open.id,
                        "wrong-step",
                        format!("`{id}` is not the open step; `{}` is.", open.id),
                        format!("Finish `{}` first, then call done.", open.id),
                    ));
                }
                Some(_) => {}
            }
        }
        // A blocker report is not a completed step until ADLC sorts it (contract §7.2,
        // "Refusals"). With no saved refusal at the open step, nothing blocks it, so ADLC
        // runs the step's checks as for a `done` without `reason`. Otherwise the judge sorts
        // it: `complete` runs the checks, `agent-fix` gives the work back to the agent, and
        // `owner-needed` opens the handover question. Without a usable answer the checks run;
        // without a judge route the owner is asked.
        let mut checked_report: Option<(&str, String)> = None;
        // Whether the cheap fallback judge answered a blocker report, when it was asked.
        let mut blocker_fallback: Option<bool> = None;
        if let Some(value) = obj.get("reason") {
            // At `plan`, a planner may report a blocker too, such as a refusal that no plan-file
            // change can fix. The owner answers `questions` and `plan-approval` directly.
            if matches!(open.id, "questions" | "plan-approval")
                || marker.is_some()
                || obj.get("question").is_some_and(|value| !value.is_null())
                || obj.get("text").is_some_and(|value| !value.is_null())
            {
                return Err(bad_request(
                    "A blocker report cannot be combined with this done request.",
                    "At `plan` or a step after planning, call done with only `reason` and the blocker report; resolve an interrupted check first.",
                ));
            }
            let report = value
                .as_str()
                .filter(|report| {
                    !report.trim().is_empty() && report.len() <= crate::test_report::REPORT_LIMIT
                })
                .ok_or_else(|| {
                    bad_request(
                        "The blocker report must be nonempty text of at most 2000 bytes.",
                        "Call done with a short blocker report in `reason`.",
                    )
                })?;
            if st.eval && !(open.id == "mutation" && self.table.signal_driven()) {
                return Err(bad_request(
                    "An eval run cannot ask a person to resolve a blocker.",
                    "Continue without asking a person, or let the eval policy stop the run.",
                ));
            }
            if report.chars().any(|c| {
                (c.is_control() && c != '\n')
                    || matches!(c, '\u{061c}' | '\u{200e}' | '\u{200f}' | '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}')
            }) {
                return Err(bad_request(
                    "The blocker report contains a control character.",
                    "Remove control and bidirectional formatting characters, then call done again.",
                ));
            }
            if open.id == "mutation" && self.table.signal_driven() {
                let reason = super::dispatch::mutation_blocker_reason(report).ok_or_else(|| {
                    bad_request(
                        "The mutation blocker report has no clear cause.",
                        "Call done with a short first sentence that says what stopped mutation.",
                    )
                })?;
                st.pending_mutation_skip = Some(Self::pending_mutation_skip(st, repo, &reason)?);
            } else if st.flail.get(open.id).is_none_or(|tries| *tries == 0)
                && last_refusal
                    .as_ref()
                    .is_none_or(|saved| saved.step != open.id)
            {
                checked_report = Some((
                    "checked",
                    "No refusal was saved at the step, so ADLC ran its checks.".into(),
                ));
            } else {
                let saved_refusal = last_refusal.as_ref().filter(|saved| saved.step == open.id);
                let saved = saved_refusal.map(|saved| saved.message.clone());
                let plan_need_saved = saved_refusal.filter(|saved| {
                    open.id == "build"
                        && matches!(
                            saved
                                .facts
                                .as_ref()
                                .and_then(|facts| facts.cause.as_deref()),
                            Some(
                                crate::round_scope::PLAN_CAUSE
                                    | crate::round_scope::PLAN_EDITED_CAUSE
                            )
                        )
                });
                if plan_need_saved.is_none()
                    && let Err((message, next)) =
                        crate::blocker_report::check_after(saved.as_deref(), report)
                {
                    return Err(bad_request(&message, next));
                }
                // The builder reported a plan need inside a feedback round: route it from
                // its records. A report naming a picked item goes to the judge; the owner
                // signs any revised plan.
                if let Some(saved) = plan_need_saved
                    && let Some((needs, picked)) = self.round_plan_facts(
                        st,
                        repo,
                        saved
                            .facts
                            .as_ref()
                            .and_then(|facts| facts.cause.as_deref()),
                    )
                {
                    let cause = saved
                        .facts
                        .as_ref()
                        .and_then(|facts| facts.cause.clone())
                        .unwrap_or_default();
                    let named = crate::plan_route::named_item(report, &picked);
                    let sorted = if named.is_some() {
                        self.sort_blocker(
                            st,
                            repo,
                            obj,
                            open.id,
                            Some(saved.message.as_str()),
                            report,
                        )?
                    } else {
                        None
                    };
                    blocker_fallback = sorted.as_ref().and_then(|sorted| sorted.fallback);
                    let verdict = sorted.and_then(|sorted| sorted.verdict);
                    let verdict_str = verdict.as_ref().map(|verdict| verdict.verdict);
                    let (retries, revisions) = Self::round_plan_counts(&dir);
                    let facts = crate::plan_route::Facts {
                        needs: &needs,
                        picked: &picked,
                        report_item: named,
                        verdict: verdict_str,
                        retries,
                        revisions,
                        repeated: repeated_checkout,
                    };
                    let decision = crate::plan_route::route(&facts);
                    // The automatic round fallback waits until the new tries end. A reached
                    // run limit asks the owner before any other automatic revision starts.
                    let decision = if decision.route == Route::Revise
                        && decision.row == "auto-round-fallback"
                    {
                        crate::plan_route::Decision {
                            route: Route::Retry,
                            row: decision.row,
                        }
                    } else if decision.route == Route::Revise {
                        match self.plan_route_bound(st, repo, &dir, &cause) {
                            Some(bound) if bound.route == Route::Ask => bound,
                            _ => decision,
                        }
                    } else {
                        decision
                    };
                    let message = saved.message.clone();
                    match decision.route {
                        Route::Revise => {
                            self.log_plan_route(
                                &dir,
                                Route::Revise,
                                &decision.row,
                                &needs,
                                named,
                                verdict_str,
                            )?;
                            let _ = state::append_log(
                                &dir,
                                &json!({
                                    "ts": super::now_millis(),
                                    "event": "blocker-report",
                                    "step": open.id,
                                    "outcome": "revise",
                                    "reason": "ADLC routed the plan need to the planner.",
                                }),
                            );
                            self.start_round_revision(
                                st,
                                repo,
                                &needs,
                                Some(report),
                                &decision.row,
                            )?;
                            return Err(Refusal::new(
                                "not-ready",
                                message,
                                "ADLC queued a plan approval for the round's plan revision. Call next to show the plan approval and dispatch the planner.",
                            ));
                        }
                        Route::Ask => {
                            self.log_plan_route(
                                &dir,
                                Route::Ask,
                                &decision.row,
                                &needs,
                                named,
                                verdict_str,
                            )?;
                            st.counted_refusal = Some(saved.clone());
                            let _ = state::append_log(
                                &dir,
                                &json!({
                                    "ts": super::now_millis(),
                                    "event": "blocker-report",
                                    "step": open.id,
                                    "outcome": "owner-needed",
                                    "reason": if decision.row.starts_with("bounds-") {
                                        "ADLC asks the owner because a limit is reached."
                                    } else {
                                        "ADLC asks the owner because no route rule decided."
                                    },
                                }),
                            );
                            return Err(self.ask_plan_route_owner(
                                st,
                                repo,
                                &dir,
                                &cause,
                                &message,
                                saved.facts.as_ref(),
                                Some(report),
                            )?);
                        }
                        Route::Retry | Route::Restore => {
                            let reason = verdict.as_ref().map_or_else(
                                || {
                                    "The judge found that the agent can remove this blocker without the owner."
                                        .to_string()
                                },
                                |verdict| verdict.reason.clone(),
                            );
                            let mut event = json!({
                                "ts": super::now_millis(),
                                "event": "blocker-report",
                                "step": open.id,
                                "outcome": "agent-fix",
                                "reason": reason,
                            });
                            if let Some(fallback) = blocker_fallback {
                                event["fallback"] = json!(fallback);
                            }
                            let _ = state::append_log(&dir, &event);
                            return Err(self.retry_plan_need_after_report(
                                st, repo, &dir, &cause, &message, report, &decision, &needs,
                            )?);
                        }
                    }
                }
                // A saved refusal from a failed check settles through the check rule.
                // ADLC does not dispatch the triage judge for it. On an unchanged checkout it
                // reuses the saved result and runs no check again.
                let mut skip_triage = false;
                if let Some(refusal) = saved_refusal
                    && refusal
                        .facts
                        .as_ref()
                        .and_then(|facts| facts.cause.as_deref())
                        .is_some_and(handover::check_cause)
                {
                    let facts = refusal.facts.clone().unwrap_or_default();
                    let current =
                        adlc_packs::changes::checkout_fingerprint_in(&repo.top, Some(&dir));
                    let ignored = handover::ignored_digest(&repo.top, &dir);
                    let unchanged = current.is_some()
                        && facts.tree.as_deref() == current.as_deref()
                        && facts.ignored.is_some()
                        && facts.ignored == ignored;
                    if unchanged {
                        skip_triage = true;
                        st.counted_refusal = Some(refusal.clone());
                        if self.flag_settlement(repo, st, open.id, facts.cause.as_deref(), true)
                            == handover::Settlement::ContinueFlagged
                            && self.can_continue_step(repo, st, open.id)
                        {
                            let report_command = crate::blocker_report::command(report);
                            let why = format!(
                                "Step `{}` failed a check and the builder reported a blocker. {}",
                                open.id,
                                Self::flag_why(open.id, facts.cause.as_deref(), &facts)
                            );
                            if let Some(next) = self.flag_and_continue(
                                st,
                                repo,
                                open.id,
                                None,
                                &why,
                                Some(report),
                                report_command.as_deref(),
                            ) {
                                let _ = state::append_log(
                                    &dir,
                                    &json!({
                                        "ts": super::now_millis(),
                                        "event": "blocker-report",
                                        "step": open.id,
                                        "outcome": "flagged",
                                        "reason": "The saved refusal is a failed check, so ADLC flagged it and continued.",
                                    }),
                                );
                                return Err(Refusal::new(
                                    "not-ready",
                                    refusal.message.clone(),
                                    next,
                                ));
                            }
                        }
                    } else {
                        checked_report = Some((
                            "checked",
                            "The checkout changed since the saved refusal, so ADLC ran its checks."
                                .into(),
                        ));
                        skip_triage = true;
                    }
                }
                // At `build`, a blocker after proof files that do not match the approved
                // records may also ask for a plan change (contract §11.2, "Proof files and the
                // inventory"). The handover keeps that refusal, so `revise plan` gives its
                // problems to the planner.
                let mismatch = last_refusal.as_ref().filter(|saved| {
                    open.id == "build"
                        && saved.step == open.id
                        && crate::round_scope::offers_revise_plan(saved.facts.as_ref())
                });
                let revise_plan = mismatch.is_some();
                // A report that may change the approved plan always reaches the owner.
                let sorted = if revise_plan || skip_triage || checked_report.is_some() {
                    None
                } else {
                    self.sort_blocker(st, repo, obj, open.id, saved.as_deref(), report)?
                };
                blocker_fallback = sorted.as_ref().and_then(|sorted| sorted.fallback);
                match sorted.map(|sorted| sorted.verdict) {
                    Some(Some(verdict)) if verdict.verdict == "agent-fix" => {
                        let mut event = json!({
                            "ts": super::now_millis(),
                            "event": "blocker-report",
                            "step": open.id,
                            "outcome": "agent-fix",
                            "reason": verdict.reason,
                        });
                        if let Some(fallback) = blocker_fallback {
                            event["fallback"] = json!(fallback);
                        }
                        let _ = state::append_log(&dir, &event);
                        return Err(self.flail(
                            st,
                            repo,
                            open.id,
                            "blocker-agent-fix",
                            format!(
                                "The judge found that the agent can remove this blocker without the owner: {}",
                                verdict.reason
                            ),
                            "Do that work, commit it, then call done without `reason`. Report a blocker again only when the owner must decide or act."
                                .into(),
                        ));
                    }
                    Some(Some(verdict)) if verdict.verdict == "complete" => {
                        checked_report = Some(("complete", verdict.reason));
                    }
                    Some(None) => {
                        checked_report = Some((
                            "no-verdict",
                            if blocker_fallback == Some(false) {
                                "Both the judge and the cheap fallback judge gave no usable answer, so ADLC ran the step's checks."
                            } else {
                                "The judge gave no usable answer, so ADLC ran the step's checks."
                            }
                            .into(),
                        ));
                    }
                    Some(Some(_)) => {}
                    None => {}
                }
                if checked_report.is_none() {
                    if let Some(saved) = mismatch {
                        st.counted_refusal = Some(saved.clone());
                    }
                    let report = adlc_review::scrub::evidence_text(report.trim());
                    let report = handover::text_block(&report);
                    let (plan_line, options): (String, Vec<String>) = if revise_plan {
                        (
                            format!("\n{}", crate::file_reconcile::REVISE_PLAN_LINE),
                            vec![
                                "retry".into(),
                                crate::file_reconcile::REVISE_PLAN.into(),
                                "stop".into(),
                            ],
                        )
                    } else {
                        (String::new(), vec!["retry".into(), "stop".into()])
                    };
                    let refusal_code = last_refusal
                        .as_ref()
                        .filter(|saved| saved.step == open.id)
                        .and_then(|saved| saved.code.as_deref());
                    let core_notice =
                        crate::stale_adlc::old_adlc_blocker_notice(repo, st, open.id, refusal_code)
                            .map(|notice| format!("\n\n{notice}"))
                            .unwrap_or_default();
                    let text = blocker_text(open.id, &report, &core_notice, &plan_line, &st.run);
                    let blocker_builder = Self::is_builder_session(st).then(|| st.session.clone());
                    let handover_cause = last_refusal
                        .as_ref()
                        .and_then(|saved| saved.facts.as_ref())
                        .and_then(|facts| facts.cause.clone());
                    let (id, _) = Self::open_handover_raw(
                        st,
                        open.id,
                        text,
                        options,
                        crate::state::Need::Blocker,
                        handover_cause.as_deref(),
                        self.on_failure_setting(repo, st),
                    );
                    if let Some(question) =
                        st.questions.iter_mut().find(|question| question.id == id)
                    {
                        question.owner_required = true;
                        question.blocker_builder = blocker_builder;
                    }
                    return self.packet(st, repo);
                }
            }
        }
        if let Some((outcome, reason)) = checked_report {
            let mut event = json!({
                "ts": super::now_millis(),
                "event": "blocker-report",
                "step": open.id,
                "outcome": outcome,
                "reason": reason,
            });
            if let Some(fallback) = blocker_fallback {
                event["fallback"] = json!(fallback);
            }
            let _ = state::append_log(&dir, &event);
        }
        // A valid `done` for the open step releases any outstanding fixer packet guard,
        // so harnesses without child turn-end hooks (such as Claude Code) and failed or
        // stopped launches can re-dispatch after a refusal (contract §7.2, "Running fixers").
        let _ = crate::dispatch_wait::mark_role_returned(&dir, st.open, "fixer");
        // A commit leaves the machine only after a done: refuse one whose subject breaks the
        // repository's commit.subjectPattern before the check and the push (contract §6,
        // "`pull-request`: the title and commit subjects").
        crate::commit_subjects::check(&repo.top, &dir, st, open.id)?;
        // At `complex` and `most`, the judge answers whether the change wants an architecture
        // tour when the rules cannot decide. It goes through the harness at the done before the
        // first review step, so the tour can be written while review runs, and again at
        // `pull-request` only if not yet judged or if the change grew past the level it judged.
        // Without the harness, or without a usable answer, the run wants no tour
        // (contract §6, "`pull-request`: architecture tour").
        let review_like = crate::second_opinion_step::review_like;
        let before_review = !review_like(open.id)
            && crate::signals::ids(&dir, &self.table)
                .is_ok_and(|ids| ids.get(st.open + 1).is_some_and(|next| review_like(next)));
        if (open.id == "pull-request" || before_review)
            && obj.get("question").is_none_or(Value::is_null)
            && let Some(question) =
                crate::pull_request_step::tour::judge_question(&repo.top, &dir, &st.run, st.eval)
        {
            let replies = crate::signals::harness_judge::replies_from(obj)?;
            let judge = crate::signals::harness_judge::for_point(
                crate::signals::harness_judge::Point::Done(open.id),
                &st.session,
                &repo.common_dir,
                &repo.top,
                &st.capabilities,
                adapter::parse_harness(st.harness.as_ref())?,
                replies,
            );
            let reply = match judge {
                Some(judge) => match judge.ask(
                    &question.packet,
                    crate::session_title::TOUR,
                    "The architecture tour question",
                    "ADLC then publishes no tour.",
                )? {
                    crate::signals::harness_judge::Asked::Reply(reply) => Some(reply),
                    crate::signals::harness_judge::Asked::Missing => None,
                },
                None => None,
            };
            let tour =
                crate::pull_request_step::tour::record_verdict(&dir, &question, reply.as_deref());
            // A done without text would run the check and finish the run before the tour.
            if open.id == "pull-request" && tour && obj.get("text").is_none_or(Value::is_null) {
                let mut packet = self.packet(st, repo)?;
                packet["notice"] = json!(
                    "The judge asks for an architecture tour of this change. Follow the architecture tour line of the instruction, then call done again."
                );
                return Ok(packet);
            }
        }
        let mut recovered_pass = false;
        let mut recovered_tip: Option<String> = None;
        if marker.is_some() && open.id == "advisory-check" {
            // A verdict or not-run record can be durable before progress is saved, and the
            // marker does not bind that record to this attempt. Re-querying can overwrite it.
            return Err(Refusal::new(
                "interrupted-evidence",
                "The interrupted advisory check may already have recorded its outcome.",
                "Ask the owner to inspect the run state, advisory record and certificate chain before recovery. Do not rerun the check or alter its records.",
            ));
        }
        if marker.is_some() {
            // A pass can reach the certificate ref before the run state advances. The marker
            // records the chain tip at the start of the attempt, so ADLC can tell a pass that
            // this attempt wrote from an older one. Statements at or before the tip belong to
            // earlier visits, so the check runs as usual. A pass after the tip for this tree
            // finishes the step without rerunning its check or appending another statement.
            // Without a known tip, any passing statement for the step refuses, so ADLC
            // neither reruns nor appends evidence.
            let entries = adlc_evidence::checked_chain(&repo.top, &st.run)
                .map_err(|error| Refusal::new("evidence", error.message, error.next))?;
            let last = entries.len().saturating_sub(1);
            // The first statement that the interrupted attempt appended. An unrecorded tip,
            // or a tip no longer in the chain, proves nothing.
            let marker_tip = crate::done_running::interrupted(&dir)
                .map_err(|error| state_io(&dir, &error))?
                .and_then(|marker| {
                    marker
                        .get("chainTip")
                        .and_then(Value::as_str)
                        .map(str::to_owned)
                });
            let first_new = marker_tip.as_deref().and_then(|tip| {
                if tip.is_empty() {
                    Some(0)
                } else {
                    entries
                        .iter()
                        .position(|(commit, _)| commit == tip)
                        .map(|index| index + 1)
                }
            });
            let mut current_tree: Option<String> = None;
            for (index, (_, bytes)) in entries.into_iter().enumerate() {
                let statement: adlc_evidence::Statement =
                    serde_json::from_slice(&bytes).map_err(|error| {
                        Refusal::new(
                            "evidence",
                            format!("Cannot read a checked statement: {error}."),
                            "Ask the owner to inspect and restore the run's certificate chain.",
                        )
                    })?;
                if open.id == "mutation"
                    && statement.predicate.step == "mutation"
                    && matches!(
                        statement.predicate.result,
                        adlc_evidence::StepResult::NotRun { .. }
                    )
                    && statement
                        .predicate
                        .evidence
                        .iter()
                        .any(|entry| entry.name == adlc_evidence::MUTATION_TOOL_ERROR_EVIDENCE)
                {
                    return Err(Refusal::new(
                        "interrupted-evidence",
                        "The interrupted mutation check may already have recorded its tool-error result.",
                        "Ask the owner to inspect the run state and certificate chain before recovery. Do not rerun the check or alter the evidence until they are reconciled.",
                    ));
                }
                if statement.predicate.result == adlc_evidence::StepResult::Pass
                    && (statement.predicate.step == open.id
                        || (index == last && adlc_evidence::closing(&statement.predicate.step)))
                {
                    match first_new {
                        Some(first) if index < first => {
                            // The statement belongs to an earlier visit, not to this attempt.
                        }
                        Some(_) => {
                            let tree = match &current_tree {
                                Some(tree) => tree.clone(),
                                None => {
                                    let tree = adlc_evidence::subject(&repo.top, "HEAD", None)
                                        .map_err(|error| {
                                            Refusal::new("evidence", error.message, error.next)
                                        })?
                                        .git_tree;
                                    current_tree = Some(tree.clone());
                                    tree
                                }
                            };
                            let same_tree = statement.subject.iter().any(|subject| {
                                subject.name == "change" && subject.digest.git_tree == tree
                            });
                            if same_tree {
                                recovered_pass = true;
                                recovered_tip = marker_tip.clone();
                            }
                        }
                        None => {
                            return Err(Refusal::new(
                                "interrupted-evidence",
                                format!(
                                    "The interrupted step `{}` has a passing statement or closing certificate while its run state remains open.",
                                    open.id
                                ),
                                "Ask the owner to inspect the run state and certificate chain. Do not rerun the check or alter the evidence until they are reconciled.",
                            ));
                        }
                    }
                }
            }
        }
        // At pull-request, `text` is the description: ADLC checks it and saves the body
        // file, and adds no try (contract §6, "`pull-request`: the body file").
        // A JSON object with `items` is the list for the issue comment, not a description
        // (contract §6, "`pull-request`: the issue comment").
        if open.id == "pull-request"
            && obj.get("question").is_none_or(Value::is_null)
            && let Some(input) = obj
                .get("text")
                .and_then(Value::as_str)
                .and_then(crate::pull_request_step::issue_comment::parse)
        {
            let notice = crate::pull_request_step::submit_issue_comment(
                &repo.top,
                &dir,
                st.eval,
                st.named_issue.as_ref(),
                &input,
            )?;
            let mut packet = self.packet(st, repo)?;
            packet["notice"] = json!(notice);
            return Ok(packet);
        }
        // A JSON object whose `schema` names the architecture tour is the main agent's tour
        // at the pull request (contract §6, "`pull-request`: architecture tour"). While review
        // runs, the tour subagent's answer comes the same way.
        if matches!(open.id, "pull-request" | "review" | "second-opinion")
            && obj.get("question").is_none_or(Value::is_null)
            && let Some(graph) = obj
                .get("text")
                .and_then(Value::as_str)
                .and_then(crate::pull_request_step::tour::parse)
        {
            let notice = crate::pull_request_step::tour::submit(&repo.top, &dir, &st.run, &graph)?;
            let mut packet = self.packet(st, repo)?;
            packet["notice"] = json!(notice);
            return Ok(packet);
        }
        if open.id == "pull-request"
            && obj.get("question").is_none_or(Value::is_null)
            && let Some(text) = description(obj)?
        {
            let open_pull = crate::pull_request_step::opened_draft(&dir).map(|pull| pull.number);
            let save = || {
                crate::pull_request_step::guide::save_description(
                    &repo.top, &dir, &st.run, text, open_pull,
                )
            };
            let notice = match save() {
                Err(refusal) if refusal.code == footer_summary::NEEDED => {
                    match self.settle_footer_summary(st, repo, &dir, obj) {
                        Ok(true) => save().map_err(footer_summary::unsettled)?,
                        Ok(false) => return Err(footer_summary::unsettled(refusal)),
                        // The repeat after the dispatch must carry the description again.
                        Err(mut dispatch) => {
                            if dispatch.code == "judge-dispatch" {
                                dispatch
                                    .next
                                    .push_str(" Pass the same description in `text` again.");
                            }
                            return Err(dispatch);
                        }
                    }
                }
                saved => saved?,
            };
            let mut packet = self.packet(st, repo)?;
            packet["notice"] = json!(notice);
            return Ok(packet);
        }
        // Only at build, and only without an answer's `question`, is `text` a report.
        // Elsewhere ADLC ignores `text` on done, as it always has.
        if open.id == "build"
            && self.table.signal_driven()
            && obj.get("question").is_none_or(Value::is_null)
            && let Some(report) = test_report(obj)?
        {
            return self.test_report(st, repo, report);
        }
        let closing = closes_before_tail(&steps, st.open);
        if closing && open.id != "pull-request" {
            st.close = None;
        }
        if open.id == "plan"
            && crate::retroactive::planning_read::first_done(repo, st, || {
                if progress {
                    announce(ReplyBudget::Progress(DONE_PROGRESS_LIMIT));
                } else {
                    announce(ReplyBudget::Work(HOST_REPLY_LIMIT));
                }
            })?
        {
            return self.packet(st, repo);
        }
        // The limit or the progress frame is announced before the clean-tree and test checks,
        // so the adapter knows at once that this done may run long (contract §7, "Reply limits").
        // The run's step budget comes from the config at the run base.
        let commands = adlc_packs::steps::step_budget(&repo.top, &dir);
        let heartbeat = progress;
        let limit = done_reply_budget(
            open.id,
            commands,
            closing && self.table.signal_driven(),
            progress,
        );
        // A fix can run commands and then start another reviewer round on this done.
        let limit = if !heartbeat
            && crate::second_opinion_step::review_like(open.id)
            && crate::second_opinion_step::load(&dir, open.id).is_ok_and(|state| {
                state.is_some_and(|s| s.phase == adlc_review::state::Phase::Fixing)
            }) {
            Some(limit.unwrap_or(DONE_REPLY_MARGIN) + commands)
        } else {
            limit
        };
        if let Some(limit) = limit {
            if heartbeat {
                announce(ReplyBudget::Progress(limit));
            } else {
                announce(ReplyBudget::Work(limit));
            }
        }
        // The plan files ride in the first work commit: amend that commit before the clean
        // check when the plan files are still in the working tree.
        let planning = matches!(open.id, "plan" | "questions" | "plan-approval");
        let mut ignore_pending_plan =
            !planning && crate::planning::amend_plan_files_into_head(repo, &dir, st);
        // With test-first off, no work commit precedes its passing done, so the plan files
        // need their own commit to bind the statement to the change.
        if ignore_pending_plan
            && open.id == "test-first"
            && st.test_first_off().is_some()
            && crate::planning::commit_plan_files(repo, &dir, "plan-approval", st)
        {
            ignore_pending_plan = false;
        }
        // A done takes the run's step files from the working tree after the step's check passes.
        // The clean checks allow them while the step check reads them. Plan files that wait for
        // the first work commit are allowed too.
        let ignore_step_files = ignore_step_files(st.folder());
        // adlc-lint-ignore run-data-reference -- The clean check exempts the run's plan files.
        let plan_prefix = format!(".adlc/changes/{}/", st.folder());
        let ignore_step_files = move |path: &str| {
            ignore_step_files(path)
                || (ignore_pending_plan
                    && path.strip_prefix(&plan_prefix).is_some_and(|name| {
                        !name.contains('/') && adlc_evidence::run_data::KEPT.contains(&name)
                    }))
        };
        // Only ADLC writes the run record, so ADLC puts back a changed copy before it
        // records the checked HEAD (contract §7.2, "The run record").
        restore_run_record(&repo.top, &dir, st, open.id);
        let checked_head = if clean_before_check(&self.table, open.id) {
            let result = timing::phase("clean-before", || {
                if matches!(open.id, "test-first" | "mutation") {
                    crate::statements::require_clean_in_scope_ignoring(
                        repo,
                        open.id,
                        &crate::steps::test_step_may_write(
                            open,
                            &repo.top,
                            &state::run_dir(&repo.common_dir, &st.run),
                            &st.run,
                            st.folder(),
                        ),
                        crate::lookup::test_config_repair_mode(repo, st, open.id),
                        &ignore_step_files,
                    )?;
                } else {
                    crate::statements::require_clean_with_baseline_ignoring(
                        repo,
                        open.id,
                        crate::statements::DONE_CLEAN_NEXT,
                        &ignore_step_files,
                    )?;
                }
                crate::statements::head(repo)
            });
            if matches!(open.id, "test-first" | "mutation") {
                Some(self.scoped_clean_result(st, repo, open.id, result, false)?)
            } else {
                Some(self.tool_ignore_result(st, repo, open.id, result)?)
            }
        } else {
            None
        };
        if self.table.signal_driven() {
            crate::settings::Settings::load_for_run(st.eval)?;
        }
        if let Some(pending) = st.pending_mutation_skip.as_ref() {
            if open.id != "mutation" || pending.position != st.open {
                st.pending_mutation_skip = None;
            } else {
                let current = Self::pending_mutation_skip(st, repo, &pending.reason)?;
                if checked_head.is_none() || current.tree != pending.tree {
                    let next = if pending.question.is_some() {
                        "Restore the earlier tree, or resolve the open mutation handover before continuing."
                    } else {
                        "Call done to run mutation on this tree, or report the blocker again."
                    };
                    return Err(Refusal::new(
                        "mutation-skip-stale",
                        "The mutation blocker belongs to a different checked tree.",
                        next,
                    ));
                }
            }
        }
        // From build on, the run's local history stays linear (contract §7.2, "Rules for
        // `done`: a merge in an open run").
        if self.table.signal_driven() && steps.iter().take(st.open + 1).any(|id| id == "build") {
            crate::run_merge::check_at_step(
                &repo.top,
                &dir,
                &st.run,
                open.id,
                st.retroactive.is_some(),
            )?;
        }
        if (crate::statements::checked(open.id) || crate::second_opinion_step::review_like(open.id))
            && let Some(head) = checked_head.as_deref()
            && self.table.signal_driven()
            && let Err(refusal) = crate::signals::check_existing_tests(
                repo,
                st,
                &self.table,
                head,
                self.eval.as_ref(),
                open.id,
            )
        {
            return Err(self.flail(
                st,
                repo,
                open.id,
                refusal.code,
                refusal.message,
                refusal.next,
            ));
        }
        if open.id == "test-first" {
            crate::test_command::verify_repair(repo, st)?;
        }
        // A light run without `test-first` checks its outside states at the `done` that would
        // open `review`.
        let light_run = crate::signals::load(&dir)
            .ok()
            .flatten()
            .is_some_and(|run| run.derived.size == "light");
        let opens_review = light_run
            && steps.get(st.open + 1).is_some_and(|id| id == "review")
            && !steps.iter().any(|id| id == "test-first");
        // With test-first off, no test exists at `test-first`, so the `build` after it checks
        // the outside states. A run without `test-first` keeps its own rule.
        let tests_at_build =
            st.test_first_off().is_some() && steps.iter().any(|id| id == "test-first");
        let outside_states_step = if tests_at_build {
            open.id == "build"
        } else {
            open.id == "test-first"
        };
        if (outside_states_step || opens_review)
            && self.table.signal_driven()
            && let Some(head) = checked_head.as_deref()
            && let Err(refusal) =
                crate::signals::outside_states::check(repo, st, head, self.eval.as_ref())
        {
            return Err(self.flail(
                st,
                repo,
                open.id,
                refusal.code,
                refusal.message,
                refusal.next,
            ));
        }
        let run = st.run.clone();
        let folder = st.folder().to_string();
        let answers = st.answers.clone();
        let ctx = CheckCtx {
            eval: self.eval.as_ref(),
            top: &repo.top,
            run: &run,
            folder: &folder,
            state_dir: &state::run_dir(&repo.common_dir, &run),
            answers: &answers,
            on_done: true,
        };
        if matches!(open.id, "plan" | "questions" | "plan-approval")
            && let Err(refusal) =
                crate::plan_hygiene::check(ctx.top, ctx.folder, st.run_record.as_ref())
        {
            return Err(self.flail(
                st,
                repo,
                open.id,
                refusal.code,
                refusal.message,
                refusal.next,
            ));
        }
        if let Err(refusal) =
            crate::run_record::check_unwritten(ctx.top, ctx.folder, st.run_record.as_ref())
        {
            return Err(self.flail(
                st,
                repo,
                open.id,
                refusal.code,
                refusal.message,
                refusal.next,
            ));
        }
        // The builder's cover record is required before build's checks run (contract 6,
        // "`premortem`"). A missing or invalid record fails closed.
        if open.id == "build"
            && self.table.signal_driven()
            && let Err(refusal) =
                crate::premortem_step::require_cover(ctx.top, ctx.state_dir, ctx.folder)
        {
            return Err(self.flail(
                st,
                repo,
                open.id,
                refusal.code,
                refusal.message,
                refusal.next,
            ));
        }
        let judge_diff = self.table.signal_driven()
            && open.id != "pull-request"
            && crate::signals::judges_after(open.id, closing);
        let harness_judge = if judge_diff {
            let replies = crate::signals::harness_judge::replies_from(obj)?;
            crate::signals::harness_judge::for_point(
                crate::signals::harness_judge::Point::Done(open.id),
                &st.session,
                &repo.common_dir,
                &repo.top,
                &st.capabilities,
                adapter::parse_harness(st.harness.as_ref())?,
                replies,
            )
        } else {
            None
        };
        let mut publication_announced = false;
        // A retried failure repeats only on the same local ignored files. Compare them before
        // the checks write their own output (contract §7.2, "Rules for `done`: a repeat after a
        // retry").
        if let Some(retried) = st
            .retried
            .as_ref()
            .filter(|retried| retried.step == open.id)
        {
            let run_dir = state::run_dir(&repo.common_dir, &st.run);
            if !crate::repeat_failure::same_ignored(retried, &repo.top, &run_dir) {
                st.retried = None;
            }
        }
        if let Some(refusal) = self.unchanged_repeat(st, repo, open.id, last_refusal) {
            return Err(refusal);
        }
        let skip_preflight = open.id == "mutation" && st.pending_mutation_skip.is_some();
        let mut check_ms: u64 = 0;
        let verified = if crate::planning::ticket_is_editable(&ctx, open.id) {
            adlc_packs::test_record::verify_planning_ticket(ctx.top, ctx.folder, ctx.state_dir)
        } else {
            adlc_packs::test_record::verify_ticket(ctx.top, ctx.folder, ctx.state_dir)
        };
        let check_executed = verified.is_ok() && !recovered_pass;
        let mut deferred_learn_notice: Option<String> = None;
        let outcome = if recovered_pass {
            // The interrupted attempt already recorded the pass. Acknowledge its marker and
            // finish the step from the recorded statement without rerunning the check.
            if let Some(marker) = marker {
                // Keep the interrupted attempt's tip, so a second crash during this
                // recovery still proves that the pass came from this step's attempt.
                let tip = recovered_tip.as_deref().unwrap_or_default();
                *marker = Some(
                    crate::done_running::Marker::retry_call_with_tip(
                        &dir,
                        &st.session,
                        Some(open.id),
                        crate::done_running::call_id(obj.get("checkCallId")),
                        Some(st.open),
                        Some(tip),
                    )
                    .map_err(|error| state_io(&dir, &error))?,
                );
            }
            Outcome::Pass
        } else {
            match verified {
                Ok(()) => {
                    if open.id == "pull-request"
                        && st.certificate_deferred
                        && st.questions.is_empty()
                    {
                        let remaining = crate::signals::ids(&dir, &self.table)?;
                        let (closed, learned) = self.certify_closing(
                            st,
                            repo,
                            &dir,
                            open.id,
                            &remaining,
                            None,
                            &mut publication_announced,
                            announce,
                        )?;
                        if let Some(closed) = closed {
                            st.close = Some(closed);
                        }
                        deferred_learn_notice = learned;
                    }
                    if let Some(marker) = marker {
                        let tip = crate::done_running::chain_tip(&repo.top, &st.run)
                            .map_err(|error| Refusal::new("evidence", error.message, error.next))?;
                        *marker = Some(
                            crate::done_running::Marker::retry_call_with_tip(
                                &dir,
                                &st.session,
                                Some(open.id),
                                crate::done_running::call_id(obj.get("checkCallId")),
                                Some(st.open),
                                Some(&tip),
                            )
                            .map_err(|error| state_io(&dir, &error))?,
                        );
                    }
                    // The run base's setup command runs once for this checkout before the first
                    // step that runs the project's commands (contract §12, "Repository
                    // `setup.command`").
                    if let Err(refusal) = crate::trusted_setup::ensure(repo, st, open.id) {
                        return Err(self.flail(
                            st,
                            repo,
                            open.id,
                            refusal.code,
                            refusal.message,
                            refusal.next,
                        ));
                    }
                    let check = || {
                        crate::host_load::before_check(&dir);
                        timing::phase("check", || {
                            adlc_evidence::check_boundary(|| {
                                if skip_preflight {
                                    crate::build_steps::mutation_skip_preflight(&ctx)
                                } else if open.id == "mutation" {
                                    adlc_packs::mutation::with_runaway_validation(
                                        self.table.signal_driven(),
                                        || (open.check)(&ctx),
                                    )
                                } else {
                                    (open.check)(&ctx)
                                }
                            })
                        })
                    };
                    let checked_at = adlc_base::clock::now();
                    // A footer that may fit with a summary: settle it once, then check once more,
                    // so the check gives its usual body-file guidance.
                    let outcome = match check() {
                        Outcome::Refused(refusal)
                            if matches!(open.id, "build" | "static-checks")
                                && matches!(
                                    refusal.code,
                                    "related-tests-needed" | "related-tests-invalid"
                                ) =>
                        {
                            let invalid = (refusal.code == "related-tests-invalid")
                                .then_some(refusal.message.as_str());
                            self.select_related(st, repo, &ctx, open.id, obj, invalid)?
                        }
                        Outcome::Refused(refusal)
                            if refusal.code == crate::measure_step::JUDGMENT_NEEDED =>
                        {
                            self.settle_measure_judgment(st, repo, &dir, open.id, obj)?;
                            match check() {
                                Outcome::Refused(again)
                                    if again.code == crate::measure_step::JUDGMENT_NEEDED =>
                                {
                                    Outcome::Refused(crate::refusal::Refusal::new(
                                        "measure",
                                        "The measurement's judgment could not be settled.",
                                        "Call done again.",
                                    ))
                                }
                                other => other,
                            }
                        }
                        Outcome::Refused(refusal) if refusal.code == footer_summary::NEEDED => {
                            if self.settle_footer_summary(st, repo, &dir, obj)? {
                                match check() {
                                    Outcome::Refused(again) => {
                                        Outcome::Refused(footer_summary::unsettled(again))
                                    }
                                    other => other,
                                }
                            } else {
                                Outcome::Refused(footer_summary::unsettled(refusal))
                            }
                        }
                        other => other,
                    };
                    check_ms = u64::try_from(adlc_base::clock::since(checked_at).as_millis())
                        .unwrap_or(u64::MAX);
                    // A passing check's time is the reference for the estimate in `status`.
                    if !skip_preflight
                        && matches!(
                            outcome,
                            Outcome::Pass
                                | Outcome::PullRequestResolution
                                | Outcome::MutationPassed { .. }
                        )
                    {
                        let ms = adlc_base::clock::since(checked_at).as_millis();
                        crate::check_times::record_time(
                            &dir,
                            open.id,
                            &crate::check_times::Time {
                                ms: u64::try_from(ms).unwrap_or(u64::MAX),
                                busy: crate::host_load::busy_before_check(),
                                commands: adlc_packs::trace::command_keys(),
                            },
                        );
                    }
                    outcome
                }
                Err(error) => {
                    if let Some(cause) = error.cause {
                        adlc_packs::trace::cause(cause);
                    }
                    Outcome::NotReady {
                        message: error.message,
                        next: error.next,
                    }
                }
            }
        };
        // The judgments of the practices that measure after review are asked once `build` has
        // passed, so that the reviewers see what they drop.
        if check_executed
            && open.id == "build"
            && matches!(outcome, Outcome::Pass)
            && matches!(
                crate::measure_step::judge_early(&ctx),
                Err(ref refusal) if refusal.code == crate::measure_step::JUDGMENT_NEEDED
            )
        {
            self.settle_measure_judgment(st, repo, &dir, open.id, obj)?;
        }
        let incomplete = match &outcome {
            Outcome::Pass if open.id == "mutation" => st
                .pending_mutation_skip
                .as_ref()
                .map(|pending| pending.reason.clone()),
            Outcome::NotReady { message, .. }
                if open.id == "mutation"
                    && self.table.signal_driven()
                    && adlc_packs::trace::noted(adlc_packs::mutation::RUNAWAY_CAUSE) =>
            {
                Some(adlc_review::scrub::evidence_text(message))
            }
            _ => None,
        };
        if let Outcome::MutationToolError(error) = &outcome {
            validate_mutation_tool_error(repo, open.id, error)?;
        }
        if matches!(outcome, Outcome::MutationToolError(_)) || incomplete.is_some() {
            match std::fs::symlink_metadata(dir.join("mutation/restore.json")) {
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
                _ => {
                    return Err(Refusal::new(
                        "mutant-leftover",
                        "A mutation restore journal appeared after the mutation check.",
                        "Review the journal and call done to recover before retrying mutation.",
                    ));
                }
            }
            if crate::mutant_leftover::recover_for_done(repo, st, &dir)?.is_some() {
                return Err(Refusal::new(
                    "mutant-leftover",
                    "A leftover mutant was restored after the mutation check.",
                    "Review the restored source and rerun mutation.",
                ));
            }
        }
        let pass_like = matches!(
            outcome,
            Outcome::Pass
                | Outcome::PullRequestHeld
                | Outcome::MutationPassed { .. }
                | Outcome::MutationToolError(_)
                | Outcome::FailedOnBase { .. }
                | Outcome::ContinuedFailure { .. }
        );
        if pass_like {
            let took = take_step_files(repo, &dir, st, open.id)?;
            if crate::second_opinion_step::review_like(open.id) {
                crate::review_step::refresh_taken_tree(&repo.top, &dir, open.id)?;
            }
            // A later refusal leaves the taken files only in run state, so save it. A done
            // that took nothing leaves the saved state as it was.
            if took {
                state::save_atomic(&dir, st).map_err(|error| state_io(&dir, &error))?;
            }
        }
        let clean = if let Some(head) = checked_head {
            let result = timing::phase("clean-after", || {
                if matches!(open.id, "test-first" | "mutation") {
                    crate::statements::clean_head_in_scope_ignoring(
                        repo,
                        open.id,
                        &crate::steps::test_step_may_write(
                            open,
                            &repo.top,
                            &state::run_dir(&repo.common_dir, &st.run),
                            &st.run,
                            st.folder(),
                        ),
                        crate::lookup::test_config_repair_mode(repo, st, open.id),
                        &ignore_step_files,
                    )
                } else {
                    crate::statements::clean_head_ignoring(repo, open.id, &ignore_step_files)
                }
            });
            let clean = if matches!(open.id, "test-first" | "mutation") {
                self.scoped_clean_result(st, repo, open.id, result, true)?
            } else {
                self.tool_ignore_result(st, repo, open.id, result)?
            };
            if clean.head() != head {
                return Err(Refusal::new(
                    "uncommitted-changes",
                    "The check changed HEAD, so its result does not certify the original commit.",
                    "Review the check's commit, restore the intended HEAD, then retry done.",
                ));
            }
            Some(clean)
        } else {
            None
        };
        crate::signals::check_state(&repo.top, &dir, st, &self.table)?;
        // The runaway outcome and a passing skip preflight both reached the guards above.
        // Other refusals can come from lint, static checks, or integrity checks.
        let outcome = if incomplete.is_some() {
            Outcome::Pass
        } else {
            outcome
        };
        let added = if judge_diff
            && matches!(
                outcome,
                Outcome::Pass
                    | Outcome::MutationPassed { .. }
                    | Outcome::MutationToolError(_)
                    | Outcome::FailedOnBase { .. }
                    | Outcome::ContinuedFailure { .. }
            ) {
            timing::phase("judge", || {
                crate::signals::after_judgment(repo, st, &self.table, harness_judge.as_ref())
            })?
        } else {
            crate::signals::Added::default()
        };
        // Review can finish with an owner question or a stale-snapshot refusal,
        // not just Pass. Record its terminal facts before returning any of them.
        let terminal_review = crate::second_opinion_step::review_like(open.id)
            && crate::second_opinion_step::terminal(&dir, open.id)
                .is_ok_and(|result| result.is_some());
        let review_record = if terminal_review {
            timing::phase("statement", || {
                crate::statements::record(
                    repo,
                    st,
                    open.id,
                    &self.table,
                    clean.as_ref(),
                    self.eval.as_ref(),
                    None,
                )
            })?
        } else {
            crate::statements::Recorded::default()
        };
        let review_notice = review_record.notice;
        // A signal-driven run records ordinary not-run totals on the normal advance path.
        // A waiver remains a separate decision; continuing does not create one.
        let outcome = match outcome {
            Outcome::MutationPassed { totals }
                if open.id == "mutation"
                    && !self.table.signal_driven()
                    && !crate::build_steps::mutation_not_run_continued(&st.answers) =>
            {
                match totals["notRun"].as_str().map(str::to_owned) {
                    Some(reason) => crate::build_steps::mutation_not_run_question(&reason),
                    None => Outcome::MutationPassed { totals },
                }
            }
            other => other,
        };
        // Only a run that records statements can record the failure and go on. Any other
        // run keeps the usual failure path.
        let outcome = match outcome {
            Outcome::FailedOnBase { message, next } if !self.table.signal_driven() => {
                Outcome::NotReady { message, next }
            }
            Outcome::ContinuedFailure { record } if !self.table.signal_driven() => {
                Outcome::NotReady {
                    message: record.summary,
                    next: "Fix the failing checks, then call done.".into(),
                }
            }
            other => other,
        };
        // Failed `build` checks add up their time. When the total is more than
        // `test.ownerAfterSeconds`, the owner decides at once instead of the next try
        // (contract §6, "Build failure: the owner after the time limit").
        let outcome = if open.id == "build" && check_executed {
            match outcome {
                Outcome::Pass | Outcome::FailedOnBase { .. } => {
                    st.build_failure_ms = 0;
                    outcome
                }
                Outcome::NotReady { mut message, next } => {
                    use adlc_packs::steps::{
                        BEFORE_CHANGE_CAUSE, OWNER_AFTER_CAUSE, TIMED_OUT_CAUSE,
                        UNCHANGED_FAILURE_CAUSE,
                    };
                    let immediate = adlc_packs::trace::noted(BEFORE_CHANGE_CAUSE)
                        || adlc_packs::trace::noted(TIMED_OUT_CAUSE)
                        || adlc_packs::trace::noted(UNCHANGED_FAILURE_CAUSE)
                        || adlc_packs::trace::noted(OWNER_AFTER_CAUSE);
                    if immediate {
                        Outcome::NotReady { message, next }
                    } else {
                        st.build_failure_ms = st.build_failure_ms.saturating_add(check_ms);
                        let limit = adlc_packs::steps::owner_after_seconds(ctx.top, &dir);
                        let limit_ms = u64::try_from(limit.as_millis()).unwrap_or(u64::MAX);
                        if st.build_failure_ms > limit_ms {
                            adlc_packs::trace::cause(OWNER_AFTER_CAUSE);
                            message.push_str(&format!(
                                "\nThe failed build checks have taken {} s in all, more than `test.ownerAfterSeconds` ({} s). The owner decides how to go on.",
                                st.build_failure_ms as f64 / 1000.0,
                                limit.as_secs()
                            ));
                        }
                        Outcome::NotReady { message, next }
                    }
                }
                other => other,
            }
        } else {
            outcome
        };
        if matches!(
            outcome,
            Outcome::Waiting { .. } | Outcome::WaitingRefusal { .. }
        ) {
            let count = waits.get(open.id).copied().unwrap_or(0).saturating_add(1);
            st.waits.insert(open.id.to_string(), count);
            if count > WAIT_LIMIT {
                // The wait is for reviewer answers or for the verifier's verdict file.
                let reviewers = crate::second_opinion_step::review_like(open.id)
                    && adlc_review::state::load_kind(
                        &dir,
                        adlc_review::step::Kind::for_step(open.id),
                    )
                    .ok()
                    .flatten()
                    .is_some_and(|review| {
                        matches!(
                            review.phase,
                            adlc_review::state::Phase::Answering
                                | adlc_review::state::Phase::FixReviewing
                        )
                    });
                let next = if st.builder.as_deref() == Some(st.session.as_str())
                    || Self::is_planner_session(st)
                {
                    crate::build_steps::HAND_BACK
                } else if reviewers {
                    "If reviewers are still running, wait for them to return, then call done. If one ended without writing, call next to see its dispatch again."
                } else {
                    "If the verifier is still running, wait for it to return, then call done. If it ended without writing, call next to see its dispatch again."
                };
                let message = if reviewers {
                    "The reviewers have not written all their answers after many checks."
                } else {
                    "The verifier has not written its verdict file after many checks."
                };
                return Err(self.flail(
                    st,
                    repo,
                    open.id,
                    "not-ready",
                    message.into(),
                    next.into(),
                ));
            }
        }
        match outcome {
            // A failed skip preflight leaves mutation open. Return its actual refusal without
            // exhausting ordinary mutation's tries; dispatch releases a fresh pending skip.
            Outcome::Setup { message, next } if skip_preflight => {
                Err(Refusal::new("setup", message, next.clone()).with_owner_fix(next))
            }
            Outcome::Refused(refusal) if skip_preflight => Err(refusal),
            Outcome::NotReady { message, next } if skip_preflight => {
                Err(Refusal::new("not-ready", message, next))
            }
            Outcome::Setup { message, next } => {
                Err(self.setup_refusal(st, repo, open.id, message, next))
            }
            Outcome::Refused(refusal) => {
                if Self::immediate_handover(open.id).is_none()
                    && let Some(next) = Self::child_wait(st, &dir, open.id, &waits, &refusal.next)
                {
                    return Err(Refusal::new(refusal.code, refusal.message, next));
                }
                let refusal = if check_executed {
                    Self::flail_from_check_repeated(
                        self,
                        st,
                        repo,
                        open.id,
                        refusal.code,
                        refusal.message,
                        refusal.next,
                        repeated_checkout,
                    )
                } else {
                    Self::flail(
                        self,
                        st,
                        repo,
                        open.id,
                        refusal.code,
                        refusal.message,
                        refusal.next,
                    )
                };
                Err(refusal)
            }
            Outcome::Continue => {
                // A failed push must not hide the review's next dispatch.
                // ADLC keeps the new state, and the next review result
                // publishes again.
                let publication = if crate::second_opinion_step::review_like(open.id) {
                    publish_run(repo, st, &mut publication_announced, announce).err()
                } else {
                    None
                };
                st.flail.remove(open.id);
                st.rerun_failures.remove(open.id);
                let mut packet = self.packet(st, repo)?;
                if let Some(refusal) = publication {
                    packet["notice"] = json!(format!(
                        "Publication failed: {} {} The next review result publishes again.",
                        refusal.message, refusal.next
                    ));
                }
                Ok(packet)
            }
            Outcome::Waiting { message } => {
                let mut packet = self.packet(st, repo)?;
                if !packet["dispatch"].is_null() {
                    let stale = crate::dispatch_state::stale(&dir, st.open, now_millis()).filter(
                        |flight| {
                            packet["dispatch"]["role"] == flight.role
                                && packet["step"] == flight.step
                        },
                    );
                    let prefix = stale
                        .map_or_else(String::new, |flight| format!("{} ", flight.stale_prefix()));
                    let description = if packet["dispatch"]["title"].is_string() {
                        DISPATCH_DESCRIPTION
                    } else {
                        ""
                    };
                    packet["instruction"] = json!(format!(
                        "{prefix}{message}{description} {WAIT_FOR_DISPATCH}"
                    ));
                }
                Ok(packet)
            }
            Outcome::WaitingRefusal { message, next } => {
                Err(Refusal::new("not-ready", message, next))
            }
            Outcome::RequeueStaticChecks { message, next } => {
                crate::signals::requeue_static_checks(repo, st, &self.table)?;
                Err(Refusal::new("static-checks", message, next))
            }
            Outcome::Ask { questions } => {
                if terminal_review
                    && let Err(refusal) =
                        publish_run(repo, st, &mut publication_announced, announce)
                {
                    return Err(self.flail(
                        st,
                        repo,
                        open.id,
                        refusal.code,
                        refusal.message,
                        refusal.next,
                    ));
                }
                self.apply_questions(st, repo, questions);
                // A new approval request covers the planner's change, so the plan is
                // committed before team review reads it from HEAD.
                if open.id == "plan-approval"
                    && !crate::planning::locked_at_approval(open.id, &dir)
                    && crate::planning::plan_commit_needed(repo, st, &dir, open.id)
                {
                    crate::planning::commit_plan_files(repo, &dir, open.id, st);
                }
                self.refresh_team_review(st, repo, announce)?;
                if may_settle_express && self.settle_express(st, repo)? {
                    return self.done(
                        st,
                        repo,
                        &Map::new(),
                        announce,
                        DoneCall {
                            may_settle_express: false,
                            progress,
                        },
                    );
                }
                let mut packet = self.packet(st, repo)?;
                if let Some(notice) = review_notice {
                    packet["notice"] = json!(notice);
                }
                Ok(packet)
            }
            // Review-like steps still publish terminal facts and include their notice.
            Outcome::Progressed { message, next }
                if !crate::second_opinion_step::review_like(open.id) =>
            {
                st.nudges.remove(open.id);
                Err(Refusal::new("not-ready", message, next))
            }
            Outcome::NotReady { message, next } | Outcome::Progressed { message, next } => {
                // A pending review's notice already says that HEAD moved and
                // how to restore the reviewed tree. Do not say it twice.
                let message = match review_notice {
                    Some(notice) if review_record.review_pending => notice,
                    Some(notice) => format!("{message} {notice}"),
                    None => message,
                };
                if crate::second_opinion_step::review_like(open.id)
                    && let Err(refusal) =
                        publish_run(repo, st, &mut publication_announced, announce)
                {
                    // Keep the review's message after the push failure.
                    return Err(self.flail(
                        st,
                        repo,
                        open.id,
                        refusal.code,
                        format!("{} {message}", refusal.message),
                        refusal.next,
                    ));
                }
                if Self::immediate_handover(open.id).is_none()
                    && let Some(next) = Self::child_wait(st, &dir, open.id, &waits, &next)
                {
                    return Err(Refusal::new("not-ready", message, next));
                }
                let refusal = if check_executed {
                    Self::flail_from_check_repeated(
                        self,
                        st,
                        repo,
                        open.id,
                        "not-ready",
                        message,
                        next,
                        repeated_checkout,
                    )
                } else {
                    Self::flail(self, st, repo, open.id, "not-ready", message, next)
                };
                Err(refusal)
            }
            pass @ (Outcome::Pass
            | Outcome::PullRequestHeld
            | Outcome::PullRequestResolution
            | Outcome::MutationPassed { .. }
            | Outcome::MutationToolError(_)
            | Outcome::FailedOnBase { .. }
            | Outcome::ContinuedFailure { .. }) => {
                let mutation = match &pass {
                    Outcome::MutationPassed { totals } => Some(totals),
                    _ => None,
                };
                let tool_error = match &pass {
                    Outcome::MutationToolError(error) => Some(error),
                    _ => None,
                };
                let continued_failure = match &pass {
                    Outcome::ContinuedFailure { record } => Some(record.as_ref()),
                    _ => None,
                };
                // The check failed only in tests that fail the same way on the run base. The
                // checked step records a passing statement with the record, mutation records
                // `fail`, and the run goes on (contract §6, "Tests that fail the same way on
                // the run base").
                let failed_on_base = matches!(pass, Outcome::FailedOnBase { .. });
                if open.id == "build" {
                    st.build_fix_scope = None;
                    st.build_failure_ms = 0;
                    if let Some(items) = left_items.as_ref()
                        && crate::reopen::round_at(&dir, st.open).is_some()
                    {
                        crate::reopen::set_round_plan_left(&dir, items.clone())?;
                    }
                }
                if open.id == "build"
                    && matches!(pass, Outcome::Pass | Outcome::FailedOnBase { .. })
                {
                    let dir = state::run_dir(&repo.common_dir, &st.run);
                    let commit = adlc_evidence::subject(&repo.top, "HEAD", None)
                        .map(|subject| subject.git_commit)
                        .unwrap_or_default();
                    let entries = adlc_packs::head_failures::repaired_entries(&dir, &commit);
                    if !entries.is_empty() {
                        for entry in entries.into_iter().filter_map(scrubbed_step_tests) {
                            if !st.head_failures.contains(&entry) {
                                st.head_failures.push(entry);
                            }
                        }
                        adlc_packs::head_failures::clear(&dir)
                            .map_err(|error| Refusal::new("state-io", error.message, error.next))?;
                    }
                }
                st.setup_refusals.remove(open.id);
                st.plan_problems.remove(open.id);
                st.tried.remove(open.id);
                st.waits.remove(open.id);
                if crate::second_opinion_step::review_like(open.id) {
                    // The builder returned before review. A step that review
                    // reopens has no builder running until a new one is named.
                    st.builder = None;
                    st.builder_step = None;
                }
                if open.id == "pull-request" {
                    st.flail.remove(open.id);
                    st.rerun_failures.remove(open.id);
                    st.status = RunStatus::Finished;
                    st.pull_request_held = matches!(pass, Outcome::PullRequestHeld);
                    // The pull request the step recorded, for the run record and the dashboard.
                    st.pull_request =
                        state::PullRequestRef::read(&state::run_dir(&repo.common_dir, &st.run));
                    st.waiting_for = WaitingFor::Owner;
                    if st.planning_dirty.as_ref().is_some_and(|dirty| {
                        matches!(dirty.step.as_str(), "test-first" | "mutation")
                    }) {
                        st.planning_dirty = None;
                    }
                    st.open += 1;
                    if matches!(pass, Outcome::PullRequestResolution) {
                        state::save_atomic(&dir, st).map_err(|error| state_io(&dir, &error))?;
                        if crate::resolution_round::start_locked(repo, &st.run, &self.table)? {
                            *st = state::load(&repo.common_dir, &st.run)?;
                        }
                    }
                    let mut reply = self.packet(st, repo)?;
                    if let Some(text) = deferred_learn_notice.take() {
                        let combined = reply["notice"]
                            .as_str()
                            .map_or_else(|| text.clone(), |existing| format!("{existing} {text}"));
                        reply["notice"] = json!(combined);
                    }
                    return Ok(reply);
                }
                let refs_before = adlc_evidence::local_refs(&repo.top, &st.run)
                    .map_err(|error| Refusal::new("evidence", error.message, error.next))?;
                if review_record.review_pending {
                    // A clean but different HEAD cannot use the cached pass.
                    // The notice names how to restore the reviewed snapshot.
                    // The review check refuses a moved tree before it returns
                    // Pass, so this guards other checks of a review-like step.
                    if let Err(refusal) =
                        publish_run(repo, st, &mut publication_announced, announce)
                    {
                        return Err(self.flail(
                            st,
                            repo,
                            open.id,
                            refusal.code,
                            refusal.message,
                            refusal.next,
                        ));
                    }
                    st.flail.remove(open.id);
                    st.rerun_failures.remove(open.id);
                    let mut packet = self.packet(st, repo)?;
                    packet["notice"] = json!(review_notice);
                    return Ok(packet);
                }
                let notice = if terminal_review {
                    review_notice
                } else if self.table.signal_driven()
                    || crate::second_opinion_step::review_like(open.id)
                {
                    // Even fixed review-only tables must use the same writer.
                    // record() refuses a Pass without a terminal review payload.
                    // A planner retraction must land before the statement records the signals.
                    crate::signals::retract_before_record(repo, st, &self.table, open.id)?;
                    // The base run that failed at `base-proof` settles before `build` records.
                    if open.id == "build"
                        && matches!(
                            pass,
                            Outcome::Pass
                                | Outcome::FailedOnBase { .. }
                                | Outcome::ContinuedFailure { .. }
                        )
                    {
                        self.settle_base_note(
                            st,
                            repo,
                            !matches!(pass, Outcome::ContinuedFailure { .. }),
                            clean.as_ref(),
                        )?;
                    }
                    let recorded = timing::phase("statement", || {
                        if failed_on_base {
                            crate::statements::record_failed_on_base(
                                repo,
                                st,
                                open.id,
                                &self.table,
                                clean.as_ref(),
                                self.eval.as_ref(),
                            )
                        } else if let Some(record) = continued_failure {
                            crate::statements::record_continued_failure(
                                repo,
                                st,
                                open.id,
                                &self.table,
                                clean.as_ref(),
                                self.eval.as_ref(),
                                record,
                            )
                        } else if let Some(reason) = incomplete.as_deref() {
                            crate::statements::record_mutation_incomplete(
                                repo,
                                st,
                                &self.table,
                                clean.as_ref(),
                                self.eval.as_ref(),
                                reason,
                            )
                        } else if let Some(error) = tool_error {
                            crate::statements::record_mutation_tool_error(
                                repo,
                                st,
                                &self.table,
                                clean.as_ref(),
                                self.eval.as_ref(),
                                error,
                            )
                        } else {
                            crate::statements::record(
                                repo,
                                st,
                                open.id,
                                &self.table,
                                clean.as_ref(),
                                self.eval.as_ref(),
                                mutation,
                            )
                        }
                    })?;
                    if let Some(related_tests) = recorded.related_tests.or_else(|| {
                        // A later step that ran build's related selection, such as mutation
                        // or a review rerun, names its commands in the run record (§7.2).
                        adlc_packs::steps::take_step_tests(
                            &crate::state::run_dir(&repo.common_dir, &st.run),
                            open.id,
                        )
                        .and_then(scrubbed_step_tests)
                    }) {
                        st.related_tests.insert(st.open, related_tests);
                    }
                    record_tests_outside_change(
                        &crate::state::run_dir(&repo.common_dir, &st.run),
                        st,
                        recorded.flaky_tests,
                        recorded.unrelated_tests,
                    )?;
                    recorded.notice.or_else(|| {
                        mutation.and_then(|totals| totals["notRun"].as_str()).map(|reason| {
                            format!("Mutation did not complete: {reason} The run continues without a mutation pass.")
                        })
                    })
                } else {
                    tool_error
                        .map(|error| {
                            format!(
                                "Mutation did not complete: {} The run continues without a mutation pass.",
                                error.reason
                            )
                        })
                        .or_else(|| {
                            mutation.and_then(|totals| {
                                totals["nothingToMutate"].as_str().map(str::to_owned)
                            })
                        })
                        .or_else(|| {
                            // A fixed table records no statement; the off line still shows.
                            mutation.filter(|totals| totals["off"].is_string()).map(|totals| {
                                format!(
                                    "{} The run continues without a mutation pass.",
                                    adlc_packs::mutation::preview::line(&totals["preview"])
                                )
                            })
                        })
                };
                let is_planning = matches!(open.id, "plan" | "questions" | "plan-approval");
                // adlc-lint-ignore run-data-reference -- The clean check exempts the run's plan files.
                let plan_prefix = is_planning.then(|| format!(".adlc/changes/{}", st.folder()));
                // Label only a refusal caused by ADLC's own run-field write.
                let plan_clean_before = plan_prefix.as_deref().is_some_and(|prefix| {
                    crate::statements::require_clean_under(repo, open.id, prefix, "").is_ok()
                });
                // A lock that signals create while opening the next step does not make this
                // planning done owner-committed.
                let planning_locked =
                    is_planning && crate::planning::locked_at_approval(open.id, &dir);
                let late_practice = timing::phase("signals", || {
                    crate::signals::after_with_eval(
                        repo,
                        st,
                        &self.table,
                        open.id,
                        closing,
                        added,
                        self.eval.as_ref(),
                    )
                })?;
                if is_planning {
                    // A planning `done` makes no commit in a normal run. Team review,
                    // retroactive runs and feedback-round plan revisions keep one plan commit.
                    // A ticket already locked at `plan-approval` is owned by the owner.
                    let locked = planning_locked;
                    let needed = crate::planning::plan_commit_needed(repo, st, &dir, open.id);
                    if !locked && needed {
                        crate::planning::commit_plan_files(repo, &dir, open.id, st);
                    }
                    if locked || needed {
                        // adlc-lint-ignore run-data-reference -- The clean check exempts the run's plan files.
                        let prefix = format!(".adlc/changes/{}", st.folder());
                        let run_id = st.folder().to_string();
                        if let Err(refusal) = crate::statements::require_clean_under_with_ignoring(
                            repo,
                            open.id,
                            &prefix,
                            |paths| {
                                if locked {
                                    crate::planning::locked_commit_next(&run_id, paths)
                                } else {
                                    crate::planning::commit_failed_next()
                                }
                            },
                            &ignore_step_files,
                        ) {
                            if refusal.code == "uncommitted-changes" {
                                if plan_clean_before {
                                    adlc_packs::trace::cause("run-fields-updated");
                                }
                                let marker = state::PlanningDirty {
                                    step: open.id.into(),
                                    message: refusal.message.clone(),
                                };
                                let repeated = st.planning_dirty.as_ref() == Some(&marker);
                                let refusal = if repeated {
                                    self.flail(
                                        st,
                                        repo,
                                        open.id,
                                        refusal.code,
                                        refusal.message,
                                        refusal.next,
                                    )
                                } else {
                                    refusal
                                };
                                st.planning_dirty = Some(marker);
                                return Err(refusal);
                            }
                            return Err(refusal);
                        }
                    }
                    if st
                        .planning_dirty
                        .as_ref()
                        .is_some_and(|dirty| dirty.step == open.id)
                    {
                        st.planning_dirty = None;
                    }
                }
                if open.id == "plan" {
                    let steps = crate::signals::ids(&dir, &self.table)?;
                    if let Some(question) = crate::test_command::question(repo, st, &steps)? {
                        self.apply_questions(st, repo, vec![question]);
                        return self.packet(st, repo);
                    }
                }
                let packet = |st: &RunState| -> Result<Value, Refusal> {
                    let mut packet = self.packet(st, repo)?;
                    if let Some(notice) = &notice {
                        packet["notice"] = json!(notice);
                    }
                    Ok(packet)
                };
                let remaining = crate::signals::ids(&dir, &self.table)?;
                let last = closes_before_tail(&remaining, st.open);
                let refs_after = adlc_evidence::local_refs(&repo.top, &st.run)
                    .map_err(|error| Refusal::new("evidence", error.message, error.next))?;
                let refs_changed = refs_before != refs_after;
                let pending = st.published_refs != refs_after;
                if (!last || st.waiting_for == WaitingFor::Owner)
                    && (crate::statements::checked(open.id)
                        || refs_changed
                        || pending
                        || st.waiting_for == WaitingFor::Owner)
                    && let Err(refusal) =
                        publish_run(repo, st, &mut publication_announced, announce)
                {
                    return Err(self.flail(
                        st,
                        repo,
                        open.id,
                        refusal.code,
                        refusal.message,
                        refusal.next,
                    ));
                }
                st.flail.remove(open.id);
                st.rerun_failures.remove(open.id);
                let mut closed = None;
                let mut learn_notice = None;
                if last {
                    let deferred = st.waiting_for == WaitingFor::Owner
                        && st
                            .questions
                            .iter()
                            .all(|question| question.id == "handover-build")
                        && remaining.get(st.open + 1).map(String::as_str) == Some("pull-request");
                    if st.waiting_for == WaitingFor::Owner && !deferred {
                        return packet(st);
                    }
                    if deferred {
                        st.certificate_deferred = true;
                    } else {
                        let (certified, learned) = self.certify_closing(
                            st,
                            repo,
                            &dir,
                            open.id,
                            &remaining,
                            clean.as_ref(),
                            &mut publication_announced,
                            announce,
                        )?;
                        closed = certified;
                        learn_notice = learned;
                    }
                }
                if st
                    .planning_dirty
                    .as_ref()
                    .is_some_and(|dirty| matches!(dirty.step.as_str(), "test-first" | "mutation"))
                {
                    st.planning_dirty = None;
                }
                if matches!(open.id, "plan" | "questions" | "plan-approval") {
                    crate::signals::prepare_bounded_build(
                        repo,
                        st,
                        &self.table,
                        self.eval.as_ref(),
                    )?;
                }
                st.open += 1;
                if let Some(request) = late_practice {
                    // The plan approval is open again. The planner gets the late practice as the
                    // owner's change request, as after `revise plan` (contract §5, "A late
                    // practice").
                    self.packet(st, repo)?;
                    let covered = crate::planning::covered_plan(&repo.top, &st.run)?;
                    crate::away::record_plan_change(&dir, &covered, st, request)
                        .map_err(|e| state_io(&dir, &e))?;
                }
                if open.id == "mutation" {
                    st.pending_mutation_skip = None;
                }
                // After a move onto a newer base, test-first proved the frozen tests without
                // the build work. Put the work back now (contract 7.1).
                let restored = if open.id == "test-first" {
                    crate::base_move::restore_work(repo, st)
                } else {
                    None
                };
                self.probe(st, repo);
                self.refresh_team_review(st, repo, announce)?;
                if may_settle_express && self.settle_express(st, repo)? {
                    return self.done(
                        st,
                        repo,
                        &Map::new(),
                        announce,
                        DoneCall {
                            may_settle_express: false,
                            progress,
                        },
                    );
                }
                // The premortem check makes no model call, so it runs in the done that opened
                // it: it passes or names its subagent (contract 6, "`premortem`").
                let opens_premortem = st.status == RunStatus::Open
                    && st.waiting_for == WaitingFor::Agent
                    && self
                        .open_step(st, repo)
                        .is_some_and(|step| step.id == "premortem");
                if opens_premortem {
                    return self.done(
                        st,
                        repo,
                        &Map::new(),
                        announce,
                        DoneCall {
                            may_settle_express: false,
                            progress,
                        },
                    );
                }
                let mut reply = packet(st)?;
                if let Some(text) = restored {
                    let notice = match reply["notice"].as_str() {
                        Some(earlier) if !earlier.is_empty() => format!("{earlier} {text}"),
                        _ => text,
                    };
                    reply["notice"] = json!(notice);
                }
                for text in learn_notice.into_iter().chain(deferred_learn_notice.take()) {
                    let notice = match reply["notice"].as_str() {
                        Some(earlier) if !earlier.is_empty() => format!("{earlier} {text}"),
                        _ => text,
                    };
                    reply["notice"] = json!(notice);
                }
                if let Some(closed) = closed {
                    st.close = Some(closed);
                }
                Ok(reply)
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::blocker_text;

    /// The blocker note names the blocker in its chat line. Each row is a report and the line
    /// that the owner reads.
    #[test]
    fn the_blocker_note_names_the_blocker() {
        let rows = [
            (
                "a clause before a colon",
                "```text\nThe run has no change goal to build: the owner answer to D1 repeats the prompt.\n\nWhat I tried: I read the plan.\n```",
                "The agent found a blocker: the run has no change goal to build.",
            ),
            (
                "the first sentence",
                "```text\nThe staging key is missing. I cannot create it.\n```",
                "The agent found a blocker: the staging key is missing.",
            ),
            (
                "a label before the colon",
                "```text\nBlocker: the database is read-only.\n```",
                "The agent found a blocker: the database is read-only.",
            ),
            (
                "a long sentence stays whole",
                "```text\nThe owner must choose which of the three payment providers the new checkout page should call first.\n```",
                "The agent found a blocker: the owner must choose which of the three payment providers the new checkout page should call first.",
            ),
            (
                "a reason after the main clause stays",
                "```text\nThe build checks cannot start because the fix changed an unrelated file.\n```",
                "The agent found a blocker: the build checks cannot start because the fix changed an unrelated file.",
            ),
            (
                "a joining word after a comma stays",
                "```text\nThe staging key is missing, and the build checks cannot start until the owner adds it.\n```",
                "The agent found a blocker: the staging key is missing, and the build checks cannot start until the owner adds it.",
            ),
            (
                "a 50-word sentence fits whole",
                "```text\nThe owner must choose which of the two payment providers the new checkout page should call first when the buyer pays for more than one item and the order has a discount that applies to only one provider and the receipt must name it before the run goes on today.\n```",
                "The agent found a blocker: the owner must choose which of the two payment providers the new checkout page should call first when the buyer pays for more than one item and the order has a discount that applies to only one provider and the receipt must name it before the run goes on today.",
            ),
            (
                "a sentence over 50 words keeps the general line",
                "```text\nThe owner must choose which of the two payment providers the new checkout page should call first when the buyer pays for more than one item and the order has a discount that applies to only one provider and the receipt must name it before the run goes on today still.\n```",
                "The agent reported a blocker it cannot fix alone.",
            ),
            (
                "a name keeps its capitals",
                "```text\nD1 has no answer yet.\n```",
                "The agent found a blocker: D1 has no answer yet.",
            ),
            (
                "code marks are dropped",
                "```text\nThe `deploy` token expired.\n```",
                "The agent found a blocker: the deploy token expired.",
            ),
            (
                "an empty report keeps the general line",
                "```text\n```",
                "The agent reported a blocker it cannot fix alone.",
            ),
            (
                "a line that breaks the note keeps the general line",
                "```text\nThe call adlc::run panicked.\n```",
                "The agent reported a blocker it cannot fix alone.",
            ),
        ];
        for (name, report, line) in rows {
            let text = blocker_text("build", report, "", "", "T-01");
            let chat_line = text.lines().nth(1).unwrap_or_default();
            assert_eq!(chat_line, format!("- {line}"), "{name}: {text}");
            assert!(
                crate::owner_message::validate_rendered(&text).is_empty(),
                "{name}: {text}"
            );
            assert!(
                text.contains(report.trim()),
                "{name}: the details keep the report"
            );
        }
    }
}
