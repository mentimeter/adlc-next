//! The steps of a run: instruction, what may be written, a check, and why.

use crate::refusal::Refusal;
use crate::state::{Answer, Question};
use serde_json::{Value, json};
use std::path::Path;
use std::path::PathBuf;

pub struct DispatchInput {
    pub label: &'static str,
    pub text: String,
    pub file: PathBuf,
}

pub struct Dispatch {
    pub role: String,
    /// The gateway model that the step names for this dispatch, such as the cheap reviewer
    /// model of a review eval trial. `None` lets ADLC resolve the role's model.
    pub model: Option<String>,
    pub effort: Option<String>,
    pub brief: &'static str,
    pub input: Option<DispatchInput>,
}

/// The brief's template, a context line before it, and the lines after it: the commit
/// subject line and the team rules line.
#[derive(Clone, Copy)]
pub(crate) struct BriefText<'a> {
    pub template: &'a str,
    pub context: &'a str,
    /// Never cut: the request makes room for it.
    pub rules: &'a str,
}

impl Dispatch {
    /// Preserve the request's whitespace; a bounded excerpt always names its source.
    pub fn brief_for(&self, run: &str, folder: &str, request: &str, request_file: &Path) -> String {
        self.brief_for_with_ticket_shape(run, folder, request, request_file, "")
    }

    pub fn brief_for_with_ticket_shape(
        &self,
        run: &str,
        folder: &str,
        request: &str,
        request_file: &Path,
        ticket_shape: &str,
    ) -> String {
        let text = BriefText {
            template: self.brief,
            context: "",
            rules: "",
        };
        self.brief_with_context(run, folder, request, request_file, ticket_shape, text)
    }

    pub(crate) fn brief_with_context(
        &self,
        run: &str,
        folder: &str,
        request: &str,
        request_file: &Path,
        ticket_shape: &str,
        text: BriefText,
    ) -> String {
        let BriefText {
            template,
            context,
            rules,
        } = text;
        let (label, request, request_file) = self
            .input
            .as_ref()
            .map_or(("request", request, request_file), |input| {
                (input.label, input.text.as_str(), input.file.as_path())
            });
        let path = crate::path_text::run_path(request_file);
        let path = path.to_string_lossy();
        let premortem = request_file.with_file_name(crate::premortem_step::ITEMS_FILE);
        let quality_repairs = request_file.with_file_name(crate::retroactive::repairs::BRIEF_FILE);
        let template = fill(template, run, folder)
            .replace("{requestFile}", &path)
            .replace(
                "{premortemFile}",
                &crate::path_text::run_path(&premortem).to_string_lossy(),
            )
            .replace(
                "{qualityRepairsFile}",
                &crate::path_text::run_path(&quality_repairs).to_string_lossy(),
            );
        // Insert the shape last: signal reasons are data, not placeholders.
        let render = |request: &str| {
            let brief = template
                .split("{ticketShape}")
                .map(|part| part.replace("{request}", request))
                .collect::<Vec<_>>()
                .join(ticket_shape);
            if rules.is_empty() {
                format!("{context}{brief}")
            } else {
                format!("{context}{}\n{rules}", brief.trim_end())
            }
        };
        let full = render(request);
        let limit = MAX_BRIEF_WORDS;
        if word_count(&full) <= limit || !template.contains("{request}") {
            return full;
        }
        let marker = |count| format!("({label} cut at {count} words; full text in `{path}`)");
        let reserved = word_count(&render("")) + word_count(&marker(0));
        let (request, count) = word_prefix(request, limit.saturating_sub(reserved));
        render(&format!("{request}\n{}", marker(count)))
    }
}

/// The brief line that names the team rules file of the run base (contract 11.2).
pub(crate) fn team_rules_line(path: &Path) -> String {
    format!(
        "Team rules (run base): `{}`.",
        crate::path_text::run_path(path).display()
    )
}

/// The brief placeholder for the plan text limits that the spec checks enforce.
pub(crate) const TEXT_LIMITS: &str = "{textLimits}";

/// The most words an instruction may have (contract 6).
pub const MAX_INSTRUCTION_WORDS: usize = MAX_BRIEF_WORDS + 7;
/// The most words a dispatch brief may have. The instruction limit adds seven words for
/// the harness mapping's role prompt.
pub(crate) const MAX_BRIEF_WORDS: usize = 450;

/// What a check may look at: the working tree and the run.
pub struct CheckCtx<'a> {
    pub eval: Option<&'a crate::eval::EvalMode>,
    pub top: &'a Path,
    pub run: &'a str,
    /// The name of the run's folder under `.adlc/changes/` (contract §2, "Run folders").
    pub folder: &'a str,
    pub state_dir: &'a Path,
    pub answers: &'a [Answer],
    /// Commands and freeze writes are permitted only on an explicit `done`.
    pub on_done: bool,
}

/// The result of a check.
#[derive(Debug, Clone, PartialEq)]
pub enum Outcome {
    Refused(crate::refusal::Refusal),
    Pass,
    /// The pull request step passed without publication because the run is held.
    PullRequestHeld,
    /// The pull request passed and stays a draft until an edited base-sync conflict
    /// resolution takes a resolution round.
    PullRequestResolution,
    MutationPassed {
        totals: serde_json::Value,
    },
    /// Mutation did not complete because a confirmed ADLC tool error stopped it.
    MutationToolError(adlc_evidence::MutationToolError),
    /// `build` or `static-checks` failed, or mutation's baseline failed, only in tests that
    /// fail the same way on the run base. ADLC records a passing statement for the
    /// checked step, a failing statement for mutation, and the run goes on (contract §6,
    /// "Tests that fail the same way on the run base").
    FailedOnBase {
        message: String,
        next: String,
    },
    /// Mutation could not complete its baseline on a tree whose `build` failed and continued
    /// after the owner chose `continue`. ADLC records a `fail` statement with
    /// `build-failure-continued` evidence and goes on (contract §6, "Build failure: fix or
    /// continue").
    ContinuedFailure {
        record: Box<adlc_evidence::ContinuedFailure>,
    },
    Continue,
    /// A dispatched role has not written its output yet. Adds no try.
    Waiting {
        message: String,
    },
    /// Refuse while a dispatched role's output is stale. Adds no try.
    WaitingRefusal {
        message: String,
        next: String,
    },
    Ask {
        questions: Vec<Question>,
    },
    /// The measurement of a practice that measures at `static-checks` fails when the closing
    /// `measure` step measures the final tree. ADLC queues `static-checks` again for the
    /// builder and asks nobody (contract §11.2, "The `measure` step").
    RequeueStaticChecks {
        message: String,
        next: String,
    },
    NotReady {
        message: String,
        next: String,
    },
    /// A dependency or program is unavailable. Adds no try.
    Setup {
        message: String,
        next: String,
    },
    Progressed {
        message: String,
        next: String,
    },
}

/// One step. A check may run commands only when `CheckCtx::on_done` is true.
pub struct Step {
    pub id: &'static str,
    /// May hold `{run}` (run id) and `{folder}` (run folder name).
    pub instruction: &'static str,
    /// Globs; may hold `{run}` and `{folder}`.
    pub may_write: &'static [&'static str],
    pub why: &'static str,
    pub check: fn(&CheckCtx) -> Outcome,
    pub dispatch: Option<fn(&CheckCtx) -> Option<Dispatch>>,
}

/// An ordered, validated list of steps.
pub struct StepTable {
    steps: Vec<Step>,
    name: &'static str,
}

impl Step {
    /// The globs the agent may write, with `{run}` and `{folder}` filled in. At
    /// `pull-request`, while a base-sync conflict is open, only its conflicting files.
    pub fn may_write_for(&self, run: &str, folder: &str, run_dir: Option<&Path>) -> Vec<String> {
        if self.id == "pull-request"
            && let Some(files) =
                run_dir.and_then(crate::pull_request_step::base_sync_conflict_files)
        {
            return files;
        }
        self.may_write
            .iter()
            .map(|g| fill(g, run, folder))
            .collect()
    }

    /// The instruction, with `{run}` and `{folder}` filled in.
    pub fn instruction_for(&self, run: &str, folder: &str) -> String {
        fill(self.instruction, run, folder)
    }
}

/// The globs that `test-first`, `base-proof` or `mutation` may write: the step's globs, the
/// base config's test data globs (contract §6, "Test data files"), and at `test-first` and
/// `base-proof` each file that holds an inline test module, which may change inside that module.
pub fn test_step_may_write(
    step: &Step,
    top: &std::path::Path,
    run_dir: &std::path::Path,
    run: &str,
    folder: &str,
) -> Vec<String> {
    let mut paths = step.may_write_for(run, folder, Some(run_dir));
    paths.extend(adlc_packs::steps::test_data_globs(top, run_dir));
    if matches!(step.id, "test-first" | "base-proof") {
        paths.extend(adlc_packs::steps::test_module_files(top));
    }
    paths
}

/// Replaces `{run}` in `template` with the run's id, and `{folder}` with the name of its
/// folder under `.adlc/changes/` (contract §2, "Run folders").
pub fn fill(template: &str, run: &str, folder: &str) -> String {
    let mut filled = template.replace("{folder}", folder).replace("{run}", run);
    if filled.contains(TEXT_LIMITS) {
        filled = filled.replace(TEXT_LIMITS, &adlc_ticket::spec::text_limits());
    }
    if filled.contains("{testFiles}") {
        filled.replace("{testFiles}", &crate::planning::test_file_globs())
    } else {
        filled
    }
}

impl StepTable {
    /// Refuses an empty table, a repeated id, or an instruction over
    /// [`MAX_INSTRUCTION_WORDS`] words.
    pub fn new(steps: Vec<Step>) -> Result<StepTable, String> {
        if steps.is_empty() {
            return Err("A step table needs at least one step. Add a step.".into());
        }
        for (i, step) in steps.iter().enumerate() {
            let words = word_count(step.instruction);
            if words > MAX_INSTRUCTION_WORDS {
                return Err(format!(
                    "Step {} has an instruction of {words} words; the limit is {MAX_INSTRUCTION_WORDS}. Shorten it.",
                    step.id
                ));
            }
            if steps[..i].iter().any(|earlier| earlier.id == step.id) {
                return Err(format!(
                    "Step id {} is used twice. Give each step its own id.",
                    step.id
                ));
            }
        }
        Ok(StepTable {
            steps,
            name: "custom",
        })
    }

    fn named(mut self, name: &'static str) -> Self {
        self.name = name;
        self
    }

    fn binding(&self) -> Value {
        let binds: serde_json::Map<String, Value> = self
            .steps
            .iter()
            .filter_map(|step| binds(step.id).map(|text| (step.id.to_owned(), json!(text))))
            .collect();
        json!({"name": self.name, "steps": self.ids(), "binds": binds})
    }

    /// The binding that binaries wrote before steps declared what they bind.
    fn legacy_binding(&self) -> Value {
        json!({"name": self.name, "steps": self.ids()})
    }

    /// Keep the table alongside the state, without changing the state format.
    /// The binary that binds the table is recorded beside it.
    pub fn bind(&self, run_dir: &Path) -> std::io::Result<()> {
        std::fs::write(
            run_dir.join("step-table.json"),
            format!("{}\n", self.binding()),
        )?;
        record_binary(run_dir)
    }

    pub fn check_binding(&self, run_dir: &Path) -> Result<(), Refusal> {
        self.check_binding_in(run_dir, crate::kept_build::running_folder().as_deref())
    }

    /// [`check_binding`](Self::check_binding) with the folder of kept copies given, so a test
    /// points it at a folder of its own. `None` means no folder is known.
    pub fn check_binding_in(&self, run_dir: &Path, kept: Option<&Path>) -> Result<(), Refusal> {
        // An older core must not move a newer core's run to its own table (§13).
        if let Some(state) = crate::writer::saved_state(&run_dir.join("state.json")) {
            let run = run_dir
                .file_name()
                .map(|name| name.to_string_lossy())
                .unwrap_or_default();
            crate::writer::check(&state, &run, &crate::writer::Writer::current())?;
        }
        let unreadable = |error: String| {
            Refusal::new(
                "state-unreadable",
                format!("Cannot read the run's step-table.json: {error}."),
                "Restore step-table.json in the run folder, then repeat the request.",
            )
        };
        let saved: Value = match std::fs::read_to_string(run_dir.join("step-table.json")) {
            Ok(text) => serde_json::from_str(&text).map_err(|e| unreadable(e.to_string()))?,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                return Err(Refusal::new(
                    "table-unknown",
                    "This run has no recorded step table. It may have been started by an older binary.",
                    format!(
                        "If the run state is readable and open, ask the owner to stop it with `confirm` kind `stop` first. Then ask with `confirm` kind `archive` for the run folder `{}`, and call start <request> for a new run. Do not guess its step table.",
                        crate::path_text::run_path(run_dir).display()
                    ),
                ));
            }
            Err(e) => return Err(unreadable(e.to_string())),
        };
        if saved == self.binding() || saved == self.legacy_binding() {
            return Ok(());
        }
        let changed = match self.carry_forward(run_dir, &saved) {
            Carry::Carried => return self.rebind(run_dir, &saved),
            Carry::Changed { steps, back } => {
                if let Some(back) = back
                    && let Some(result) = self.go_back(run_dir, &saved, back)
                {
                    return result;
                }
                steps
            }
            Carry::Unproven => Vec::new(),
        };
        let name = saved["name"].as_str();
        let next = match name {
            Some(name) if !cfg!(feature = "fixture-tables") && is_fixture_table(name) => {
                fixture_table_next(name, run_dir)
            }
            Some(name) if name == "builtin" || is_fixture_table(name) => format!(
                "Set ADLC_NEXT_STEP_TABLE to `{name}` (or unset it for builtin) and use the binary with the run's original steps, then repeat the request."
            ),
            _ => format!(
                "{} Do not guess its step table.",
                crate::signals::restart_next(run_dir)
            ),
        };
        let message = match name {
            Some(name) if name == self.name && !changed.is_empty() => format!(
                "This run's `{name}` step table differs from the `{name}` step table of this binary. These steps up to the open step changed: {}.",
                changed
                    .iter()
                    .map(|id| format!("`{id}`"))
                    .collect::<Vec<_>>()
                    .join(", ")
            ),
            Some(name) if name == self.name => format!(
                "This run's `{name}` step table differs from the `{name}` step table of this binary."
            ),
            Some(name) => format!(
                "This run uses the `{name}` step table, not `{}`.",
                self.name
            ),
            None => "This run's step-table.json names no known step table.".into(),
        };
        let next = format!("{next} {}", binaries_text_in(run_dir, kept));
        Err(Refusal::new("table-mismatch", message, next).agent_cannot_fix())
    }

    /// What this table would do with the open run in `run_dir`, without a change to it
    /// (contract §7.1, "Update ADLC: `adlc-next update`"). `adlc-next update` asks the new
    /// build for this before it replaces the old one, so it can warn about each open run.
    pub fn preview(&self, run_dir: &Path) -> Preview {
        let saved: Option<Value> = std::fs::read(run_dir.join("step-table.json"))
            .ok()
            .and_then(|bytes| serde_json::from_slice(&bytes).ok());
        let Some(saved) = saved else {
            return Preview::Refuse;
        };
        if saved == self.binding() || saved == self.legacy_binding() {
            return Preview::Same;
        }
        match self.carry_forward(run_dir, &saved) {
            Carry::Carried => Preview::Carry,
            Carry::Changed {
                back: Some(back), ..
            } => {
                let run = run_dir.file_name().and_then(|name| name.to_str());
                let st = run.and_then(|run| crate::state::load_from_dir(run_dir, run).ok());
                match st
                    .filter(|st| st.status == crate::state::RunStatus::Open)
                    .and_then(|st| self.plan_back(run_dir, &saved, back, &st))
                {
                    Some(plan) => Preview::Back(plan.step),
                    None => Preview::Refuse,
                }
            }
            Carry::Changed { back: None, .. } | Carry::Unproven => Preview::Refuse,
        }
    }

    /// Decides whether a run bound to `saved` may move to this table (contract 13).
    /// Anything ADLC cannot read or prove is `Unproven`.
    fn carry_forward(&self, run_dir: &Path, saved: &Value) -> Carry {
        let Some(saved) = saved.as_object() else {
            return Carry::Unproven;
        };
        if saved.len() != 3 || saved.get("name").and_then(Value::as_str) != Some(self.name) {
            return Carry::Unproven;
        }
        let Some(old) = saved.get("steps").and_then(Value::as_array) else {
            return Carry::Unproven;
        };
        let Some(old) = old
            .iter()
            .map(|id| id.as_str().map(str::to_owned))
            .collect::<Option<Vec<String>>>()
        else {
            return Carry::Unproven;
        };
        let Some(old_binds) = saved.get("binds").and_then(Value::as_object) else {
            return Carry::Unproven;
        };
        if old_binds.len() != old.len()
            || old_binds
                .iter()
                .any(|(id, text)| !old.contains(id) || !text.is_string())
        {
            return Carry::Unproven;
        }
        let Some(open) = read_open(run_dir) else {
            return Carry::Unproven;
        };
        let run_ids = match crate::signals::load(run_dir) {
            Ok(Some(signals)) => signals.derived.steps,
            Ok(None) if !self.signal_driven() => old.clone(),
            _ => return Carry::Unproven,
        };
        let Some(passed) = run_ids.get(..open) else {
            return Carry::Unproven;
        };
        // The run reaches its open step and every passed step.
        let mut reach = None;
        for id in passed.iter().chain(run_ids.get(open)) {
            let Some(at) = old.iter().position(|old_id| old_id == id) else {
                return Carry::Unproven;
            };
            reach = reach.max(Some(at));
        }
        let Some(reach) = reach else {
            return Carry::Unproven;
        };
        let new = self.ids();
        let mut changed: Vec<String> = Vec::new();
        let mut note = |id: &str| {
            if !changed.iter().any(|seen| seen == id) {
                changed.push(id.to_owned());
            }
        };
        if self.signal_driven() {
            // A run repeats steps and can go back to an earlier one, so compare tables, not the
            // run's sequence: the steps that the run used keep their order relative to each other.
            let mut used: Vec<&str> = Vec::new();
            for id in passed.iter().chain(run_ids.get(open)) {
                if !used.contains(&id.as_str()) {
                    used.push(id);
                }
            }
            used.sort_by_key(|id| old.iter().position(|old_id| old_id == id));
            let mut previous = None;
            for id in used {
                match self.index_of(id) {
                    Some(at) => {
                        if previous.is_some_and(|before| at <= before) {
                            note(id);
                        }
                        previous = Some(at);
                    }
                    None => note(id),
                }
            }
        } else {
            for (at, id) in old[..=reach].iter().enumerate() {
                if new.get(at) != Some(&id.as_str()) {
                    note(id);
                    if let Some(other) = new.get(at) {
                        note(other);
                    }
                }
            }
        }
        for id in passed {
            let kept = old_binds.get(id).and_then(Value::as_str);
            if self.index_of(id).is_none() || kept.is_none() || kept != binds(id) {
                note(id);
            }
        }
        if changed.is_empty() {
            return Carry::Carried;
        }
        // The run can go back only when every step that it used is in this table. It goes back
        // to the first changed step in run order. For other tables the steps before it are the
        // first steps of this table, so the step at its place opens.
        let used = &run_ids[..run_ids.len().min(open + 1)];
        let back = used
            .iter()
            .all(|id| self.index_of(id).is_some())
            .then(|| used.iter().position(|id| changed.contains(id)))
            .flatten()
            .filter(|&back| self.signal_driven() || back < new.len());
        Carry::Changed {
            steps: changed,
            back,
        }
    }

    /// Takes an open run back to the step at `back` in run order, then binds it to this table
    /// (contract 13, "Going back to a changed step"). `None` when the run cannot go back: the
    /// caller refuses as before. Otherwise the result is the reply for the request: the
    /// `step-table-went-back` refusal after the move, or the reason the move did not happen.
    ///
    /// The move changes `state.json`, so it holds the run lock. It never waits for the lock: a
    /// caller that holds it without lending it gets `run-busy`, and nothing changes.
    fn go_back(&self, run_dir: &Path, saved: &Value, back: usize) -> Option<Result<(), Refusal>> {
        let run = run_dir.file_name()?.to_str()?;
        let status = crate::state::load_from_dir(run_dir, run).ok()?.status;
        if status != crate::state::RunStatus::Open {
            return None;
        }
        let run_lock = match crate::state::try_lock_unless_held(run_dir) {
            Ok(Some(lock)) => lock,
            Ok(None) => {
                return Some(Err(Refusal::new(
                    "run-busy",
                    format!(
                        "This binary changed a step that run {run} uses. Another operation holds the run, so ADLC did not take the run back to that step."
                    ),
                    "Repeat the request when the other operation finishes.",
                )));
            }
            Err(refusal) => return Some(Err(refusal)),
        };
        let lock = run_dir.join("step-table.lock");
        let guard = match crate::file_lock::exclusive(&lock) {
            Ok(guard) => guard,
            Err(error) => return Some(Err(lock_refusal(&lock, &error))),
        };
        // Under both locks, check the binding and the run again.
        let current = std::fs::read(run_dir.join("step-table.json"))
            .ok()
            .and_then(|bytes| serde_json::from_slice::<Value>(&bytes).ok());
        let mut st = crate::state::load_from_dir(run_dir, run).ok();
        let again = match self.carry_forward(run_dir, saved) {
            Carry::Changed {
                back: Some(again), ..
            } => Some(again),
            _ => None,
        };
        if current.as_ref() != Some(saved)
            || again != Some(back)
            || st
                .as_ref()
                .is_none_or(|st| st.status != crate::state::RunStatus::Open)
        {
            drop(guard);
            drop(run_lock);
            return Some(self.check_binding(run_dir));
        }
        let st = st.as_mut()?;
        let open = st.open;
        let Back {
            run_ids,
            reopened,
            schedule,
            after,
            step,
        } = self.plan_back(run_dir, saved, back, st)?;
        let event = json!({
            "ts": crate::engine::now_millis(),
            "event": "step-table-went-back",
            "from": saved,
            "to": self.binding(),
            "step": step,
        });
        let saved_move = (|| -> Result<(), String> {
            crate::state::append_log(run_dir, &event).map_err(|e| e.to_string())?;
            let mut again: Vec<String> = run_ids[back..].to_vec();
            again.extend_from_slice(&after[reopened..]);
            if let Some(schedule) = schedule {
                crate::signals::replace_schedule(run_dir, st, schedule)
                    .map_err(|refusal| refusal.message)?;
            }
            crate::dispatch_state::clear_at_open(run_dir, open).map_err(|e| e.to_string())?;
            reopen_at(st, reopened, &again);
            crate::state::save_atomic(run_dir, st).map_err(|e| e.to_string())?;
            crate::state::save_json_atomic(run_dir, "step-table.json", &self.binding())
                .map_err(|e| e.to_string())
        })();
        drop(guard);
        drop(run_lock);
        Some(match saved_move {
            // The record only names a binary in refusals, so a failed write does not fail the move.
            Ok(()) => {
                let _ = record_binary(run_dir);
                Err(went_back(run, &step))
            }
            Err(error) => Err(Refusal::new(
                "table-mismatch",
                format!(
                    "This run can go back to step `{step}` of the `{}` step table of this binary, but ADLC could not save the move: {error}.",
                    self.name
                ),
                "Make the run folder and its log.jsonl writable, then repeat the request.",
            )),
        })
    }

    /// How the open run `st` goes back to the step at `back` in run order, or `None` when it
    /// cannot (contract 13, "Going back to a changed step"). It reads and writes nothing else.
    fn plan_back(
        &self,
        run_dir: &Path,
        saved: &Value,
        back: usize,
        st: &crate::state::RunState,
    ) -> Option<Back> {
        let open = st.open;
        // Without `signals.json`, the run's steps are its step table: the saved one now, and
        // this table after the move.
        let (run_ids, signals) = match crate::signals::load(run_dir) {
            Ok(Some(signals)) => (signals.derived.steps, true),
            _ => (
                saved["steps"]
                    .as_array()?
                    .iter()
                    .map(|id| id.as_str().map(str::to_owned))
                    .collect::<Option<Vec<String>>>()?,
                false,
            ),
        };
        let used = &run_ids[back..run_ids.len().min(open + 1)];
        // A signed plan approval is the owner's authority: ADLC never opens it again here.
        if used.iter().any(|id| id == "plan-approval") {
            return None;
        }
        let (reopened, schedule) = if self.signal_driven() {
            // Only a schedule that ADLC saved moves; the digest in state.json proves it.
            let bytes = std::fs::read(run_dir.join("signals.json")).ok()?;
            if !crate::signals::digest_saved(&bytes, st) {
                return None;
            }
            // The run's schedule keeps its history. The changed step and each later step that
            // the run holds are queued again at the open place, in table order.
            let mut queued: Vec<String> = Vec::new();
            for id in &run_ids[back..] {
                if !queued.contains(id) {
                    queued.push(id.clone());
                }
            }
            queued.sort_by_key(|id| self.index_of(id));
            let mut schedule = run_ids[..open].to_vec();
            schedule.extend(queued);
            let valid = schedule.iter().enumerate().all(|(i, id)| {
                self.index_of(id).is_some()
                    && (!schedule[..i].contains(id) || adlc_signals::steps::may_recur(id))
            });
            if !valid {
                return None;
            }
            (open, Some(schedule))
        } else {
            (back, None)
        };
        let after: Vec<String> = match &schedule {
            Some(schedule) => schedule.clone(),
            None if signals => run_ids.clone(),
            None => self.ids().iter().map(|id| (*id).to_owned()).collect(),
        };
        let step = after.get(reopened)?.clone();
        if step == "plan-approval" {
            return None;
        }
        Some(Back {
            run_ids,
            reopened,
            schedule,
            after,
            step,
        })
    }

    /// Log the move, then bind the run to this table.
    ///
    /// Callers may or may not hold the run lock, so the move takes its own
    /// lock and reads the binding again under it. When another process moved
    /// the run first, this one checks the new binding instead of logging a
    /// second move.
    fn rebind(&self, run_dir: &Path, saved: &Value) -> Result<(), Refusal> {
        let lock = run_dir.join("step-table.lock");
        let guard =
            crate::file_lock::exclusive(&lock).map_err(|error| lock_refusal(&lock, &error))?;
        let current = std::fs::read(run_dir.join("step-table.json"))
            .ok()
            .and_then(|bytes| serde_json::from_slice::<Value>(&bytes).ok());
        if current.as_ref() != Some(saved) {
            drop(guard);
            return self.check_binding(run_dir);
        }
        let event = json!({
            "ts": crate::engine::now_millis(),
            "event": "step-table-carried",
            "from": saved,
            "to": self.binding(),
        });
        crate::state::append_log(run_dir, &event)
            .and_then(|()| crate::state::save_json_atomic(run_dir, "step-table.json", &self.binding()))
            // The record only names a binary in refusals, so a failed write does not fail the move.
            .map(|()| {
                let _ = record_binary(run_dir);
            })
            .map_err(|error| {
                Refusal::new(
                    "table-mismatch",
                    format!(
                        "This run can move to the `{}` step table of this binary, but ADLC could not save the move: {error}.",
                        self.name
                    ),
                    "Make the run folder and its log.jsonl writable, then repeat the request.",
                )
            })
    }

    pub fn steps(&self) -> &[Step] {
        &self.steps
    }

    pub fn signal_driven(&self) -> bool {
        matches!(self.name, "builtin" | "signals-fixture")
    }

    pub fn index_of(&self, id: &str) -> Option<usize> {
        self.steps.iter().position(|s| s.id == id)
    }

    /// The ids of all steps, for messages.
    pub fn ids(&self) -> Vec<&'static str> {
        self.steps.iter().map(|s| s.id).collect()
    }
}

/// The code of the reply after ADLC took a run back to a changed step. Callers that
/// hold the run's state load it again.
pub(crate) const WENT_BACK: &str = "step-table-went-back";

fn went_back(run: &str, step: &str) -> Refusal {
    Refusal::new(
        WENT_BACK,
        format!(
            "This binary changed a step that run {run} uses. The run went back to step `{step}`. Its commits stay, and the checks of `{step}` and of each later step run again."
        ),
        "Call adlc_next with action next for the open step.",
    )
}

fn lock_refusal(lock: &Path, error: &std::io::Error) -> Refusal {
    Refusal::new(
        "state-io",
        format!("Cannot lock {}: {error}.", lock.display()),
        "Make the run folder writable and remove anything at that path that is not a regular file, then repeat the request.",
    )
}

/// Opens the step at `open` again, and clears the records of the steps in `again`, which run
/// again: their tries, waits, nudges, rounds and plan problems. Open questions and the last
/// counted refusal belong to the step that was open, so they go too. Answers stay.
fn reopen_at(st: &mut crate::state::RunState, open: usize, again: &[String]) {
    st.open = open;
    st.waiting_for = crate::state::WaitingFor::Agent;
    st.questions.clear();
    st.shown_questions.clear();
    st.counted_refusal = None;
    st.retried = None;
    st.pending_mutation_skip = None;
    for id in again {
        st.flail.remove(id);
        st.rerun_failures.remove(id);
        st.setup_refusals.remove(id);
        st.waits.remove(id);
        st.nudges.remove(id);
        st.plan_problems.remove(id);
        st.tried.remove(id);
        st.auto_retried.remove(id);
        let prefix = format!("{id}:");
        st.rounds.retain(|key, _| !key.starts_with(&prefix));
    }
    st.related_tests.retain(|&at, _| at < open);
}

/// What a binary's step table would do with an open run, as [`StepTable::preview`] says.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Preview {
    /// The run has this table already.
    Same,
    /// The run moves to this table and keeps every passed step.
    Carry,
    /// The run goes back to this step, and its checks run again.
    Back(String),
    /// This table refuses the run with `table-mismatch` or another refusal.
    Refuse,
}

/// How a run goes back to a changed step, as [`StepTable::plan_back`] works it out.
struct Back {
    /// The run's step ids before the move.
    run_ids: Vec<String>,
    /// The open place after the move.
    reopened: usize,
    /// The new schedule of a signal-driven run.
    schedule: Option<Vec<String>>,
    /// The run's step ids after the move.
    after: Vec<String>,
    /// The step that opens again.
    step: String,
}

/// The result of comparing a run's saved step table with this binary's.
enum Carry {
    /// Every step up to the open step is the same, with the same meaning.
    Carried,
    /// These steps up to the open step changed. `back` is the place in run order of the first
    /// of them, when the run can go back to it.
    Changed {
        steps: Vec<String>,
        back: Option<usize>,
    },
    /// ADLC cannot prove that the passed steps keep their meaning.
    Unproven,
}

/// The file in the run folder that names the binary that bound the step table.
const BINARY_FILE: &str = "binary.json";

/// Records this binary's path, build and SHA-256 as the binary that bound the run's step table.
/// The hash ties a kept copy of this build to the run (contract §13, "The kept build"). A binary
/// that cannot read its own bytes records no hash, and the run then cannot fall back.
fn record_binary(run_dir: &Path) -> std::io::Result<()> {
    let mut record = json!({"build": adlc_packs::binary_version()});
    if let Some(path) = this_binary() {
        record["path"] = json!(path);
    }
    if let Some(sha256) = crate::kept_build::running_sha256() {
        record["sha256"] = json!(sha256);
    }
    crate::state::save_json_atomic(run_dir, BINARY_FILE, &record)
}

fn this_binary() -> Option<String> {
    crate::doctor::running_binary()
        .ok()?
        .to_str()
        .map(str::to_owned)
}

/// The run's `binary.json`. Only a small regular file is read: the check never blocks on a pipe
/// or follows a link.
fn read_record(run_dir: &Path) -> Option<Value> {
    let file = run_dir.join(BINARY_FILE);
    std::fs::symlink_metadata(&file)
        .ok()
        .filter(|meta| meta.file_type().is_file() && meta.len() <= 64 * 1024)
        .and_then(|_| std::fs::read(&file).ok())
        .and_then(|bytes| serde_json::from_slice(&bytes).ok())
}

/// The SHA-256 that the run's `binary.json` records for the build that bound its step table, when
/// it is 64 lowercase hex digits.
pub(crate) fn recorded_sha256(run_dir: &Path) -> Option<String> {
    read_record(run_dir)?
        .get("sha256")?
        .as_str()
        .filter(|sha256| crate::kept_build::is_sha256(sha256))
        .map(str::to_owned)
}

/// The build identity that the run's `binary.json` records for the build that bound its step
/// table, when it is plain text.
pub(crate) fn recorded_build(run_dir: &Path) -> Option<String> {
    read_record(run_dir)?
        .get("build")?
        .as_str()
        .filter(|build| plain_build(build))
        .map(str::to_owned)
}

/// The name of the fixture step table that the run's `step-table.json` names. It is `None` for
/// `builtin`, for a name that is not a known fixture table and for a file that cannot be read.
/// Only test builds run a fixture table; a forward to a kept build sets it for the copy.
pub(crate) fn saved_fixture_table(run_dir: &Path) -> Option<String> {
    let bytes = std::fs::read(run_dir.join("step-table.json")).ok()?;
    let saved: Value = serde_json::from_slice(&bytes).ok()?;
    saved
        .get("name")?
        .as_str()
        .filter(|name| is_fixture_table(name))
        .map(str::to_owned)
}

/// Names the binary that bound the run's step table and this binary, so the reader knows
/// which binary has the run's original steps. The record is saved run data: a field that is
/// not a plain absolute path or build identity counts as not recorded.
/// A kept copy of the run's build is named too, when ADLC knows one and the run was bound by another
/// build than this one. `kept` is the folder of kept copies, or `None` when no folder is known.
fn binaries_text_in(run_dir: &Path, kept: Option<&Path>) -> String {
    let this = describe(Some(adlc_packs::binary_version().to_owned()), this_binary());
    let record = read_record(run_dir);
    let field = |name: &str| {
        record
            .as_ref()
            .and_then(|record| record.get(name))
            .and_then(Value::as_str)
            .map(str::to_owned)
    };
    let build = field("build").filter(|build| plain_build(build));
    let path = field("path").filter(|path| plain_path(path));
    // A run that this binary bound has no other build to fall back to, so the text names no kept copy.
    let same_build = build.as_deref() == Some(adlc_packs::binary_version())
        || recorded_sha256(run_dir)
            .is_some_and(|sha256| Some(sha256.as_str()) == crate::kept_build::running_sha256());
    let run = if build.is_none() && path.is_none() {
        "This run does not record the binary that bound its step table.".to_owned()
    } else {
        format!(
            "The run's step table was bound by {}.",
            describe(build, path)
        )
    };
    let kept = if same_build {
        String::new()
    } else {
        kept_text(run_dir, kept)
    };
    format!("{run} This binary is {this}.{kept}")
}

/// What ADLC knows about a kept copy of the run's build, for the next action of `table-mismatch`.
/// A run that records no hash, and an eval process, get no sentence.
fn kept_text(run_dir: &Path, kept: Option<&Path>) -> String {
    use crate::kept_build::{KEPT_DAYS, KEPT_MAX, Unusable};
    if crate::eval::process_env().is_some() {
        return String::new();
    }
    let Some(folder) = kept else {
        return String::new();
    };
    match crate::kept_build::usable(folder, run_dir) {
        Ok(kept) => format!(
            " ADLC kept that build at `{}`, and its hash matches the run's record. The owner can finish the run with that file, or stop the run and start a new one.",
            kept.path.display()
        ),
        Err(Unusable::NotRecorded) => String::new(),
        Err(Unusable::Missing) => format!(
            " ADLC no longer keeps that build: it keeps at most {KEPT_MAX} builds for {KEPT_DAYS} days, and only while an open run uses them. Stop the run and start a new one, or install that build again and repeat the request."
        ),
        Err(Unusable::HashDiffers) => " The file that ADLC kept for that build does not match the run's record, so ADLC does not run it. Stop the run and start a new one.".to_owned(),
        Err(Unusable::NotPrivate) => " The folder or the file that ADLC kept for that build is a link, belongs to another user or can be written by others, so ADLC does not run it. Stop the run and start a new one.".to_owned(),
    }
}

fn describe(build: Option<String>, path: Option<String>) -> String {
    let build = build.map_or_else(
        || "adlc-next of an unknown version".to_owned(),
        |build| format!("adlc-next {build}"),
    );
    match path {
        Some(path) => format!("{build} at `{path}`"),
        None => format!("{build} at an unknown path"),
    }
}

pub(crate) fn plain_build(build: &str) -> bool {
    !build.is_empty()
        && build.len() <= 200
        && build
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || b".-+_".contains(&byte))
}

fn plain_path(path: &str) -> bool {
    // A path that the binary of another system recorded still names that binary.
    (Path::new(path).is_absolute() || path.starts_with('/'))
        && path.len() <= 4096
        && !path.chars().any(|c| c.is_control() || c == '`')
}

/// The run's open step index, from `state.json`.
fn read_open(run_dir: &Path) -> Option<usize> {
    let text = std::fs::read_to_string(run_dir.join("state.json")).ok()?;
    let state: Value = serde_json::from_str(&text).ok()?;
    usize::try_from(state.get("open")?.as_u64()?).ok()
}

/// What each step's pass binds. A run carries a passed step to another step table only when
/// this text is the same in both. Change the text when a step starts to bind other evidence,
/// or the same evidence with another meaning. A step with no entry is never carried.
pub(crate) fn binds(id: &str) -> Option<&'static str> {
    Some(match id {
        "plan" => "ticket.json and spec.md under the plan rules",
        "questions" => "the owner's answers, each linked to a spec section or no change",
        "plan-approval" => "plan-approval statement: ticket, previous statement, approved checks",
        "premortem" => "premortem.json: at most three typed items on the approved spec",
        "base-proof" => "base-proof statement with base-proof.json",
        "test-first" => "test-first statement: the failing test run and its test files",
        "build" => "build statement: the test run and every Appendix check",
        "static-checks" => "static-checks statement: the changed languages' pack checks",
        "removal-check" => {
            "no added test line uses a removed name or file without asserting its absence"
        }
        "advisory-check" => {
            "advisories of added dependency versions; a not-run statement when it did not run"
        }
        "mutation" => "mutation statement: mutants on changed lines and mutation.json",
        "review" => "review statement: reviewer verdicts and review packets",
        "second-opinion" => "second-opinion statement: verdicts and its packet",
        "measure" => {
            "measure statement per practice: the result files, counts and verdict of its measurement"
        }
        "minimal" => "minimal statement: the committed change with no signal",
        "pull-request" => "the published pull request for the certified change",
        "stub-one" => ".adlc/changes/<run>/stub-one.md with text",
        "stub-two" => ".adlc/changes/<run>/stub-two.md with text",
        "stub-three" => ".adlc/changes/<run>/stub-three.md with text",
        _ => return None,
    })
}

pub(crate) fn is_fixture_table(name: &str) -> bool {
    matches!(
        name,
        "planning" | "stubs" | "signals-fixture" | "build-steps"
    )
}

fn fixture_table_next(name: &str, run_dir: &Path) -> String {
    format!(
        "If the run state is readable and open, ask the owner to stop it with `confirm` kind `stop` first. Then ask with `confirm` kind `archive` for the run folder `{}`, and call start <request> for a new run. Alternatively, developers can use a test build with the fixture-tables feature and the run's original `{name}` step table, then repeat the request.",
        crate::path_text::run_path(run_dir).display()
    )
}

/// The table the binary uses. Planning precedes later build steps.
pub fn builtin() -> StepTable {
    let mut table = crate::planning::table();
    table.steps.push(crate::premortem_step::step());
    table.steps.push(crate::build_steps::base_proof_step());
    table.steps.extend(crate::build_steps::table().steps);
    table.steps.push(crate::removal_step::step());
    table.steps.push(crate::advisory_step::step());
    table.steps.push(crate::review_step::step());
    table.steps.push(crate::second_opinion_step::step());
    table.steps.push(crate::measure_step::step());
    table.steps.push(minimal_step());
    table.steps.push(crate::pull_request_step::step());
    table.named("builtin")
}

/// Use the built-in signal-driven table with a fixture's mutation check.
#[cfg(test)]
pub(crate) fn signal_test_table(steps: Vec<Step>) -> StepTable {
    StepTable::new(steps)
        .expect("test signal steps are valid")
        .named("signals-fixture")
}

#[cfg(feature = "fixture-tables")]
pub fn builtin_with_mutation_check(check: fn(&CheckCtx) -> Outcome) -> StepTable {
    let mut table = builtin();
    table
        .steps
        .iter_mut()
        .find(|step| step.id == "mutation")
        .expect("the built-in table has a mutation step")
        .check = check;
    table
}

/// Isolate build scenarios from planning, without bypassing the workflow engine.
#[cfg(feature = "fixture-tables")]
pub fn build_steps() -> StepTable {
    crate::build_steps::table().named("build-steps")
}

/// Fixed planning and build table for planning lifecycle fixtures.
#[cfg(feature = "fixture-tables")]
pub fn planning() -> StepTable {
    let mut table = crate::planning::table();
    table.steps.extend(crate::build_steps::table().steps);
    table.named("planning")
}

/// Exercise unavailable-step handling independently of the binary's current packs.
#[cfg(feature = "fixture-tables")]
pub fn signals_fixture() -> StepTable {
    let mut table = crate::planning::table();
    table.steps.push(minimal_step());
    table.named("signals-fixture")
}

pub(crate) fn minimal_step() -> Step {
    Step {
        id: "minimal",
        instruction: "Make the requested change. Commit it with `git add <paths>` and `git commit -m \"<message>\"` from the repository root, then call done without `reason`. adlc-next runs the checks after done, so you need not run them first. Call done with `reason` only when the owner must run a command or make a decision. Write each commit subject as `type(scope): summary`. If the repository has git hooks in a hooks folder, put `-c core.hooksPath=/dev/null` after `git`. New signals in the diff add steps.",
        may_write: &["**"],
        why: "A change with no signal takes the minimal path.",
        check: crate::signals::minimal,
        dispatch: None,
    }
}

#[cfg(feature = "fixture-tables")]
pub fn stubs() -> StepTable {
    let steps = vec![
        Step {
            id: "stub-one",
            instruction: "Write a short note in `.adlc/changes/{folder}/stub-one.md`, then call `done`.",
            may_write: &[".adlc/changes/{folder}/stub-one.md"],
            why: "A placeholder step. It proves the loop: ADLC hands out a step, the agent works, ADLC checks the work before it moves on.",
            check: stub_one,
            dispatch: None,
        },
        Step {
            id: "stub-two",
            instruction: "Write a short note in `.adlc/changes/{folder}/stub-two.md`, then call `done`.",
            may_write: &[".adlc/changes/{folder}/stub-two.md"],
            why: "A placeholder step. It proves that steps come in order and that none can be skipped.",
            check: stub_two,
            dispatch: None,
        },
        Step {
            id: "stub-three",
            instruction: "Write a short note in `.adlc/changes/{folder}/stub-three.md`, then call `done`.",
            may_write: &[".adlc/changes/{folder}/stub-three.md"],
            why: "A placeholder step. The last one: when its check passes, the run is finished.",
            check: stub_three,
            dispatch: None,
        },
    ];
    StepTable::new(steps)
        .expect("the builtin steps are valid; a test checks them")
        .named("stubs")
}

#[cfg(feature = "fixture-tables")]
fn stub_one(ctx: &CheckCtx) -> Outcome {
    stub_check(ctx, "stub-one")
}

#[cfg(feature = "fixture-tables")]
fn stub_two(ctx: &CheckCtx) -> Outcome {
    stub_check(ctx, "stub-two")
}

#[cfg(feature = "fixture-tables")]
fn stub_three(ctx: &CheckCtx) -> Outcome {
    stub_check(ctx, "stub-three")
}

/// Passes when `.adlc/changes/<run>/<step>.md` has more than white space.
#[cfg(feature = "fixture-tables")]
fn stub_check(ctx: &CheckCtx, step: &str) -> Outcome {
    let relative = format!(".adlc/changes/{}/{step}.md", ctx.folder);
    let path = ctx.top.join(&relative);
    match std::fs::read_to_string(&path) {
        Ok(text) if !text.trim().is_empty() => Outcome::Pass,
        Ok(_) => Outcome::NotReady {
            message: format!("`{relative}` is empty."),
            next: format!("Write a short note in `{relative}`, then call done."),
        },
        Err(_) => Outcome::NotReady {
            message: format!("`{relative}` does not exist yet."),
            next: format!("Write a short note in `{relative}`, then call done."),
        },
    }
}

/// Words, split on white space.
pub fn word_count(text: &str) -> usize {
    text.split_whitespace().count()
}

fn word_prefix(text: &str, budget: usize) -> (&str, usize) {
    let mut count = 0;
    let mut in_word = false;
    let end = text
        .char_indices()
        .find_map(|(index, c)| {
            if c.is_whitespace() {
                in_word = false;
            } else if !in_word {
                if count == budget {
                    return Some(index);
                }
                count += 1;
                in_word = true;
            }
            None
        })
        .unwrap_or(text.len());
    (&text[..end], count)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testutil::temp_dir;

    /// The gate takes a waiver as `waiverNotBuilt` only for a step outside
    /// `adlc_signals::steps::BUILT`. So the binary's table never builds such a step.
    #[test]
    fn the_builtin_table_builds_no_step_outside_the_built_list() {
        for step in builtin().ids() {
            assert!(
                !adlc_signals::steps::ORDER.contains(&step)
                    || adlc_signals::steps::BUILT.contains(&step),
                "{step} is built but missing from adlc_signals::steps::BUILT"
            );
        }
        for step in adlc_evidence::WAIVABLE_STEPS {
            assert!(adlc_signals::steps::BUILT.contains(step), "{step}");
        }
    }

    fn always_pass(_: &CheckCtx) -> Outcome {
        Outcome::Pass
    }

    #[test]
    fn fixture_table_refusal_prioritizes_archiving_over_a_test_build() {
        let run_dir = Path::new(".adlc/changes/example-run");
        for name in ["planning", "stubs", "signals-fixture", "build-steps"] {
            let next = fixture_table_next(name, run_dir);
            assert_eq!(
                next,
                format!(
                    "If the run state is readable and open, ask the owner to stop it with `confirm` kind `stop` first. Then ask with `confirm` kind `archive` for the run folder `{}`, and call start <request> for a new run. Alternatively, developers can use a test build with the fixture-tables feature and the run's original `{name}` step table, then repeat the request.",
                    run_dir.display()
                )
            );
        }
    }

    #[test]
    fn every_builtin_step_names_what_it_binds() {
        for table in [builtin(), stubs()] {
            let binding = table.binding();
            for id in table.ids() {
                assert!(binding["binds"][id].is_string(), "step {id} binds nothing");
            }
        }
    }

    #[test]
    fn concurrent_checks_carry_the_run_once() {
        let dir = temp_dir("carry-concurrent");
        let table = stubs();
        let binds = table.binding()["binds"].clone();
        for round in 0..10 {
            let older = json!({"name": "stubs", "steps": ["stub-one", "stub-two"], "binds": {"stub-one": binds["stub-one"], "stub-two": binds["stub-two"]}});
            std::fs::write(dir.join("step-table.json"), older.to_string()).unwrap();
            std::fs::write(dir.join("state.json"), r#"{"open":1}"#).unwrap();
            std::fs::write(dir.join("log.jsonl"), "").unwrap();
            let barrier = std::sync::Barrier::new(4);
            std::thread::scope(|scope| {
                for _ in 0..4 {
                    scope.spawn(|| {
                        let table = stubs();
                        barrier.wait();
                        table.check_binding(&dir).unwrap();
                    });
                }
            });
            let log = std::fs::read_to_string(dir.join("log.jsonl")).unwrap();
            assert_eq!(
                log.matches("step-table-carried").count(),
                1,
                "round {round}: {log}"
            );
        }
    }

    #[test]
    fn a_carry_that_cannot_be_saved_refuses_and_names_the_repair() {
        let dir = temp_dir("carry-unsaved");
        let table = stubs();
        let binds = table.binding()["binds"].clone();
        let older = json!({"name": "stubs", "steps": ["stub-one", "stub-two"], "binds": {"stub-one": binds["stub-one"], "stub-two": binds["stub-two"]}});
        std::fs::write(dir.join("step-table.json"), older.to_string()).unwrap();
        std::fs::write(dir.join("state.json"), r#"{"open":1}"#).unwrap();
        std::fs::create_dir(dir.join("log.jsonl")).unwrap();
        let refusal = table.check_binding(&dir).unwrap_err();
        assert_eq!(refusal.code, "table-mismatch");
        assert!(
            refusal.message.contains("could not save"),
            "{}",
            refusal.message
        );
        assert!(refusal.next.contains("writable"), "{}", refusal.next);
        let saved: Value =
            serde_json::from_slice(&std::fs::read(dir.join("step-table.json")).unwrap()).unwrap();
        assert_eq!(saved, older);
    }

    #[test]
    fn every_builtin_instruction_is_at_most_300_words() {
        for table in [builtin(), stubs()] {
            assert!(!table.steps().is_empty());
            for step in table.steps() {
                let words = word_count(step.instruction);
                assert!(
                    words <= MAX_INSTRUCTION_WORDS,
                    "step {} has {words} words",
                    step.id
                );
            }
        }
    }

    #[test]
    fn table_refuses_an_instruction_over_the_word_limit() {
        let long: &'static str =
            Box::leak("word ".repeat(MAX_INSTRUCTION_WORDS + 1).into_boxed_str());
        let step = Step {
            id: "long",
            instruction: long,
            may_write: &[],
            why: "test",
            check: always_pass,
            dispatch: None,
        };
        let Err(message) = StepTable::new(vec![step]) else {
            panic!("an instruction over the limit must be refused");
        };
        assert!(message.contains("long"), "{message}");
        assert!(
            message.contains(&MAX_INSTRUCTION_WORDS.to_string()),
            "{message}"
        );

        let exact: &'static str = Box::leak("word ".repeat(MAX_INSTRUCTION_WORDS).into_boxed_str());
        let ok = Step {
            id: "exact",
            instruction: exact,
            may_write: &[],
            why: "test",
            check: always_pass,
            dispatch: None,
        };
        assert!(StepTable::new(vec![ok]).is_ok());
    }

    #[test]
    fn stub_check_not_ready_then_pass() {
        let table = stubs();
        let top = temp_dir("stub-check");
        let run = "T-0000000000000000000000000A";
        let ctx = CheckCtx {
            eval: None,
            top: &top,
            run,
            folder: run,
            state_dir: &top,
            answers: &[],
            on_done: true,
        };
        let first = &table.steps()[0];
        assert!(matches!(
            (first.check)(&ctx),
            Outcome::NotReady { ref next, .. } if !next.is_empty()
        ));
        let dir = top.join(".adlc").join("changes").join(run);
        std::fs::create_dir_all(&dir).unwrap();
        let file = dir.join(format!("{}.md", first.id));
        std::fs::write(&file, "  \n").unwrap();
        assert!(
            matches!((first.check)(&ctx), Outcome::NotReady { .. }),
            "white space alone is not content"
        );
        std::fs::write(&file, "done\n").unwrap();
        assert_eq!((first.check)(&ctx), Outcome::Pass);
    }

    #[test]
    fn dispatch_brief_within_the_word_limit() {
        let table = builtin();
        let briefs: Vec<_> = table
            .steps()
            .iter()
            .filter_map(|s| s.dispatch.as_ref())
            .collect();
        assert_eq!(briefs.len(), 10); // Premortem, review, second-opinion and mutation each add a dispatch hook.
        let top = temp_dir("dispatch-briefs");
        let ctx = CheckCtx {
            eval: None,
            top: &top,
            run: "T-0000000000000000000000000A",
            folder: "T-0000000000000000000000000A",
            state_dir: &top,
            answers: &[],
            on_done: false,
        };
        for hook in briefs {
            if let Some(dispatch) = hook(&ctx) {
                assert!(word_count(dispatch.brief) <= 300);
            }
        }
    }
}
