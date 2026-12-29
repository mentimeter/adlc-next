//! Quality repairs for retroactive runs: tests the branch lacks.
use crate::refusal::Refusal;
use adlc_signals::SignalId;
use serde::{Deserialize, Serialize};
use std::collections::BTreeSet;
use std::path::Path;

/// The file in the state folder that tells the planner which repairs the run needs.
pub const BRIEF_FILE: &str = "quality-repairs.md";

/// The refusal code when a retroactive behavior change plans no repair test.
pub const PLAN_MISSING: &str = "retro-repair-tests-missing";

/// The plan facts that decide whether a retroactive behavior change needs a repair test.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PlanInput {
    #[serde(default)]
    pub behavior_change: bool,
    #[serde(default)]
    pub live_changed_tests: Vec<String>,
    #[serde(default)]
    pub changed_files: Vec<String>,
    #[serde(default)]
    pub config_only_reason: Option<String>,
    #[serde(default)]
    pub config_only_diff: bool,
    /// The `- Keeps: <behaviour>` entries of the approved plan for the preserved-behaviour
    /// no-new-test route.
    #[serde(default)]
    pub kept_behaviours: Vec<String>,
    #[serde(default)]
    pub test_paths: Vec<String>,
    #[serde(default)]
    pub changed_test_paths: Vec<String>,
}

/// The result of the repair test rule for a plan.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PlanOutcome {
    pub pass: bool,
    pub repair_tests: Vec<String>,
    pub missing: bool,
}

/// The planned repair tests of a spec: new test files from `### Test plan` and additions to
/// existing test files under `## Changed tests` that `B..H` did not change.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct PlannedRepairs {
    pub tests: Vec<String>,
    pub edits: Vec<String>,
}

impl PlannedRepairs {
    pub fn is_empty(&self) -> bool {
        self.tests.is_empty() && self.edits.is_empty()
    }

    pub fn all(&self) -> impl Iterator<Item = &String> {
        self.tests.iter().chain(&self.edits)
    }
}

/// The repair tests that a spec plans. `changed_files` are the paths changed in `B..H`.
pub fn planned_from_spec(
    spec: &adlc_ticket::spec::Spec,
    changed_files: &[String],
) -> PlannedRepairs {
    let changed: BTreeSet<&str> = changed_files.iter().map(String::as_str).collect();
    let mut tests = Vec::new();
    for (_, path) in spec.test_plan_paths() {
        if !tests.iter().any(|present| present == path) {
            tests.push(path.to_owned());
        }
    }
    let mut edits = Vec::new();
    for path in spec.changed_test_paths() {
        if !changed.contains(path) && !edits.iter().any(|present| present == path) {
            edits.push(path.to_owned());
        }
    }
    PlannedRepairs { tests, edits }
}

/// The repair test rule of a retroactive plan (contract §4, "The spec of a retroactive run").
pub fn plan_outcome(input: &PlanInput) -> PlanOutcome {
    let reason = input
        .config_only_reason
        .as_deref()
        .is_some_and(|reason| !reason.trim().is_empty());
    let config_exception = reason && input.config_only_diff;
    let preserved_behaviour_exception = reason && !input.kept_behaviours.is_empty();
    let no_new_test = config_exception || preserved_behaviour_exception;
    let needs_repair = input.behavior_change && input.live_changed_tests.is_empty() && !no_new_test;
    let changed: BTreeSet<&str> = input.changed_files.iter().map(String::as_str).collect();
    let mut repairs = Vec::new();
    for path in &input.test_paths {
        if !repairs.contains(path) {
            repairs.push(path.clone());
        }
    }
    for path in &input.changed_test_paths {
        if !changed.contains(path.as_str()) && !repairs.contains(path) {
            repairs.push(path.clone());
        }
    }
    let missing = needs_repair && repairs.is_empty();
    PlanOutcome {
        pass: !missing,
        repair_tests: repairs,
        missing,
    }
}

/// The facts of one practice whose signal the run has.
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct PracticeInput {
    #[serde(default)]
    pub id: String,
    #[serde(default)]
    pub has_plan: bool,
    #[serde(default)]
    pub plan_heading: Option<String>,
    #[serde(default)]
    pub plan_actions: Vec<String>,
    #[serde(default)]
    pub has_measure: bool,
    #[serde(default)]
    pub mode: Option<String>,
    #[serde(default)]
    pub at: Option<String>,
    #[serde(default)]
    pub gate: Option<String>,
    #[serde(default)]
    pub files_paths: Vec<String>,
    #[serde(default)]
    pub files_registries: Vec<String>,
    #[serde(default)]
    pub proof_files: Vec<String>,
    #[serde(default)]
    pub targets: Vec<String>,
    #[serde(default)]
    pub targets_added: bool,
    #[serde(default)]
    pub has_review: bool,
}

/// One practice of the run, as `quality-repairs.md` lists it.
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct PracticeRepair {
    pub id: String,
    pub enforced: bool,
    pub at: Option<String>,
    pub mode: Option<String>,
    pub gate: Option<String>,
    pub files_paths: Vec<String>,
    pub files_registries: Vec<String>,
    pub proof_files: Vec<String>,
    pub targets: Vec<String>,
    pub targets_added: bool,
    pub plan_heading: Option<String>,
    pub plan_actions: Vec<String>,
    pub has_review: bool,
    pub hint: Option<String>,
}

/// The enforced-practice rule and proof hint for one practice.
pub fn practice_repair(input: &PracticeInput) -> PracticeRepair {
    let mode = input.mode.as_deref().unwrap_or("enforce");
    let enforced = input.has_plan || (input.has_measure && mode == "enforce");
    let hint = if !enforced {
        None
    } else if input.has_plan {
        let mut hint = String::new();
        if input.targets_added && input.proof_files.is_empty() {
            hint.push_str(
                "No proof file changed in B..H; plan proof records for the new behavior. ",
            );
        }
        hint.push_str(
            "Plan `create` (or `update`) records for missing proof files with `path` and `expect`, instead of a `reuse` that hides a gap.",
        );
        Some(hint)
    } else {
        Some(
            "Name each proof file it will add under ### Changes so its targets are approved targets."
                .into(),
        )
    };
    PracticeRepair {
        id: input.id.clone(),
        enforced,
        at: input.at.clone(),
        mode: input.mode.clone(),
        gate: input.gate.clone(),
        files_paths: input.files_paths.clone(),
        files_registries: input.files_registries.clone(),
        proof_files: input.proof_files.clone(),
        targets: input.targets.clone(),
        targets_added: input.targets_added,
        plan_heading: input.plan_heading.clone(),
        plan_actions: input.plan_actions.clone(),
        has_review: input.has_review,
        hint,
    }
}

fn current_at(at: adlc_packs::external::At) -> &'static str {
    match at {
        adlc_packs::external::At::AfterReview => "after-review",
        adlc_packs::external::At::StaticChecks => "static-checks",
    }
}

fn current_mode(mode: adlc_packs::external::Mode) -> &'static str {
    match mode {
        adlc_packs::external::Mode::Enforce => "enforce",
        adlc_packs::external::Mode::Report => "report",
    }
}

fn current_gate(gate: adlc_packs::external::Gate) -> &'static str {
    match gate {
        adlc_packs::external::Gate::Advisory => "advisory",
        adlc_packs::external::Gate::Require => "require",
    }
}

fn practice_repairs(top: &Path, base: &str, head: &str, signals: &[String]) -> Vec<PracticeRepair> {
    let Ok(choice) = crate::signals::rule_packs_at(top, Some(base)) else {
        return Vec::new();
    };
    let changes = adlc_packs::measure_run::changes_between(top, base, head).unwrap_or_default();
    let mut out = Vec::new();
    for external in &choice.external {
        let adlc_packs::external::Loaded::Active(pack) = &external.state else {
            continue;
        };
        for item in &pack.practices {
            let signal = item.signal_id(&pack.id);
            if !signals.iter().any(|id| id == &signal) {
                continue;
            }
            let files_paths = item
                .files
                .as_ref()
                .map(|files| files.paths.clone())
                .unwrap_or_default();
            let files_registries = item
                .files
                .as_ref()
                .map(|files| files.registries.clone())
                .unwrap_or_default();
            let proof_files = item
                .files
                .as_ref()
                .map(|files| {
                    changes
                        .paths
                        .iter()
                        .filter(|path| !changes.deleted.contains(*path))
                        .filter(|path| {
                            adlc_paths::glob::any_match(&files.paths, path)
                                && !adlc_paths::glob::any_match(&files.registries, path)
                        })
                        .cloned()
                        .collect()
                })
                .unwrap_or_default();
            let (at, mode, gate, targets, targets_added) = match &item.measure {
                Some(measure) => (
                    Some(current_at(measure.at).to_owned()),
                    Some(current_mode(measure.mode).to_owned()),
                    Some(current_gate(measure.gate).to_owned()),
                    adlc_packs::measure_run::raised_by(measure, &changes)
                        .into_keys()
                        .collect(),
                    measure.rules.added != adlc_evidence::measure::AddedLimits::default(),
                ),
                None => (None, None, None, Vec::new(), false),
            };
            let input = PracticeInput {
                id: format!("{}/{}", pack.id, item.id),
                has_plan: item.plan.is_some(),
                plan_heading: item.plan.as_ref().map(|plan| plan.heading.clone()),
                plan_actions: item
                    .plan
                    .as_ref()
                    .map(|plan| plan.actions.clone())
                    .unwrap_or_default(),
                has_measure: item.measure.is_some(),
                mode,
                at,
                gate,
                files_paths,
                files_registries,
                proof_files,
                targets,
                targets_added,
                has_review: item.review.is_some(),
            };
            out.push(practice_repair(&input));
        }
    }
    out
}

/// The tests and practice parts of `quality-repairs.md`.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Repairs {
    pub behavior_change: bool,
    pub live_changed_tests: Vec<String>,
    pub pack_test_globs: Vec<String>,
    pub test_file_globs: Vec<String>,
    pub test_data_globs: Vec<String>,
    pub commands: Vec<String>,
    pub collects: Vec<String>,
    pub command_log: String,
    pub behavior_without_tests: Vec<String>,
    #[serde(default)]
    pub practices: Vec<PracticeRepair>,
}

fn paths_of(files: &[adlc_signals::FileChange]) -> Vec<String> {
    let mut paths = BTreeSet::new();
    for file in files {
        if let adlc_signals::Status::Renamed { from } = &file.status {
            paths.insert(from.clone());
        }
        paths.insert(file.path.clone());
    }
    paths.into_iter().collect()
}

fn nearby_test(behavior: &str, tests: &[String]) -> bool {
    let behavior_path = Path::new(behavior);
    let stem = behavior_path
        .file_stem()
        .and_then(|stem| stem.to_str())
        .unwrap_or(behavior);
    let parent = behavior_path.parent().unwrap_or(Path::new(""));
    tests.iter().any(|test| {
        let test_path = Path::new(test);
        test_path.parent() == Some(parent)
            || test_path
                .file_stem()
                .and_then(|stem| stem.to_str())
                .is_some_and(|test_stem| test_stem.contains(stem))
            || test.contains(&format!("/{stem}"))
    })
}

/// Compute the test repairs that `B..H` needs, from the run base packs and config and `B..H`.
pub fn needed(
    top: &Path,
    state_dir: &Path,
    base: &str,
    head: &str,
    signals: &[String],
) -> Result<Repairs, Refusal> {
    let error = |error: adlc_packs::PackError| Refusal::new("not-ready", error.message, error.next);
    let packs = adlc_packs::manifest::builtin().map_err(error)?;
    let data = adlc_packs::test_data::TestData::at_base(top, base).map_err(error)?;
    let diff = adlc_signals::diff_between(top, base, head).map_err(|e| {
        Refusal::new(
            "signals-diff",
            format!("Cannot read {base}..{head}: {e}."),
            "Restore the base and head commits, then call done.",
        )
    })?;
    let live_changed_tests: Vec<String> = diff
        .files
        .iter()
        .filter(|file| file.status != adlc_signals::Status::Deleted)
        .map(|file| file.path.clone())
        .filter(|path| adlc_packs::test_data::is_test_or_data(packs, &data, path))
        .collect();
    let pack_test_globs: BTreeSet<String> = adlc_packs::steps::packs_in_use(top)
        .into_iter()
        .flat_map(|pack| pack.test_files.iter().cloned())
        .collect();
    let production = crate::signals::production_check(top, state_dir, base).ok();
    let changed_paths = paths_of(&diff.files);
    let behavior_without_tests = diff
        .files
        .iter()
        .filter(|file| file.status != adlc_signals::Status::Deleted)
        .map(|file| file.path.clone())
        .filter(|path| !adlc_packs::test_data::is_test_or_data(packs, &data, path))
        .filter(|path| !path.starts_with(".adlc/"))
        .filter(|path| production.as_ref().is_none_or(|matcher| matcher(path)))
        .filter(|path| !nearby_test(path, &live_changed_tests))
        .collect();
    let proof = adlc_packs::base_proof::proof_command_for(top, state_dir, &changed_paths);
    let (commands, collects, command_log) = proof.map_or_else(
        || (Vec::new(), Vec::new(), String::new()),
        |proof| (proof.commands, proof.collects, proof.log),
    );
    Ok(Repairs {
        behavior_change: signals.iter().any(|id| id == "behavior-change"),
        live_changed_tests,
        pack_test_globs: pack_test_globs.into_iter().collect(),
        test_file_globs: data.test_globs().to_vec(),
        test_data_globs: data.globs().to_vec(),
        commands,
        collects,
        command_log,
        behavior_without_tests,
        practices: practice_repairs(top, base, head, signals),
    })
}

fn quoted(list: &[String], fallback: &str) -> String {
    if list.is_empty() {
        return fallback.into();
    }
    list.iter()
        .map(|item| format!("`{item}`"))
        .collect::<Vec<_>>()
        .join(", ")
}

/// The text of `quality-repairs.md`.
pub fn brief_text(repairs: &Repairs) -> String {
    let yes_no = |value: bool| if value { "yes" } else { "no" };
    let mut text = String::from("# Quality repairs\n\n");
    text.push_str("## Tests\n\n");
    text.push_str(&format!(
        "- Behavior change (`tests.required`): {}\n",
        yes_no(repairs.behavior_change)
    ));
    text.push_str(&format!(
        "- Changed test in `B..H` that still exists at `H`: {} ({})\n",
        yes_no(!repairs.live_changed_tests.is_empty()),
        quoted(&repairs.live_changed_tests, "none")
    ));
    text.push_str(&format!(
        "- Pack test globs: {}\n",
        quoted(&repairs.pack_test_globs, "(none)")
    ));
    text.push_str(&format!(
        "- Test file globs (`test.files`): {}\n",
        quoted(&repairs.test_file_globs, "(none)")
    ));
    text.push_str(&format!(
        "- Test data globs (`test.dataFiles`): {}\n",
        quoted(&repairs.test_data_globs, "(none)")
    ));
    text.push_str(&format!(
        "- Selected test command: {}\n",
        quoted(&repairs.commands, "(none selected)")
    ));
    text.push_str(&format!(
        "- The command collects files that match: {}\n",
        quoted(&repairs.collects, "(unknown)")
    ));
    if !repairs.command_log.is_empty() {
        text.push_str(&format!("- Collection log: `{}`\n", repairs.command_log));
    }
    text.push_str(&format!(
        "- Changed behavior files without a changed test next to them (hint only): {}\n",
        quoted(&repairs.behavior_without_tests, "none")
    ));
    text.push_str("\n## Practices\n\n");
    if repairs.practices.is_empty() {
        text.push_str("- None of the run's practice signals apply.\n");
    }
    for practice in &repairs.practices {
        text.push_str(&format!("### `{}`\n\n", practice.id));
        text.push_str(&format!("- Enforced: {}\n", yes_no(practice.enforced)));
        text.push_str(&format!(
            "- `measure.at`: {}\n",
            practice.at.as_deref().unwrap_or("none")
        ));
        text.push_str(&format!(
            "- `mode`: {}\n",
            practice.mode.as_deref().unwrap_or("none")
        ));
        text.push_str(&format!(
            "- `gate`: {}\n",
            practice.gate.as_deref().unwrap_or("none")
        ));
        text.push_str(&format!(
            "- `files.paths`: {}\n",
            quoted(&practice.files_paths, "(none)")
        ));
        text.push_str(&format!(
            "- `files.registries`: {}\n",
            quoted(&practice.files_registries, "(none)")
        ));
        text.push_str(&format!(
            "- `B..H` proof files: {}\n",
            quoted(&practice.proof_files, "none")
        ));
        text.push_str(&format!(
            "- `measure.targets` targets for `B..H` changes: {}\n",
            quoted(&practice.targets, "none")
        ));
        text.push_str(&format!(
            "- `thresholds.added` set: {}\n",
            yes_no(practice.targets_added)
        ));
        match &practice.plan_heading {
            Some(heading) => text.push_str(&format!(
                "- `plan`: `## {heading}`; actions: {}\n",
                practice.plan_actions.join(", ")
            )),
            None => text.push_str("- `plan`: none\n"),
        }
        if practice.has_review {
            text.push_str("- `review`: yes\n");
        }
        if let Some(hint) = &practice.hint {
            text.push_str(&format!("- Hint: {hint}\n"));
        }
    }
    text.push_str("\n## How to plan repairs\n\n");
    text.push_str(
        "- Always plan these repairs. The planner never adds behavior that nobody asked for.\n",
    );
    text.push_str("- A new test file is ``Test: `<path>` `` under `### Test plan`.\n");
    text.push_str(
        "- A test added to an existing test file is a `## Changed tests` entry with a reason when `B..H` did not change that file.\n",
    );
    text.push_str(
        "- Give each `Done when` outcome whose behavior no changed test checks a repair test.\n",
    );
    text.push_str(
        "- For an enforced practice with a `plan` section: a `create` (or `update`) record for each missing proof file, with `path` and `expect`, instead of a `reuse` that hides a gap.\n",
    );
    text.push_str(
        "- For an enforced practice without a `plan` section: name each proof file it will add under `### Changes`, so its targets are approved targets.\n",
    );
    text.push_str(
        "- A repair is never a question. Never ask whether to add one; `questions.level: every-choice` does not make it one.\n",
    );
    text.push_str("- A repair is never a `## Known gaps` line. Write the planned repairs under `## Quality repairs`, or `None.`\n");
    text.push_str("- A behaviour-preserving refactor may instead use `- No new test: <reason>` and at least one `- Keeps: <behaviour>` under `## Behavior choices`; then plan no repair tests.\n");
    text.push_str("\n## Not repairs\n\n");
    text.push_str("- Lint, static checks and mutation survivors are fixed in their own steps; do not plan them.\n");
    text
}

/// Write `quality-repairs.md` into the run's state folder.
pub fn write_brief(state_dir: &Path, repairs: &Repairs) -> std::io::Result<()> {
    std::fs::write(state_dir.join(BRIEF_FILE), brief_text(repairs))
}

/// The plan rule at `plan`, `questions` and `plan-approval`: a retroactive behavior change
/// with no live changed test in `B..H` must name a repair test (contract §4, "The spec of a
/// retroactive run").
pub fn check_plan(ctx: &crate::steps::CheckCtx) -> Result<(), Refusal> {
    let st = crate::state::load_from_dir(ctx.state_dir, ctx.run)?;
    let Some(work) = &st.retroactive else {
        return Ok(());
    };
    let (Some(base), Some(head)) = (work["base"].as_str(), work["head"].as_str()) else {
        return Ok(());
    };
    let Some(signals) = crate::signals::load(ctx.state_dir)? else {
        return Ok(());
    };
    if !signals.signals.contains(SignalId::BehaviorChange) {
        return Ok(());
    }
    let spec_path = ctx
        .top
        .join(".adlc")
        .join("changes")
        .join(ctx.folder)
        .join("spec.md");
    let Ok(text) = std::fs::read_to_string(&spec_path) else {
        return Ok(());
    };
    let Ok(spec) = adlc_ticket::spec::parse(&text) else {
        return Ok(());
    };
    let tests = crate::signals::TestFiles::of_run(ctx.top, ctx.state_dir)?;
    let diff = adlc_signals::diff_between(ctx.top, base, head).map_err(|e| {
        Refusal::new(
            "signals-diff",
            format!("Cannot read {base}..{head}: {e}."),
            "Restore the base and head commits, then call done.",
        )
    })?;
    let changed_files = paths_of(&diff.files);
    let live_changed_tests: Vec<String> = diff
        .files
        .iter()
        .filter(|file| file.status != adlc_signals::Status::Deleted)
        .map(|file| file.path.clone())
        .filter(|path| tests.is_test(path))
        .collect();
    let planned = planned_from_spec(&spec, &changed_files);
    let ignored = crate::ignored_prose::ctx_reason(ctx).is_some();
    let input = PlanInput {
        behavior_change: true,
        live_changed_tests,
        changed_files,
        config_only_reason: if ignored {
            None
        } else {
            spec.config_no_test_reason().map(str::to_owned)
        },
        config_only_diff: adlc_signals::config_only_between(ctx.top, base, head, ctx.folder)
            .unwrap_or(false),
        kept_behaviours: if ignored {
            Vec::new()
        } else {
            spec.kept_behaviours()
                .into_iter()
                .map(str::to_owned)
                .collect()
        },
        test_paths: planned.tests,
        changed_test_paths: spec
            .changed_test_paths()
            .into_iter()
            .map(str::to_owned)
            .collect(),
    };
    if !plan_outcome(&input).missing {
        return Ok(());
    }
    let packs = adlc_packs::steps::may_write_test_first_in_use(ctx.top);
    let data = adlc_packs::steps::test_data_globs(ctx.top, ctx.state_dir);
    let mut globs = packs;
    for glob in data {
        if !globs.contains(&glob) {
            globs.push(glob);
        }
    }
    let proof =
        adlc_packs::base_proof::proof_command_for(ctx.top, ctx.state_dir, &input.changed_files);
    let commands = proof.as_ref().map_or_else(
        || "(none selected)".into(),
        |proof| quoted(&proof.commands, "(none selected)"),
    );
    let collects = proof.map_or_else(
        || "(unknown)".into(),
        |proof| quoted(&proof.collects, "(unknown)"),
    );
    let message = format!(
        "The commits change behavior, but `B..H` has no changed test that still exists at `HEAD` and the plan names no repair test. Test globs: {}. Selected test command: {}. It collects files that match {}.",
        quoted(&globs, "(none)"),
        commands,
        collects
    );
    adlc_packs::trace::cause("plan-rules");
    Err(Refusal::new(
        PLAN_MISSING,
        message,
        "Name a repair test under ### Test plan as Test: `<path>`, then call done.",
    ))
}
