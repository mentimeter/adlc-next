//! The review state machine. Only explicit `advance` calls perform work.
use crate::{
    Result,
    findings::Finding,
    packet::Packet,
    run::{self, Status},
    state::{self, Phase, RoundItem, State},
    verify::{self, Verdict},
};
use adlc_models::{ModelsConfig, Provider};
use serde_json::{Value, json};
use std::{
    collections::BTreeSet,
    io::Read,
    path::{Path, PathBuf},
};

pub const MAX_ANSWER_BYTES: usize = 64 * 1024;
/// Why `second-opinion` did not run on a harness without subagents.
pub const NO_SUBAGENTS: &str = "second-opinion not run: the harness reports no subagents, so it cannot dispatch the second-opinion reviewer. Ask the owner to stop this run and start a new one on a harness with subagents (stop it with the `confirm` action, kind `stop`).";
/// The `missingCapabilities` value of a statement whose fix no reviewer read.
pub const FIX_REVIEW: &str = "fix-review";
/// The `missingCapabilities` value of a statement whose step had a fix that failed its
/// checks, which ADLC reverted.
pub const FIX_REVERTED: &str = "fix-reverted";

#[cfg(test)]
mod run_data_tests {
    use super::*;

    #[test]
    fn every_answer_and_verdict_has_an_exempt_name() {
        for round in 1..=5 {
            assert!(crate::config::parse(&json!({"review":{"rounds":round}})).is_ok());
        }
        for round in 1..=u8::MAX {
            for id in crate::reviewers::all()
                .iter()
                .map(|reviewer| reviewer.id.as_str())
                .chain(["second-opinion", crate::dismissal::ROLE])
            {
                let path = answer_path("T-1", round, id);
                assert!(
                    adlc_evidence::run_data::listed(path.rsplit('/').next().unwrap()),
                    "{path}"
                );
                assert!(
                    adlc_evidence::run_data::exempt(
                        "T-1",
                        path.as_bytes(),
                        b"000000",
                        b"100644",
                        &[]
                    ),
                    "{path}"
                );
            }
        }
        for id in [
            "review-fix1",
            "review-fix255",
            "second-opinion-fix1",
            "second-opinion-fix2",
        ] {
            let path = answer_path("T-1", 1, id);
            assert!(
                adlc_evidence::run_data::listed(path.rsplit('/').next().unwrap()),
                "{path}"
            );
        }
        for name in [
            "review-r0-security.json",
            "review-r256-security.json",
            "review-r06-security.json",
            "review-r+6-security.json",
            "review-r 6-security.json",
            "review-r1-review-fix0.json",
            "review-r1-review-fix01.json",
            "review-r1-review-fix.json",
            "review-r1-review-fix1x.json",
            "review-r1-fix1.json",
        ] {
            assert!(!adlc_evidence::run_data::listed(name), "{name}");
        }
        for kind in [Kind::Review, Kind::SecondOpinion] {
            assert!(adlc_evidence::run_data::listed(
                &kind.file("-verdicts.json")
            ));
            let path = format!(".adlc/changes/T-1/{}", kind.file("-verdicts.json"));
            assert!(
                adlc_evidence::run_data::exempt("T-1", path.as_bytes(), b"000000", b"100644", &[]),
                "{path}"
            );
        }
        assert!(crate::config::parse(&json!({"review":{"rounds":6}})).is_err());
    }
}

#[cfg(test)]
mod removal_confirmation_tests {
    use super::*;
    use adlc_models::ModelsConfig;
    use adlc_review_fixtures::review_support::{RUN, Repo, finished, git};
    use serde_json::json;

    fn context<'a>(repo: &'a Repo, config: &'a ModelsConfig) -> Context<'a> {
        Context {
            top: &repo.top,
            run_dir: &repo.dir,
            run: RUN,
            folder: RUN,
            base: &repo.base,
            reviewers: vec!["correctness".into(), "tests".into()],
            may_write: vec!["src/**".into()],
            frozen: vec![],
            changed_checks: vec![],
            plan_warnings: vec![],
            deferred_checks: vec![],
            fix_size: None,
            eval: false,
            signals: vec!["behavior-change".into()],
            config,
            provider: None,
            autofix: Default::default(),
            covered: None,
            production: None,
        }
    }

    fn answer(repo: &Repo, round: u32, id: &str, value: serde_json::Value) {
        repo.write(
            &format!(".adlc/changes/{RUN}/review-r{round}-{id}.json"),
            &finished(value).to_string(),
        );
    }

    fn commit(repo: &Repo, path: &str, text: &str) {
        repo.write(path, text);
        git(&repo.top, &["add", "--", path]);
        git(
            &repo.top,
            &["commit", "--no-gpg-sign", "-qm", &format!("Add {path}")],
        );
    }

    fn waits_for(result: Result<Action>, id: &str) {
        match result {
            Ok(Action::WaitingForReviewers { message, .. }) => assert!(
                message.contains(&format!("reviewer.{id} has not answered")),
                "{message}"
            ),
            other => panic!("a partial set must wait for reviewers: {other:?}"),
        }
    }

    #[test]
    fn tests_reviewer_gets_h_relative_branch_test_diff_and_removal_records() {
        let repo = Repo::default();
        let test = "#[test]\nfn answer() {}\n#[test]\nfn stays() {}\n";
        commit(&repo, "tests/behavior.rs", test);
        let recorded = git(&repo.top, &["rev-parse", "HEAD"]);
        let blob = git(
            &repo.top,
            &["rev-parse", &format!("{recorded}:tests/behavior.rs")],
        );
        repo.write(
            &format!(".adlc/changes/{RUN}/ticket.json"),
            &json!({"retroactive":{"head":recorded}}).to_string(),
        );
        commit(&repo, "tests/behavior.rs", "#[test]\nfn stays() {}\n");
        let removing = git(&repo.top, &["rev-parse", "HEAD"]);
        let records = json!({
            "schema": "adlc.test-removals/1",
            "removals": [{
                "path": "tests/behavior.rs",
                "test": "answer",
                "blob": blob,
                "commit": removing,
                "base": {"result": "passed", "log": "test answer ... ok"},
                "head": {"result": "absent", "log": "no test named answer"},
                "reason": {"kind": "duplicate", "detail": "It duplicates stays."},
                "replacement": {"path": "tests/behavior.rs", "test": "stays"}
            }]
        });
        repo.write(
            &format!(".adlc/changes/{RUN}/test-removals.json"),
            &records.to_string(),
        );
        let config = ModelsConfig::builtin();
        assert_eq!(advance(&context(&repo, &config)).unwrap(), Action::Continue);
        let ctx = context(&repo, &config);
        for id in ["correctness", "tests"] {
            let packet =
                std::fs::read_to_string(repo.dir.join(format!("review-packet-{id}.txt"))).unwrap();
            let (instructions, data) = packet.split_once(crate::packet::DATA_HEADER).unwrap();
            let data: serde_json::Value = serde_json::from_str(data).unwrap();
            if id == "tests" {
                assert_eq!(data["branchTestRemovals"], records["removals"], "{data}");
                let changes = data["branchTestChanges"].as_array().unwrap();
                assert_eq!(changes.len(), 1, "{data}");
                assert_eq!(changes[0]["path"], "tests/behavior.rs");
                assert_eq!(changes[0]["blobAtHead"], blob);
                let diff = changes[0]["diff"].as_str().unwrap();
                assert!(diff.contains("-fn answer()"), "{diff}");
                assert!(
                    instructions.contains("Only when `branchTestRemovals` is present"),
                    "{instructions}"
                );
            } else {
                assert!(data.get("branchTestRemovals").is_none(), "{data}");
                assert!(data.get("branchTestChanges").is_none(), "{data}");
                assert!(
                    !instructions.contains("Only when `branchTestRemovals` is present"),
                    "{instructions}"
                );
            }
        }
        answer(&repo, 1, "correctness", json!({"findings":[]}));
        waits_for(advance(&ctx), "tests");
        answer(&repo, 1, "tests", json!({"findings":[]}));
        let error = advance(&ctx).unwrap_err();
        assert!(error.contains("did not confirm"), "{error}");
        answer(
            &repo,
            1,
            "tests",
            json!({
                "findings": [],
                "removalConfirmations": [{
                    "path": "tests/behavior.rs",
                    "test": "answer",
                    "confirmed": false,
                    "reason": "Coverage drops."
                }]
            }),
        );
        let error = advance(&ctx).unwrap_err();
        assert!(error.contains("did not confirm"), "{error}");
        answer(
            &repo,
            1,
            "tests",
            json!({
                "findings": [],
                "removalConfirmations": [{
                    "path": "tests/behavior.rs",
                    "test": "answer",
                    "confirmed": true,
                    "reason": "The other test checks the same answer."
                }]
            }),
        );
        assert_eq!(advance(&ctx).unwrap(), Action::Pass);
        let state = state::load(&repo.dir).unwrap().unwrap();
        assert!(
            state
                .results
                .iter()
                .any(|result| result.id == "tests" && result.removal_confirmations.len() == 1),
            "{state:?}"
        );
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    Review,
    SecondOpinion,
}
impl Kind {
    pub fn id(self) -> &'static str {
        match self {
            Self::Review => "review",
            Self::SecondOpinion => "second-opinion",
        }
    }
    pub fn title(self) -> &'static str {
        match self {
            Self::Review => "Review",
            Self::SecondOpinion => "Second-opinion",
        }
    }
    pub fn file(self, suffix: &str) -> String {
        format!("{}{suffix}", self.id())
    }
    /// The letter of this step's stable finding ids: `R` for `review`, `S` for
    /// `second-opinion`.
    pub fn id_prefix(self) -> &'static str {
        match self {
            Self::Review => "R",
            Self::SecondOpinion => "S",
        }
    }
    pub fn for_step(id: &str) -> Self {
        if id == "second-opinion" {
            Self::SecondOpinion
        } else {
            Self::Review
        }
    }
}
// Keep the review-only entry points source-compatible. Both runners use this
// context internally, so file names and handoffs always follow the same kind.
struct StepContext<'a, 'b> {
    inputs: &'a Context<'b>,
    kind: Kind,
    approved_plan: Option<&'a adlc_ticket::approval::Covered>,
    check_tests: Option<&'a CheckTests<'a>>,
    reopen: bool,
    /// The harness reports the holder's subagent calls. Then `done` takes a reviewer answer
    /// or a verdict file only after such a call for that role.
    dispatch_proof: bool,
    /// The harness runs subagents. Without them, `second-opinion` does not run and no one
    /// checks a dismissal, as in a run without a provider key before.
    subagents: bool,
}
/// What the run's harness reports (contract §8).
#[derive(Debug, Clone, Copy)]
pub struct Harness {
    /// It reports the holder's subagent calls: `toolHook` and `subagents`.
    pub dispatch_proof: bool,
    /// It runs subagents.
    pub subagents: bool,
}
type CheckTests<'a> = dyn Fn(u8, &[String]) -> Result<()> + 'a;
/// The `review.maxReopens` of the run base, default 2.
fn max_reopens(ctx: &StepContext) -> Result<u8> {
    Ok(crate::config::at_tree(ctx.top, ctx.base, "base")?.max_reopens)
}
/// The `review.timeoutSeconds` of the run base, default 600.
fn timeout_seconds(ctx: &StepContext) -> Result<u64> {
    Ok(crate::config::at_tree(ctx.top, ctx.base, "base")?.timeout_seconds)
}
/// The packet of a round: a reopened round leaves out every path under `.adlc/` except a
/// living spec, so run data and earlier verdicts never reach a fresh reviewer.
fn packet_from(ctx: &StepContext, state: &State, from: &str) -> Result<Packet> {
    if state.round > 1 {
        Packet::between_without_core(
            ctx.top,
            ctx.base,
            from,
            &state.to,
            (ctx.run, ctx.folder),
            state.round,
            &state.documents_from,
        )
    } else {
        Packet::between(
            ctx.top,
            ctx.base,
            from,
            &state.to,
            (ctx.run, ctx.folder),
            state.round,
            &state.documents_from,
        )
    }
}
fn round_packet(ctx: &StepContext, state: &State, from: &str) -> Result<Packet> {
    packet_from(ctx, state, from)
}
/// Whether any changed path is a test file of a built-in pack or a common test folder.
fn changes_test(paths: &[String]) -> bool {
    let packs = adlc_pack_model::manifest::builtin();
    paths.iter().any(|path| {
        packs
            .as_ref()
            .is_ok_and(|packs| packs.iter().any(|pack| pack.is_test(path)))
            || path == "tests"
            || path.starts_with("tests/")
            || path == "__tests__"
            || path.starts_with("__tests__/")
    })
}
impl<'b> std::ops::Deref for StepContext<'_, 'b> {
    type Target = Context<'b>;
    fn deref(&self) -> &Self::Target {
        self.inputs
    }
}

pub struct Context<'a> {
    pub top: &'a Path,
    pub run_dir: &'a Path,
    pub run: &'a str,
    /// The name of the run's folder under `.adlc/changes/` (contract §2, "Run folders").
    pub folder: &'a str,
    pub base: &'a str,
    pub reviewers: Vec<String>,
    pub may_write: Vec<String>,
    pub frozen: Vec<String>,
    /// The Appendix checks, and the files that they run, that changed after the plan
    /// approval, one line each, for the packet.
    pub changed_checks: Vec<String>,
    /// The best-effort plan warnings for the review packet.
    pub plan_warnings: Vec<String>,
    /// The slow Appendix checks that have not run yet.
    pub deferred_checks: Vec<String>,
    pub signals: Vec<String>,
    pub config: &'a ModelsConfig,
    pub provider: Option<&'a dyn Provider>,
    /// The run's `review.autofix` level, fixed at run start.
    pub autofix: crate::config::Autofix,
    /// Reads the plan that the owner approved as it stands: `Ok(None)` when there is none, and
    /// an error when ADLC cannot read it. ADLC checks the `approved` quote of each
    /// `design-change` witness against it. Without a reader, no witness counts.
    pub covered: Option<PlanReader<'a>>,
    /// Whether a path is production code (contract §5, "Review findings that raise the level").
    /// Only a confirmed tag on a production path raises the level. `None` counts every path as
    /// production code.
    pub production: Option<PathCheck<'a>>,
    /// Sizes the diff of a fix from the tree before it to the tree after it. `None` counts the
    /// diff as full, so `reviewer.fix` runs.
    pub fix_size: Option<FixSizer<'a>>,
    /// The run is an eval run. A fix review never runs in an eval.
    pub eval: bool,
}
/// See [`Context::fix_size`].
pub type FixSizer<'a> = &'a dyn Fn(&str, &str) -> crate::fix_review::FixDelta;
/// See [`Context::covered`]. The step calls it only when the verifier has work.
pub type PlanReader<'a> =
    &'a dyn Fn() -> std::result::Result<Option<adlc_ticket::approval::Covered>, String>;
/// See [`Context::production`].
pub type PathCheck<'a> = &'a dyn Fn(&str) -> bool;
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Action {
    Pass,
    Continue,
    Waiting(String),
    StaleVerdict {
        message: String,
        next: String,
    },
    /// Some waiting reviewers have not answered, and every answer on disk is valid. `done`
    /// refuses with this message and next action, as a wait: it takes no answer.
    WaitingForReviewers {
        message: String,
        next: String,
    },
    /// `done` refuses with this message and this next action.
    Refused {
        message: String,
        next: String,
    },
    Owner(String),
    NotRun,
    Failed,
}
/// Review facts only. ADLC binds these to HEAD and signs the statement.
pub struct Terminal {
    pub result: adlc_evidence::StepResult,
    pub reviewers: Vec<adlc_evidence::Reviewer>,
    pub evidence: Vec<adlc_evidence::EvidenceRef>,
    pub missing_capabilities: Vec<String>,
    pub reviewed_tree: String,
    pub notice: Option<String>,
    /// The `review.autofix` level that the step used. The statement records it.
    pub autofix: crate::config::Autofix,
}
pub struct Handoff {
    pub role: String,
    pub brief: String,
    pub file: PathBuf,
    /// The gateway model that the handoff names itself, such as the cheap reviewer model of a
    /// review eval trial. `None` lets ADLC choose the role's model.
    pub model: Option<String>,
    /// The effort that the handoff names itself, such as the effort of the fix review tier.
    /// `None` lets ADLC choose the role's effort.
    pub effort: Option<String>,
}
pub fn dispatch(dir: &Path) -> Result<Option<Handoff>> {
    dispatch_kind(dir, Kind::Review)
}
pub fn dispatch_kind(dir: &Path, kind: Kind) -> Result<Option<Handoff>> {
    let Some(mut state) = state::load_kind(dir, kind)? else {
        return Ok(None);
    };
    if state.phase == Phase::Answering {
        if !expire_timeouts(&mut state, dir, kind, adlc_base::clock::now_ms()).is_empty() {
            state::save_kind(dir, &state, kind)?;
        }
        return Ok(reviewer_handoffs(dir, &state).into_iter().next());
    }
    if evaluates(&state)
        && let Some(handoff) = eval_handoffs(dir, kind)?.into_iter().next()
    {
        return Ok(Some(handoff));
    }
    if state.phase == Phase::Dismissing {
        let file = dir.join(packet_file(crate::dismissal::ROLE));
        return Ok(Some(Handoff {
            role: format!("reviewer.{}", crate::dismissal::ROLE),
            brief: crate::dismissal::HARNESS_BRIEF
                .replace("{packet}", &file.display().to_string())
                .replace("{round}", &state.round.to_string()),
            file,
            model: None,
            effort: None,
        }));
    }
    if state.phase == Phase::FixReviewing {
        let check = state.fix_check.as_ref().ok_or_else(|| {
            "The saved fix review has no diff to review. Restore the saved run state, then call done."
                .to_string()
        })?;
        let file = dir.join(packet_file(crate::fix_review::ROLE));
        let id = crate::fix_review::answer_id(kind.id(), check.pass);
        let brief = crate::fix_review::HARNESS_BRIEF
            .replace("{packet}", &file.display().to_string())
            .replace("{round}", &state.round.to_string())
            .replace("{id}", &id);
        return Ok(Some(Handoff {
            role: format!("reviewer.{}", crate::fix_review::ROLE),
            brief,
            file,
            model: check.model.clone(),
            effort: check.effort.clone(),
        }));
    }
    let (role, brief) = match state.phase {
        Phase::Verifying => ("verifier", verify::brief(state.design_changes)),
        Phase::Fixing => {
            let mut brief = crate::fix::BRIEF.to_string();
            if state.final_fix {
                brief.push_str(FINAL_FIX_RULE);
            }
            ("fixer", brief)
        }
        _ => return Ok(None),
    };
    let brief = brief
        .replace("review-findings.json", &kind.file("-findings.json"))
        .replace("review-verdicts.json", &kind.file("-verdicts.json"))
        .replace("review-fixes.json", &kind.file("-fixes.json"));
    let mut brief = format!(
        "{brief}\nRead findings from `{}`.",
        dir.join(kind.file("-findings.json")).display()
    );
    if state.phase == Phase::Fixing
        && let Some(failure) = rerun_failure(dir, kind)?
    {
        brief.push_str(&format!(
            " ADLC's test rerun after the last fix failed: {failure}"
        ));
        brief.push_str(&crate::fix::fails_checks_rule(&kind.file("-fixes.json")));
    }
    if state.phase == Phase::Verifying {
        brief.push_str(&format!(
            " Write verifier output to `.adlc/changes/{{folder}}/{}`, not ADLC's state folder.",
            kind.file("-verdicts.json")
        ));
    }
    if state.phase == Phase::Fixing {
        brief.push_str(&format!(
            " Write a fixer reply to `.adlc/changes/{{folder}}/{}` only when you leave a finding, not ADLC's state folder. When you fixed every finding, write no reply file.",
            kind.file("-fixes.json")
        ));
    }
    Ok(Some(Handoff {
        role: role.into(),
        brief,
        file: dir.join(kind.file("-findings.json")),
        model: None,
        effort: None,
    }))
}
/// The sentence that the fixer brief adds for the final loop of a fix review whose findings
/// are only Low.
const FINAL_FIX_RULE: &str = " This is the final fix of the fix review loop. For a Low finding, fix it only if you believe it is a real problem. Leave the others as they are; ADLC ends the loop after this fix.";

/// Whether the step waits for the answers of an open review eval batch.
pub fn eval_waits(dir: &Path, kind: Kind) -> Result<bool> {
    Ok(match state::load_kind(dir, kind)? {
        Some(state) if evaluates(&state) => !eval_handoffs(dir, kind)?.is_empty(),
        _ => false,
    })
}
/// Whether the step may wait for a review eval: it passed, or the owner accepted it.
fn evaluates(state: &State) -> bool {
    state.phase == Phase::Passed || (state.phase == Phase::Owner && state.accepted)
}
/// The reviewer dispatches of the open review eval batch (contract §11.2, "Review eval in a
/// run"). `{folder}` in each brief stays for the caller to fill.
fn eval_handoffs(dir: &Path, kind: Kind) -> Result<Vec<Handoff>> {
    Ok(crate::eval_harness::dispatches(dir, "{folder}", kind)?
        .into_iter()
        .map(|dispatch| Handoff {
            role: dispatch.role,
            brief: dispatch.brief,
            file: dispatch.file,
            model: Some(dispatch.model).filter(|model| !model.is_empty()),
            effort: None,
        })
        .collect())
}
/// Every reviewer dispatch of the round that waits for answers, one handoff each, in
/// reviewer order. The main agent dispatches them in parallel. Empty in any other phase.
pub fn reviewer_dispatches_kind(dir: &Path, kind: Kind) -> Result<Vec<Handoff>> {
    Ok(match state::load_kind(dir, kind)? {
        Some(mut state) if state.phase == Phase::Answering => {
            if !expire_timeouts(&mut state, dir, kind, adlc_base::clock::now_ms()).is_empty() {
                state::save_kind(dir, &state, kind)?;
            }
            reviewer_handoffs(dir, &state)
        }
        Some(state) if evaluates(&state) => eval_handoffs(dir, kind)?,
        Some(_) => vec![],
        None => vec![],
    })
}
fn reviewer_handoffs(dir: &Path, state: &State) -> Vec<Handoff> {
    waiting_reviewers(state)
        .into_iter()
        .filter(|id| !state.staged.contains(id))
        .map(|id| {
            let file = dir.join(packet_file(&id));
            Handoff {
                role: format!("reviewer.{id}"),
                brief: run::HARNESS_BRIEF
                    .replace("{packet}", &file.display().to_string())
                    .replace("{round}", &state.round.to_string())
                    .replace("{id}", &id),
                file,
                model: state.active_fallbacks.get(&id).cloned().or_else(|| {
                    (id == "second-opinion")
                        .then(|| state.harness_model.clone())
                        .flatten()
                }),
                effort: None,
            }
        })
        .collect()
}
fn packet_file(id: &str) -> String {
    format!("review-packet-{id}.txt")
}
/// The files a review step may write. `folder` names the run folder under `.adlc/changes`.
pub fn may_write(dir: &Path, folder: &str) -> Result<Vec<String>> {
    may_write_kind(dir, folder, Kind::Review)
}
pub fn may_write_kind(dir: &Path, folder: &str, kind: Kind) -> Result<Vec<String>> {
    Ok(match state::load_kind(dir, kind)? {
        Some(state) if evaluates(&state) => crate::eval_harness::may_write(dir, folder, kind)?,
        Some(state) if state.phase == Phase::Answering => waiting_reviewers(&state)
            .iter()
            .map(|id| answer_path(folder, state.round, id))
            .collect(),
        Some(state) if state.phase == Phase::Fixing => {
            with_fix_reply(state.may_write, fix_reply_path(folder, kind))
        }
        Some(state) if state.phase == Phase::FixReviewing => state
            .fix_check
            .as_ref()
            .map(|check| {
                vec![answer_path(
                    folder,
                    state.round,
                    &crate::fix_review::answer_id(kind.id(), check.pass),
                )]
            })
            .unwrap_or_default(),
        Some(state) if state.phase == Phase::Dismissing => {
            vec![answer_path(folder, state.round, crate::dismissal::ROLE)]
        }
        Some(state) if state.phase == Phase::Verifying => {
            vec![format!(
                ".adlc/changes/{folder}/{}",
                kind.file("-verdicts.json")
            )]
        }
        _ => vec![],
    })
}
/// A restore that an answer refusal asks for, bound to its round and reviewed tree.
#[derive(serde::Serialize, serde::Deserialize)]
struct Restore {
    round: u8,
    source: String,
    paths: Vec<String>,
    add: Vec<String>,
    commit: Vec<String>,
}
fn restore_file(kind: Kind) -> String {
    kind.file("-restore.json")
}
/// The restore that the open answer refusal asks for. `None` in any other
/// phase, round or reviewed tree, and when the record cannot be read.
pub fn pending_restore_kind(
    dir: &Path,
    kind: Kind,
) -> Result<Option<adlc_paths::restore::PendingRestore>> {
    let Some(state) = state::load_kind(dir, kind)? else {
        return Ok(None);
    };
    if state.phase != Phase::Answering {
        return Ok(None);
    }
    let Ok(bytes) = std::fs::read(dir.join(restore_file(kind))) else {
        return Ok(None);
    };
    Ok(serde_json::from_slice::<Restore>(&bytes)
        .ok()
        .filter(|restore| restore.round == state.round && restore.source == state.to)
        .map(|restore| adlc_paths::restore::PendingRestore {
            source: restore.source,
            paths: restore.paths,
            add: restore.add,
            commit: restore.commit,
        }))
}
fn clear_restore(dir: &Path, kind: Kind) -> Result<()> {
    match std::fs::remove_file(dir.join(restore_file(kind))) {
        Err(error) if error.kind() != std::io::ErrorKind::NotFound => Err(format!(
            "Cannot remove {}. Make the run folder writable, then call done.",
            restore_file(kind)
        )),
        _ => Ok(()),
    }
}
pub fn frozen_kind(dir: &Path, folder: &str, kind: Kind) -> Result<Vec<String>> {
    Ok(state::load_kind(dir, kind)?
        .map(|state| frozen_for(&state, folder))
        .unwrap_or_default())
}
fn frozen_for(state: &State, folder: &str) -> Vec<String> {
    let mut frozen = state.frozen.clone();
    if matches!(state.phase, Phase::Verifying | Phase::Fixing) {
        frozen.push(format!(".adlc/changes/{folder}/review-r*-*.json"));
    }
    frozen
}
fn model_file(round: u8, id: &str) -> String {
    format!("review-model-r{round}-{id}.json")
}
/// Record the mapped gateway model in the reviewer dispatch ADLC issued: a reviewer or
/// `second-opinion` whose answer is due, or the dismissal check.
pub fn record_harness_model(dir: &Path, kind: Kind, id: &str, model: Option<&str>) -> Result<()> {
    let Some(state) = state::load_kind(dir, kind)? else {
        return Ok(());
    };
    let due = match state.phase {
        Phase::Answering => {
            waiting_reviewers(&state)
                .iter()
                .any(|waiting| waiting == id)
                && (crate::reviewers::all().iter().any(|spec| spec.id == id)
                    || crate::reviewers::is_practice_id(id)
                    || (kind == Kind::SecondOpinion && id == "second-opinion"))
        }
        Phase::Dismissing => id == crate::dismissal::ROLE,
        Phase::FixReviewing => id == crate::fix_review::ROLE,
        _ => false,
    };
    if due {
        let key = if state.phase == Phase::FixReviewing {
            let pass = state.fix_check.as_ref().map_or(1, |check| check.pass);
            crate::fix_review::answer_id(kind.id(), pass)
        } else {
            id.to_owned()
        };
        state::write(dir, &model_file(state.round, &key), &model)?;
    }
    Ok(())
}
fn harness_model(dir: &Path, round: u8, id: &str) -> Result<Option<String>> {
    match std::fs::read(dir.join(model_file(round, id))) {
        Ok(bytes) => serde_json::from_slice(&bytes).map_err(|_| {
            "Invalid reviewer model record. Restore the saved run state, then call done.".into()
        }),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(_) => Err(
            "Cannot read reviewer model record. Make the run folder readable, then call done."
                .into(),
        ),
    }
}
fn issued_file(kind: Kind, round: u8, role: &str) -> String {
    format!("{}-issued-r{round}-{role}.json", kind.id())
}
/// Record that the holder made an allowed subagent call while the step waited for `role`:
/// `reviewer.<id>` for a reviewer whose answer is due, or `verifier`. The record is kept
/// for the round. It shows that a subagent call was made. It does not show that the
/// subagent wrote the file, or which model ran.
/// Moves a passed review of `kind` from the reviewed tree `reviewed` to `replay`, so that the
/// next reopened round diffs from `replay`. A feedback round after an update merge uses it: the
/// replay is the certified change on the newest merged default-branch commit, so the round
/// reviews only its own change (contract §6, "Commits made after the certificate").
///
/// Returns whether it moved the review. A review that is not passed, or whose tree differs from
/// `reviewed` in more than run data, stays as it is.
pub fn move_passed_tree(
    top: &Path,
    run_dir: &Path,
    run: &str,
    base: &str,
    kind: Kind,
    reviewed: &str,
    replay: &str,
) -> Result<bool> {
    let Some(mut state) = state::load_kind(run_dir, kind)? else {
        return Ok(false);
    };
    if state.phase != Phase::Passed
        || state.to == replay
        || adlc_evidence::run_data::trees_differ(top, run, &state.to, reviewed)
            .map_err(|e| format!("{} {}", e.message, e.next))?
    {
        return Ok(false);
    }
    pin_tree(top, run, base, kind, &mut state, replay)?;
    state.to = replay.to_owned();
    state::save_kind(run_dir, &state, kind)?;
    Ok(true)
}
/// The ids of the findings that a certified feedback round fixed: the `ids` of ADLC's
/// `fixed-findings.json` in the run folder (contract §6, "Review: findings the run does not
/// fix"). Empty when the file is absent or unreadable.
fn round_fixed(run_dir: &Path) -> Vec<String> {
    std::fs::read(run_dir.join("fixed-findings.json"))
        .ok()
        .and_then(|bytes| serde_json::from_slice::<Value>(&bytes).ok())
        .filter(|record| record["schema"] == "adlc.fixed-findings/1")
        .and_then(|record| serde_json::from_value(record["ids"].clone()).ok())
        .unwrap_or_default()
}
/// The one reviewer of a resolution round.
pub const RESOLUTION_REVIEWER: &str = "correctness";
/// Marks the next reopened round of a passed step as a resolution round, or not: one reviewer
/// reads only the resolution, and a confirmed finding goes to the owner, not to a fixer
/// (contract §6, "Conflict resolutions after the certificate"). Returns whether the step has a
/// saved state.
pub fn set_resolution(run_dir: &Path, kind: Kind, resolution: bool) -> Result<bool> {
    let Some(mut state) = state::load_kind(run_dir, kind)? else {
        return Ok(false);
    };
    if state.resolution != resolution {
        state.resolution = resolution;
        state::save_kind(run_dir, &state, kind)?;
    }
    Ok(true)
}
pub fn record_dispatch_issued(dir: &Path, kind: Kind, role: &str) -> Result<()> {
    let Some(state) = state::load_kind(dir, kind)? else {
        return Ok(());
    };
    let waits_for = match state.phase {
        Phase::Answering => waiting_reviewers(&state)
            .iter()
            .any(|id| role.strip_prefix("reviewer.") == Some(id.as_str())),
        Phase::Verifying => role == "verifier",
        _ => false,
    };
    if waits_for {
        state::write(dir, &issued_file(kind, state.round, role), &true)?;
    }
    Ok(())
}
/// Record the holder's allowed subagent call while reviewers answer. `call` is the call's
/// arguments as text. The call counts for the one waiting reviewer whose packet file it
/// names. A call that names no such packet, or more than one, counts for the first waiting
/// reviewer that has no call yet. So each reviewer needs its own call, in any order.
pub fn record_reviewer_call(dir: &Path, kind: Kind, call: &str) -> Result<()> {
    let Some(state) = state::load_kind(dir, kind)? else {
        return Ok(());
    };
    if state.phase != Phase::Answering {
        return Ok(());
    }
    let waiting = waiting_reviewers(&state);
    let named = waiting
        .iter()
        .filter(|id| call.contains(&packet_file(id)))
        .collect::<Vec<_>>();
    let id = match named.as_slice() {
        [id] => Some(*id),
        _ => waiting
            .iter()
            .find(|id| !issued_record(dir, kind, state.round, &format!("reviewer.{id}"))),
    };
    match id {
        Some(id) => record_dispatch_issued(dir, kind, &format!("reviewer.{id}")),
        None => Ok(()),
    }
}
/// Forget an earlier call for `role` in this round, when the step starts to wait for it. So
/// a call from before an owner restart does not count for the new round.
fn clear_dispatch_issued(ctx: &StepContext, round: u8, role: &str) -> Result<()> {
    match std::fs::remove_file(ctx.run_dir.join(issued_file(ctx.kind, round, role))) {
        Err(error) if error.kind() != std::io::ErrorKind::NotFound => Err(
            "Cannot clear an earlier dispatch record. Make the run folder writable, then call done."
                .into(),
        ),
        _ => Ok(()),
    }
}
/// Whether the step may take the file that `role` writes in this round. A record that is
/// missing, unreadable or not the value that ADLC wrote never counts as present.
fn dispatch_issued(ctx: &StepContext, round: u8, role: &str) -> bool {
    !ctx.dispatch_proof || issued_record(ctx.run_dir, ctx.kind, round, role)
}
fn issued_record(dir: &Path, kind: Kind, round: u8, role: &str) -> bool {
    std::fs::read(dir.join(issued_file(kind, round, role)))
        .ok()
        .and_then(|bytes| serde_json::from_slice::<bool>(&bytes).ok())
        == Some(true)
}
fn verdict_file(ctx: &StepContext) -> PathBuf {
    ctx.top.join(format!(
        ".adlc/changes/{}/{}",
        ctx.folder,
        ctx.kind.file("-verdicts.json")
    ))
}
pub fn advance(ctx: &Context) -> Result<Action> {
    advance_kind(ctx, Kind::Review)
}
/// The caller must verify that the owner approved this covered plan.
pub fn advance_with_approved_plan(
    ctx: &Context,
    approved_plan: &adlc_ticket::approval::Covered,
) -> Result<Action> {
    advance_inner(&StepContext {
        inputs: ctx,
        kind: Kind::Review,
        approved_plan: Some(approved_plan),
        check_tests: None,
        reopen: false,
        dispatch_proof: false,
        subagents: true,
    })
}
pub fn advance_kind(ctx: &Context, kind: Kind) -> Result<Action> {
    advance_inner(&StepContext {
        inputs: ctx,
        kind,
        approved_plan: None,
        check_tests: None,
        reopen: false,
        dispatch_proof: false,
        subagents: true,
    })
}
pub fn advance_with_tests(
    ctx: &Context,
    kind: Kind,
    reopen: bool,
    check_tests: &CheckTests,
) -> Result<Action> {
    advance_with_tests_and_plan(ctx, kind, None, reopen, check_tests)
}
/// The caller must verify that the owner approved `approved_plan`.
pub fn advance_with_tests_and_plan(
    ctx: &Context,
    kind: Kind,
    approved_plan: Option<&adlc_ticket::approval::Covered>,
    reopen: bool,
    check_tests: &CheckTests,
) -> Result<Action> {
    advance_with_dispatch_proof(
        ctx,
        kind,
        approved_plan,
        reopen,
        check_tests,
        Harness {
            dispatch_proof: false,
            subagents: true,
        },
    )
}
/// Like [`advance_with_tests_and_plan`], on a harness that reports `harness`. With
/// `dispatch_proof`, the caller records the holder's subagent calls with
/// [`record_dispatch_issued`]. Then a reviewer answer or a verdict file counts only after
/// such a call for its role.
pub fn advance_with_dispatch_proof(
    ctx: &Context,
    kind: Kind,
    approved_plan: Option<&adlc_ticket::approval::Covered>,
    reopen: bool,
    check_tests: &CheckTests,
    harness: Harness,
) -> Result<Action> {
    advance_inner(&StepContext {
        inputs: ctx,
        kind,
        approved_plan,
        check_tests: Some(check_tests),
        reopen,
        dispatch_proof: harness.dispatch_proof,
        subagents: harness.subagents,
    })
}
fn advance_inner(ctx: &StepContext) -> Result<Action> {
    let mut state = match state::load_kind(ctx.run_dir, ctx.kind)? {
        // An owner restart starts again at round 1 on the current tree.
        // The stable ids go on from the last one, so no id repeats in the run.
        Some(old) if old.restart => {
            let mut state = fresh(ctx)?;
            state.snapshot_commit = old.snapshot_commit;
            state.last_id = old.last_id.max(old.unfixed.len() as u32);
            state
        }
        Some(state) => state,
        None => fresh(ctx)?,
    };
    state.adopt_follow_ups(ctx.kind);
    // New mandatory freezes can strengthen a saved run, never widen its writes.
    for path in &ctx.frozen {
        if !state.frozen.contains(path) {
            state.frozen.push(path.clone());
        }
    }
    let action = match state.phase {
        Phase::Passed => passed(ctx, &mut state)?,
        // An accepted handover passes on the reviewed tree. A later change
        // reopens review like a passed step, and the acceptance ends.
        Phase::Owner if state.accepted => {
            let had_conflicts = !state.conflicts.is_empty();
            if had_conflicts {
                let conflicts = std::mem::take(&mut state.conflicts);
                let findings = state.verifier_findings();
                let round = state.round_items_round.unwrap_or(0);
                for id in conflicts {
                    let decision = state
                        .verdicts
                        .iter()
                        .rev()
                        .find(|d| d.id == id)
                        .cloned()
                        .ok_or_else(|| {
                            "The saved conflict has no verdict. Restore the saved run state, then call done.".to_string()
                        })?;
                    let finding = findings.iter().find(|f| f.id == id).ok_or_else(|| {
                        "The saved conflict has no finding. Restore the saved run state, then call done.".to_string()
                    })?;
                    state.name_decision(
                        ctx.kind,
                        finding,
                        Some(format!("design-change: {}", decision.reason)),
                        decision.witness.clone(),
                    );
                    if let Some(entry) = state
                        .unfixed
                        .iter_mut()
                        .find(|u| u.finding.id == finding.id && u.group == state::Group::NotFixed)
                    {
                        entry.kept_in_round = Some(round);
                        entry.design_change = true;
                        if entry.decision.is_none() {
                            entry.decision = decision.witness.clone();
                        }
                    }
                }
            }
            // A saved handover that left confirmed findings unfixed: they stay unfixed.
            let fix_after_accept = std::mem::take(&mut state.fix_after_accept);
            if fix_after_accept {
                for finding in state.confirmed.clone() {
                    state.name_unfixed(ctx.kind, state::Group::NotFixed, &finding, None);
                }
            }
            state.accepted = false;
            if had_conflicts && !fix_after_accept && !state.confirmed.is_empty() {
                let after = state.to.clone();
                state::write(
                    ctx.run_dir,
                    &ctx.kind.file("-findings.json"),
                    &state.confirmed,
                )?;
                pin_snapshot(ctx, &mut state, &after)?;
                clear_rerun_failure(ctx.run_dir, ctx.kind)?;
                state.phase = Phase::Fixing;
                Action::Continue
            } else {
                let action = passed(ctx, &mut state)?;
                state.accepted = matches!(action, Action::Pass);
                action
            }
        }
        Phase::NotRun => Action::NotRun,
        Phase::Owner => Action::Owner(
            state
                .notice()
                .unwrap_or_else(|| format!("{} needs an owner decision.", ctx.kind.title())),
        ),
        Phase::Reviewing => review(ctx, &mut state)?,
        Phase::Answering => answer(ctx, &mut state)?,
        Phase::Verifying => verify(ctx, &mut state)?,
        Phase::Dismissing => dismiss(ctx, &mut state)?,
        Phase::Fixing => fix(ctx, &mut state)?,
        Phase::FixReviewing => fix_review_answer(ctx, &mut state)?,
    };
    let action = if action == Action::Pass {
        review_eval(ctx, &mut state)?
    } else {
        action
    };
    // Reviewer threads never write state: one update after all joins and checks.
    state::save_kind(ctx.run_dir, &state, ctx.kind)?;
    Ok(action)
}
/// A new review state at round 1 on the current tree.
fn fresh(ctx: &StepContext) -> Result<State> {
    let tree = crate::snapshot::tree_in(ctx.top, Some(ctx.run_dir))?;
    crate::config::check_at(ctx.top, ctx.base)?;
    let chosen = if ctx.kind == Kind::Review {
        let mut choices =
            crate::choose::choose(ctx.top, ctx.base, &tree, &ctx.reviewers, &ctx.signals)?;
        if let Some(plan) = ctx.approved_plan {
            let paths = crate::snapshot::paths(ctx.top, ctx.base, &tree)?;
            crate::choose::include_approved_tests(
                ctx.top,
                ctx.base,
                &tree,
                &mut choices,
                &paths,
                plan,
            )?;
        }
        if let Some(reader) = ctx.covered
            && let Ok(Some(plan)) = reader()
        {
            let ignored =
                crate::choose::kept_behaviours_ignored(ctx.top, ctx.run_dir, ctx.folder, &plan);
            crate::choose::include_kept_behaviours(&plan, ignored, &mut choices);
        }
        crate::choose::include_mutation_explanations(ctx.top, ctx.run, &mut choices);
        choices
    } else {
        vec![]
    };
    Ok(State {
        schema: "adlc.review/1".into(),
        round: 1,
        limit: 0,
        phase: Phase::Reviewing,
        from: ctx.base.into(),
        to: tree.clone(),
        documents_from: tree,
        snapshot_commit: None,
        reviewers: if ctx.kind == Kind::SecondOpinion {
            vec!["second-opinion".into()]
        } else {
            chosen.iter().map(|c| c.reviewer.clone()).collect()
        },
        chosen,
        may_write: ctx.may_write.clone(),
        frozen: ctx.frozen.clone(),
        approved_missing_tests: vec![],
        results: vec![],
        history: vec![],
        verdicts: vec![],
        follow_ups: vec![],
        confirmed: vec![],
        unfixed: vec![],
        last_id: 0,
        evidence: vec![],
        statement_written: false,
        owner_reason: None,
        fix_after_accept: false,
        not_run_reason: None,
        resolution_note: None,
        rounds_limit_from: None,
        granted_rounds: 0,
        unreviewed_fix: false,
        fixed_paths: vec![],
        accepted: false,
        restart: false,
        controls: vec![],
        rule_actions: vec![],
        review_eval: None,
        autofix: ctx.autofix,
        pending_fix: None,
        pending_revert: None,
        given_up: vec![],
        reverted: vec![],
        restate: false,
        harness_model: None,
        pending_decisions: vec![],
        staged: vec![],
        design_changes: false,
        resolution: false,
        round_scope: None,
        round_scoped: false,
        round_items: vec![],
        round_items_round: None,
        conflicts: vec![],
        fix_check: None,
        fix_passes: 0,
        final_fix: false,
        fixes: vec![],
        fix_review_from: None,
        reviewer_deadlines: Default::default(),
        reviewer_fallbacks: Default::default(),
        active_fallbacks: Default::default(),
        scoped_reviewers: false,
    })
}
fn passed(ctx: &StepContext, state: &mut State) -> Result<Action> {
    let tree = crate::snapshot::tree_in(ctx.top, Some(ctx.run_dir))?;
    if tree == state.to {
        state.restate = false;
        return Ok(Action::Pass);
    }
    // A tree that differs only in run data, such as the run record that ADLC committed
    // at the first finish, is the reviewed change. A retried `done` must pass on it.
    if !adlc_evidence::run_data::trees_differ(ctx.top, ctx.run, &state.to, &tree)
        .map_err(|e| format!("{} {}", e.message, e.next))?
    {
        pin_snapshot(ctx, state, &tree)?;
        state.to = tree;
        state.restate = false;
        return Ok(Action::Pass);
    }
    if !ctx.reopen {
        return Err(format!(
            "The change moved after {} passed. Restore the reviewed tree, then call done; otherwise ask the owner to stop this run and start a new one (stop it with the `confirm` action, kind `stop`).",
            ctx.kind.id()
        ));
    }
    // After the reopen cap the step never opens another round: the other review-like step and
    // this one stop reopening each other (contract §6, "Review: rounds").
    if state.round.saturating_sub(1) >= max_reopens(ctx)? {
        state.confirmed.clear();
        pin_snapshot(ctx, state, &tree)?;
        state.to = tree;
        state.restate = false;
        let _ = state::log(
            ctx.run_dir,
            &json!({
                "ts": adlc_base::clock::now_ms(),
                "event": "review-reopen-capped",
                "step": ctx.kind.id(),
                "round": state.round,
                "reason": "maxReopens",
            }),
        );
        return Ok(Action::Pass);
    }
    // A reopened round checks a new change once, not the previously confirmed findings.
    state.confirmed.clear();
    // A round that needs no second opinion records its pass on the new tree without a
    // model call (contract §6, "Round scope").
    if ctx.kind == Kind::SecondOpinion
        && state
            .round_scope
            .as_ref()
            .is_some_and(|scope| scope.record_only)
    {
        state.round_scope = None;
        pin_snapshot(ctx, state, &tree)?;
        state.from = std::mem::replace(&mut state.to, tree);
        state.round += 1;
        state.history.append(&mut state.results);
        state.results.clear();
        state.phase = Phase::Passed;
        state.reviewers = vec!["second-opinion".into()];
        state.staged.clear();
        state.pending_fix = None;
        state.round_scoped = true;
        state.reviewer_deadlines.clear();
        state.reviewer_fallbacks.clear();
        state.active_fallbacks.clear();
        return Ok(Action::Pass);
    }
    reopen_round(state, ctx.kind, tree);
    review(ctx, state)
}
fn review(ctx: &StepContext, state: &mut State) -> Result<Action> {
    if ctx.provider.is_none() && !ctx.subagents && ctx.kind == Kind::SecondOpinion {
        state.phase = Phase::NotRun;
        state.not_run_reason = Some(NO_SUBAGENTS.into());
        return Ok(Action::NotRun);
    }
    if crate::snapshot::tree_in(ctx.top, Some(ctx.run_dir))? != state.to {
        return Err(format!(
            "The change moved during {}. Restore the reviewed tree, then call done; otherwise ask the owner to stop this run and start a new one (stop it with the `confirm` action, kind `stop`).",
            ctx.kind.id()
        ));
    }
    let mut packet = round_packet(ctx, state, &state.from)?;
    packet.round_items = state.round_items.clone();
    state.controls = packet.controls.clone();
    packet.changed_checks = ctx.changed_checks.clone();
    packet.plan_warnings = ctx.plan_warnings.clone();
    packet.deferred_checks = ctx.deferred_checks.clone();
    packet.dropped_targets = adlc_packs::measure_judgment::dropped_lines(ctx.run_dir);
    packet.measurement_findings = adlc_packs::measure_findings::reviewer_lines(ctx.run_dir);
    let mut approved_packet = if let Some(plan) = ctx.approved_plan {
        let mut variant = packet.clone();
        variant.add_changed_tests(plan);
        state.approved_missing_tests =
            variant.add_test_move_candidates(ctx.top, ctx.base, &state.approved_missing_tests)?;
        Some(variant)
    } else {
        None
    };
    // A reopened round runs only the reviewers whose area the new diff touches, plus `tests`
    // when the new diff changes a test. It never reruns every reviewer chosen at start.
    if ctx.kind == Kind::Review && state.round > 1 && !state.resolution && !state.scoped_reviewers {
        let fixed = state.to.clone();
        let commit = pin_snapshot(ctx, state, &fixed)?;
        let mut reviewers =
            crate::choose::for_fix(ctx.top, ctx.base, &state.from, &fixed, &commit)?;
        let paths = crate::snapshot::paths(ctx.top, &state.from, &fixed)?;
        if changes_test(&paths) && !reviewers.iter().any(|id| id == "tests") {
            reviewers.push("tests".into());
        }
        reviewers.sort();
        reviewers.dedup();
        state.reviewers = reviewers;
    }
    // Recheck a listed path or a possible moved destination on a fix.
    if ctx.kind == Kind::Review
        && state.round > 1
        && let Some(plan) = ctx.approved_plan
        && (packet
            .files
            .iter()
            .any(|file| plan.changed_test_paths().any(|path| path == file.path))
            || approved_packet
                .as_ref()
                .is_some_and(Packet::has_test_move_candidates))
        && !state.reviewers.iter().any(|id| id == "tests")
    {
        state.reviewers.push("tests".into());
        state.reviewers.sort();
    }
    // A round with no reviewer from its change still gets the correctness lens.
    if ctx.kind == Kind::Review && !state.resolution && state.reviewers.is_empty() {
        state.reviewers.push(RESOLUTION_REVIEWER.into());
    }
    let resolution = if ctx.kind == Kind::SecondOpinion {
        let review = state::load(ctx.run_dir)?;
        if state.round == 1 {
            let known = |keep: &dyn Fn(&verify::Decision) -> bool| {
                review.as_ref().map_or_else(Vec::new, |s| {
                    crate::findings::merge_duplicates(
                        s.history
                            .iter()
                            .chain(&s.results)
                            .flat_map(|r| &r.findings)
                            .filter(|f| s.verdicts.iter().any(|v| v.id == f.id && keep(v)))
                            .cloned()
                            .collect(),
                    )
                })
            };
            packet.review_findings = known(&|v| v.verdict == Verdict::Confirmed);
            // A second opinion must not raise a design change again, with an accepted witness
            // (the owner decides it) or not (the run leaves it not fixed).
            let accepted = known(&verify::Decision::owner_decision);
            packet.owner_decisions = known(&|v| v.verdict == Verdict::DesignChange)
                .into_iter()
                .map(|finding| crate::packet::OwnerDecision {
                    status: if accepted.iter().any(|a| a.id == finding.id) {
                        "left for the owner"
                    } else {
                        "not fixed"
                    }
                    .into(),
                    finding,
                })
                .collect();
            for finding in packet
                .review_findings
                .iter_mut()
                .chain(packet.owner_decisions.iter_mut().map(|d| &mut d.finding))
            {
                finding.text = crate::scrub::evidence_text(&crate::scrub::scrub(&finding.text));
            }
        }
        let builder = adlc_models::resolve(ctx.config, &adlc_models::Role::Builder);
        let families = reviewer_families(ctx, review.as_ref());
        match adlc_models::resolve_second_opinion(ctx.config, &builder, &families) {
            Ok(resolution) => {
                state.resolution_note = resolution.note.clone();
                // The harness handoff names this model.
                state.harness_model = Some(resolution.model.as_str().to_string());
                Some((resolution, families))
            }
            Err(reason) => {
                state.phase = Phase::NotRun;
                state.not_run_reason = Some(reason);
                return Ok(Action::NotRun);
            }
        }
    } else {
        None
    };
    let ids = waiting_reviewers(state);
    let tests_id = ids.iter().find(|id| *id == "tests");
    let mut tests_packet = if tests_id.is_some() {
        let mut variant = approved_packet.take().unwrap_or_else(|| packet.clone());
        variant.add_test_neighbors(ctx.top, ctx.base)?;
        variant.add_mutation_tests(ctx.top, ctx.run);
        variant.add_mutation_explanations(ctx.top, ctx.run);
        variant.add_flaky_tests(ctx.top, ctx.run);
        variant.add_unproven_tests(ctx.top, ctx.run);
        variant.add_build_only_tests(ctx.top, ctx.run);
        variant.add_pass_on_base_files(ctx.top, ctx.run);
        variant.add_branch_test_removals(ctx.top, ctx.run_dir)?;
        (variant.has_new_tests()
            || variant.has_changed_tests()
            || variant.has_flaky_tests()
            || variant.has_unproven_tests()
            || variant.has_build_only_tests()
            || variant.has_pass_on_base_files()
            || variant.has_mutation_explanations()
            || variant.has_branch_test_removals())
        .then_some(variant)
    } else {
        None
    };
    if state.round > 1 {
        let round = state.round;
        // Tests-only rules must not shrink the common packet's earlier context.
        packet.add_earlier(
            ctx.top,
            ctx.base,
            ctx.folder,
            &state.frozen,
            run::system_bytes(
                ctx.config,
                &ids,
                &|id| answer_path(ctx.folder, round, id),
                crate::reviewers::TestsData {
                    outside_states: packet.has_outside_states(),
                    kept_behaviours: !packet.kept_behaviours().is_empty(),
                    ..Default::default()
                },
                packet.has_lint_ignores(),
                &packet.practice_reviewers,
            )?,
        )?;
        if let (Some(variant), Some(id)) = (&mut tests_packet, tests_id) {
            variant.add_earlier(
                ctx.top,
                ctx.base,
                ctx.folder,
                &state.frozen,
                run::system_bytes(
                    ctx.config,
                    std::slice::from_ref(id),
                    &|id| answer_path(ctx.folder, round, id),
                    variant.tests_data(),
                    variant.has_lint_ignores(),
                    &variant.practice_reviewers,
                )?,
            )?;
        }
    }
    // Oversized packets are a preparation error, not a reviewer to retry.
    let common_manifest = packet.manifest()?;
    let tests_manifest = tests_packet
        .as_ref()
        .map(Packet::tests_manifest)
        .transpose()?;
    pin_snapshot(ctx, state, &packet.to)?;
    for manifest in std::iter::once(common_manifest).chain(tests_manifest) {
        add_evidence(
            state,
            adlc_evidence::put_evidence(
                ctx.top,
                ctx.run,
                adlc_evidence::EvidenceKind::ReviewPacket,
                manifest.to_string().as_bytes(),
            )
            .map_err(|e| e.to_string())?,
        );
    }
    let packets = run::Packets {
        common: &packet,
        tests: tests_packet.as_ref(),
    };
    if resolution.is_none() {
        // The notes of the reviewer model choices, on either route.
        let builder = adlc_models::resolve(ctx.config, &adlc_models::Role::Builder);
        let notes = state
            .reviewers
            .iter()
            .filter_map(|id| {
                adlc_models::resolve_reviewer(
                    ctx.config,
                    &adlc_models::Role::Reviewer(id.clone()),
                    &builder,
                )
                .note
            })
            .collect::<BTreeSet<_>>()
            .into_iter()
            .collect::<Vec<_>>();
        state.resolution_note = (!notes.is_empty()).then(|| notes.join(" "));
    }
    let Some(provider) = ctx.provider else {
        // Round 1 of review takes the valid pre-review answers for an unchanged change
        // outside tests (contract §6, "`mutation`: pre-review").
        if ctx.kind == Kind::Review && state.round == 1 && state.history.is_empty() {
            let adopted = crate::pre_review::adopt(
                ctx.inputs,
                &state.to,
                &ids,
                ctx.dispatch_proof,
                |id, bytes| {
                    check_answer(&answer_path(ctx.folder, 1, id), &packet, id, bytes).is_ok()
                },
            )?;
            if let Some(manifest) = adopted.manifest {
                add_evidence(
                    state,
                    adlc_evidence::put_evidence(
                        ctx.top,
                        ctx.run,
                        adlc_evidence::EvidenceKind::ReviewPacket,
                        manifest.to_string().as_bytes(),
                    )
                    .map_err(|e| e.to_string())?,
                );
            }
            stage(ctx, state, adopted.answers)?;
        }
        return start_harness(ctx, state, packets, &ids);
    };
    let results = if let Some((resolution, families)) = resolution {
        if ids.is_empty() {
            vec![]
        } else {
            vec![run::run_second_opinion(
                provider,
                ctx.config,
                &resolution,
                &families,
                &packet,
                ctx.run_dir,
            )?]
        }
    } else {
        run::run_packet_variants(provider, ctx.config, packets, &ids, ctx.run_dir)?
    };
    for result in results {
        state.results.retain(|r| r.id != result.id);
        state.results.push(result);
    }
    state.results.sort_by(|a, b| a.id.cmp(&b.id));
    if crate::snapshot::tree_in(ctx.top, Some(ctx.run_dir))? != state.to {
        return owner(
            ctx,
            state,
            &format!(
                "The change moved while {} ran. Ask the owner to stop this run and start a new one (stop it with the `confirm` action, kind `stop`); the saved answers apply only to the earlier packet.",
                if ctx.kind == Kind::Review {
                    "reviewers"
                } else {
                    ctx.kind.id()
                }
            ),
        );
    }
    conclude(ctx, state)
}
/// The model families of the review's reviewers, which `second-opinion` must not share.
/// Without a recorded model, the families that the reviewers resolve to.
fn reviewer_families(ctx: &StepContext, review: Option<&State>) -> Vec<String> {
    let builder = adlc_models::resolve(ctx.config, &adlc_models::Role::Builder);
    let families = review.map_or_else(Vec::new, |s| {
        s.history
            .iter()
            .chain(&s.results)
            .filter(|r| r.id != crate::fix_review::ROLE && r.model.contains('/'))
            .map(|r| ctx.config.family_of(&r.model))
            .collect::<Vec<_>>()
    });
    if !families.is_empty() {
        return families;
    }
    // Even without a scheduled/available review, distinguish the normal
    // reviewer family from a genuinely independent third family.
    let ids = review
        .map(|s| s.reviewers.clone())
        .filter(|ids| !ids.is_empty())
        .unwrap_or_else(|| ctx.reviewers.clone());
    let ids = if ids.is_empty() {
        crate::reviewers::by_signal()
    } else {
        ids
    };
    ids.iter()
        .map(|id| {
            adlc_models::resolve_reviewer(
                ctx.config,
                &adlc_models::Role::Reviewer(id.clone()),
                &builder,
            )
            .family
        })
        .collect()
}
/// Move each waiting reviewer whose deadline passed onto its fallback model. The fallback
/// has no time limit. Returns the reviewers whose fallback became active.
fn expire_timeouts(state: &mut State, dir: &Path, kind: Kind, now: u64) -> Vec<(String, String)> {
    let waiting = waiting_reviewers(state);
    let mut expired = Vec::new();
    for id in waiting {
        if state.active_fallbacks.contains_key(&id) {
            continue;
        }
        let Some(deadline) = state.reviewer_deadlines.get(&id).copied() else {
            continue;
        };
        if now < deadline {
            continue;
        }
        let Some(model) = state.reviewer_fallbacks.get(&id).cloned() else {
            continue;
        };
        state.reviewer_deadlines.remove(&id);
        state.active_fallbacks.insert(id.clone(), model.clone());
        let _ = std::fs::remove_file(dir.join(issued_file(
            kind,
            state.round,
            &format!("reviewer.{id}"),
        )));
        let _ = std::fs::remove_file(dir.join(model_file(state.round, &id)));
        let _ = state::log(
            dir,
            &json!({
                "ts": now,
                "event": "reviewer-timeout",
                "step": kind.id(),
                "round": state.round,
                "reviewer": id,
                "fallback": model,
            }),
        );
        expired.push((id, model));
    }
    expired
}
fn waiting_reviewers(state: &State) -> Vec<String> {
    state
        .reviewers
        .iter()
        .filter(|id| {
            !state
                .results
                .iter()
                .any(|r| &r.id == *id && matches!(r.status, Status::Passed))
        })
        .cloned()
        .collect()
}
fn answer_path(folder: &str, round: u8, id: &str) -> String {
    format!(".adlc/changes/{folder}/review-r{round}-{id}.json")
}
/// Write each pre-review answer to its round-1 answer file, with the records that `done`
/// reads for a reviewer: its call and its model. `done` takes the files from the working tree
/// and checks them as any answer.
fn stage(ctx: &StepContext, state: &mut State, answers: Vec<(String, Vec<u8>)>) -> Result<()> {
    for (id, bytes) in answers {
        let path = ctx.top.join(answer_path(ctx.folder, 1, &id));
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent).map_err(|_| stage_error())?;
        }
        std::fs::write(&path, &bytes).map_err(|_| stage_error())?;
        let role = format!("reviewer.{id}");
        state::write(ctx.run_dir, &issued_file(ctx.kind, 1, &role), &true)?;
        if let Some(model) = crate::pre_review::model(ctx.run_dir, &id) {
            state::write(ctx.run_dir, &model_file(1, &id), &model)?;
        }
        state.staged.push(id);
    }
    Ok(())
}
fn stage_error() -> String {
    "Cannot write a pre-review answer to the run folder under .adlc/changes. Make it writable, then call done.".into()
}
fn start_harness(
    ctx: &StepContext,
    state: &mut State,
    packets: run::Packets<'_>,
    ids: &[String],
) -> Result<Action> {
    if ids.is_empty() {
        return conclude(ctx, state);
    }
    // Only provider rounds save failed results. ADLC no longer calls a provider, so
    // such a round cannot finish: the owner restarts the step.
    if state
        .results
        .iter()
        .any(|r| matches!(r.status, Status::Failed))
    {
        let id = ctx.kind.id();
        return owner(
            ctx,
            state,
            &format!(
                "This {id} round started on the provider route, which ADLC no longer uses, and some reviewers did not answer. Ask the owner to restart {id} at round 1 on the current tree."
            ),
        );
    }
    // Prepare every full request before writing any packet file. A staged reviewer has
    // its answer already and gets no packet.
    let ids = ids
        .iter()
        .filter(|id| !state.staged.contains(id))
        .cloned()
        .collect::<Vec<_>>();
    let packets = ids
        .iter()
        .map(|id| {
            let (text, bytes) = run::harness_packet_with(
                ctx.config,
                packets.for_reviewer(id),
                id,
                &answer_path(ctx.folder, state.round, id),
                "",
            )?;
            Ok((id.clone(), text, bytes))
        })
        .collect::<Result<Vec<_>>>()?;
    for (id, text, bytes) in &packets {
        std::fs::write(ctx.run_dir.join(packet_file(id)), text).map_err(|_| {
            "Cannot write reviewer packet. Make the run folder writable and retry done.".to_string()
        })?;
        state::log(
            ctx.run_dir,
            &json!({
                "ts": adlc_base::clock::now_ms(),
                "event": "review-packet",
                "step": ctx.kind.id(),
                "round": state.round,
                "reviewer": id,
                "bytes": {
                    "total": bytes.total,
                    "diff": bytes.diff,
                    "context": bytes.context,
                    "instructions": bytes.instructions,
                },
            }),
        )?;
    }
    // Only a reviewer whose role names a fallback model has a time limit. A role without a
    // fallback keeps no deadline. The fallback itself never has a deadline.
    let timeout_ms = timeout_seconds(ctx)?.saturating_mul(1000);
    let now = adlc_base::clock::now_ms();
    for id in &ids {
        let role = if id == "second-opinion" {
            adlc_models::Role::SecondOpinion
        } else {
            adlc_models::Role::Reviewer(id.clone())
        };
        if state.active_fallbacks.contains_key(id) {
            state.reviewer_deadlines.remove(id);
            continue;
        }
        if let Some(fallback) = ctx.config.role_fallback_model(&role) {
            state
                .reviewer_fallbacks
                .insert(id.clone(), fallback.as_str().to_string());
            state
                .reviewer_deadlines
                .entry(id.clone())
                .or_insert(now.saturating_add(timeout_ms));
        } else {
            state.reviewer_fallbacks.remove(id);
            state.reviewer_deadlines.remove(id);
        }
    }
    for id in &ids {
        clear_dispatch_issued(ctx, state.round, &format!("reviewer.{id}"))?;
    }
    state.phase = Phase::Answering;
    Ok(Action::Continue)
}
/// Refuses files changed outside the reviewer answers. When every path can be
/// restored safely, the next action is the one restore line the guard allows.
fn outside_answers(
    ctx: &StepContext,
    state: &State,
    outside: &[String],
    keep: &str,
) -> Result<Action> {
    let message = format!(
        "Files changed outside the reviewer answers: {}.",
        outside.join(", ")
    );
    // The guard checks frozen paths again with the step's full list.
    let restorable = !outside.iter().any(|path| {
        state
            .frozen
            .iter()
            .any(|pattern| adlc_paths::glob::matches(pattern, path))
    });
    let restore = if restorable {
        restore_for(ctx.top, &state.to, outside)?
    } else {
        None
    };
    let Some((restore, command)) = restore else {
        clear_restore(ctx.run_dir, ctx.kind)?;
        return Ok(Action::Refused {
            message,
            next: format!(
                "Ask the owner to restore these files to the reviewed tree and commit them. Keep only {keep}, then call done."
            ),
        });
    };
    state::write(
        ctx.run_dir,
        &restore_file(ctx.kind),
        &Restore {
            round: state.round,
            source: restore.source,
            paths: restore.paths,
            add: restore.add,
            commit: restore.commit,
        },
    )?;
    Ok(Action::Refused {
        message,
        next: format!(
            "Run `{command}` alone from the repository root. Keep only {keep}, then call done."
        ),
    })
}
/// The restore of `paths` to `source`, with its command line. Git names a path
/// only where it knows it, so the line stages paths that only the working tree
/// holds and commits only paths in `HEAD` or in the source.
pub(crate) fn restore_for(
    top: &Path,
    source: &str,
    paths: &[String],
) -> Result<Option<(adlc_paths::restore::PendingRestore, String)>> {
    let probe = adlc_paths::restore::PendingRestore {
        source: source.into(),
        paths: paths.to_vec(),
        add: vec![],
        commit: vec![],
    };
    // Check the spelling before any path reaches git.
    if probe.command().is_none() {
        return Ok(None);
    }
    let in_source = crate::snapshot::present_paths(top, source, paths)?;
    let in_head = match crate::snapshot::head_tree(top)? {
        Some(head) => crate::snapshot::present_paths(top, &head, paths)?,
        None => vec![],
    };
    let in_index = crate::snapshot::indexed_paths(top, paths)?;
    let restore = adlc_paths::restore::PendingRestore {
        add: paths
            .iter()
            .filter(|path| !in_source.contains(path) && !in_index.contains(path))
            .cloned()
            .collect(),
        commit: paths
            .iter()
            .filter(|path| in_source.contains(path) || in_head.contains(path))
            .cloned()
            .collect(),
        ..probe
    };
    Ok(restore.command().map(|command| (restore, command)))
}
/// Takes the answers of every waiting reviewer at once, in any order. A missing, unproven or
/// invalid answer refuses `done`, names each such reviewer and takes no answer.
fn answer(ctx: &StepContext, state: &mut State) -> Result<Action> {
    let after = crate::snapshot::tree_in(ctx.top, Some(ctx.run_dir))?;
    let changed = crate::snapshot::paths(ctx.top, &state.to, &after)?;
    let timed_out = expire_timeouts(state, ctx.run_dir, ctx.kind, adlc_base::clock::now_ms());
    let waiting = waiting_reviewers(state);
    let keep = match waiting.as_slice() {
        [] => {
            return Err(
                "No reviewer is waiting. Restore the saved review state, then call done."
                    .to_string(),
            );
        }
        [id] => format!(
            "{} changed, call done to take it",
            answer_path(ctx.folder, state.round, id)
        ),
        _ => "the reviewer answers changed, call done to take them".to_string(),
    };
    let allowed = state
        .reviewers
        .iter()
        .map(|id| answer_path(ctx.folder, state.round, id))
        .collect::<BTreeSet<_>>();
    let outside = changed
        .iter()
        .filter(|path| !allowed.contains(*path))
        .cloned()
        .collect::<Vec<_>>();
    if !outside.is_empty() {
        return outside_answers(ctx, state, &outside, &keep);
    }
    clear_restore(ctx.run_dir, ctx.kind)?;
    let packet = round_packet(ctx, state, &state.from)?;
    let tests_packet = if waiting.iter().any(|id| id == "tests") {
        let mut variant = packet.clone();
        variant.add_pass_on_base_files(ctx.top, ctx.run);
        variant.add_branch_test_removals(ctx.top, ctx.run_dir)?;
        Some(variant)
    } else {
        None
    };
    let packet_for = |id: &str| {
        if id == "tests" {
            tests_packet.as_ref().unwrap_or(&packet)
        } else {
            &packet
        }
    };
    let builder = adlc_models::resolve(ctx.config, &adlc_models::Role::Builder);
    // Check every waiting answer before taking any, so the refusal names each problem.
    let mut problems = Vec::new();
    let mut answers = Vec::new();
    for id in waiting {
        let path = answer_path(ctx.folder, state.round, &id);
        if !changed.contains(&path) {
            let fell_back = timed_out.iter().find(|(who, _)| *who == id);
            problems.push(Problem {
                missing: true,
                reason: if let Some((_, model)) = fell_back {
                    format!("reviewer.{id} did not answer in time; its fallback {model} is waiting in {path}")
                } else {
                    format!("reviewer.{id} has not answered in {path}")
                },
                error: if let Some((_, model)) = fell_back {
                    format!(
                        "reviewer.{id} did not answer in time. Dispatch reviewer.{id} with its fallback model {model} as given so it writes {path} without committing it, then call done."
                    )
                } else {
                    format!(
                        "reviewer.{id} has not answered. Dispatch it as given so it writes {path} without committing it, then call done."
                    )
                },
                id,
            });
            continue;
        }
        if !dispatch_issued(ctx, state.round, &format!("reviewer.{id}")) {
            problems.push(Problem {
                missing: false,
                reason: format!("ADLC saw no subagent call for reviewer.{id}, which writes {path}"),
                error: format!(
                    "{path} changed, but ADLC saw no subagent call for reviewer.{id}. Dispatch reviewer.{id} as given so that it writes {path}, then call done."
                ),
                id,
            });
            continue;
        }
        match read_answer_full(ctx, state.round, packet_for(&id), &id) {
            Ok(answer) => answers.push((id, answer)),
            Err(error) => problems.push(Problem {
                missing: false,
                // Each answer error names its problem first, then its own recovery action.
                reason: format!(
                    "{} in {path}",
                    error
                        .split(&format!(" Dispatch reviewer.{id} "))
                        .next()
                        .unwrap_or(&error)
                        .trim_end_matches('.')
                ),
                error,
                id,
            }),
        }
    }
    let refusal = match problems.as_slice() {
        [] => None,
        [problem] => Some(problem.error.clone()),
        _ => Some(incomplete_answers(&problems)),
    };
    // A staged answer that `done` cannot take goes back to its reviewer: the next packet
    // dispatches it. The state keeps that change, so the refusal is an action.
    if let Some(refusal) = &refusal
        && problems.iter().any(|p| state.staged.contains(&p.id))
    {
        state
            .staged
            .retain(|id| !problems.iter().any(|p| &p.id == id));
        return Ok(Action::Refused {
            next: refusal_action(refusal),
            message: refusal.clone(),
        });
    }
    if let Some(refusal) = refusal {
        // A partial set is a wait, not an error: the other reviewers may still run.
        if problems.iter().all(|problem| problem.missing) {
            return Ok(Action::WaitingForReviewers {
                next: refusal_action(&refusal),
                message: refusal,
            });
        }
        return Err(refusal);
    }
    // `second-opinion` compares its family against the reviewers' families, not the builder's.
    let reviewer_families = (ctx.kind == Kind::SecondOpinion)
        .then(|| state::load(ctx.run_dir))
        .transpose()?
        .map(|review| reviewer_families(ctx, review.as_ref()));
    for (id, answer) in answers {
        let model = harness_model(ctx.run_dir, state.round, &id)?
            .or_else(|| state.active_fallbacks.get(&id).cloned());
        let (same_family, assumed_family) = match &reviewer_families {
            Some(families) => {
                let same_family = model.as_ref().is_none_or(|model| {
                    !model.contains('/') || families.contains(&ctx.config.family_of(model))
                });
                let assumed_family = !same_family
                    && model.as_ref().is_some_and(|model| {
                        std::iter::once(model.as_str())
                            .chain(families.iter().map(String::as_str))
                            .chain(std::iter::once(builder.model.as_str()))
                            .any(|name| ctx.config.is_virtual(name))
                    });
                (same_family, assumed_family)
            }
            None => {
                let same_family = model.as_ref().is_none_or(|model| {
                    !model.contains('/') || ctx.config.family_of(model) == builder.family
                });
                // A family difference that rests on a virtual alias is assumed, not proven.
                let assumed_family = !same_family
                    && model.as_ref().is_some_and(|model| {
                        ctx.config.is_virtual(model)
                            || ctx.config.is_virtual(builder.model.as_str())
                    });
                (same_family, assumed_family)
            }
        };
        state.results.retain(|r| r.id != id);
        state.results.push(run::ReviewResult {
            id: id.clone(),
            model: model.unwrap_or_else(|| "unknown".into()),
            same_family,
            assumed_family,
            status: Status::Passed,
            findings: answer.findings,
            error: None,
            harness: true,
            removal_confirmations: answer.confirmations,
            pass_on_base_classes: answer.pass_on_base_classes,
            preserved_behaviours: answer.preserved_behaviours,
            test_weakened: answer.test_weakened,
        });
        state.reviewer_deadlines.remove(&id);
        state.reviewer_fallbacks.remove(&id);
        state.active_fallbacks.remove(&id);
    }
    // Answers from an earlier round state may have changed since they were taken. Bind
    // every result to the final answer files before advancing the reviewed tree.
    for result in &mut state.results {
        let answer = read_answer_full(ctx, state.round, packet_for(&result.id), &result.id)?;
        result.findings = answer.findings;
        result.removal_confirmations = answer.confirmations;
        result.pass_on_base_classes = answer.pass_on_base_classes;
        result.preserved_behaviours = answer.preserved_behaviours;
        result.test_weakened = answer.test_weakened;
    }
    state.results.sort_by(|a, b| a.id.cmp(&b.id));
    state.to = after.clone();
    pin_snapshot(ctx, state, &after)?;
    conclude(ctx, state)
}
/// A reviewer answer that `done` cannot take.
struct Problem {
    id: String,
    /// The reviewer has not answered. Every other problem is an invalid or unproven answer.
    missing: bool,
    /// The problem alone, for a refusal that names several reviewers.
    reason: String,
    /// The full refusal when this is the only problem.
    error: String,
}
/// The recovery action of a refusal: its last sentence.
fn refusal_action(message: &str) -> String {
    let body = message.strip_suffix('.').unwrap_or(message);
    body.rfind(". ")
        .map_or(message, |at| &message[at + 2..])
        .to_string()
}
/// One refusal for several reviewer answers that `done` cannot take. It names each
/// reviewer and its problem, and its last sentence dispatches only those reviewers.
fn incomplete_answers(problems: &[Problem]) -> String {
    let reasons = problems
        .iter()
        .map(|problem| problem.reason.as_str())
        .collect::<Vec<_>>()
        .join("; ");
    let roles = problems
        .iter()
        .map(|problem| format!("reviewer.{}", problem.id))
        .collect::<Vec<_>>()
        .join(", ");
    format!(
        "{} reviewer answers cannot be taken: {reasons}. Dispatch only {roles} as given, then call done.",
        problems.len()
    )
}
fn read_answer_file(top: &Path, path: &str) -> std::io::Result<Vec<u8>> {
    let file = std::fs::File::open(top.join(path))?;
    let mut bytes = Vec::new();
    file.take((MAX_ANSWER_BYTES + 1) as u64)
        .read_to_end(&mut bytes)?;
    Ok(bytes)
}
struct Answer {
    findings: Vec<Finding>,
    confirmations: Vec<adlc_packs::test_removal::Confirmation>,
    pass_on_base_classes: Vec<crate::pass_on_base::ClassEntry>,
    preserved_behaviours: Vec<adlc_evidence::PreservedBehaviour>,
    test_weakened: Option<bool>,
}
fn read_answer_full(ctx: &StepContext, round: u8, packet: &Packet, id: &str) -> Result<Answer> {
    let path = answer_path(ctx.folder, round, id);
    let cannot_read = || {
        format!(
            "reviewer.{id} answer cannot be read. Dispatch reviewer.{id} again to rewrite {path}, then call done."
        )
    };
    let bytes = read_answer_file(ctx.top, &path).map_err(|_| cannot_read())?;
    check_answer_full(&path, packet, id, &bytes)
}
/// The findings of the answer of reviewer `id` to `packet`, after every check of
/// [`check_answer_full`].
pub(crate) fn answer_findings(packet: &Packet, id: &str, bytes: &[u8]) -> Result<Vec<Finding>> {
    check_answer_full(&format!("the answer of reviewer.{id}"), packet, id, bytes)
        .map(|answer| answer.findings)
}
/// The findings of a reviewer answer, after every check that `done` makes on it. `path` names
/// the answer file in each refusal.
fn check_answer(path: &str, packet: &Packet, id: &str, bytes: &[u8]) -> Result<Vec<Finding>> {
    check_answer_full(path, packet, id, bytes).map(|answer| answer.findings)
}
fn check_answer_full(path: &str, packet: &Packet, id: &str, bytes: &[u8]) -> Result<Answer> {
    if bytes.len() > MAX_ANSWER_BYTES {
        return Err(format!(
            "reviewer.{id} answer exceeds 64 KiB. Dispatch reviewer.{id} again to shorten {path} to at most 64 KiB, then call done."
        ));
    }
    let invalid = || {
        format!(
            "reviewer.{id} wrote invalid JSON. Dispatch reviewer.{id} again to rewrite {path} with the findings schema, then call done."
        )
    };
    let raw = std::str::from_utf8(bytes).map_err(|_| invalid())?;
    let copied = || {
        format!(
            "reviewer.{id} copied a secret or diff into its answer. Dispatch reviewer.{id} again to rewrite {path} without them, then call done."
        )
    };
    if crate::scrub::evidence_text(raw) != raw {
        return Err(copied());
    }
    let mut value: Value = serde_json::from_slice(bytes).map_err(|_| invalid())?;
    let finished = crate::findings::validate_harness_reply_bytes(bytes).map_err(|error| {
        format!(
            "reviewer.{id}: {error} Dispatch reviewer.{id} again to rewrite {path}, then call done."
        )
    })?;
    // A subagent that the harness stopped at its step limit can still leave a valid findings
    // list, often an empty one. Only an answer that states it finished counts as a review.
    if !finished {
        return Err(format!(
            "reviewer.{id} did not state that its review finished, so its subagent may have stopped at its step limit. Dispatch reviewer.{id} again to finish the review and rewrite {path} with \"complete\": true, then call done."
        ));
    }
    if let Some(object) = value.as_object_mut() {
        object.remove("complete");
    }
    let findings = crate::findings::parse_reply(&value, packet, id).map_err(|error| {
        format!(
            "reviewer.{id}: {error} Dispatch reviewer.{id} again to rewrite {path}, then call done."
        )
    })?;
    // parse_reply validates the schema and scrubs decoded text. Refuse rather
    // than silently blessing a different copy from the file in the branch.
    if findings
        .iter()
        .zip(value["findings"].as_array().unwrap())
        .any(|(finding, raw)| Some(finding.text.as_str()) != raw["text"].as_str())
    {
        return Err(copied());
    }
    let confirmations = crate::findings::parse_confirmations(&value, packet, id)
        .map_err(|error| format!("reviewer.{id}: {error} Dispatch reviewer.{id} again to rewrite {path}, then call done."))?;
    let pass_on_base_classes = crate::findings::parse_pass_classes(&value, packet, id)
        .map_err(|error| format!("reviewer.{id}: {error} Dispatch reviewer.{id} again to rewrite {path}, then call done."))?;
    let (preserved_behaviours, test_weakened) = crate::findings::parse_preserved(
        &value, packet, id,
    )
    .map_err(|error| {
        format!(
            "reviewer.{id}: {error} Dispatch reviewer.{id} again to rewrite {path}, then call done."
        )
    })?;
    Ok(Answer {
        findings,
        confirmations,
        pass_on_base_classes,
        preserved_behaviours,
        test_weakened,
    })
}
/// Name one finding as a follow-up. In the final round of the reopen cap every finding,
/// including high ones, becomes a follow-up marked as found in the final round.
fn follow_up(
    ctx: &StepContext,
    state: &mut State,
    kind: Kind,
    finding: &Finding,
    final_round: bool,
) {
    let tree = state.to.clone();
    let fixed = round_fixed(ctx.run_dir);
    if let Some(entry) = state.unfixed.iter_mut().find(|entry| {
        entry.group == state::Group::FollowUp
            && !fixed.contains(&entry.id)
            && entry.finding.id != finding.id
            && crate::findings::same_claim(finding, &entry.finding)
    }) {
        let earlier = std::mem::replace(&mut entry.finding, finding.clone());
        entry.tree = Some(tree);
        entry.fixed_in = None;
        if final_round {
            entry.found_in_final_round = true;
        }
        state.follow_ups.retain(|f| f.id != earlier.id);
    }
    state.name_unfixed(kind, state::Group::FollowUp, finding, None);
    if final_round
        && let Some(entry) = state
            .unfixed
            .iter_mut()
            .find(|entry| entry.finding.id == finding.id)
    {
        entry.found_in_final_round = true;
    }
    if !state.follow_ups.iter().any(|f| f.id == finding.id) {
        state.follow_ups.push(finding.clone());
    }
}
fn conclude(ctx: &StepContext, state: &mut State) -> Result<Action> {
    write_removal_confirmations(ctx, state)?;
    // Persist normalized, scrubbed answers only. Never archive arbitrary reply data
    // that could echo the packet's diff (including invalid replies).
    let fix_pass = state
        .results
        .iter()
        .any(|result| result.id == crate::fix_review::ROLE);
    let mut answer = json!({"round":state.round,"reviewers":state.results});
    if fix_pass {
        answer["fixPass"] = json!(state.fix_passes);
    }
    add_evidence(
        state,
        adlc_evidence::put_evidence(
            ctx.top,
            ctx.run,
            adlc_evidence::EvidenceKind::ReviewerAnswer,
            answer.to_string().as_bytes(),
        )
        .map_err(|e| e.to_string())?,
    );
    record_tests_review(ctx, state)?;
    if state
        .results
        .iter()
        .any(|r| matches!(r.status, Status::Failed))
    {
        return Ok(Action::Failed);
    }
    let (findings, actions) = state.ruled_findings();
    for action in actions {
        if !state.rule_actions.contains(&action) {
            state.rule_actions.push(action);
        }
    }
    // A follow-up that a fix changed, and that this round raises again, is still open.
    for entry in &mut state.unfixed {
        if entry.fixed_in.is_some()
            && findings
                .iter()
                .any(|finding| crate::findings::same_claim(finding, &entry.finding))
        {
            entry.fixed_in = None;
        }
    }
    // After the reopen cap the loop stops here. Every finding still open, at every severity,
    // becomes a follow-up marked as found in the final round, so no verifier or fixer runs.
    let cap = max_reopens(ctx)?;
    let final_round = state.round.saturating_sub(1) >= cap;
    let final_fix_pass = fix_pass && state.fix_passes >= cap;
    if (final_round || final_fix_pass) && !findings.is_empty() {
        for finding in &findings {
            follow_up(ctx, state, ctx.kind, finding, true);
        }
        state.final_fix = false;
        state.phase = Phase::Passed;
        return Ok(Action::Pass);
    }
    // A fix review whose findings are all Low is the final loop of the fix review: the
    // verifier and the fixer get the Low findings, and the next fix ends the loop.
    let final_low = fix_pass && crate::fix_review::low_only(&findings);
    if final_low {
        state.final_fix = true;
    }
    // Findings below the run's autofix level become follow-ups. The verifier and the fixer
    // see only the others.
    let (findings, below): (Vec<_>, Vec<_>) = if final_low {
        (findings, Vec::new())
    } else {
        findings
            .into_iter()
            .partition(|f| state.autofix.covers(f.severity))
    };
    for finding in below {
        follow_up(ctx, state, ctx.kind, &finding, false);
    }
    if findings.is_empty() {
        state.phase = Phase::Passed;
        return Ok(Action::Pass);
    }
    state::write(ctx.run_dir, &ctx.kind.file("-findings.json"), &findings)?;
    // The verifier is offered `design-change` when a witness can quote an approved plan or a
    // feedback-round item. A plan that ADLC cannot read still offers it: the witness check
    // then refuses.
    state.design_changes = !state.round_items.is_empty()
        || ctx.covered.is_some_and(|read| !matches!(read(), Ok(None)));
    // Leave any prior verdict reply untouched. The verifier must change it
    // from this snapshot and use this round's finding ids.
    state.to = crate::snapshot::tree_in(ctx.top, Some(ctx.run_dir))?;
    clear_dispatch_issued(ctx, state.round, "verifier")?;
    state.phase = Phase::Verifying;
    Ok(Action::Continue)
}
fn verify(ctx: &StepContext, state: &mut State) -> Result<Action> {
    let after = crate::snapshot::tree_in(ctx.top, Some(ctx.run_dir))?;
    let filename = ctx.kind.file("-verdicts.json");
    let response_path = format!(".adlc/changes/{}/{filename}", ctx.folder);
    let changed = crate::snapshot::paths(ctx.top, &state.to, &after)?;
    if changed.iter().any(|path| path != &response_path) {
        return Err(format!(
            "Verifier changed files outside its reply. Restore the code and write only {filename}, then call done."
        ));
    }
    let unreadable =
        || format!("Cannot read verifier output. Make {filename} readable, then call done.");
    match std::fs::symlink_metadata(verdict_file(ctx)) {
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            return Ok(Action::Waiting(format!(
                "The verifier was already dispatched and has not written {filename} yet."
            )));
        }
        Err(_) => return Err(unreadable()),
        Ok(_) => {}
    }
    if !changed.contains(&response_path) {
        return Ok(Action::StaleVerdict {
            message: format!(
                "{filename} still holds the earlier round's verdicts. The verifier has not written this round's verdicts yet."
            ),
            next: "If you cannot dispatch, return to the main agent. If the verifier is still running, wait for it to return, then call done. If it ended without writing the file, call next to see its dispatch again.".into(),
        });
    }
    if !dispatch_issued(ctx, state.round, "verifier") {
        return Err(format!(
            "{filename} changed, but ADLC saw no subagent call for the verifier. Dispatch the verifier as given so that it writes {filename}, then call done."
        ));
    }
    let bytes = std::fs::read(verdict_file(ctx)).map_err(|_| unreadable())?;
    let value: Value = serde_json::from_slice(&bytes).map_err(|_| {
        format!("Invalid verifier JSON. Rewrite {filename} with strict verdicts and retry done.")
    })?;
    let findings: Vec<Finding> = state.verifier_findings();
    // The plan is read only for a reply that holds a design change.
    let read = if value["verdicts"]
        .as_array()
        .is_some_and(|all| all.iter().any(|v| v["verdict"] == "design-change"))
    {
        ctx.covered.map_or(Ok(None), |read| read())
    } else {
        Ok(None)
    };
    let plan = match &read {
        Ok(Some(covered)) => verify::Plan::Approved(covered),
        Ok(None) => verify::Plan::None,
        Err(_) => verify::Plan::Unreadable,
    };
    let mut decisions =
        verify::parse_verdicts_with_items(&value, &findings, plan, &state.round_items)
            .map_err(|error| error.replace("review-verdicts.json", &filename))?;
    for decision in &mut decisions {
        decision.reason = crate::scrub::evidence_text(&decision.reason);
        for path in &mut decision.checked.paths {
            *path = crate::scrub::evidence_text(path);
        }
        for command in &mut decision.checked.commands {
            command.command = crate::scrub::evidence_text(&command.command);
        }
    }
    let dismissed_ids: Vec<String> = decisions
        .iter()
        .filter(|d| d.verdict == Verdict::Dismissed)
        .map(|d| d.id.clone())
        .collect();
    // With a provider, a dismissal stands only when the provider upholds it. A dismissal
    // that it does not uphold counts as confirmed. The final loop of a fix review skips the
    // check and records each dismissed Low finding as a follow-up.
    if state.final_fix {
        return settle(ctx, state, &findings, decisions, after);
    }
    if let Some(provider) = ctx.provider {
        let dismissed: Vec<(&Finding, &verify::Decision)> = decisions
            .iter()
            .filter(|d| d.verdict == Verdict::Dismissed)
            .map(|d| {
                let finding = findings.iter().find(|f| f.id == d.id).expect("checked id");
                (finding, d)
            })
            .collect();
        let from = state
            .fix_review_from
            .clone()
            .unwrap_or_else(|| state.from.clone());
        let packet = packet_from(ctx, state, &from)?;
        let checks = crate::dismissal::check(
            provider,
            ctx.config,
            ctx.run_dir,
            ctx.kind.id(),
            &packet,
            &dismissed,
        )?;
        apply_checks(&mut decisions, &dismissed_ids, checks);
    } else if !dismissed_ids.is_empty() && ctx.subagents {
        // Without a provider, a `reviewer.dismissal` subagent checks each dismissal.
        return start_dismissal(ctx, state, &findings, decisions, after);
    }
    settle(ctx, state, &findings, decisions, after)
}
/// Apply the check of each dismissal, in the order of `ids`. A dismissal that the check does
/// not uphold counts as confirmed.
fn apply_checks(
    decisions: &mut [verify::Decision],
    ids: &[String],
    checks: Vec<verify::ProviderCheck>,
) {
    for (id, check) in ids.iter().zip(checks) {
        let decision = decisions
            .iter_mut()
            .find(|d| &d.id == id)
            .expect("checked id");
        if !check.upheld {
            decision.verdict = Verdict::Confirmed;
        }
        decision.provider_check = Some(check);
    }
}
/// Hand the verifier's dismissals to a `reviewer.dismissal` subagent. The step keeps the
/// decisions until the check answers.
fn start_dismissal(
    ctx: &StepContext,
    state: &mut State,
    findings: &[Finding],
    decisions: Vec<verify::Decision>,
    after: String,
) -> Result<Action> {
    let dismissed: Vec<(&Finding, &verify::Decision)> = decisions
        .iter()
        .filter(|d| d.verdict == Verdict::Dismissed)
        .map(|d| {
            let finding = findings.iter().find(|f| f.id == d.id).expect("checked id");
            (finding, d)
        })
        .collect();
    let from = state
        .fix_review_from
        .clone()
        .unwrap_or_else(|| state.from.clone());
    let packet = packet_from(ctx, state, &from)?;
    let text = crate::dismissal::harness_packet(
        &packet,
        &dismissed,
        &answer_path(ctx.folder, state.round, crate::dismissal::ROLE),
    )?;
    std::fs::write(ctx.run_dir.join(packet_file(crate::dismissal::ROLE)), text).map_err(|_| {
        "Cannot write the dismissal check packet. Make the run folder writable and retry done."
            .to_string()
    })?;
    state.pending_decisions = decisions;
    // The verifier's committed reply is part of the reviewed tree.
    state.to = after.clone();
    pin_snapshot(ctx, state, &after)?;
    state.phase = Phase::Dismissing;
    Ok(Action::Continue)
}
/// Take the dismissal check's answer, then settle the verifier's decisions.
fn dismiss(ctx: &StepContext, state: &mut State) -> Result<Action> {
    let after = crate::snapshot::tree_in(ctx.top, Some(ctx.run_dir))?;
    let path = answer_path(ctx.folder, state.round, crate::dismissal::ROLE);
    let role = format!("reviewer.{}", crate::dismissal::ROLE);
    let changed = crate::snapshot::paths(ctx.top, &state.to, &after)?;
    let outside = changed
        .iter()
        .filter(|changed| **changed != path)
        .cloned()
        .collect::<Vec<_>>();
    if !outside.is_empty() {
        return Err(format!(
            "Files changed outside the dismissal check answer: {}. Restore them and write only {path}, then call done.",
            outside.join(", ")
        ));
    }
    if !changed.contains(&path) {
        let next = format!(
            "Dispatch {role} as given so it writes {path} without committing it, then call done."
        );
        return Ok(Action::WaitingForReviewers {
            message: format!("{role} has not answered. {next}"),
            next,
        });
    }
    let findings = state.verifier_findings();
    let mut decisions = state.pending_decisions.clone();
    let dismissed: Vec<(&Finding, &verify::Decision)> = decisions
        .iter()
        .filter(|d| d.verdict == Verdict::Dismissed)
        .map(|d| {
            let finding = findings
                .iter()
                .find(|f| f.id == d.id)
                .ok_or("The saved dismissals do not match the findings. Restore the saved run state, then call done.")?;
            Ok((finding, d))
        })
        .collect::<Result<_>>()?;
    let ids: Vec<String> = dismissed.iter().map(|(f, _)| f.id.clone()).collect();
    let model = harness_model(ctx.run_dir, state.round, crate::dismissal::ROLE)?
        .unwrap_or_else(|| "unknown".into());
    let checks = crate::dismissal::read_answer(ctx.top, &path, &dismissed, &model)?;
    apply_checks(&mut decisions, &ids, checks);
    state.pending_decisions.clear();
    settle(ctx, state, &findings, decisions, after)
}
/// Record the verifier's decisions, after any check of its dismissals.
fn settle(
    ctx: &StepContext,
    state: &mut State,
    findings: &[Finding],
    decisions: Vec<verify::Decision>,
    after: String,
) -> Result<Action> {
    state.confirmed = findings
        .iter()
        .filter(|f| {
            decisions.iter().any(|d| {
                d.id == f.id && d.verdict == Verdict::Confirmed && d.conflict_item.is_none()
            })
        })
        .cloned()
        .collect();
    record_confirmed_paths(ctx, state)?;
    // A finding that goes against an item the owner picked for this feedback round waits for
    // one owner question. The owner accept records it as a design change kept in the round.
    state.conflicts = decisions
        .iter()
        .filter(|d| d.verdict == Verdict::DesignChange && d.conflict_item.is_some())
        .map(|d| d.id.clone())
        .collect();
    // A design change never goes to the fixer. With a valid witness, it is a decision for the
    // owner on the pull request. With an invalid one, it is only not fixed: a bad witness never
    // makes it confirmed, so no one builds an unapproved design. A conflict with a round item
    // waits for the owner accept before it is named.
    for decision in decisions
        .iter()
        .filter(|d| d.verdict == Verdict::DesignChange && d.conflict_item.is_none())
    {
        let finding = findings
            .iter()
            .find(|f| f.id == decision.id)
            .expect("checked id");
        let reason = match &decision.witness_problem {
            Some(problem) => format!("design-change witness not accepted: {problem}"),
            None => format!("design-change: {}", decision.reason),
        };
        state.name_decision(ctx.kind, finding, Some(reason), decision.witness.clone());
    }
    // A dismissal that stands never waits for a person. The finding is disputed, with the
    // verifier's reason, for the human review of the pull request. In the final loop of a
    // fix review, a dismissed Low finding is a follow-up.
    for decision in decisions.iter().filter(|d| d.verdict == Verdict::Dismissed) {
        let finding = findings
            .iter()
            .find(|f| f.id == decision.id)
            .expect("checked id");
        if state.final_fix {
            state.name_unfixed(ctx.kind, state::Group::FollowUp, finding, None);
            if !state.follow_ups.iter().any(|f| f.id == finding.id) {
                state.follow_ups.push(finding.clone());
            }
        } else {
            state.name_unfixed(
                ctx.kind,
                state::Group::Disputed,
                finding,
                Some(decision.reason.clone()),
            );
        }
    }
    record_review_tags(ctx, state, findings, &decisions)?;
    // Record the verdict for each merged source too, so each reviewer's own
    // finding id keeps its verdict.
    let copies = decisions
        .iter()
        .flat_map(|d| {
            let finding = findings.iter().find(|f| f.id == d.id).expect("checked id");
            finding.merged.iter().map(|source| verify::Decision {
                id: source.id.clone(),
                merged_into: Some(d.id.clone()),
                ..d.clone()
            })
        })
        .collect::<Vec<_>>();
    state.verdicts.extend(decisions);
    state.verdicts.extend(copies);
    add_evidence(
        state,
        adlc_evidence::put_evidence(
            ctx.top,
            ctx.run,
            adlc_evidence::EvidenceKind::ReviewerAnswer,
            json!({"round":state.round,"verdicts":state.verdicts})
                .to_string()
                .as_bytes(),
        )
        .map_err(|e| e.to_string())?,
    );
    // The verifier's committed reply is part of the reviewed tree. Record it
    // before any outcome, so the statement compares HEAD with this tree.
    state.to = after.clone();
    if !state.conflicts.is_empty() {
        return owner(ctx, state, &conflict_message(state));
    }
    if state.confirmed.is_empty() {
        state.final_fix = false;
        state.phase = Phase::Passed;
        pin_snapshot(ctx, state, &after)?;
        return Ok(Action::Pass);
    }
    // A resolution round asks the owner: a true finding in a conflict resolution is the
    // author's to fix. An accept leaves the findings not fixed.
    if state.resolution {
        state.fix_after_accept = true;
        let count = state.confirmed.len();
        return owner(
            ctx,
            state,
            &format!(
                "The resolution review confirmed {count} finding(s) in the conflict resolution. The author can fix the resolution in a new merge. Answer accept to keep this resolution and list the findings as not fixed on the pull request."
            ),
        );
    }
    state::write(
        ctx.run_dir,
        &ctx.kind.file("-findings.json"),
        &state.confirmed,
    )?;
    pin_snapshot(ctx, state, &after)?;
    clear_rerun_failure(ctx.run_dir, ctx.kind)?;
    state.phase = Phase::Fixing;
    Ok(Action::Continue)
}
/// The owner question for each finding that goes against an item the owner picked for this
/// feedback round.
fn conflict_message(state: &State) -> String {
    let findings = state.verifier_findings();
    let mut lines = Vec::new();
    for id in &state.conflicts {
        let Some(decision) = state.verdicts.iter().rev().find(|d| d.id == *id) else {
            continue;
        };
        let Some(finding) = findings.iter().find(|f| f.id == *id) else {
            continue;
        };
        let item = match decision.conflict_item.as_deref() {
            Some(item_id) => state
                .round_items
                .iter()
                .find(|item| item.id == item_id)
                .map(|item| format!("\"{}\" ({item_id})", item.text.trim()))
                .unwrap_or_else(|| format!("\"{item_id}\"")),
            None => "the round change".into(),
        };
        lines.push(format!(
            "- {} ({}:{}, reviewer {}); the round item is {}.",
            finding.text.trim(),
            finding.path,
            finding.line,
            finding.reviewer,
            item
        ));
    }
    format!(
        "The verifier found {} finding(s) that go against items the owner picked for this feedback round: {}. Answer accept to keep the round's change and record each finding as a design change kept in this round, or restart to review the change again.",
        lines.len(),
        lines.join(" ")
    )
}
/// The fixer's reply in the run folder: the confirmed findings that it leaves for the owner.
fn fix_reply_path(folder: &str, kind: Kind) -> String {
    format!(".adlc/changes/{folder}/{}", kind.file("-fixes.json"))
}
/// The fixer's paths, with its reply when no path already covers it.
fn with_fix_reply(mut may_write: Vec<String>, reply: String) -> Vec<String> {
    if !may_write
        .iter()
        .any(|glob| adlc_paths::glob::matches(glob, &reply))
    {
        may_write.push(reply);
    }
    may_write
}
/// The findings that the fixer's reply leaves for the owner. Only a reply that this fix wrote
/// counts, so a reply of an earlier fix never leaves a finding of this one.
fn left_for_owner(
    ctx: &StepContext,
    state: &State,
    changed: &[String],
    rerun_failed: bool,
) -> Result<Vec<crate::fix::Left>> {
    let path = fix_reply_path(ctx.folder, ctx.kind);
    if !changed.contains(&path) {
        return Ok(vec![]);
    }
    let name = ctx.kind.file("-fixes.json");
    let file = ctx.top.join(&path);
    let unreadable = || format!("Cannot read {name}. Make it a readable file, then call done.");
    match std::fs::symlink_metadata(&file) {
        // A fix that deletes its reply leaves no finding.
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(vec![]),
        Ok(meta) if meta.file_type().is_file() => {}
        _ => return Err(unreadable()),
    }
    let bytes = std::fs::read(&file).map_err(|_| unreadable())?;
    crate::fix::parse_reply(&bytes, &state.confirmed, rerun_failed)
        .map_err(|error| error.replace("review-fixes.json", &name))
}
fn fix(ctx: &StepContext, state: &mut State) -> Result<Action> {
    let reply = fix_reply_path(ctx.folder, ctx.kind);
    let may_write = with_fix_reply(state.may_write.clone(), reply.clone());
    // Saved permissions cannot widen when the repository changes during a fix.
    let after = crate::fix::check_fix_in(
        ctx.top,
        Some(ctx.run_dir),
        &state.to,
        &may_write,
        &frozen_for(state, ctx.folder),
    )?;
    const NO_CHANGE: &str = "The fixer made no change. Fix the confirmed findings inside mayWrite, or leave a finding for the owner in its reply, then call done.";
    if after == state.to {
        if state.final_fix {
            // The fixer applied none of the Low findings of the final loop. They become
            // follow-ups, and the loop ends.
            let confirmed = state.confirmed.clone();
            for finding in &confirmed {
                state.name_unfixed(ctx.kind, state::Group::FollowUp, finding, None);
                if !state.follow_ups.iter().any(|f| f.id == finding.id) {
                    state.follow_ups.push(finding.clone());
                }
            }
            state.final_fix = false;
            state.phase = Phase::Passed;
            return Ok(Action::Pass);
        }
        return Err(NO_CHANGE.into());
    }
    let changed = crate::snapshot::paths(ctx.top, &state.to, &after)?;
    let rerun_failed = rerun_failure(ctx.run_dir, ctx.kind)?.is_some();
    let left = left_for_owner(ctx, state, &changed, rerun_failed)?;
    let given_up: Vec<crate::fix::Left> = left
        .iter()
        .filter(|entry| entry.fails_checks())
        .cloned()
        .collect();
    let mut fixed: Vec<Finding> = state
        .confirmed
        .iter()
        .filter(|finding| !left.iter().any(|l| l.id == finding.id))
        .cloned()
        .collect();
    let code_changes = changed.iter().any(|path| path != &reply);
    if code_changes
        && !given_up.is_empty()
        && state
            .confirmed
            .iter()
            .all(|finding| left.iter().any(|l| l.id == finding.id))
    {
        return Err(
            "The fixer reply gives up every confirmed finding while code changes remain. Fix at least one finding, or remove the code changes, then call done."
                .into(),
        );
    }
    // In the final Low loop, a confirmed Low finding whose path the fix does not change is
    // one that the fixer left out. It becomes a follow-up.
    let left_low: Vec<Finding> = if state.final_fix {
        fixed
            .iter()
            .filter(|finding| !changed.contains(&finding.path))
            .cloned()
            .collect()
    } else {
        Vec::new()
    };
    fixed.retain(|finding| !left_low.iter().any(|l| l.id == finding.id));
    if changed.iter().all(|path| *path == reply) {
        // A reply with no fix must leave every confirmed finding for the owner.
        if !fixed.is_empty() {
            return Err(NO_CHANGE.into());
        }
        final_left_as_follow_ups(ctx.kind, state, &left_low);
        leave_for_owner(ctx.kind, state, &left);
        state.given_up.clear();
        clear_rerun_failure(ctx.run_dir, ctx.kind)?;
        state.to = after.clone();
        pin_snapshot(ctx, state, &after)?;
        state.final_fix = false;
        state.phase = Phase::Passed;
        return Ok(Action::Pass);
    }
    if let Some(check_tests) = ctx.check_tests {
        let paths = changed.clone();
        if let Err(failure) = check_tests(state.round, &paths) {
            state::write(ctx.run_dir, &rerun_file(ctx.kind), &failure)?;
            state.given_up = given_up;
            state::save_kind(ctx.run_dir, state, ctx.kind)?;
            return Err(failure);
        }
        clear_rerun_failure(ctx.run_dir, ctx.kind)?;
        if crate::snapshot::tree_in(ctx.top, Some(ctx.run_dir))? != after {
            return Err("A review test command changed the tree. Stop the command from editing files, commit the intended fix, then call done.".into());
        }
    }
    final_left_as_follow_ups(ctx.kind, state, &left_low);
    leave_for_owner(ctx.kind, state, &left);
    state.given_up.clear();
    // Best effort: a diff that git cannot give leaves the follow-ups open.
    mark_fixed_follow_ups(ctx, state, &after);
    // Until ADLC's checks prove the fix, ADLC can revert it to the reviewed tree.
    // A revert makes only the findings of the fix not fixed.
    let fixes_before = state.fixes.clone();
    state.pending_fix = state
        .snapshot_commit
        .clone()
        .map(|snapshot| state::PendingFix {
            reviewed: state.to.clone(),
            snapshot,
            findings: fixed.clone(),
            fixed_paths: state.fixed_paths.clone(),
            unreviewed_fix: state.unreviewed_fix,
            fix_evidence: state
                .evidence
                .iter()
                .find(|e| {
                    e.name == adlc_evidence::FIX_PATHS_EVIDENCE
                        || e.name == adlc_evidence::FIX_REVIEW_EVIDENCE
                })
                .cloned(),
            fixes: fixes_before,
        });
    // A fix that changed only run data leaves no mark and no review.
    if adlc_evidence::run_data::trees_differ(ctx.top, ctx.run, &state.to, &after)
        .map_err(|e| format!("{} {}", e.message, e.next))?
    {
        let before = state.to.clone();
        let run_data = format!(".adlc/changes/{}/", ctx.folder);
        let delta = ctx
            .fix_size
            .map_or_else(crate::fix_review::FixDelta::not_sized, |size| {
                size(&before, &after)
            });
        for path in crate::snapshot::paths(ctx.top, &before, &after)? {
            if !path.starts_with(&run_data) && !state.fixed_paths.contains(&path) {
                state.fixed_paths.push(path);
            }
        }
        state.fixed_paths.sort();
        let last = std::mem::take(&mut state.final_fix);
        let can_run = !ctx.eval && (ctx.provider.is_some() || ctx.subagents);
        let review = crate::fix_review::review_action(last, !fixed.is_empty(), &delta, can_run);
        let tier = delta.tier();
        state.fixes.push(state::FixRecord {
            size: delta.size,
            carried: delta.carried,
            full: delta.full,
            review: review.into(),
            tier: (review == "ran").then_some(tier),
        });
        state.to = after.clone();
        pin_snapshot(ctx, state, &after)?;
        write_fix_paths(ctx, state)?;
        if review == "ran" {
            return start_fix_review(ctx, state, &before, &fixed, tier);
        }
        if review == "unavailable" {
            state.unreviewed_fix = true;
        }
        state.phase = Phase::Passed;
        return Ok(Action::Pass);
    }
    state.to = after.clone();
    pin_snapshot(ctx, state, &after)?;
    state.final_fix = false;
    state.phase = Phase::Passed;
    Ok(Action::Pass)
}
/// The evidence of the paths of every fix of the step, and one record for each fix.
fn write_fix_paths(ctx: &StepContext, state: &mut State) -> Result<()> {
    let record = json!({
        "schema": adlc_evidence::FIX_PATHS_SCHEMA,
        "paths": state.fixed_paths,
        "fixes": state.fixes,
    });
    let mut evidence = adlc_evidence::put_evidence(
        ctx.top,
        ctx.run,
        adlc_evidence::EvidenceKind::TestOutput,
        record.to_string().as_bytes(),
    )
    .map_err(|e| e.to_string())?;
    evidence.name = adlc_evidence::FIX_PATHS_EVIDENCE.into();
    state.evidence.retain(|entry| {
        entry.name != adlc_evidence::FIX_PATHS_EVIDENCE
            && entry.name != adlc_evidence::FIX_REVIEW_EVIDENCE
    });
    add_evidence(state, evidence);
    Ok(())
}
/// The packet of the fix review: only the diff of the fix, without run data, with the
/// confirmed findings that the fix is for.
fn fix_review_packet(
    ctx: &StepContext,
    state: &State,
    from: &str,
    fixed: &[Finding],
) -> Result<Packet> {
    let to = state.to.clone();
    let mut packet = Packet::between_without_core(
        ctx.top,
        ctx.base,
        from,
        &to,
        (ctx.run, ctx.folder),
        state.round,
        &state.documents_from,
    )?;
    let run_data = format!(".adlc/changes/{}/", ctx.folder);
    packet
        .files
        .retain(|file| !file.path.starts_with(&run_data));
    // The data check in the harness packet also bounds the size.
    let _ = fixed;
    Ok(packet)
}
/// Start the fix review of the fix from `from` to the current tree, for `fixed`.
fn start_fix_review(
    ctx: &StepContext,
    state: &mut State,
    from: &str,
    fixed: &[Finding],
    tier: crate::fix_review::FixTier,
) -> Result<Action> {
    // A fix review that cannot be prepared keeps the old caveat and passes.
    let unavailable = |ctx: &StepContext, state: &mut State| -> Result<Action> {
        if let Some(last) = state.fixes.last_mut() {
            last.review = "unavailable".into();
            last.tier = None;
        }
        state.unreviewed_fix = true;
        state.phase = Phase::Passed;
        write_fix_paths(ctx, state)?;
        Ok(Action::Pass)
    };
    let packet = match fix_review_packet(ctx, state, from, fixed) {
        Ok(packet) => packet,
        Err(_) => return unavailable(ctx, state),
    };
    let Some(pass) = state.fix_passes.checked_add(1) else {
        return unavailable(ctx, state);
    };
    let resolution = crate::fix_review::resolution(ctx.config, tier);
    // This review is a new result for the round; the round's earlier results stay in history.
    state.history.append(&mut state.results);
    state.fix_review_from = Some(from.to_owned());
    if let Some(provider) = ctx.provider {
        let (findings, model) = crate::fix_review::check(
            provider,
            &resolution,
            ctx.run_dir,
            ctx.kind.id(),
            &packet,
            fixed,
        )?;
        let findings = crate::fix_review::name_findings(findings, state.round, pass);
        state.results.push(run::ReviewResult {
            id: crate::fix_review::ROLE.into(),
            model,
            same_family: false,
            assumed_family: false,
            status: Status::Passed,
            findings,
            error: None,
            harness: false,
            removal_confirmations: vec![],
            pass_on_base_classes: vec![],
            preserved_behaviours: vec![],
            test_weakened: None,
        });
        state.fix_passes = pass;
        state.fix_check = None;
        return conclude(ctx, state);
    }
    let id = crate::fix_review::answer_id(ctx.kind.id(), pass);
    let answer = answer_path(ctx.folder, state.round, &id);
    let text = match crate::fix_review::harness_packet(&packet, fixed, &answer) {
        Ok(text) => text,
        Err(_) => return unavailable(ctx, state),
    };
    std::fs::write(ctx.run_dir.join(packet_file(crate::fix_review::ROLE)), text).map_err(|_| {
        "Cannot write the fix review packet. Make the run folder writable and retry done."
            .to_string()
    })?;
    state.fix_check = Some(state::FixCheck {
        from: from.to_owned(),
        fixed: fixed.to_vec(),
        pass,
        model: Some(resolution.model.as_str().into()),
        effort: resolution.effort.clone(),
    });
    state.phase = Phase::FixReviewing;
    Ok(Action::Continue)
}
/// Take the answer of `reviewer.fix`, then verify its findings like other findings.
fn fix_review_answer(ctx: &StepContext, state: &mut State) -> Result<Action> {
    let check = state.fix_check.clone().ok_or_else(|| {
        "The saved fix review has no diff to review. Restore the saved run state, then call done."
            .to_string()
    })?;
    let id = crate::fix_review::answer_id(ctx.kind.id(), check.pass);
    let path = answer_path(ctx.folder, state.round, &id);
    let after = crate::snapshot::tree_in(ctx.top, Some(ctx.run_dir))?;
    let changed = crate::snapshot::paths(ctx.top, &state.to, &after)?;
    let outside: Vec<String> = changed
        .iter()
        .filter(|changed| **changed != path)
        .cloned()
        .collect();
    if !outside.is_empty() {
        return Err(format!(
            "Files changed outside the fix review answer: {}. Restore them and write only {path}, then call done.",
            outside.join(", ")
        ));
    }
    if !changed.contains(&path) {
        let next = format!(
            "Dispatch reviewer.fix as given so it writes {path} without committing it, then call done."
        );
        return Ok(Action::WaitingForReviewers {
            message: format!("reviewer.fix has not answered. {next}"),
            next,
        });
    }
    let the_packet = match fix_review_packet(ctx, state, &check.from, &check.fixed) {
        Ok(packet) => packet,
        Err(_) => {
            if let Some(last) = state.fixes.last_mut() {
                last.review = "unavailable".into();
                last.tier = None;
            }
            state.unreviewed_fix = true;
            state.fix_check = None;
            state.to = after.clone();
            pin_snapshot(ctx, state, &after)?;
            state.phase = Phase::Passed;
            write_fix_paths(ctx, state)?;
            return Ok(Action::Pass);
        }
    };
    let bytes = read_answer_file(ctx.top, &path).map_err(|_| {
        format!(
            "reviewer.fix answer cannot be read. Dispatch reviewer.fix again to rewrite {path}, then call done."
        )
    })?;
    let parsed = check_answer_full(&path, &the_packet, crate::fix_review::ROLE, &bytes)?;
    if parsed.test_weakened.is_some() || !parsed.preserved_behaviours.is_empty() {
        return Err(
            "reviewer.fix must not report `preservedBehaviours` or `testWeakened`. Rewrite the answer without them.".into(),
        );
    }
    let findings = crate::fix_review::name_findings(parsed.findings, state.round, check.pass);
    let model = harness_model(ctx.run_dir, state.round, &id)?.unwrap_or_else(|| "unknown".into());
    state.results.push(run::ReviewResult {
        id: crate::fix_review::ROLE.into(),
        model,
        same_family: false,
        assumed_family: false,
        status: Status::Passed,
        findings,
        error: None,
        harness: true,
        removal_confirmations: vec![],
        pass_on_base_classes: vec![],
        preserved_behaviours: vec![],
        test_weakened: None,
    });
    state.fix_passes = check.pass;
    state.fix_check = None;
    state.fix_review_from = Some(check.from);
    state.to = after;
    let tree = state.to.clone();
    pin_snapshot(ctx, state, &tree)?;
    conclude(ctx, state)
}
/// Marks each follow-up whose cited line this fix changes as fixed in the reviewed tree. Only a
/// follow-up whose file is the same in its own tree and in the reviewed tree counts, so its line
/// still points at the text that the reviewer read. A finding on line 1, which also stands for
/// a whole file, never counts. A later round can raise it again. A diff that git cannot give
/// leaves the follow-up open.
fn mark_fixed_follow_ups(ctx: &StepContext, state: &mut State, after: &str) {
    let reviewed = state.to.clone();
    let Ok(plain) = crate::snapshot::Plain::open(ctx.top) else {
        return;
    };
    for entry in &mut state.unfixed {
        if entry.group != state::Group::FollowUp
            || entry.fixed_in.is_some()
            || entry.finding.line <= 1
        {
            continue;
        }
        let Some(tree) = entry.tree.as_deref() else {
            continue;
        };
        let path = entry.finding.path.as_str();
        if tree != reviewed
            && !plain
                .diff(tree, &reviewed, Some(path))
                .is_ok_and(|diff| diff.is_empty())
        {
            continue;
        }
        let Ok(diff) = plain.diff(&reviewed, after, Some(path)) else {
            continue;
        };
        if changes_line(&String::from_utf8_lossy(&diff), entry.finding.line) {
            entry.fixed_in = Some(reviewed.clone());
        }
    }
}
/// Whether a diff with no context lines changes or removes `line` of the old file. Lines that
/// a hunk only adds do not count: they leave the cited line as it was.
fn changes_line(diff: &str, line: u32) -> bool {
    diff.lines()
        .filter_map(|header| header.strip_prefix("@@ -"))
        .filter_map(|rest| rest.split_whitespace().next())
        .filter_map(|old| {
            let (start, count) = old.split_once(',').unwrap_or((old, "1"));
            Some((start.parse::<u32>().ok()?, count.parse::<u32>().ok()?))
        })
        .any(|(start, count)| (start..start.saturating_add(count)).contains(&line))
}
/// In the final Low loop, the findings whose path the fix did not change become follow-ups.
fn final_left_as_follow_ups(kind: Kind, state: &mut State, findings: &[Finding]) {
    for finding in findings {
        state.name_unfixed(kind, state::Group::FollowUp, finding, None);
        if !state.follow_ups.iter().any(|f| f.id == finding.id) {
            state.follow_ups.push(finding.clone());
        }
    }
}
/// Each finding that the fixer left for the owner or gave up becomes not fixed, with its
/// reason.
fn leave_for_owner(kind: Kind, state: &mut State, left: &[crate::fix::Left]) {
    for entry in left {
        if let Some(finding) = state.confirmed.iter().find(|f| f.id == entry.id).cloned() {
            state.name_unfixed(
                kind,
                state::Group::NotFixed,
                &finding,
                Some(entry.reason.clone()),
            );
        }
    }
}
/// The file that keeps ADLC's last failing review test rerun for the fixer.
fn rerun_file(kind: Kind) -> String {
    kind.file("-test-rerun.json")
}
pub(crate) fn rerun_failure(dir: &Path, kind: Kind) -> Result<Option<String>> {
    let name = rerun_file(kind);
    match std::fs::read(dir.join(&name)) {
        Ok(bytes) => serde_json::from_slice(&bytes)
            .map(Some)
            .map_err(|_| format!("Invalid {name}. Delete it from the run folder, then call done.")),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(_) => Err(format!(
            "Cannot read {name}. Make the run folder readable, then call done."
        )),
    }
}
pub(crate) fn clear_rerun_failure(dir: &Path, kind: Kind) -> Result<()> {
    match std::fs::remove_file(dir.join(rerun_file(kind))) {
        Err(error) if error.kind() != std::io::ErrorKind::NotFound => Err(format!(
            "Cannot remove {}. Make the run folder writable, then call done.",
            rerun_file(kind)
        )),
        _ => Ok(()),
    }
}
fn reopen_round(state: &mut State, kind: Kind, tree: String) {
    // A resolution round has one reviewer, which reads only the resolution. A feedback
    // round takes the reviewer set that ADLC chose from the round's change. Any other
    // reopened round gets the reviewers of the new diff in `review`, not the start set.
    let scope = state.round_scope.take();
    let mut scoped = false;
    let reviewers = if state.resolution && kind == Kind::Review {
        vec![RESOLUTION_REVIEWER.to_owned()]
    } else if kind == Kind::Review
        && let Some(scope) = scope
    {
        scoped = true;
        if scope.reviewers.is_empty() {
            vec![RESOLUTION_REVIEWER.to_owned()]
        } else {
            scope.reviewers
        }
    } else if kind == Kind::Review {
        Vec::new()
    } else {
        state.reviewers.clone()
    };
    start_round(state, tree, reviewers);
    state.scoped_reviewers = scoped;
}

/// Set the items that the owner picked for a feedback round of this step. A design-change
/// witness can quote the text of one item.
pub fn set_round_items(
    run_dir: &Path,
    kind: Kind,
    round: u32,
    items: Vec<RoundItem>,
) -> Result<()> {
    let Some(mut state) = state::load_kind(run_dir, kind)? else {
        return Ok(());
    };
    state.round_items = items;
    state.round_items_round = Some(round);
    state.conflicts.clear();
    state::save_kind(run_dir, &state, kind)
}

/// Mark the next reopened round of a passed step with the work that ADLC chose from the
/// feedback round's change (contract §6, "Round scope"). Returns whether the step has a saved
/// state. `None` clears any earlier scope.
pub fn set_round_scope(
    run_dir: &Path,
    kind: Kind,
    scope: Option<crate::state::RoundScope>,
) -> Result<bool> {
    let Some(mut state) = state::load_kind(run_dir, kind)? else {
        return Ok(false);
    };
    if state.round_scope != scope {
        state.round_scope = scope;
        state::save_kind(run_dir, &state, kind)?;
    }
    Ok(true)
}

fn start_round(state: &mut State, tree: String, reviewers: Vec<String>) {
    state.pending_fix = None;
    state.fix_check = None;
    state.fix_passes = 0;
    state.final_fix = false;
    state.fix_review_from = None;
    state.from = std::mem::replace(&mut state.to, tree);
    state.round += 1;
    state.reviewers = reviewers;
    state.history.append(&mut state.results);
    state.staged.clear();
    state.round_scoped = false;
    state.reviewer_deadlines.clear();
    state.reviewer_fallbacks.clear();
    state.active_fallbacks.clear();
    state.scoped_reviewers = false;
    state.phase = Phase::Reviewing;
}
/// An owner's answer to an owner handover, other than `stop`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OwnerDecision {
    /// Pass the step on the reviewed tree. The statement keeps `needs-attention`.
    Accept,
    /// Start the review again at round 1 on the current tree.
    Restart,
}
impl OwnerDecision {
    pub fn parse(text: &str) -> Option<Self> {
        match text.trim().to_ascii_lowercase().as_str() {
            "accept" => Some(Self::Accept),
            "restart" => Some(Self::Restart),
            _ => None,
        }
    }
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Accept => "accept",
            Self::Restart => "restart",
        }
    }
}
/// Record the owner's decision on a waiting handover. The caller must prove
/// that a person decided. The next `advance` applies it.
pub fn decide_kind(dir: &Path, kind: Kind, decision: OwnerDecision) -> Result<()> {
    let mut state = state::load_kind(dir, kind)?
        .filter(State::waiting_owner)
        .ok_or_else(|| {
            format!(
                "{} is not waiting for an owner decision. Call next to see the current step.",
                kind.title()
            )
        })?;
    match decision {
        OwnerDecision::Accept => state.accepted = true,
        OwnerDecision::Restart => state.restart = true,
    }
    state::save_kind(dir, &state, kind)
}
fn owner(ctx: &StepContext, state: &mut State, reason: &str) -> Result<Action> {
    state.phase = Phase::Owner;
    state.owner_reason = Some(reason.into());
    let tree = state.to.clone();
    pin_snapshot(ctx, state, &tree)?;
    Ok(Action::Owner(state.notice().unwrap()))
}
/// A review of a change to team rules passes only with a review eval of the
/// reviewed tree (contract §11.2, "Review eval in a run"). The eval's report is
/// `review-eval` evidence of the review statement. Without a rule change the
/// eval skips, records nothing and makes no model call. Uncached trials run
/// through the harness, in batches of reviewer dispatches.
fn review_eval(ctx: &StepContext, state: &mut State) -> Result<Action> {
    if state.review_eval.as_deref() == Some(state.to.as_str()) {
        return Ok(Action::Pass);
    }
    let base_config = crate::rules::base_text(ctx.top, ctx.base, ".adlc/config.json")?;
    let config = crate::eval::cheap_config(base_config.as_deref())?;
    let step = crate::eval_harness::run(&crate::eval_harness::Run {
        top: ctx.top,
        run: ctx.folder,
        base: ctx.base,
        head: &state.to,
        config: &config,
        run_dir: ctx.run_dir,
        kind: ctx.kind,
    })?;
    let report = match step {
        crate::eval_harness::Step::Done(report) => *report,
        crate::eval_harness::Step::Dispatched => return Ok(Action::Continue),
        crate::eval_harness::Step::Waiting(paths) => {
            let next = "Dispatch every review eval entry that has not answered, as given, without committing the answers, then call done.".to_string();
            return Ok(Action::WaitingForReviewers {
                message: format!(
                    "The review eval of this change to team rules waits for {} reviewer answer(s): {}. {next}",
                    paths.len(),
                    paths.join(", ")
                ),
                next,
            });
        }
    };
    if report.outcome == crate::eval::Outcome::Partial {
        return Err(format!(
            "The review eval of this change to team rules stopped before every trial ran: {} Call done to run the remaining trials.",
            report.reasons.join(" ")
        ));
    }
    state.review_eval = Some(state.to.clone());
    if report.outcome == crate::eval::Outcome::Skip {
        state.evidence.retain(|e| e.name != crate::eval::EVIDENCE);
        return Ok(Action::Pass);
    }
    let bytes = serde_json::to_vec(&report)
        .map_err(|_| "Cannot encode the review eval report. Retry done.".to_string())?;
    let mut evidence = adlc_evidence::put_evidence(
        ctx.top,
        ctx.run,
        adlc_evidence::EvidenceKind::TestOutput,
        &bytes,
    )
    .map_err(|e| e.to_string())?;
    evidence.name = crate::eval::EVIDENCE.into();
    // One eval report per statement: the eval of the current reviewed tree.
    state.evidence.retain(|e| e.name != crate::eval::EVIDENCE);
    add_evidence(state, evidence);
    if report.exit_code() == 0 {
        return Ok(Action::Pass);
    }
    owner(
        ctx,
        state,
        &format!(
            "The review eval of this change to team rules ended {}: {} {}",
            report.outcome_name(),
            report.line(),
            report.reasons.join(" ")
        ),
    )
}

/// The tag that ADLC records for `finding`: its eligible tag when the tag can raise the
/// level on production code and the verifier confirmed both the finding and the tag.
pub fn recorded_tag(
    finding: &Finding,
    confirmed: bool,
    production: bool,
) -> Option<adlc_evidence::review_tags::ReviewTag> {
    let tag = finding.eligible_tag()?;
    (production && confirmed && tag != adlc_evidence::review_tags::ReviewTag::Contract)
        .then_some(tag)
}

/// Keep confirmed tags across review rounds in one content-addressed evidence record.
fn record_review_tags(
    ctx: &StepContext,
    state: &mut State,
    findings: &[Finding],
    decisions: &[verify::Decision],
) -> Result<()> {
    use adlc_evidence::review_tags::{
        ConfirmedReviewTag, MAX_REVIEW_TAG_REASON_CHARS, REVIEW_TAGS_EVIDENCE, REVIEW_TAGS_SCHEMA,
        ReviewTagsEvidence,
    };
    let mut entries = if let Some(reference) = state
        .evidence
        .iter()
        .find(|e| e.name == REVIEW_TAGS_EVIDENCE)
    {
        let bytes = adlc_evidence::read_evidence(ctx.top, ctx.run, reference)
            .map_err(|e| e.to_string())?
            .ok_or(
                "Cannot read the review tags evidence. Restore the evidence ref, then retry done.",
            )?;
        let record: ReviewTagsEvidence = serde_json::from_slice(&bytes).map_err(
            |_| "Invalid review tags evidence. Restore the evidence ref, then retry done.",
        )?;
        if record.shape_problem().is_some() {
            return Err(
                "Invalid review tags evidence. Restore the evidence ref, then retry done.".into(),
            );
        }
        record.findings
    } else {
        Vec::new()
    };
    for finding in findings {
        // Only a `sensitive` or `hard-to-undo` tag on production code, from a reviewer that may
        // tag, raises the level. A `contract` tag waits for the `contract-change` signal
        // (contract §5, "Review findings that raise the level").
        let production = ctx
            .production
            .is_none_or(|production| production(&finding.path));
        // Only a finding and a tag that the verifier both confirmed record the tag. An
        // overturned dismissal is sent to the fixer, but the verifier did not confirm it.
        let confirmed = decisions
            .iter()
            .any(|d| d.id == finding.id && d.tag_confirmed());
        let Some(tag) = recorded_tag(finding, confirmed, production) else {
            continue;
        };
        let clean = crate::scrub::evidence_text(&finding.text);
        let mut words = Vec::new();
        for word in clean.split_whitespace() {
            words.push(word);
            if word
                .chars()
                .last()
                .is_some_and(|ch| matches!(ch, '.' | '!' | '?'))
            {
                break;
            }
        }
        let reason: String = words
            .join(" ")
            .chars()
            .take(MAX_REVIEW_TAG_REASON_CHARS)
            .collect();
        entries.push(ConfirmedReviewTag {
            id: finding.id.clone(),
            tag,
            reason,
        });
    }
    if entries.is_empty() {
        return Ok(());
    }
    let mut record = ReviewTagsEvidence {
        schema: REVIEW_TAGS_SCHEMA.into(),
        findings: entries,
    };
    let bytes = record.bounded_bytes().map_err(str::to_string)?;
    let mut reference = adlc_evidence::put_evidence(
        ctx.top,
        ctx.run,
        adlc_evidence::EvidenceKind::TestOutput,
        &bytes,
    )
    .map_err(|e| e.to_string())?;
    reference.name = REVIEW_TAGS_EVIDENCE.into();
    state.evidence.retain(|e| e.name != REVIEW_TAGS_EVIDENCE);
    add_evidence(state, reference);
    Ok(())
}

fn add_evidence(state: &mut State, evidence: adlc_evidence::EvidenceRef) {
    if !state.evidence.contains(&evidence) {
        state.evidence.push(evidence);
    }
}

/// Write the tests reviewer's removal confirmations as one evidence record on the review
/// statement. The latest tests answer of the step is the authority, including a round with
/// no removals that clears an earlier confirmation.
fn write_removal_confirmations(ctx: &StepContext, state: &mut State) -> Result<()> {
    use adlc_packs::test_removal::{CONFIRMATION_EVIDENCE, CONFIRMATION_SCHEMA, Confirmed};
    let result = state
        .results
        .iter()
        .rev()
        .find(|result| result.id == "tests")
        .or_else(|| {
            state
                .history
                .iter()
                .rev()
                .find(|result| result.id == "tests")
        });
    let confirmations = result
        .map(|result| result.removal_confirmations.clone())
        .unwrap_or_default();
    state
        .evidence
        .retain(|entry| entry.name != CONFIRMATION_EVIDENCE);
    if confirmations.is_empty() {
        return Ok(());
    }
    let record = Confirmed {
        schema: CONFIRMATION_SCHEMA.into(),
        removals: confirmations,
    };
    let bytes = serde_json::to_vec(&record)
        .map_err(|_| "Cannot encode the removal confirmation record. Retry done.".to_string())?;
    let mut evidence = adlc_evidence::put_evidence(
        ctx.top,
        ctx.run,
        adlc_evidence::EvidenceKind::TestOutput,
        &bytes,
    )
    .map_err(|e| e.to_string())?;
    evidence.name = CONFIRMATION_EVIDENCE.into();
    add_evidence(state, evidence);
    Ok(())
}

/// Keep the `tests` reviewer's preserved-behaviour result on the review statement when it
/// reported one (contract §6, "`base-proof`").
fn record_tests_review(ctx: &StepContext, state: &mut State) -> Result<()> {
    let Some(result) = state
        .history
        .iter()
        .chain(&state.results)
        .rev()
        .find(|result| result.id == "tests" && result.test_weakened.is_some())
    else {
        return Ok(());
    };
    let record = adlc_evidence::TestsReview {
        schema: adlc_evidence::TESTS_REVIEW_SCHEMA.into(),
        behaviours: result.preserved_behaviours.clone(),
        test_weakened: result.test_weakened.unwrap_or(false),
    };
    let bytes = serde_json::to_vec(&record).map_err(|e| e.to_string())?;
    let mut evidence = adlc_evidence::put_evidence(
        ctx.top,
        ctx.run,
        adlc_evidence::EvidenceKind::TestOutput,
        &bytes,
    )
    .map_err(|e| e.to_string())?;
    evidence.name = adlc_evidence::TESTS_REVIEW_EVIDENCE.into();
    state
        .evidence
        .retain(|entry| entry.name != adlc_evidence::TESTS_REVIEW_EVIDENCE);
    add_evidence(state, evidence);
    Ok(())
}

/// Keep the paths of the confirmed findings across rounds in one evidence record, so the
/// gate can re-derive the carried risk of a later feedback round (contract §10, "Feedback
/// round scope at the gate").
fn record_confirmed_paths(ctx: &StepContext, state: &mut State) -> Result<()> {
    if state.confirmed.is_empty() {
        return Ok(());
    }
    let mut paths: Vec<String> = state
        .evidence
        .iter()
        .find(|entry| entry.name == adlc_evidence::CONFIRMED_FINDINGS_EVIDENCE)
        .and_then(|reference| {
            adlc_evidence::read_evidence(ctx.top, ctx.run, reference)
                .ok()
                .flatten()
        })
        .and_then(|bytes| serde_json::from_slice::<Value>(&bytes).ok())
        .and_then(|record| record["paths"].as_array().cloned())
        .unwrap_or_default()
        .into_iter()
        .filter_map(|path| path.as_str().map(str::to_owned))
        .collect();
    for finding in &state.confirmed {
        if !paths.contains(&finding.path) {
            paths.push(finding.path.clone());
        }
    }
    paths.sort();
    paths.dedup();
    let record = json!({
        "schema": adlc_evidence::CONFIRMED_FINDINGS_SCHEMA,
        "paths": paths,
    });
    let mut evidence = adlc_evidence::put_evidence(
        ctx.top,
        ctx.run,
        adlc_evidence::EvidenceKind::TestOutput,
        record.to_string().as_bytes(),
    )
    .map_err(|e| e.to_string())?;
    evidence.name = adlc_evidence::CONFIRMED_FINDINGS_EVIDENCE.into();
    state
        .evidence
        .retain(|entry| entry.name != adlc_evidence::CONFIRMED_FINDINGS_EVIDENCE);
    add_evidence(state, evidence);
    Ok(())
}
pub fn terminal(run_dir: &Path) -> Result<Option<Terminal>> {
    terminal_kind(run_dir, Kind::Review)
}
pub fn terminal_kind(run_dir: &Path, kind: Kind) -> Result<Option<Terminal>> {
    let Some(state) = state::load_kind(run_dir, kind)? else {
        return Ok(None);
    };
    let result = match state.phase {
        Phase::Passed => adlc_evidence::StepResult::Pass,
        Phase::Owner => adlc_evidence::StepResult::NeedsAttention,
        Phase::NotRun => adlc_evidence::StepResult::NotRun {
            reason: state
                .not_run_reason
                .clone()
                .unwrap_or_else(|| NO_SUBAGENTS.into()),
        },
        _ => return Ok(None),
    };
    let all = state
        .history
        .iter()
        .chain(&state.results)
        .collect::<Vec<_>>();
    let ids = all.iter().map(|r| r.id.clone()).collect::<BTreeSet<_>>();
    let reviewers = ids
        .into_iter()
        .map(|id| {
            let findings = all
                .iter()
                .filter(|r| r.id == id)
                .flat_map(|r| &r.findings)
                .collect::<Vec<_>>();
            let count = |verdict| {
                findings
                    .iter()
                    .filter(|f| {
                        state
                            .verdicts
                            .iter()
                            .any(|d| d.id == f.id && d.verdict == verdict)
                    })
                    .count() as u32
            };
            adlc_evidence::Reviewer {
                model: all.iter().rev().find(|r| r.id == id).unwrap().model.clone(),
                confirmed: count(Verdict::Confirmed),
                dismissed: count(Verdict::Dismissed),
                // A design change with an accepted witness is a decision for the owner on the
                // pull request. No verdict waits for a person during the run.
                needs_person: findings
                    .iter()
                    .filter(|f| {
                        state
                            .verdicts
                            .iter()
                            .any(|d| d.id == f.id && d.owner_decision())
                    })
                    .count() as u32,
                follow_ups: state
                    .follow_ups
                    .iter()
                    .filter(|f| f.reviewers().any(|r| r == id))
                    .count() as u32,
                id,
            }
        })
        .collect();
    let mut missing_capabilities = if all.iter().any(|r| r.same_family) {
        vec![
            if kind == Kind::SecondOpinion {
                "second-opinion-third-family"
            } else {
                "reviewer-other-family"
            }
            .into(),
        ]
    } else if all.iter().any(|r| r.assumed_family) {
        vec![
            if kind == Kind::SecondOpinion {
                "second-opinion-family-proof"
            } else {
                "reviewer-family-proof"
            }
            .into(),
        ]
    } else {
        vec![]
    };
    // A harness-route answer is a file in the branch. ADLC cannot prove which model
    // wrote it, or that a reviewer wrote it.
    if all.iter().any(|r| r.harness) {
        missing_capabilities.push("reviewer-model-proof".into());
    }
    // A fix after the last reviewer round has no reviewer behind it, only ADLC's checks.
    if state.unreviewed_fix {
        missing_capabilities.push(FIX_REVIEW.into());
    }
    // A feedback round whose change was not deep and carried no risk needed no second
    // opinion. An earlier second opinion read the pull request (contract §6, "Round scope").
    if state.round_scoped {
        missing_capabilities.push("round-scoped".into());
    }
    // A fix that failed its checks was reverted. Its findings are not fixed.
    if !state.reverted.is_empty() {
        missing_capabilities.push(FIX_REVERTED.into());
    }
    let notice = state.notice();
    Ok(Some(Terminal {
        result,
        reviewers,
        evidence: state.evidence,
        missing_capabilities,
        reviewed_tree: state.to,
        notice,
        autofix: state.autofix,
    }))
}

/// Keep packet trees and fixer baselines reachable after garbage collection.
/// A local retention ref keeps the chain even when closing a run moves the
/// reviewed ref to the branch head. Evidence still contains no diff.
fn pin_snapshot(ctx: &StepContext, state: &mut State, tree: &str) -> Result<String> {
    pin_tree(ctx.top, ctx.run, ctx.base, ctx.kind, state, tree)
}
pub(crate) fn pin_tree(
    top: &Path,
    run: &str,
    base: &str,
    kind: Kind,
    state: &mut State,
    tree: &str,
) -> Result<String> {
    if run.is_empty() || !run.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-') {
        return Err("The ticket is not a safe ref component. Use the ticket id returned by start, then retry done.".into());
    }
    if let Some(commit) = &state.snapshot_commit {
        let previous_tree =
            crate::snapshot::text(top, &["rev-parse", &format!("{commit}^{{tree}}")])?;
        if previous_tree.trim() == tree {
            return Ok(commit.clone());
        }
    }
    let mut command = crate::snapshot::write_command(top)?;
    command.args([
        "-c",
        "commit.gpgsign=false",
        "commit-tree",
        tree,
        "-m",
        "Review snapshot",
    ]);
    if let Some(parent) = &state.snapshot_commit {
        command.args(["-p", parent]);
    } else if crate::snapshot::text(top, &["cat-file", "-t", base])?.trim() == "commit" {
        command.args(["-p", base]);
    }
    let commit = String::from_utf8(crate::snapshot::output(&mut command)?)
        .map_err(|_| "Cannot read snapshot commit. Check git and retry done.".to_string())?;
    let commit = commit.trim().to_string();
    // Proposed: retain intermediate packet trees independently of the closing
    // certificate's reviewed ref. Only ADLC pins the final reviewed HEAD;
    // publishing synthetic snapshot commits there would make that push diverge.
    // Publication of this local retention ref is not implicit.
    crate::snapshot::output(crate::snapshot::write_command(top)?.args([
        "update-ref",
        &format!("refs/adlc/{}-snapshots/{}", kind.id(), run),
        &commit,
    ]))?;
    state.snapshot_commit = Some(commit.clone());
    Ok(commit)
}

#[cfg(test)]
mod preserved_behaviour_tests {
    use super::*;
    use adlc_models::ModelsConfig;
    use adlc_review_fixtures::review_support::{RUN, Repo, finished, git};
    use serde_json::json;

    fn context<'a>(repo: &'a Repo, config: &'a ModelsConfig) -> Context<'a> {
        Context {
            top: &repo.top,
            run_dir: &repo.dir,
            run: RUN,
            folder: RUN,
            base: &repo.base,
            reviewers: vec!["correctness".into(), "tests".into()],
            may_write: vec!["src/**".into()],
            frozen: vec![],
            changed_checks: vec![],
            plan_warnings: vec![],
            deferred_checks: vec![],
            fix_size: None,
            eval: false,
            signals: vec!["behavior-change".into()],
            config,
            provider: None,
            autofix: Default::default(),
            covered: None,
            production: None,
        }
    }

    fn answer(repo: &Repo, round: u32, id: &str, value: serde_json::Value) {
        repo.write(
            &format!(".adlc/changes/{RUN}/review-r{round}-{id}.json"),
            &finished(value).to_string(),
        );
    }

    fn waits_for(result: Result<Action>, id: &str) {
        match result {
            Ok(Action::WaitingForReviewers { message, .. }) => assert!(
                message.contains(&format!("reviewer.{id} has not answered")),
                "{message}"
            ),
            other => panic!("a partial set must wait for reviewers: {other:?}"),
        }
    }

    #[test]
    fn tests_reviewer_reports_preserved_behaviours_on_the_signed_result() {
        let config = ModelsConfig::builtin();
        let spec = "# Refactor\n\n## Intent\nKeep the behavior.\n\n## Done when\nThe answer returns 42.\n\n## Behavior choices\n- No new test: Rename a helper.\n- Keeps: The answer returns 42.\n- Keeps: Bad input is rejected.\n\n## Out of scope\n- Other work.\n\n---\n\n## Appendix\n### Checks\nCheck 1: `git --version`\n";
        let ticket = json!({
            "schema": "adlc.ticket/1",
            "decisions": [],
            "retroactive": {"schema": "adlc.retroactive/1"},
            "tests": {"required": true, "skipReason": null}
        });
        for (label, reply, passes, error) in [
            (
                "valid",
                json!({
                    "findings": [],
                    "preservedBehaviours": [
                        {"behaviour": "The answer returns 42.", "preserved": true},
                        {"behaviour": "Bad input is rejected.", "preserved": true}
                    ],
                    "testWeakened": false
                }),
                true,
                "",
            ),
            (
                "missing fields",
                json!({"findings": []}),
                false,
                "Set `testWeakened`",
            ),
            (
                "wrong behaviour",
                json!({
                    "findings": [],
                    "preservedBehaviours": [
                        {"behaviour": "Another behavior.", "preserved": true},
                        {"behaviour": "Bad input is rejected.", "preserved": true}
                    ],
                    "testWeakened": false
                }),
                false,
                "Set one `preservedBehaviours` entry",
            ),
        ] {
            let mut repo = Repo::default();
            repo.write(&format!(".adlc/changes/{RUN}/spec.md"), spec);
            repo.write(
                &format!(".adlc/changes/{RUN}/ticket.json"),
                &ticket.to_string(),
            );
            git(&repo.top, &["add", "."]);
            git(
                &repo.top,
                &["commit", "--no-gpg-sign", "-qm", "Retroactive plan"],
            );
            repo.base = git(&repo.top, &["rev-parse", "HEAD"]);
            repo.write("src/a.rs", "changed\n");
            let approved = adlc_ticket::approval::covered_ticket(
                &adlc_ticket::spec::parse(spec).unwrap(),
                &ticket,
            );
            let mut ctx = context(&repo, &config);
            ctx.reviewers = vec!["correctness".into()];
            ctx.signals.clear();
            let reader = || Ok(Some(approved.clone()));
            ctx.covered = Some(&reader);
            assert_eq!(
                advance_with_approved_plan(&ctx, &approved).unwrap(),
                Action::Continue,
                "{label}"
            );
            let state = state::load(&repo.dir).unwrap().unwrap();
            assert_eq!(state.reviewers, ["correctness", "tests"], "{label}");
            let choice = state
                .chosen
                .iter()
                .find(|choice| choice.reviewer == "tests")
                .unwrap();
            assert_eq!(
                serde_json::to_value(&choice.reasons).unwrap(),
                json!([{"by": "preserved-behaviour"}]),
                "{label}"
            );
            let packet = std::fs::read_to_string(repo.dir.join("review-packet-tests.txt")).unwrap();
            assert!(packet.contains("keptBehaviours"), "{label}");
            assert!(packet.contains("The answer returns 42."), "{label}");
            assert!(packet.contains("Each entry in `keptBehaviours`"), "{label}");
            let common =
                std::fs::read_to_string(repo.dir.join("review-packet-correctness.txt")).unwrap();
            let (_, data) = common.split_once(crate::packet::DATA_HEADER).unwrap();
            let data: serde_json::Value = serde_json::from_str(data).unwrap();
            assert!(data.get("keptBehaviours").is_none(), "{label}");
            answer(&repo, 1, "correctness", json!({"findings": []}));
            waits_for(advance_with_approved_plan(&ctx, &approved), "tests");
            answer(&repo, 1, "tests", reply);
            let result = advance_with_approved_plan(&ctx, &approved);
            if passes {
                assert_eq!(result.unwrap(), Action::Pass, "{label}");
                let state = state::load(&repo.dir).unwrap().unwrap();
                let entry = state
                    .evidence
                    .iter()
                    .find(|entry| entry.name == adlc_evidence::TESTS_REVIEW_EVIDENCE)
                    .expect("tests-review evidence");
                let bytes = adlc_evidence::read_evidence(&repo.top, RUN, entry)
                    .unwrap()
                    .unwrap();
                let record: adlc_evidence::TestsReview = serde_json::from_slice(&bytes).unwrap();
                assert_eq!(record.schema, adlc_evidence::TESTS_REVIEW_SCHEMA);
                assert!(!record.test_weakened);
                assert_eq!(
                    record.behaviours,
                    vec![
                        adlc_evidence::PreservedBehaviour {
                            behaviour: "The answer returns 42.".into(),
                            preserved: true
                        },
                        adlc_evidence::PreservedBehaviour {
                            behaviour: "Bad input is rejected.".into(),
                            preserved: true
                        }
                    ]
                );
            } else {
                let message = result.unwrap_err();
                assert!(message.contains(error), "{label}: {message}");
            }
        }
    }
}
