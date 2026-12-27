use crate::{PracticeSignal, SignalId, SignalSet};
use serde::{Deserialize, Serialize};
pub const ORDER: &[&str] = &[
    "plan",
    "questions",
    "plan-approval",
    "premortem",
    "test-first",
    "base-proof",
    "build",
    "static-checks",
    "removal-check",
    "advisory-check",
    "mutation",
    "review",
    "second-opinion",
    "measure",
];
pub const TAIL: &[&str] = &["pull-request"];

/// The steps of [`ORDER`] that this version builds, and `visual-check`, which the opt-in
/// pack records after `static-checks`. A waiver of a step outside this list is a waiver of
/// a step that this version lacks (contract §12, `waiverNotBuilt`). ADLC's own step
/// table must never build a step outside it.
pub const BUILT: &[&str] = &[
    "plan",
    "questions",
    "plan-approval",
    "premortem",
    "test-first",
    "base-proof",
    "build",
    "static-checks",
    "removal-check",
    "advisory-check",
    "mutation",
    "review",
    "second-opinion",
    "measure",
    "visual-check",
];

/// Signals that a plan approval covers only when its statement records them
/// (contract §5 and §9.3). A later approval must record each one that the run has.
pub const APPROVAL_RECORDED: &[SignalId] = &[
    SignalId::SensitiveCode,
    SignalId::TrustRootChange,
    SignalId::InstructionChange,
    SignalId::OwnershipChange,
    SignalId::GatePolicyChange,
];

/// The signals in `present` that must be recorded by an approval and that
/// `approved` (the signal ids of a plan-approval statement) does not record.
pub fn not_approved(
    present: impl IntoIterator<Item = SignalId>,
    approved: &[String],
) -> Vec<SignalId> {
    let mut missing: Vec<SignalId> = present
        .into_iter()
        .filter(|id| APPROVAL_RECORDED.contains(id))
        .filter(|id| !approved.iter().any(|name| name == id.as_str()))
        .collect();
    missing.sort();
    missing.dedup();
    missing
}

/// The one step-to-phase table: each step with the fixed phase number and name that people
/// see, whatever steps the run skips. Session titles, the dashboard, pull request stats and
/// packets all read it. People learn these numbers, so never renumber a phase. P0 (triage)
/// and P2 (routing) have no step, because ADLC does both itself.
pub const PHASES: &[(&str, u8, &str)] = &[
    ("plan", 1, "Plan"),
    ("questions", 1, "Plan"),
    ("plan-approval", 1, "Plan"),
    ("premortem", 1, "Plan"),
    ("test-first", 3, "Test"),
    ("base-proof", 3, "Test"),
    ("minimal", 4, "Build"),
    ("build", 4, "Build"),
    ("static-checks", 4, "Build"),
    ("removal-check", 4, "Build"),
    ("advisory-check", 4, "Build"),
    ("mutation", 4, "Build"),
    ("review", 5, "Review"),
    ("second-opinion", 5, "Review"),
    ("measure", 5, "Review"),
    ("pull-request", 5, "Review"),
];

/// The phase number of a step, from [`PHASES`]. `None` for a step with no phase.
pub fn phase(step: &str) -> Option<u8> {
    PHASES
        .iter()
        .find(|(id, ..)| *id == step)
        .map(|(_, number, _)| *number)
}

/// The short name that people see next to a phase number, from [`PHASES`].
pub fn phase_name(phase: u8) -> Option<&'static str> {
    PHASES
        .iter()
        .find(|(_, number, _)| *number == phase)
        .map(|(.., name)| *name)
}

/// The label of a step's phase on every surface, such as `P4 Build`.
pub fn phase_label(step: &str) -> Option<String> {
    let number = phase(step)?;
    Some(format!("P{number} {}", phase_name(number)?))
}

/// The work of one step in a feedback round.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct RoundStep {
    pub id: String,
    /// `round` for real work sized to the round, `record` for a statement with no model call.
    pub work: String,
    /// `round-scope`, `carried`, `pr-level` or `unexplained`.
    pub reason: String,
}

/// The work of a feedback round: the scope size, its reviewers, whether the second opinion
/// runs, and a reason for each held step (contract §6, "Round scope").
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct RoundWork {
    pub size: String,
    pub reviewers: Vec<String>,
    pub second_opinion: String,
    pub steps: Vec<RoundStep>,
    pub unexplained: Vec<String>,
}

/// Size a feedback round's work to the round's own change. The pull request keeps its level
/// and every held step still records a statement on the new tree. The work inside the steps
/// follows the signals of the round's change and the carried risks (contract §6, "Round
/// scope").
#[allow(clippy::too_many_arguments)]
pub fn round_work(
    held: &[String],
    round: &SignalSet,
    carried: &SignalSet,
    carried_reviewers: &[String],
    pr: &SignalSet,
    bounded: bool,
    available: &[&str],
    prior_reviewers: &[String],
    prior_real_second: bool,
    fix_reviewers: &[String],
) -> RoundWork {
    let mut combined = round.clone();
    combined.merge(carried.iter().cloned());
    let scope = derive_bounded(&combined, available, bounded);
    let pr_derived = derive_bounded(pr, available, false);
    let carried_any = !carried.ids().is_empty() || !carried_reviewers.is_empty();
    let pr_second = pr_derived.steps.iter().any(|step| step == "second-opinion");
    let real_second = scope.size == "deep" || carried_any || (pr_second && !prior_real_second);
    let mut reviewers: std::collections::BTreeSet<String> =
        scope.reviewers.iter().cloned().collect();
    reviewers.extend(fix_reviewers.iter().cloned());
    reviewers.extend(carried_reviewers.iter().cloned());
    for id in &pr_derived.reviewers {
        if !prior_reviewers.iter().any(|prior| prior == id) {
            reviewers.insert(id.clone());
        }
    }
    if reviewers.is_empty() {
        reviewers.insert("correctness".into());
    }
    let mut steps = Vec::new();
    let mut unexplained = Vec::new();
    for id in held {
        let in_scope = scope.steps.iter().any(|step| step == id);
        let in_pr = pr_derived.steps.iter().any(|step| step == id);
        let reason = if id == "build" || in_scope {
            "round-scope"
        } else if in_pr {
            "pr-level"
        } else {
            unexplained.push(id.clone());
            "unexplained"
        };
        let (work, reason) = if id == "second-opinion" {
            if !real_second {
                ("record", "pr-level")
            } else if scope.size == "deep" {
                ("round", "round-scope")
            } else if carried_any {
                ("round", "carried")
            } else {
                ("round", "pr-level")
            }
        } else {
            ("round", reason)
        };
        steps.push(RoundStep {
            id: id.clone(),
            work: work.into(),
            reason: reason.into(),
        });
    }
    RoundWork {
        size: scope.size,
        reviewers: reviewers.into_iter().collect(),
        second_opinion: if real_second { "run" } else { "round-scoped" }.into(),
        steps,
        unexplained,
    }
}

/// The steps of a round after `held`: `build`, then each later check that `held` has and that
/// runs again after a build, in the fixed order, then the tail steps that `held` has. `table_has`
/// and `keep` filter the steps.
pub fn round(
    held: &[String],
    table_has: impl Fn(&str) -> bool,
    keep: impl Fn(&str) -> bool,
) -> Vec<String> {
    ORDER
        .iter()
        .chain(TAIL)
        .filter(|id| {
            keep(id)
                && table_has(id)
                && (**id == "build"
                    || (held.iter().any(|step| step == *id)
                        && (repeatable(id) || TAIL.contains(id))))
        })
        .map(|id| (*id).to_owned())
        .collect()
}

/// The schedule after a practice with a `plan` section raises its signal when the run has passed
/// `plan-approval` (contract §5, "A late practice"): the steps up to `open` stay, then
/// `plan-approval` again, then the round of `build`. `None` when `held` has no `plan-approval` at
/// or before `open`, or the table has none: the rule for a run with no passing approval applies.
pub fn after_late_practice(
    held: &[String],
    open: usize,
    table_has: impl Fn(&str) -> bool,
) -> Option<Vec<String>> {
    if !table_has("plan-approval") || !held.iter().take(open + 1).any(|id| id == "plan-approval") {
        return None;
    }
    let mut steps: Vec<String> = held.iter().take(open + 1).cloned().collect();
    steps.push("plan-approval".into());
    steps.extend(round(held, &table_has, |_| true));
    Some(steps)
}

/// Only build and checks of the final code may occur more than once.
pub fn repeatable(step: &str) -> bool {
    step == "build" || post_build(step)
}

/// Whether a run's schedule may hold `step` more than once. Besides the
/// repeatable steps, a late signal can reopen `plan-approval` (contract §5),
/// and each feedback round ends with the `pull-request` tail again (contract §6).
pub fn may_recur(step: &str) -> bool {
    repeatable(step) || step == "plan-approval" || TAIL.contains(&step)
}

fn post_build(step: &str) -> bool {
    matches!(
        step,
        "static-checks"
            | "removal-check"
            | "advisory-check"
            | "mutation"
            | "review"
            | "second-opinion"
            | "measure"
    )
}

/// Keep history stable and rebuild pending checks in the derived order.
pub fn reschedule(recorded: &[String], open: usize, derived: &[String]) -> Vec<String> {
    reschedule_with_build(recorded, open, derived, false)
}

pub fn reschedule_with_build(
    recorded: &[String],
    open: usize,
    derived: &[String],
    force_build: bool,
) -> Vec<String> {
    let boundary = open.saturating_add(1).min(recorded.len());
    let completed = &recorded[..boundary];
    let queued = &recorded[boundary..];
    let mut steps = completed.to_vec();
    let rebuild = completed.iter().any(|step| step == "build")
        && derived
            .iter()
            .position(|step| step == "build")
            .is_some_and(|build| derived[..build].iter().any(|step| !recorded.contains(step)));
    let mut pending = Vec::new();
    for step in derived {
        let not_passed = !completed.contains(step);
        // A feedback round queues the tail again after the tail has passed once.
        let already_queued =
            (repeatable(step) || TAIL.contains(&step.as_str())) && queued.contains(step);
        let build_again = step == "build" && (rebuild || force_build);
        let check_after_build = post_build(step) && pending.iter().any(|step| step == "build");
        if not_passed || already_queued || build_again || check_after_build {
            pending.push(step.clone());
        }
    }
    steps.extend(pending);
    steps
}
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct NotRun {
    pub step: String,
    pub reason: String,
}
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RunSteps {
    pub steps: Vec<String>,
    pub not_run: Vec<NotRun>,
    pub reviewers: Vec<String>,
    #[serde(deserialize_with = "deserialize_size")]
    pub size: String,
}

fn deserialize_size<'de, D: serde::Deserializer<'de>>(deserializer: D) -> Result<String, D::Error> {
    let size = String::deserialize(deserializer)?;
    Ok(adlc_ticket::canonical_size(&size).map_or_else(|| size.clone(), str::to_owned))
}

pub fn added_by(id: SignalId) -> &'static [&'static str] {
    match id {
        SignalId::BehaviorChange => &["premortem", "test-first", "mutation", "review"],
        SignalId::SensitiveCode => &["premortem", "plan-approval", "review", "second-opinion"],
        SignalId::TrustRootChange => &["plan-approval", "second-opinion"],
        SignalId::InstructionChange => &["plan-approval"],
        // An additive REVIEW.md change still needs the review eval of its team rules.
        SignalId::TeamRuleChange => &["review"],
        // A CODEOWNERS-only change: a person still approves, without a second opinion (contract §5).
        SignalId::OwnershipChange => &["plan-approval"],
        SignalId::UnclearRequest => &["questions", "plan-approval"],
        // A planner question needs the owner's answer and a plan approval. It says nothing
        // about risk, so it leaves the run level as it is (see [`level_effect`]).
        SignalId::OwnerDecision => &["questions", "plan-approval"],
        SignalId::Retroactive => &["plan-approval", "base-proof", "review"],
        // A changed existing test gets the tests reviewer. A plan that lists it under
        // `## Changed tests` needs plan approval by its own rule (contract §4, "Changed tests").
        // It keeps the `minimal` path: a test fix runs `review` after `static-checks`.
        SignalId::ExistingTestChange => &["review"],
        SignalId::OutsideDependency => &[],
        // A version-only change takes the `minimal` path, as a typo does, plus the advisory lookup
        // (contract §5, "`dependency-change`").
        SignalId::DependencyChange => &["advisory-check"],
        // Adds the `spec-diff` reviewer.
        SignalId::WideChange => &["review"],
        SignalId::WideChangeDeep => &["premortem", "review"],
        // Adds the `correctness` and `security` reviewers, who audit each added ignore.
        SignalId::LintIgnore => &["review"],
        // Adds the `tests` reviewer for an ignore in a pack test file.
        SignalId::TestLintIgnore => &["review"],
        // A change to adlc-next's own configuration or policy always needs a person (contract §12).
        SignalId::GatePolicyChange => &["plan-approval"],
        // A new test must not keep removed behavior alive.
        SignalId::Removal => &["removal-check"],
        // Adds the `tests` reviewer, who checks that the tests still run as before.
        SignalId::TestSetupChange => &["review"],
    }
}

/// What a signal does to the run level (contract §5, "Run levels"). The level describes risk,
/// so a signal that only asks for a decision has no effect.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LevelEffect {
    /// The signal leaves the level to the diff and to the other signals.
    None,
    /// The run is `full` at least: it cannot take the `light` path.
    AtLeastFull,
    /// The run is `deep`.
    Deep,
}

/// The level effect of a signal. Every signal declares one.
pub fn level_effect(id: SignalId) -> LevelEffect {
    match id {
        SignalId::SensitiveCode
        | SignalId::TrustRootChange
        | SignalId::OwnershipChange
        | SignalId::WideChangeDeep => LevelEffect::Deep,
        SignalId::InstructionChange
        | SignalId::UnclearRequest
        | SignalId::Retroactive
        | SignalId::WideChange
        | SignalId::GatePolicyChange => LevelEffect::AtLeastFull,
        SignalId::BehaviorChange
        | SignalId::TeamRuleChange
        | SignalId::OwnerDecision
        | SignalId::ExistingTestChange
        | SignalId::OutsideDependency
        | SignalId::DependencyChange
        | SignalId::LintIgnore
        | SignalId::TestLintIgnore
        | SignalId::Removal
        | SignalId::TestSetupChange => LevelEffect::None,
    }
}

#[derive(Serialize)]
pub struct Explanation {
    pub steps: Vec<serde_json::Value>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub reviewers: Vec<String>,
}

/// Explains recorded requirements without replacing the run's decisions with current defaults.
pub fn explain(
    id: SignalId,
    present: bool,
    recorded: &[String],
    not_run: &[NotRun],
    available: &[&str],
) -> Explanation {
    let reviewers = crate::reviewers::for_signal(id);
    let added = added_by(id);
    if added.is_empty() {
        return Explanation {
            steps: vec![],
            reviewers,
        };
    }
    let minimal = keeps_minimal(id);
    let steps = ORDER
        .iter()
        .filter(|step| {
            (!minimal && ["plan", "build"].contains(step))
                || added.contains(step)
                || (**step == "static-checks"
                    && (available.contains(step) || recorded.iter().any(|s| s == *step)))
        })
        .filter_map(|step| {
            if let Some(n) = not_run.iter().find(|n| n.step == *step) {
                return Some(serde_json::json!({"step":step,"state":"not-run","reason":n.reason}));
            }
            if recorded.iter().any(|s| s == *step) {
                return Some(serde_json::json!({"step":step,"state":"in-run"}));
            }
            if present {
                return None;
            }
            // An absent signal cannot add a step that this version lacks.
            Some(if available.contains(step) {
                serde_json::json!({"step":step,"state":"would-add"})
            } else {
                serde_json::json!({"step":step,"state":"not-run","reason":not_built(step)})
            })
        })
        .collect();
    Explanation { steps, reviewers }
}
/// Steps that check the committed change without a plan or a build. When a run's signals want only
/// these, it keeps the `minimal` path and runs them after `static-checks`, in [`ORDER`] (contract §6).
pub const AFTER_MINIMAL: &[&str] = &["advisory-check", "review", "measure"];

/// Whether signal `id` leaves the run on the `minimal` path. Test-only signals can add a
/// `tests` review without a plan.
pub fn keeps_minimal(id: SignalId) -> bool {
    added_by(id).iter().all(|step| {
        AFTER_MINIMAL.contains(step)
            && (*step != "review"
                || matches!(id, SignalId::ExistingTestChange | SignalId::TestLintIgnore))
    })
}

/// The reason of the `not-run` statement of a step that this version lacks.
pub fn not_built(step: &str) -> String {
    format!("{step} is not built in this version of adlc-next")
}
/// A provisional scope names concrete files in exactly one counted module, or in none when
/// every counted file is a move. The caller checks each file against its trusted view; manifests
/// must come from the run base and this scope.
///
/// `exists_at_base` tells whether a scope file exists in the run base. A planned file that is
/// absent there and has the file name of another planned file that exists there counts as a move
/// of that file, and a move has no module. The counted diff confirms it later.
pub fn bounded_scope(
    paths: &[String],
    rules: &crate::RepoRules,
    is_test: &dyn Fn(&str) -> bool,
    manifests: impl FnOnce(&mut crate::Diff) -> Option<std::collections::BTreeSet<String>>,
    valid_path: impl Fn(&str) -> bool,
    exists_at_base: impl Fn(&str) -> bool,
) -> (bool, Option<crate::WideCounts>) {
    if paths.is_empty()
        || paths.iter().any(|path| {
            path.is_empty()
                || path.starts_with('/')
                || path.ends_with('/')
                || path.contains(['*', '?', '[', '{', '\\'])
                || path.split('/').any(|part| matches!(part, "" | "." | ".."))
                || !valid_path(path)
        })
    {
        return (false, None);
    }
    let at_base: Vec<bool> = paths.iter().map(|path| exists_at_base(path)).collect();
    fn file_name(path: &str) -> &str {
        path.rsplit('/').next().unwrap_or(path)
    }
    let mut moves: Vec<(&String, &String)> = Vec::new();
    for (index, path) in paths.iter().enumerate() {
        if at_base[index] {
            continue;
        }
        let name = file_name(path);
        if let Some(other) = paths
            .iter()
            .zip(&at_base)
            .enumerate()
            .filter(|(other_index, _)| *other_index != index)
            .find_map(|(_, (other, &exists))| {
                (exists
                    && file_name(other) == name
                    && crate::production_path(other, rules, is_test)
                        == crate::production_path(path, rules, is_test)
                    && !moves.iter().any(|(_, used)| *used == other))
                .then_some(other)
            })
        {
            moves.push((path, other));
        }
    }
    let change = |path: &String| {
        let moved = moves.iter().find(|(to, _)| *to == path);
        crate::FileChange {
            path: path.clone(),
            status: match moved {
                Some((_, from)) => crate::Status::Renamed {
                    from: (*from).clone(),
                },
                None => crate::Status::Modified,
            },
            old: Some(if moved.is_some() { "same\n" } else { "old\n" }.into()),
            new: Some(if moved.is_some() { "same\n" } else { "new\n" }.into()),
            binary: false,
            mode_changed: false,
            symlink_changed: false,
            old_link: false,
            new_link: false,
            generated: false,
            same_bytes: moved.is_some(),
        }
    };
    let mut diff = crate::Diff {
        files: paths
            .iter()
            .filter(|path| !moves.iter().any(|(_, from)| from == path))
            .map(change)
            .collect(),
        ..Default::default()
    };
    let manifests = manifests(&mut diff);
    let counts = crate::wide_counts(&diff, rules, is_test, manifests.as_ref());
    (one_module(&counts, &diff, rules, is_test), Some(counts))
}

/// One counted module, or none when the diff holds a pure move (contract §5, "Run levels").
fn one_module(
    counts: &crate::WideCounts,
    diff: &crate::Diff,
    rules: &crate::RepoRules,
    is_test: &dyn Fn(&str) -> bool,
) -> bool {
    counts.modules == Some(1)
        || (counts.modules == Some(0) && crate::rules::wide::has_pure_move(diff, rules, is_test))
}

/// The facts of a diff that decide whether the counted diff confirms the provisional bounded
/// limit (contract §5, "Run levels"). ADLC records these facts when a limit raises the level.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LightFit {
    pub counts: crate::WideCounts,
    pub one_module: bool,
    pub wide: Vec<SignalId>,
    pub light_lines: u64,
}

impl LightFit {
    /// One counted module, or none when the diff holds a pure move; at most the `light` line
    /// limit; and no `wide-change` signal.
    pub fn fits(&self) -> bool {
        self.one_module && self.counts.lines <= self.light_lines && self.wide.is_empty()
    }
}

/// The counted diff facts that decide the bounded limit. The `light` line limit is the one
/// that applies to `rules`.
pub fn light_fit(
    diff: &crate::Diff,
    rules: &crate::RepoRules,
    is_test: &dyn Fn(&str) -> bool,
    manifests: Option<&std::collections::BTreeSet<String>>,
) -> LightFit {
    let counts = crate::wide_counts(diff, rules, is_test, manifests);
    let wide = crate::wide_signals(diff, rules, is_test, manifests)
        .into_iter()
        .map(|signal| signal.id)
        .collect();
    LightFit {
        one_module: one_module(&counts, diff, rules, is_test),
        counts,
        wide,
        light_lines: rules.light_lines(),
    }
}

/// Whether the counted diff confirms the provisional bounded limit.
pub fn bounded_diff(
    diff: &crate::Diff,
    rules: &crate::RepoRules,
    is_test: &dyn Fn(&str) -> bool,
    manifests: Option<&std::collections::BTreeSet<String>>,
) -> bool {
    light_fit(diff, rules, is_test, manifests).fits()
}

/// Whether signals permit the provisional bounded path: a behavior change and no signal that
/// raises the level (see [`level_effect`]). A signal that only asks for a decision does not.
pub fn bounded_signals(signals: &SignalSet) -> bool {
    signals.contains(SignalId::BehaviorChange)
        && signals
            .iter()
            .all(|signal| level_effect(signal.id) == LevelEffect::None)
}

/// Whether signals let a level ceiling keep the run `light` (contract §5, "Level ceilings"): a
/// behavior change with no gated signal. `wide-change` does not count; every other signal that
/// stops the light path does.
pub fn ceiling_signals(signals: &SignalSet) -> bool {
    bounded_signals(&signals.without(SignalId::WideChange))
}

/// The `light` schedule that a level ceiling keeps (contract §5, "Level ceilings"): the steps
/// and level of the light path without `wide-change`, with the reviewers of every signal.
pub fn derive_ceiling(signals: &SignalSet, available: &[&str]) -> RunSteps {
    let mut derived = derive_bounded(&signals.without(SignalId::WideChange), available, true);
    for reviewer in crate::reviewers::select(signals) {
        if !derived.reviewers.contains(&reviewer) {
            derived.reviewers.push(reviewer);
        }
    }
    derived.reviewers.sort();
    derived
}

/// Requirements that apply to every run of a size, independently of its signals.
pub struct SizeRequirements {
    pub size: &'static str,
    pub steps: &'static [&'static str],
    pub reviewers: &'static [&'static str],
}

pub const BOUNDED_MAX_LINES: u64 = 75;
pub const RUN_SIZE_EVIDENCE: &str = "run-size";
pub const RUN_SIZE_SCHEMA: &str = "adlc.run-size/1";

pub const SIZE_REQUIREMENTS: &[SizeRequirements] = &[
    SizeRequirements {
        size: "quick",
        steps: &[],
        reviewers: &[],
    },
    SizeRequirements {
        size: "light",
        steps: &["review"],
        reviewers: &["security"],
    },
    SizeRequirements {
        size: "full",
        steps: &["plan-approval", "review"],
        reviewers: &["security"],
    },
    SizeRequirements {
        size: "deep",
        steps: &["plan-approval", "review"],
        reviewers: &["security"],
    },
];

pub fn size_requirements(size: &str) -> Option<&'static SizeRequirements> {
    let size = adlc_ticket::canonical_size(size)?;
    SIZE_REQUIREMENTS
        .iter()
        .find(|requirements| requirements.size == size)
}

/// The ordering of recorded sizes, including historical names.
pub fn size_rank(size: &str) -> Option<usize> {
    let size = size_requirements(size)?.size;
    SIZE_REQUIREMENTS
        .iter()
        .position(|requirements| requirements.size == size)
}

pub fn derive(signals: &SignalSet, available: &[&str]) -> RunSteps {
    derive_bounded(signals, available, false)
}

/// `bounded` is provisional until a caller verifies the diff against the size limits.
pub fn derive_bounded(signals: &SignalSet, available: &[&str], bounded: bool) -> RunSteps {
    derive_at_least(signals, available, bounded, "quick")
}

/// Derive the schedule without dropping an earlier size requirement.
pub fn derive_at_least(
    signals: &SignalSet,
    available: &[&str],
    bounded: bool,
    previous: &str,
) -> RunSteps {
    derive_inner(signals, available, bounded, previous, true)
}

/// Remove the steps that a raise of the level after `build` does not add (contract §5,
/// "Run levels"). Other requirements of the higher level stay.
pub fn skip_after_build_raise(derived: &mut RunSteps) {
    derived
        .steps
        .retain(|step| !matches!(step.as_str(), "premortem" | "test-first"));
    derived
        .not_run
        .retain(|entry| !matches!(entry.step.as_str(), "premortem" | "test-first"));
}

/// Raise `derived` to the level of a repository floor (contract §5, "Level floors"). A floor
/// only raises: a level at or above it stays as it is. Returns the floor when it raised the level.
pub fn raise_to_floor(
    derived: &mut RunSteps,
    signals: &SignalSet,
    available: &[&str],
    floor: Option<&crate::LevelRule>,
) -> Option<crate::LevelRule> {
    let floor = floor?;
    if size_rank(&floor.level)? <= size_rank(&derived.size)? {
        return None;
    }
    *derived = derive_at_least(signals, available, false, &floor.level);
    Some(floor.clone())
}

/// The signal-only schedule used for certificates from older cores.
pub fn derive_legacy(signals: &SignalSet, available: &[&str]) -> RunSteps {
    derive_inner(signals, available, false, "quick", false)
}

fn derive_inner(
    signals: &SignalSet,
    available: &[&str],
    bounded: bool,
    previous: &str,
    size_requirements_enabled: bool,
) -> RunSteps {
    let previous = size_requirements(previous).unwrap_or(&SIZE_REQUIREMENTS[3]);
    let bounded =
        bounded && bounded_signals(signals) && size_rank(previous.size) <= size_rank("light");
    let mut wanted = vec![];
    for s in signals.iter() {
        wanted.extend_from_slice(added_by(s.id));
    }
    // A practice with a `measure` section adds its step and takes the run off the `minimal` path,
    // as `removal` does: a failed measurement needs a `build` to go back to (contract §11.2,
    // "Practices").
    let measured = signals.practices().any(|practice| practice.measure);
    if measured {
        wanted.push("measure");
    }
    // A practice that measures only at `static-checks` is the exception: its `fail` refuses
    // `static-checks` like any static check, so it needs no `build` to go back to. It keeps the
    // `minimal` path, unless a `review` could change the tree after `static-checks`.
    let measured_late = signals
        .practices()
        .any(|practice| practice.measure && !practice.static_only);
    // A practice with a `plan` section needs a plan and its approval, so it leaves the `minimal`
    // path too (contract §11.2, "The `plan` section").
    let planned = signals.practices().any(|practice| practice.plan);
    if planned {
        wanted.push("plan-approval");
    }
    // A practice with a `review` section adds `review` and one reviewer, and leaves the `minimal`
    // path, which has no review (contract §11.2, "The `review` section").
    let reviewed = signals.practices().any(|practice| practice.review);
    if reviewed {
        wanted.push("review");
    }
    let measured_late = measured_late || (measured && wanted.contains(&"review"));
    let minimal =
        !measured_late && !planned && !reviewed && signals.iter().all(|s| keeps_minimal(s.id));
    if signals.contains(SignalId::Retroactive) {
        wanted.retain(|step| *step != "test-first");
    }
    if bounded {
        wanted.retain(|step| !matches!(*step, "premortem" | "test-first"));
    }
    let size = if signals
        .iter()
        .any(|signal| level_effect(signal.id) == LevelEffect::Deep)
    {
        "deep"
    } else if minimal {
        "quick"
    } else if bounded {
        "light"
    } else {
        "full"
    };
    let size = if size_rank(previous.size) > size_rank(size) {
        previous.size
    } else {
        size
    };
    let minimal = minimal && size == "quick";
    let requirements = size_requirements(size).expect("derived size is known");
    let mut reviewers = crate::reviewers::select(signals);
    reviewers.extend(signals.practices().filter_map(PracticeSignal::reviewer_id));
    if size_requirements_enabled {
        wanted.extend_from_slice(requirements.steps);
        for reviewer in requirements.reviewers {
            if !reviewers.iter().any(|selected| selected == reviewer) {
                reviewers.push((*reviewer).into());
            }
        }
    }
    reviewers.sort();
    let mut out = RunSteps {
        steps: vec![],
        not_run: vec![],
        reviewers,
        size: size.into(),
    };
    if minimal {
        out.steps.push("minimal".into());
        if available.contains(&"static-checks") {
            out.steps.push("static-checks".into());
        }
        let after = ORDER
            .iter()
            .filter(|step| AFTER_MINIMAL.contains(step) && wanted.contains(step));
        for step in after {
            if available.contains(step) {
                out.steps.push((*step).into());
            } else {
                out.not_run.push(NotRun {
                    step: (*step).into(),
                    reason: not_built(step),
                });
            }
        }
        out.steps.extend(
            TAIL.iter()
                .filter(|step| available.contains(step))
                .map(|step| (*step).into()),
        );
        return out;
    }
    wanted.extend(["plan", "build"]);
    if available.contains(&"static-checks") {
        wanted.push("static-checks");
    }
    for step in ORDER {
        if wanted.contains(step) {
            if available.contains(step) {
                out.steps.push((*step).into());
            } else {
                out.not_run.push(NotRun {
                    step: (*step).into(),
                    reason: not_built(step),
                });
            }
        }
    }
    out.steps.extend(
        TAIL.iter()
            .filter(|step| available.contains(step))
            .map(|step| (*step).into()),
    );
    out
}
