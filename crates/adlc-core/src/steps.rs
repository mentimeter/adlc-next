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
    pub model: Option<&'static str>,
    pub effort: Option<&'static str>,
    pub brief: &'static str,
    pub input: Option<DispatchInput>,
}

/// The brief's template, a context line before it, the owner's title rule and
/// the team rules line after it.
#[derive(Clone, Copy)]
pub(crate) struct BriefText<'a> {
    pub template: &'a str,
    pub context: &'a str,
    pub title_rule: &'a str,
    /// Never cut: the request makes room for it.
    pub rules: &'a str,
}

impl Dispatch {
    /// Preserve the request's whitespace; a bounded excerpt always names its source.
    pub fn brief_for(&self, run: &str, request: &str, request_file: &Path) -> String {
        self.brief_for_with_ticket_shape(run, request, request_file, "")
    }

    pub fn brief_for_with_ticket_shape(
        &self,
        run: &str,
        request: &str,
        request_file: &Path,
        ticket_shape: &str,
    ) -> String {
        let text = BriefText {
            template: self.brief,
            context: "",
            title_rule: "",
            rules: "",
        };
        self.brief_with_context(run, request, request_file, ticket_shape, text)
    }

    pub(crate) fn brief_with_context(
        &self,
        run: &str,
        request: &str,
        request_file: &Path,
        ticket_shape: &str,
        text: BriefText,
    ) -> String {
        let BriefText {
            template,
            context,
            title_rule,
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
        let template = fill(template, run).replace("{requestFile}", &path).replace(
            "{premortemFile}",
            &crate::path_text::run_path(&premortem).to_string_lossy(),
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
        let full_suffix = title_rule_suffix(title_rule, limit);
        if word_count(&full) + word_count(&full_suffix) <= limit {
            return full + &full_suffix;
        }

        if !template.contains("{request}") {
            let suffix = title_rule_suffix(title_rule, limit.saturating_sub(word_count(&full)));
            return full + &suffix;
        }
        let marker = |count| {
            if title_rule.is_empty() {
                format!("({label} cut at {count} words; full text in `{path}`)")
            } else {
                format!("(Full {label}: `{path}`)")
            }
        };
        let reserved = word_count(&render("")) + word_count(&marker(0));
        if reserved > limit && word_count(&full) <= limit {
            // A cut cannot make room here, so keep the text and shorten the title rule.
            let suffix = title_rule_suffix(title_rule, limit - word_count(&full));
            return full + &suffix;
        }
        let suffix = title_rule_suffix(title_rule, limit.saturating_sub(reserved));
        let budget = limit.saturating_sub(reserved + word_count(&suffix));
        let (request, count) = word_prefix(request, budget);
        render(&format!("{request}\n{}", marker(count))) + &suffix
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
pub const MAX_INSTRUCTION_WORDS: usize = 300;
// Reserve seven words for the harness mapping's role prompt.
pub(crate) const MAX_BRIEF_WORDS: usize = MAX_INSTRUCTION_WORDS - 7;

/// What a check may look at: the working tree and the run.
pub struct CheckCtx<'a> {
    pub eval: Option<&'a crate::eval::EvalMode>,
    pub top: &'a Path,
    pub run: &'a str,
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
    MutationPassed {
        totals: serde_json::Value,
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
    /// May hold `{run}`, which is replaced by the run's id.
    pub instruction: &'static str,
    /// Globs; may hold `{run}`.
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
    /// The globs the agent may write, with `{run}` filled in.
    pub fn may_write_for(&self, run: &str) -> Vec<String> {
        self.may_write.iter().map(|g| fill(g, run)).collect()
    }

    /// The instruction, with `{run}` filled in.
    pub fn instruction_for(&self, run: &str) -> String {
        fill(self.instruction, run)
    }
}

/// The globs that `test-first` or `mutation` may write: the step's globs, the base
/// config's test data globs (contract §6, "Test data files"), and at `test-first` each
/// file that holds an inline test module, which may change inside that module.
pub fn test_step_may_write(
    step: &Step,
    top: &std::path::Path,
    run_dir: &std::path::Path,
    run: &str,
) -> Vec<String> {
    let mut paths = step.may_write_for(run);
    paths.extend(adlc_packs::steps::test_data_globs(top, run_dir));
    if step.id == "test-first" {
        paths.extend(adlc_packs::steps::test_module_files(top));
    }
    paths
}

/// Replaces `{run}` in `template` with the run's id.
pub fn fill(template: &str, run: &str) -> String {
    let mut filled = template.replace("{run}", run);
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
    pub fn bind(&self, run_dir: &Path) -> std::io::Result<()> {
        std::fs::write(
            run_dir.join("step-table.json"),
            format!("{}\n", self.binding()),
        )
    }

    /// Verify an outside run's open step without carrying or writing its binding.
    pub(crate) fn verifies_open_binding(&self, run_dir: &Path, open: usize) -> bool {
        let Some(state) = crate::writer::saved_state(&run_dir.join("state.json")) else {
            return false;
        };
        let run = run_dir
            .file_name()
            .map(|name| name.to_string_lossy())
            .unwrap_or_default();
        if state.get("open").and_then(Value::as_u64) != u64::try_from(open).ok()
            || crate::writer::check(&state, &run, &crate::writer::Writer::current()).is_err()
        {
            return false;
        }
        let Some(saved) = adlc_paths::config::read_regular(&run_dir.join("step-table.json"))
            .ok()
            .and_then(|bytes| serde_json::from_slice::<Value>(&bytes).ok())
        else {
            return false;
        };
        if saved == self.binding() || saved == self.legacy_binding() {
            return true;
        }
        // Carry checks the order through the open step and the meaning of passed
        // steps. Also require the resolved open step to be present in the saved table.
        let Some(step) = crate::signals::step_at(run_dir, self, open) else {
            return false;
        };
        saved["steps"]
            .as_array()
            .is_some_and(|steps| steps.iter().any(|id| id.as_str() == Some(step.id)))
            && matches!(self.carry_forward(run_dir, &saved), Carry::Carried)
            && read_open(run_dir) == Some(open)
    }

    pub fn check_binding(&self, run_dir: &Path) -> Result<(), Refusal> {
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
            Carry::Changed(steps) => steps,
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
        Err(Refusal::new("table-mismatch", message, next))
    }

    /// Decides whether a run bound to `saved` may move to this table (contract 13).
    /// Anything the core cannot read or prove is `Unproven`.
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
        for (at, id) in old[..=reach].iter().enumerate() {
            if new.get(at) != Some(&id.as_str()) {
                note(id);
                if let Some(other) = new.get(at) {
                    note(other);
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
            Carry::Carried
        } else {
            Carry::Changed(changed)
        }
    }

    /// Log the move, then bind the run to this table.
    ///
    /// Callers may or may not hold the run lock, so the move takes its own
    /// lock and reads the binding again under it. When another process moved
    /// the run first, this one checks the new binding instead of logging a
    /// second move.
    fn rebind(&self, run_dir: &Path, saved: &Value) -> Result<(), Refusal> {
        let lock = run_dir.join("step-table.lock");
        let guard = crate::file_lock::exclusive(&lock).map_err(|error| {
            Refusal::new(
                "state-io",
                format!("Cannot lock {}: {error}.", lock.display()),
                "Make the run folder writable and remove anything at that path that is not a regular file, then repeat the request.",
            )
        })?;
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
            .map_err(|error| {
                Refusal::new(
                    "table-mismatch",
                    format!(
                        "This run can move to the `{}` step table of this binary, but the core could not save the move: {error}.",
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

/// The result of comparing a run's saved step table with this binary's.
enum Carry {
    /// Every step up to the open step is the same, with the same meaning.
    Carried,
    /// These steps up to the open step changed.
    Changed(Vec<String>),
    /// The core cannot prove that the passed steps keep their meaning.
    Unproven,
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
        "test-first" => "test-first statement: the failing test run and the frozen test files",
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
    table.steps.push(minimal_step());
    table.steps.push(crate::pull_request_step::step());
    table.named("builtin")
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
        instruction: "Make the requested change. Commit it with `git add <paths>` and `git commit -m \"<message>\"` from the repository root, then call done. If the repository has git hooks in a hooks folder, put `-c core.hooksPath=/dev/null` after `git`. New signals in the diff add steps.",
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
            instruction: "Write a short note in `.adlc/changes/{run}/stub-one.md`, then call `done`.",
            may_write: &[".adlc/changes/{run}/stub-one.md"],
            why: "A placeholder step. It proves the loop: the core hands out a step, the agent works, the core checks the work before it moves on.",
            check: stub_one,
            dispatch: None,
        },
        Step {
            id: "stub-two",
            instruction: "Write a short note in `.adlc/changes/{run}/stub-two.md`, then call `done`.",
            may_write: &[".adlc/changes/{run}/stub-two.md"],
            why: "A placeholder step. It proves that steps come in order and that none can be skipped.",
            check: stub_two,
            dispatch: None,
        },
        Step {
            id: "stub-three",
            instruction: "Write a short note in `.adlc/changes/{run}/stub-three.md`, then call `done`.",
            may_write: &[".adlc/changes/{run}/stub-three.md"],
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
    let relative = format!(".adlc/changes/{}/{step}.md", ctx.run);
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

fn title_rule_suffix(rule: &str, words: usize) -> String {
    if rule.is_empty() || words < 3 {
        return String::new();
    }
    let (prefix, _) = word_prefix(rule, words - 2);
    if prefix.len() < rule.len() {
        format!("\nTitle rule: {}…", prefix.trim_end())
    } else {
        format!("\nTitle rule: {rule}")
    }
}

pub(crate) fn add_title_rule(instruction: &mut String, rule: &str) {
    if !rule.is_empty() {
        let words = MAX_INSTRUCTION_WORDS.saturating_sub(word_count(instruction));
        instruction.push_str(&title_rule_suffix(rule, words));
    }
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
    fn unknown_saved_table_names_the_restart_step() {
        let dir = temp_dir("unknown-saved-table");
        std::fs::write(
            dir.join("step-table.json"),
            r#"{"name":"retired-table","steps":["build"]}"#,
        )
        .unwrap();
        let refusal = builtin().check_binding(&dir).unwrap_err();
        assert_eq!(refusal.code, "table-mismatch");
        assert_eq!(
            refusal.next,
            format!(
                "Ask the owner to stop this readable open run with the `confirm` action, kind `stop`, then use `confirm` with kind `archive` for the run folder `{}`. Call start <request> for a new run. Do not guess its step table.",
                dir.display()
            )
        );
        assert_eq!(
            refusal.message,
            "This run uses the `retired-table` step table, not `builtin`."
        );
    }

    #[test]
    fn missing_saved_table_name_names_the_restart_step() {
        let dir = temp_dir("missing-saved-table-name");
        std::fs::write(dir.join("step-table.json"), r#"{"steps":["build"]}"#).unwrap();
        let refusal = builtin().check_binding(&dir).unwrap_err();
        assert_eq!(refusal.code, "table-mismatch");
        assert_eq!(
            refusal.next,
            format!(
                "Ask the owner to stop this readable open run with the `confirm` action, kind `stop`, then use `confirm` with kind `archive` for the run folder `{}`. Call start <request> for a new run. Do not guess its step table.",
                dir.display()
            )
        );
        assert_eq!(
            refusal.message,
            "This run's step-table.json names no known step table."
        );
    }

    #[test]
    fn selectable_saved_table_keeps_the_selection_step() {
        let dir = temp_dir("selectable-saved-table");
        builtin().bind(&dir).unwrap();
        let refusal = stubs().check_binding(&dir).unwrap_err();
        assert_eq!(refusal.code, "table-mismatch");
        assert_eq!(
            refusal.message,
            "This run uses the `builtin` step table, not `stubs`."
        );
        assert_eq!(
            refusal.next,
            "Set ADLC_NEXT_STEP_TABLE to `builtin` (or unset it for builtin) and use the binary with the run's original steps, then repeat the request."
        );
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
    fn table_refuses_an_instruction_over_300_words() {
        let long: &'static str = Box::leak("word ".repeat(301).into_boxed_str());
        let step = Step {
            id: "long",
            instruction: long,
            may_write: &[],
            why: "test",
            check: always_pass,
            dispatch: None,
        };
        let Err(message) = StepTable::new(vec![step]) else {
            panic!("a 301-word instruction must be refused");
        };
        assert!(message.contains("long"), "{message}");
        assert!(message.contains("300"), "{message}");

        let exact: &'static str = Box::leak("word ".repeat(300).into_boxed_str());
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
    fn a_title_rule_never_pushes_a_fitting_brief_over_the_limit() {
        let dispatch = Dispatch {
            role: "planner".into(),
            model: None,
            effort: None,
            brief: "x",
            input: Some(DispatchInput {
                label: "existing work",
                text: "Read the committed diff b..h.".into(),
                // Spaces make the cut marker longer than the core data.
                file: PathBuf::from("/run one two three/intent.txt"),
            }),
        };
        let rule = "Use a short imperative title ".repeat(6);
        // Each brief fits without the rule: filler plus five words of core data.
        for filler in 270..=MAX_BRIEF_WORDS - 5 {
            let template = format!("{}{{request}}", "word ".repeat(filler));
            let brief = dispatch.brief_with_context(
                "T-0",
                "",
                Path::new("request.txt"),
                "",
                BriefText {
                    template: &template,
                    context: "",
                    title_rule: &rule,
                    rules: "",
                },
            );
            assert!(word_count(&brief) <= MAX_BRIEF_WORDS, "{filler}: {brief}");
        }
    }

    #[test]
    fn dispatch_brief_at_most_300_words() {
        let table = builtin();
        let briefs: Vec<_> = table
            .steps()
            .iter()
            .filter_map(|s| s.dispatch.as_ref())
            .collect();
        assert_eq!(briefs.len(), 9); // Premortem, review, second-opinion and mutation each add a dispatch hook.
        let top = temp_dir("dispatch-briefs");
        let ctx = CheckCtx {
            eval: None,
            top: &top,
            run: "T-0000000000000000000000000A",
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
