//! The run store seen through its sessions (contract 8): the core's side of
//! [`RunLookup`], so the run's whole session tree is held to its open step.
//!
//! The trait lives in `adlc-paths`, which does not know the core. The core
//! depends on it and implements the trait here, over the state on disk.

use crate::git::Repo;
use crate::refusal::Refusal;
use crate::state;
use crate::steps::StepTable;
use adlc_packs::static_commands::{Resolver, Source};
use adlc_paths::config;
use adlc_paths::decide::{
    Decision, GuardedStep, Listed, ListedWord, RunLookup, StepContext, TestConfigRepair,
};
use std::{
    collections::{BTreeMap, BTreeSet},
    path::Path,
};

/// The harness that the path rules assume when a request names none.
pub const DEFAULT_HARNESS: &str = "opencode";

/// Looks runs up in the store of `repo`, for one call.
///
/// The harness supplies the caller's parent. Recorded links complete its whole
/// chain. Binding and decision share one snapshot of every intersecting run.
pub struct StoreLookup<'a> {
    repo: &'a Repo,
    table: &'a StepTable,
    session: &'a str,
    runs: Result<Vec<state::RunState>, Decision>,
    /// Open runs of this worktree's branch that do not hold the caller (contract 8,
    /// "Guarded sessions"). The guard denies the caller's writes while one is open.
    outside: Vec<state::RunState>,
    /// The eval mode of the process, which decides how approvals verify.
    eval: Option<&'a crate::eval::EvalMode>,
    /// The harness that sent the call. It picks the harness's message tools and the tool
    /// names in denials.
    harness: &'a str,
    /// The harness's per-session notes folder, as its hook input names it.
    scratchpad: Option<&'a str>,
}

impl<'a> StoreLookup<'a> {
    pub fn new(
        repo: &'a Repo,
        table: &'a StepTable,
        session: &'a str,
        parent: Option<&'a str>,
    ) -> Self {
        // Cache absent links too: shared ancestors cost one read per call.
        let mut parents = BTreeMap::new();
        let mut parent_of = |current: &str| {
            parents
                .entry(current.to_string())
                .or_insert_with(|| {
                    if current == session && parent.is_some() {
                        parent.map(str::to_string)
                    } else {
                        state::parent_of(&repo.common_dir, current)
                    }
                })
                .clone()
        };
        let open = state::open_runs(&repo.common_dir);
        let runs = adlc_paths::decide::session_chain(session, &mut parent_of).and_then(|chain| {
            let mut seen = BTreeSet::new();
            let mut runs = Vec::new();
            for run in open.iter().cloned() {
                let members = run.session_members(&mut parent_of);
                let dir = state::run_dir(&repo.common_dir, &run.run);
                if chain.is_disjoint(&members) {
                    // A damaged policy must not hide a session it previously named.
                    let indexed = crate::adoption::mentions_any(&dir, &chain).map_err(|error| {
                        Decision::Deny {
                            reason: error.message,
                            next: error.next,
                        }
                    })?;
                    if indexed {
                        crate::adoption::Policy::load(&dir).map_err(|error| Decision::Deny {
                            reason: error.message,
                            next: error.next,
                        })?;
                    }
                    continue;
                }
                if !seen.insert(run.run.clone()) {
                    continue;
                }
                let policy =
                    crate::adoption::Policy::load(&dir).map_err(|error| Decision::Deny {
                        reason: error.message,
                        next: error.next,
                    })?;
                // A blocked subtree retains coverage from holders known before its
                // refused start, but not coverage created solely by a later adoption.
                let mut prior: Option<BTreeSet<String>> = None;
                let mut current = session.to_string();
                while chain.contains(&current) {
                    if current == run.session {
                        break;
                    }
                    if let Some(block) = policy.blocked.get(&current) {
                        prior = Some(match prior {
                            Some(existing) => existing
                                .intersection(&block.prior_members)
                                .cloned()
                                .collect(),
                            None => block.prior_members.clone(),
                        });
                    } else if run.sessions.contains(&current) || policy.granted.contains(&current) {
                        break;
                    }
                    let Some(parent) = parent_of(&current) else {
                        break;
                    };
                    current = parent;
                }
                let effective =
                    prior.map_or(members, |seeds| expand_members(seeds, &mut parent_of));
                if !chain.is_disjoint(&effective) {
                    runs.push(run);
                }
            }
            runs.sort_by_key(|run| std::cmp::Reverse((run.session == session, run.run.clone())));
            Ok(runs)
        });
        // A run that does not load may govern this caller. Deny, as for a damaged policy.
        let runs = match state::damaged_run(&repo.common_dir) {
            Some(refusal) => Err(Decision::Deny {
                reason: refusal.message,
                next: refusal.next,
            }),
            None => runs,
        };
        let outside = match &runs {
            Ok(governing) => {
                let mut candidates = open
                    .into_iter()
                    .filter(|run| governing.iter().all(|held| held.run != run.run))
                    .peekable();
                match &repo.branch {
                    Some(branch) => candidates
                        .filter(|run| run.branch.as_deref() == Some(branch.as_str()))
                        .collect(),
                    None if candidates.peek().is_none() => Vec::new(),
                    None => {
                        // A detached HEAD does not name the branch of this worktree. Fail
                        // closed: a run counts as here unless another worktree has its
                        // branch checked out.
                        let elsewhere = branches_checked_out_elsewhere(repo);
                        candidates
                            .filter(|run| {
                                elsewhere.as_ref().is_none_or(|elsewhere| {
                                    run.branch
                                        .as_ref()
                                        .is_none_or(|branch| !elsewhere.contains(branch))
                                })
                            })
                            .collect()
                    }
                }
            }
            Err(_) => Vec::new(),
        };
        Self {
            repo,
            table,
            session,
            runs,
            outside,
            eval: None,
            harness: DEFAULT_HARNESS,
            scratchpad: None,
        }
    }

    /// Verify approvals with the process's eval mode.
    pub fn with_eval(mut self, eval: Option<&'a crate::eval::EvalMode>) -> Self {
        self.eval = eval;
        self
    }

    /// Judge calls as calls of `harness`, one of [`adlc_paths::tools::HARNESSES`].
    pub fn with_harness(mut self, harness: &'a str) -> Self {
        self.harness = harness;
        self
    }

    /// Let plain writes land in the harness's per-session notes folder `scratchpad`
    /// (contract 8, "Agent notes"). Only the harness's own hook input names it.
    pub fn with_scratchpad(mut self, scratchpad: Option<&'a str>) -> Self {
        self.scratchpad = scratchpad;
        self
    }

    /// A wrong table must refuse, not look like a missing run (which allows writes).
    pub fn check_table_binding(&self) -> Result<(), Refusal> {
        let Ok(runs) = &self.runs else {
            // The decision returns the caller-chain denial unchanged.
            return Ok(());
        };
        for run in runs {
            let dir = state::run_dir(&self.repo.common_dir, &run.run);
            let checked = adlc_packs::freeze::frozen_paths(&dir)
                .map_err(|e| Refusal::new("state-unreadable", e.message, e.next))
                .and_then(|_| self.table.check_binding(&dir));
            if let Err(mut refusal) = checked {
                if runs.len() > 1 {
                    refusal.message = format!("Run {}: {}", run.run, refusal.message);
                }
                return Err(refusal);
            }
        }
        Ok(())
    }

    /// The same distinct open runs used for path decisions, without resolving steps.
    pub(crate) fn governing_runs(&self) -> &[state::RunState] {
        self.runs.as_deref().unwrap_or_default()
    }

    /// A fresh single-run lookup for callers inspecting one run's current phase.
    pub fn step_of(&self, session: &str) -> Option<StepContext> {
        let run = state::find_open_run_of(&self.repo.common_dir, session)?;
        self.context(&run).map(|guarded| guarded.context)
    }
}

/// The branches checked out in the other worktrees of the clone, or `None` when git
/// cannot list them.
fn branches_checked_out_elsewhere(repo: &Repo) -> Option<BTreeSet<String>> {
    let list = crate::git::git_read(&repo.top, &["worktree", "list", "--porcelain", "-z"]).ok()?;
    let here = repo.top.canonicalize().ok()?;
    let mut branches = BTreeSet::new();
    let mut other = false;
    for field in list.split('\0') {
        if let Some(top) = field.strip_prefix("worktree ") {
            // A folder that does not resolve may be this one, so it does not count.
            other = Path::new(top).canonicalize().is_ok_and(|top| top != here);
        } else if let Some(branch) = field.strip_prefix("branch refs/heads/")
            && other
        {
            branches.insert(branch.to_string());
        }
    }
    Some(branches)
}

fn expand_members(
    mut members: BTreeSet<String>,
    parent_of: &mut impl FnMut(&str) -> Option<String>,
) -> BTreeSet<String> {
    for seed in members.clone() {
        let mut current = seed;
        let mut seen = BTreeSet::new();
        for _ in 0..=adlc_paths::decide::MAX_SESSION_DEPTH {
            if !seen.insert(current.clone()) {
                break;
            }
            members.insert(current.clone());
            let Some(parent) = parent_of(&current) else {
                break;
            };
            current = parent;
        }
    }
    members
}

impl RunLookup for StoreLookup<'_> {
    fn runs_for_session(&self, session: &str) -> Result<Vec<(String, StepContext)>, Decision> {
        self.guarded_runs_for_session(session).map(|runs| {
            runs.into_iter()
                .map(|(run, guarded)| (run, guarded.context))
                .collect()
        })
    }

    fn guarded_runs_for_session(
        &self,
        session: &str,
    ) -> Result<Vec<(String, GuardedStep)>, Decision> {
        if session != self.session {
            return StoreLookup::new(self.repo, self.table, session, None)
                .with_eval(self.eval)
                .with_harness(self.harness)
                .with_scratchpad(self.scratchpad)
                .guarded_runs_for_session(session);
        }
        self.runs.as_ref().map_err(Clone::clone)?
            .iter()
            .map(|run| {
                self.context(run).map(|ctx| (run.run.clone(), ctx)).ok_or_else(|| Decision::Deny {
                    reason: format!("Cannot find the open step of run {}.", run.run),
                    next: "Restore the run state and its original step table, then repeat the request.".into(),
                })
            })
            .collect()
    }

    fn outside_runs_for_session(
        &self,
        session: &str,
    ) -> Result<Vec<(String, GuardedStep)>, Decision> {
        if session != self.session {
            return StoreLookup::new(self.repo, self.table, session, None)
                .with_eval(self.eval)
                .with_harness(self.harness)
                .with_scratchpad(self.scratchpad)
                .outside_runs_for_session(session);
        }
        Ok(self
            .outside
            .iter()
            .map(|run| {
                let dir = state::run_dir(&self.repo.common_dir, &run.run);
                let ctx = self
                    .table
                    .verifies_open_binding(&dir, run.open)
                    .then(|| self.context(run))
                    .flatten()
                    .unwrap_or_else(|| GuardedStep {
                        // The outside guard needs no step permissions. An empty step says
                        // the real step is unavailable, not that the run is absent.
                        context: StepContext {
                            harness: self.harness.to_string(),
                            root: self.repo.top.to_string_lossy().into_owned(),
                            step: String::new(),
                            may_write: Vec::new(),
                            frozen: Vec::new(),
                            harness_owned: Vec::new(),
                            scratchpad: None,
                        },
                        test_config_repair: TestConfigRepair::Inactive,
                        restore: None,
                        existing_tests: Default::default(),
                    });
                (run.run.clone(), ctx)
            })
            .collect())
    }

    fn confirmed_hook_command(&self, run: &str, session: &str) -> Option<String> {
        crate::commit_hooks::command(self.repo, run, session)
    }

    fn pull_request_number(&self, run: &str) -> Option<u64> {
        let dir = state::run_dir(&self.repo.common_dir, run);
        crate::team_review::stored(&dir)?.pull_request_number()
    }

    /// The caller resumes its own subagent while the packet of the open planning step
    /// dispatches the planner (contract 8, "Resuming the run's subagent"). The core writes
    /// the planner offer only when the packet it sent dispatches the planner, so the offer
    /// shows the packet's decision. The core has recorded the subagent's child session, so
    /// its tool calls reach this guard. The error names the first rule that fails.
    fn resumes_own_agent(&self, run: &str, session: &str, agent: &str) -> Result<(), String> {
        if session != self.session || !adlc_paths::decide::own_agent_id(agent) {
            return Err("The agent id is not a plain agent id of this session.".into());
        }
        let Some(state) = self.governing_runs().iter().find(|state| state.run == run) else {
            return Err("This session governs no open run.".into());
        };
        if state.session != session {
            return Err("This session does not hold the run.".into());
        }
        if state.waiting_for == state::WaitingFor::Owner {
            return Err("The run waits for the owner. Resume the planner after the owner answers and the packet dispatches it.".into());
        }
        let dir = state::run_dir(&self.repo.common_dir, run);
        let Some(step) = crate::signals::step_at(&dir, self.table, state.open) else {
            return Err("The core cannot read the run's open step.".into());
        };
        if !matches!(step.id, "questions" | "plan-approval") {
            return Err(format!(
                "The open step `{}` does not resume a planner.",
                step.id
            ));
        }
        let child = format!("{session}:{agent}");
        let Some(offer) = crate::dispatch_state::offer_for(
            &dir,
            step.id,
            state.open,
            "planner",
            session,
            crate::engine::now_millis(),
        ) else {
            return Err(format!(
                "The core has no planner offer for this session at `{}`: the last packet did not dispatch the planner.",
                step.id
            ));
        };
        // Once a planner runs for this offer, only that planner may be resumed.
        if offer.started() && offer.child.as_deref() != Some(child.as_str()) {
            return Err(
                "Another planner already runs for this step; only that planner may be resumed."
                    .into(),
            );
        }
        if state::parent_of(&self.repo.common_dir, &child).as_deref() != Some(session) {
            return Err(
                "The core has seen no tool call from this agent as a subagent of this session."
                    .into(),
            );
        }
        Ok(())
    }

    fn listed_commands(&self, run: &str) -> Vec<Listed> {
        let open = self
            .governing_runs()
            .iter()
            .find(|state| state.run == run)
            .map(|state| state.open)
            .or_else(|| {
                state::load(&self.repo.common_dir, run)
                    .ok()
                    .map(|state| state.open)
            });
        let dir = state::run_dir(&self.repo.common_dir, run);
        let Some(step) = open.and_then(|open| crate::signals::step_at(&dir, self.table, open))
        else {
            return Vec::new();
        };
        let review_like = crate::second_opinion_step::review_like(step.id);
        let wrapped_test_step = matches!(step.id, "test-first" | "build" | "mutation");
        if !review_like && !wrapped_test_step {
            return Vec::new();
        }
        read_listed_commands(&self.repo.top, &dir, step.id, review_like).unwrap_or_default()
    }
}

fn read_listed_commands(
    top: &Path,
    dir: &Path,
    step: &str,
    review_like: bool,
) -> Option<Vec<Listed>> {
    let frozen = adlc_packs::freeze::Frozen::load(dir).ok()?;
    let bytes = match frozen {
        Some(frozen) => frozen.read_matching(top, ".adlc/config.json")?,
        None if step == "test-first" => committed_test_config(top)?,
        None => return None,
    };
    let text = std::str::from_utf8(&bytes).ok()?;
    let tests = adlc_packs::config::test_commands_from(text).ok()?;
    let wrapper_setting = adlc_packs::command::cargo_test_wrapper();
    let wrapper_configured = match &wrapper_setting {
        Ok(Some(_)) | Err(_) => true,
        Ok(None) => false,
    };
    let wrapper = wrapper_setting.ok().flatten();
    let wrapper = wrapper.as_deref().and_then(Path::to_str);
    if !review_like {
        let direct = if wrapper_configured {
            tests
                .iter()
                .filter(|command| adlc_packs::command::is_cargo_command(command))
                .filter_map(|command| listed_command(command, false, None, None, true))
                .collect::<Vec<_>>()
        } else {
            Vec::new()
        };
        let wrapped = wrapper.into_iter().flat_map(|wrapper| {
            tests
                .iter()
                .filter(|command| adlc_packs::command::is_cargo_command(command))
                .filter_map(|command| listed_wrapped_command(top, command, wrapper))
        });
        return Some(direct.into_iter().chain(wrapped).collect());
    }

    let packs = adlc_packs::manifest::builtin().ok()?;
    let overrides = adlc_packs::config::static_checks_from(text, packs).ok()?;
    let base = adlc_packs::changes::base(dir).ok()?;
    let resolver = Resolver::new(top, &base, &overrides);
    let checks = packs.iter().flat_map(|pack| {
        pack.static_checks.iter().filter_map(|check| {
            let resolved = resolver.resolve(&format!("{}/{}", pack.id, check.id), check);
            (check.lint.is_none() || resolved.source != Source::Pack).then_some(resolved.command)
        })
    });
    Some(
        tests
            .iter()
            .map(|command| {
                let requires_wrapper =
                    wrapper_configured && adlc_packs::command::is_cargo_command(command);
                listed_command(command, false, None, None, requires_wrapper)
            })
            .chain(wrapper.into_iter().flat_map(|wrapper| {
                tests
                    .iter()
                    .filter(|command| adlc_packs::command::is_cargo_command(command))
                    .map(move |command| listed_wrapped_command(top, command, wrapper))
            }))
            .chain(checks.map(|command| listed_command(&command, true, None, None, false)))
            .flatten()
            .collect(),
    )
}

/// The harness-owned folders of the run's config: the frozen config once the run froze it,
/// and before that the config at the run base. A later change to the config in the worktree
/// has no effect. A config that cannot be read, that no longer matches its frozen digest, or
/// that is invalid, holds no folders.
fn base_harness_owned(repo: &crate::git::Repo, run: &state::RunState) -> Vec<String> {
    let dir = state::run_dir(&repo.common_dir, &run.run);
    let frozen = match adlc_packs::freeze::Frozen::load(&dir) {
        Ok(frozen) => frozen,
        Err(_) => return Vec::new(),
    };
    let bytes = match frozen {
        Some(frozen) if frozen.lists(".adlc/config.json") => {
            frozen.read_matching(&repo.top, ".adlc/config.json")
        }
        _ => {
            let Ok(base) = crate::signals::trusted_run_base(repo, run) else {
                return Vec::new();
            };
            crate::signals::base_config(&repo.top, base.as_deref())
                .ok()
                .flatten()
        }
    };
    let Some(bytes) = bytes else {
        return Vec::new();
    };
    std::str::from_utf8(&bytes)
        .ok()
        .and_then(|text| config::harness_owned_folders(Some(text)).ok())
        .unwrap_or_default()
}

fn committed_test_config(top: &Path) -> Option<Vec<u8>> {
    let mut path = top.to_path_buf();
    for component in [".adlc", "config.json"] {
        path.push(component);
        if std::fs::symlink_metadata(&path)
            .ok()?
            .file_type()
            .is_symlink()
        {
            return None;
        }
    }
    let current = adlc_paths::config::read_regular(&top.join(".adlc/config.json")).ok()?;
    let committed =
        crate::git::git_read(top, &["cat-file", "blob", "HEAD:.adlc/config.json"]).ok()?;
    let current_commands =
        adlc_packs::config::test_commands_from(std::str::from_utf8(&current).ok()?).ok()?;
    let committed_commands = adlc_packs::config::test_commands_from(&committed).ok()?;
    (current_commands == committed_commands).then_some(current)
}

fn listed_wrapped_command(top: &Path, command: &str, wrapper: &str) -> Option<Listed> {
    let program = adlc_ticket::program::Lookup::from_env(top)
        .find(command)
        .ok()?;
    let program = program.to_str()?;
    listed_command(command, false, Some(wrapper), Some(program), false)
}

fn listed_command(
    command: &str,
    expand_files: bool,
    wrapper: Option<&str>,
    resolved_program: Option<&str>,
    requires_wrapper: bool,
) -> Option<Listed> {
    let words = adlc_ticket::program::words(command).ok()?;
    let assignments = words.iter().take_while(|word| word.assignment_ok).count();
    let mut listed = words[..assignments]
        .iter()
        .map(|word| ListedWord::Fixed(word.text.clone()))
        .collect::<Vec<_>>();
    if let Some(wrapper) = wrapper {
        listed.push(ListedWord::Fixed(wrapper.into()));
    }
    listed.extend(
        words
            .into_iter()
            .enumerate()
            .skip(assignments)
            .map(|(index, word)| {
                if index == assignments && requires_wrapper {
                    ListedWord::Cargo
                } else if index == assignments
                    && let Some(program) = resolved_program
                {
                    ListedWord::Fixed(program.into())
                } else if expand_files && word.unquoted && word.text == "{files}" {
                    ListedWord::Files
                } else {
                    ListedWord::Fixed(word.text)
                }
            }),
    );
    Some(Listed {
        words: listed,
        assignments,
        runner_prefix: if wrapper.is_some() {
            assignments + 1
        } else {
            0
        },
        requires_wrapper,
    })
}

pub(crate) fn test_config_repair_mode(
    repo: &crate::git::Repo,
    run: &state::RunState,
    step: &str,
) -> TestConfigRepair {
    if step != "test-first" || !crate::test_command::repairing(repo, run) {
        TestConfigRepair::Inactive
    } else if crate::test_command::repair_config_writable(&repo.top) {
        TestConfigRepair::Writable
    } else {
        TestConfigRepair::Blocked
    }
}

impl StoreLookup<'_> {
    fn context(&self, run: &state::RunState) -> Option<GuardedStep> {
        let step = crate::signals::step_at(
            &state::run_dir(&self.repo.common_dir, &run.run),
            self.table,
            run.open,
        )?;
        // An unreadable config holds no patterns, so fewer paths are allowed.
        let test_config_repair = test_config_repair_mode(self.repo, run, step.id);
        let test_repair = test_config_repair != TestConfigRepair::Inactive;
        let harness_owned = if test_repair {
            Vec::new()
        } else {
            base_harness_owned(self.repo, run)
        };
        let mut frozen = adlc_packs::freeze::whole_frozen_paths(&state::run_dir(
            &self.repo.common_dir,
            &run.run,
        ))
        .unwrap_or_else(|_| vec!["**".into()]);
        // The owner confirmed a change to these frozen tests at build.
        let unlocked = crate::refreeze::unlocked(run, step.id);
        frozen.retain(|path| !unlocked.contains(path));
        if crate::second_opinion_step::review_like(step.id) {
            crate::review_step::extend_frozen(&mut frozen, &run.run);
            frozen.extend(
                adlc_review::step::frozen_kind(
                    &state::run_dir(&self.repo.common_dir, &run.run),
                    &run.run,
                    adlc_review::step::Kind::for_step(step.id),
                )
                .unwrap_or_else(|_| vec!["**".into()]),
            );
        }
        let state_dir = state::run_dir(&self.repo.common_dir, &run.run);
        let ctx = crate::steps::CheckCtx {
            eval: None,
            top: &self.repo.top,
            run: &run.run,
            state_dir: &state_dir,
            answers: &run.answers,
            on_done: false,
        };
        if crate::planning::ticket_is_editable(&ctx, step.id) {
            let ticket = format!(".adlc/changes/{}/ticket.json", run.run);
            frozen.retain(|path| path != &ticket);
        }
        // The core owns its state. A shared git dir outside top is already
        // outside the writable repository; protect an in-repo one explicitly.
        let common = self
            .repo
            .common_dir
            .canonicalize()
            .unwrap_or_else(|_| self.repo.common_dir.clone());
        let top = self
            .repo
            .top
            .canonicalize()
            .unwrap_or_else(|_| self.repo.top.clone());
        if let Ok(relative) = common.strip_prefix(top) {
            frozen.push(
                relative
                    .join("adlc-next")
                    .join("**")
                    .to_string_lossy()
                    .replace('\\', "/"),
            );
        }
        // Exact ancestors prevent deleting/moving frozen files through a folder.
        // Keep the empty ancestor: it protects the root, not its writable children.
        let frozen: BTreeSet<_> = frozen
            .iter()
            .flat_map(|path| {
                Path::new(path)
                    .ancestors()
                    .map(|parent| parent.to_string_lossy().replace('\\', "/"))
            })
            .collect();
        let context = StepContext {
            harness: self.harness.to_string(),
            root: self.repo.top.to_string_lossy().into_owned(),
            step: step.id.to_string(),
            may_write: if crate::second_opinion_step::review_like(step.id) {
                adlc_review::step::may_write_kind(
                    &state::run_dir(&self.repo.common_dir, &run.run),
                    &run.run,
                    adlc_review::step::Kind::for_step(step.id),
                )
                .unwrap_or_default()
            } else if step.id == "plan-approval"
                && let Some(paths) = crate::planning::frozen_approval_writes(&ctx)
            {
                paths
            } else if matches!(step.id, "test-first" | "mutation") {
                crate::steps::test_step_may_write(
                    step,
                    &self.repo.top,
                    &state::run_dir(&self.repo.common_dir, &run.run),
                    &run.run,
                )
            } else {
                step.may_write_for(&run.run)
            },
            frozen: frozen.into_iter().collect(),
            harness_owned,
            // Test config repair writes only the config, as with `harnessOwned`.
            scratchpad: self.scratchpad.filter(|_| !test_repair).map(str::to_string),
        };
        // A pending answer refusal lets the agent run the one restore it names.
        let restore = if crate::second_opinion_step::review_like(step.id) {
            adlc_review::step::pending_restore_kind(
                &state_dir,
                adlc_review::step::Kind::for_step(step.id),
            )
            .ok()
            .flatten()
        } else {
            None
        };
        // An eval run's approval verifies only with the eval mode. Without it, list nothing.
        let existing_tests = if run.eval == self.eval.is_some() && self.table.signal_driven() {
            crate::signals::guarded_existing_tests(self.repo, run, self.table, step.id, self.eval)
        } else {
            Default::default()
        };
        Some(GuardedStep {
            context,
            test_config_repair,
            restore,
            existing_tests,
        })
    }
}

#[cfg(test)]
mod tests {
    use crate::{
        engine::Engine,
        steps,
        testutil::{Scratch, temp_repo},
    };
    use serde_json::json;

    #[test]
    fn tool_before_denies_writes_to_judge_packets_without_a_run() {
        let top = temp_repo("protect-judge-packets");
        let engine = Engine::new(top.to_path_buf(), steps::build_steps());
        let packet = ".git/adlc-next/judge/0123456789abcdef.txt";
        for (tool, args) in [
            (
                "write",
                json!({"filePath": top.join(packet), "content": "x"}),
            ),
            (
                "edit",
                json!({"filePath": top.join(packet), "oldString": "a", "newString": "b"}),
            ),
            ("bash", json!({"command": format!("echo x > {packet}")})),
            ("bash", json!({"command": "rm -rf .git/adlc-next/judge"})),
            ("bash", json!({"command": "rm -rf .git/adlc-next"})),
        ] {
            let reply = engine
                .handle(&json!({"session":"s", "op":"tool-before", "tool":tool, "args":args}));
            assert_eq!(reply["decision"], "deny", "{tool} {args}: {reply}");
        }
        let reply = engine.handle(&json!({"session":"s", "op":"tool-before", "tool":"read", "args":{"filePath": top.join(packet)}}));
        assert_eq!(reply["decision"], "allow", "{reply}");
        for path in ["notes.txt", ".git/info/exclude"] {
            let reply = engine.handle(&json!({"session":"s", "op":"tool-before", "tool":"write", "args":{"filePath": top.join(path), "content":"x"}}));
            assert_eq!(reply["decision"], "allow", "{path}: {reply}");
        }
    }

    /// On Windows, a short 8.3 name of the packet folder's parent reaches the same folder.
    #[cfg(windows)]
    #[test]
    fn tool_before_denies_judge_packet_writes_through_a_short_folder_name() {
        let top = temp_repo("protect-judge-short");
        let engine = Engine::new(top.to_path_buf(), steps::build_steps());
        std::fs::create_dir_all(top.join(".git/adlc-next/judge")).unwrap();
        if !top.join(".git/ADLC-N~1").is_dir() {
            adlc_paths::normalise::short_names::skip_without_short_names(&top);
            return;
        }
        let packet = ".git/ADLC-N~1/judge/0123456789abcdef.txt";
        for (tool, args) in [
            (
                "write",
                json!({"filePath": top.join(packet), "content": "x"}),
            ),
            ("write", json!({"filePath": packet, "content": "x"})),
            ("bash", json!({"command": format!("echo x > {packet}")})),
        ] {
            let reply = engine
                .handle(&json!({"session":"s", "op":"tool-before", "tool":tool, "args":args}));
            assert_eq!(reply["decision"], "deny", "{tool} {args}: {reply}");
        }
    }

    #[test]
    fn a_whole_tree_checkout_reports_the_frozen_reason_before_the_judge_folder() {
        let (_scratch, engine, _repo, [_, second]) = shared_root_runs("judge-reason-order");
        let reply = engine.handle(&json!({"session":"h2", "op":"tool-before", "tool":"bash", "args":{"command":"git checkout HEAD~3 -- ."}}));
        assert_eq!(reply["decision"], "deny", "{second}: {reply}");
        let reason = reply["reason"].as_str().unwrap();
        assert!(!reason.contains("packet folder"), "{reason}");
        assert!(reason.contains("frozen"), "{reason}");
    }

    fn shared_root_runs(label: &str) -> (Scratch, Engine, crate::git::Repo, [String; 2]) {
        let top = temp_repo(label);
        let engine = Engine::new(top.to_path_buf(), steps::build_steps());
        let mut runs = Vec::new();
        for (branch, holder, frozen) in [
            ("first", "h1", "tests/first.rs"),
            ("second", "h2", "tests/second.rs"),
        ] {
            crate::testutil::git(
                &top,
                &["symbolic-ref", "HEAD", &format!("refs/heads/{branch}")],
            )
            .unwrap();
            let linked = engine.handle(&json!({"session":holder, "parentSession":"root", "op":"tool-before", "tool":"read", "args":{"filePath":"README.md"}}));
            assert_eq!(linked["decision"], "allow", "{linked}");
            let started =
                engine.handle(&json!({"session":holder, "op":"start", "request":"Add a check"}));
            assert_eq!(started["ok"], true, "{started}");
            let run = started["run"].as_str().unwrap().to_string();
            let repo = crate::git::discover(&top).unwrap();
            let dir = crate::state::run_dir(&repo.common_dir, &run);
            let mut state = crate::state::load(&repo.common_dir, &run).unwrap();
            state.open = 1;
            crate::state::save_atomic(&dir, &state).unwrap();
            std::fs::create_dir_all(top.join("tests")).unwrap();
            std::fs::write(top.join(frozen), "synthetic frozen test").unwrap();
            adlc_packs::freeze::freeze(&top, &[frozen.into()])
                .unwrap()
                .save(&top, &dir)
                .unwrap();
            runs.push(run);
        }
        let repo = crate::git::discover(&top).unwrap();
        (top, engine, repo, runs.try_into().unwrap())
    }

    #[test]
    fn an_inner_run_cannot_hide_an_outer_runs_frozen_test() {
        let (_scratch, engine, repo, runs) = shared_root_runs("nested-run-guards");
        // h2's ancestor becomes a member of the newer run, but must still
        // inherit the older run through root.
        crate::state::record_parent(&repo.common_dir, "h2", "sibling").unwrap();
        crate::state::record_parent(&repo.common_dir, "sibling", "root").unwrap();
        let reply = engine.handle(&json!({"session":"sibling", "parentSession":"root", "op":"tool-before", "tool":"write", "args":{"filePath":"tests/first.rs", "content":"x"}}));
        assert_eq!(reply["decision"], "deny", "{reply}");
        assert!(
            reply["reason"]
                .as_str()
                .unwrap()
                .starts_with(&format!("Run {}: ", runs[0])),
            "{reply}"
        );
    }

    #[test]
    fn an_inner_run_cannot_hide_an_outer_runs_table_binding() {
        let (_scratch, engine, repo, runs) = shared_root_runs("nested-run-binding");
        crate::state::record_parent(&repo.common_dir, "h2", "sibling").unwrap();
        crate::state::record_parent(&repo.common_dir, "sibling", "root").unwrap();
        steps::stubs()
            .bind(&crate::state::run_dir(&repo.common_dir, &runs[0]))
            .unwrap();
        let reply = engine.handle(&json!({"session":"sibling", "parentSession":"root", "op":"tool-before", "tool":"read", "args":{"filePath":"README.md"}}));
        assert_eq!(reply["decision"], "deny", "{reply}");
        assert!(
            reply["reason"]
                .as_str()
                .unwrap()
                .starts_with(&format!("Run {}: ", runs[0])),
            "{reply}"
        );
    }

    #[test]
    fn a_subagents_narrow_run_guards_its_holder_parent_and_siblings() {
        let top = temp_repo("child-run-guards-parent");
        let engine = Engine::new(top.to_path_buf(), steps::build_steps());
        let first =
            engine.handle(&json!({"session":"parent", "op":"start", "request":"Add a check"}));
        let first_run = first["run"].as_str().unwrap();
        let repo = crate::git::discover(&top).unwrap();
        let mut state = crate::state::load(&repo.common_dir, first_run).unwrap();
        state.open = 1;
        crate::state::save_atomic(&crate::state::run_dir(&repo.common_dir, first_run), &state)
            .unwrap();
        let alone = engine.handle(&json!({"session":"parent", "op":"tool-before", "tool":"write", "args":{"filePath":"src/lib.rs", "content":"x"}}));
        assert_eq!(alone["decision"], "allow", "{alone}");
        crate::state::record_parent(&repo.common_dir, "child", "parent").unwrap();
        crate::testutil::git(&top, &["symbolic-ref", "HEAD", "refs/heads/child-run"]).unwrap();
        let second =
            engine.handle(&json!({"session":"child", "op":"start", "request":"Add a check"}));
        assert_eq!(second["ok"], true, "{second}");
        let second_run = second["run"].as_str().unwrap();
        for session in ["parent", "sibling", "child"] {
            let reply = engine.handle(&json!({"session":session, "parentSession":(session == "sibling").then_some("parent"), "op":"tool-before", "tool":"write", "args":{"filePath":"src/lib.rs", "content":"x"}}));
            assert_eq!(reply["decision"], "deny", "{session}: {reply}");
            assert!(
                reply["reason"]
                    .as_str()
                    .unwrap()
                    .starts_with(&format!("Run {second_run}: ")),
                "{session}: {reply}"
            );
        }
    }

    #[test]
    fn test_first_may_write_a_rust_file_only_when_it_holds_a_test_module() {
        let top = temp_repo("test-first-module-guard");
        std::fs::create_dir_all(top.join("src")).unwrap();
        std::fs::write(
            top.join("src/with_module.rs"),
            "pub fn one() {}\n#[cfg(test)]\nmod tests {}\n",
        )
        .unwrap();
        std::fs::write(top.join("src/plain.rs"), "pub fn one() {}\n").unwrap();
        let engine = Engine::new(top.to_path_buf(), steps::build_steps());
        let started =
            engine.handle(&json!({"session":"root", "op":"start", "request":"Add a check"}));
        assert_eq!(started["ok"], true, "{started}");
        for (path, decision) in [("src/with_module.rs", "allow"), ("src/plain.rs", "deny")] {
            let reply = engine.handle(&json!({"session":"root", "op":"tool-before", "tool":"write", "args":{"filePath":path, "content":"x"}}));
            assert_eq!(reply["decision"], decision, "{path}: {reply}");
        }
    }

    #[test]
    fn binding_and_decision_share_one_run_and_parent_snapshot() {
        let top = temp_repo("guard-one-snapshot");
        let engine = Engine::new(top.to_path_buf(), steps::build_steps());
        let started =
            engine.handle(&json!({"session":"root", "op":"start", "request":"Add a check"}));
        let run = started["run"].as_str().unwrap();
        let repo = crate::git::discover(&top).unwrap();
        crate::state::record_parent(&repo.common_dir, "child", "root").unwrap();
        let table = steps::build_steps();
        let lookup = super::StoreLookup::new(&repo, &table, "child", None);
        lookup.check_table_binding().unwrap();
        let dir = crate::state::run_dir(&repo.common_dir, run);
        std::fs::rename(dir.join("state.json"), dir.join("saved-state.json")).unwrap();
        crate::state::record_parent(&repo.common_dir, "child", "unrelated").unwrap();
        let reply = adlc_paths::decide::decide_for_session(
            &lookup,
            "child",
            "write",
            &json!({"filePath":"src/lib.rs", "content":"x"}),
        )
        .to_json();
        assert_eq!(reply["decision"], "deny", "{reply}");
    }

    #[test]
    fn a_single_run_denial_keeps_its_message_when_the_chain_matches_it_twice() {
        let top = temp_repo("single-run-message");
        let engine = Engine::new(top.to_path_buf(), steps::build_steps());
        crate::state::record_parent(&top.join(".git"), "child", "parent").unwrap();
        let started =
            engine.handle(&json!({"session":"child", "op":"start", "request":"Add a check"}));
        assert_eq!(started["ok"], true, "{started}");
        let repo = crate::git::discover(&top).unwrap();
        let table = steps::build_steps();
        let lookup = super::StoreLookup::new(&repo, &table, "child", None);
        let args = json!({"filePath":"src/lib.rs", "content":"x"});
        let expected =
            adlc_paths::decide::decide(&lookup.step_of("child").unwrap(), "write", &args).to_json();
        let reply = engine
            .handle(&json!({"session":"child", "op":"tool-before", "tool":"write", "args":args}));
        assert_eq!(reply["decision"], "deny", "{reply}");
        assert_eq!(reply["reason"], expected["reason"]);
        assert_eq!(reply["next"], expected["next"]);
    }

    #[test]
    fn a_shared_root_and_its_sibling_obey_every_open_run() {
        let (_scratch, engine, repo, runs) = shared_root_runs("shared-root-guards");
        assert!(runs[0] < runs[1], "the first run must be older");
        for session in ["root", "sibling", "h1", "h2"] {
            for path in ["tests/first.rs", "tests/second.rs", "src/lib.rs"] {
                let reply = engine.handle(&json!({"session":session, "parentSession":(session == "sibling").then_some("root"), "op":"tool-before", "tool":"write", "args":{"filePath":path, "content":"x"}}));
                let denied = path.starts_with("tests/");
                assert_eq!(
                    reply["decision"],
                    if denied { "deny" } else { "allow" },
                    "{session}, {path}: {reply}"
                );
            }
        }
        for (run, holder) in runs.into_iter().zip(["h1", "h2"]) {
            let state = crate::state::load(&repo.common_dir, &run).unwrap();
            assert_eq!(state.session, holder);
        }
    }

    #[test]
    fn a_holder_also_obeys_other_runs_it_belongs_to() {
        let (_scratch, engine, repo, runs) = shared_root_runs("holder-other-run");
        let mut state = crate::state::load(&repo.common_dir, &runs[1]).unwrap();
        state.sessions.insert("h1".into());
        crate::state::save_atomic(&crate::state::run_dir(&repo.common_dir, &runs[1]), &state)
            .unwrap();
        let reply = engine.handle(&json!({"session":"h1", "op":"tool-before", "tool":"write", "args":{"filePath":"tests/second.rs", "content":"x"}}));
        assert_eq!(reply["decision"], "deny", "{reply}");
    }

    #[test]
    fn every_shared_run_has_its_table_binding_checked() {
        let (_scratch, engine, repo, runs) = shared_root_runs("shared-root-bindings");
        steps::stubs()
            .bind(&crate::state::run_dir(&repo.common_dir, &runs[0]))
            .unwrap();
        let reply = engine.handle(&json!({"session":"sibling", "parentSession":"root", "op":"tool-before", "tool":"read", "args":{"filePath":"README.md"}}));
        assert_eq!(reply["decision"], "deny", "{reply}");
        assert!(
            reply["reason"].as_str().unwrap().contains("step table"),
            "{reply}"
        );
    }

    #[test]
    fn table_binding_is_checked_at_the_session_depth_limit() {
        let top = temp_repo("binding-depth-limit");
        let engine = Engine::new(top.to_path_buf(), steps::build_steps());
        let started =
            engine.handle(&json!({"session":"s32", "op":"start", "request":"Add a check"}));
        let run = started["run"].as_str().unwrap();
        let repo = crate::git::discover(&top).unwrap();
        steps::stubs()
            .bind(&crate::state::run_dir(&repo.common_dir, run))
            .unwrap();
        for depth in 1..32 {
            crate::state::record_parent(
                &repo.common_dir,
                &format!("s{depth}"),
                &format!("s{}", depth + 1),
            )
            .unwrap();
        }
        let reply = engine.handle(&json!({"session":"s0", "parentSession":"s1", "op":"tool-before", "tool":"read", "args":{"filePath":"README.md"}}));
        assert_eq!(reply["decision"], "deny", "{reply}");
        assert!(
            reply["reason"].as_str().unwrap().contains("step table"),
            "{reply}"
        );
    }

    #[test]
    fn a_sibling_of_the_holder_cannot_commit_a_frozen_test() {
        let top = temp_repo("sibling-frozen-commit");
        let engine = Engine::new(top.to_path_buf(), steps::build_steps());
        let started =
            engine.handle(&json!({"session":"root", "op":"start", "request":"Add a check"}));
        assert_eq!(started["ok"], true, "{started}");
        let run = started["run"].as_str().unwrap();
        let repo = crate::git::discover(&top).unwrap();
        let run_dir = crate::state::run_dir(&repo.common_dir, run);
        let linked = engine.handle(&json!({"session":"holder", "parentSession":"root", "op":"tool-before", "tool":"read", "args":{"filePath":"README.md"}}));
        assert_eq!(linked["decision"], "allow", "{linked}");
        let adopted = engine.handle(&json!({"session":"holder", "op":"next"}));
        assert_eq!(adopted["ok"], true, "{adopted}");
        let mut state = crate::state::load(&repo.common_dir, run).unwrap();
        state.open = 1;
        crate::state::save_atomic(&run_dir, &state).unwrap();
        std::fs::create_dir_all(top.join("tests")).unwrap();
        std::fs::write(top.join("tests/frozen.rs"), "synthetic frozen test").unwrap();
        adlc_packs::freeze::freeze(&top, &["tests/frozen.rs".into()])
            .unwrap()
            .save(&top, &run_dir)
            .unwrap();
        for command in [
            "git add -- tests/frozen.rs",
            "git commit -m x -- tests/frozen.rs",
        ] {
            let reply = engine.handle(&json!({"session":"sibling", "parentSession":"root", "op":"tool-before", "tool":"bash", "args":{"command":command}}));
            assert_eq!(reply["decision"], "deny", "{command}: {reply}");
            assert!(
                reply["reason"].as_str().unwrap().contains("frozen"),
                "{reply}"
            );
        }
    }

    #[test]
    fn tool_before_denies_shell_deletion_of_run_state() {
        let top = temp_repo("protect-run-state");
        let engine = Engine::new(top.to_path_buf(), steps::build_steps());
        let started =
            engine.handle(&json!({"session":"s", "op":"start", "request":"Synthetic change"}));
        let run = started["run"].as_str().unwrap();
        let repo = crate::git::discover(&top).unwrap();
        let mut state = crate::state::load(&repo.common_dir, run).unwrap();
        state.open = 1; // Build permits general repository writes, but not run-state writes.
        crate::state::save_atomic(&crate::state::run_dir(&repo.common_dir, run), &state).unwrap();
        let path = format!(".git/adlc-next/runs/{run}/frozen.json");
        let reply = engine.handle(&json!({"session":"s", "op":"tool-before", "tool":"bash", "args":{"command":format!("rm -f {path}")}}));
        assert_eq!(reply["decision"], "deny", "{reply}");
        let reply = engine.handle(&json!({"session":"s", "op":"tool-before", "tool":"write", "args":{"filePath":top.join(path), "content":"{\"files\":[]}"}}));
        assert_eq!(reply["decision"], "deny", "{reply}");
    }

    #[test]
    fn tool_before_denies_moving_or_deleting_the_run_state_folders() {
        let top = temp_repo("protect-run-parents");
        let engine = Engine::new(top.to_path_buf(), steps::build_steps());
        let started =
            engine.handle(&json!({"session":"s", "op":"start", "request":"Synthetic change"}));
        let run = started["run"].as_str().unwrap();
        let repo = crate::git::discover(&top).unwrap();
        let mut state = crate::state::load(&repo.common_dir, run).unwrap();
        state.open = 1;
        crate::state::save_atomic(&crate::state::run_dir(&repo.common_dir, run), &state).unwrap();
        for command in [
            "rm -rf .git/adlc-next",
            "rm -rf .git",
            "mv .git/adlc-next moved",
            "mv .git g",
            "cp -R fake/adlc-next .git",
            "cd .git && rm -rf adlc-next",
        ] {
            let reply = engine.handle(&json!({"session":"s", "op":"tool-before", "tool":"bash", "args":{"command":command}}));
            assert_eq!(reply["decision"], "deny", "{command}: {reply}");
        }
        let reply = engine.handle(&json!({"session":"s", "op":"tool-before", "tool":"bash", "args":{"command":"cargo test"}}));
        assert_eq!(reply["decision"], "allow", "{reply}");
    }

    #[test]
    fn tool_before_denies_frozen_ancestors_and_root_but_allows_sibling_writes() {
        let top = temp_repo("protect-frozen-ancestors");
        let engine = Engine::new(top.to_path_buf(), steps::build_steps());
        let started =
            engine.handle(&json!({"session":"s", "op":"start", "request":"Synthetic change"}));
        let run = started["run"].as_str().unwrap();
        let repo = crate::git::discover(&top).unwrap();
        let run_dir = crate::state::run_dir(&repo.common_dir, run);
        let mut state = crate::state::load(&repo.common_dir, run).unwrap();
        state.open = 1;
        crate::state::save_atomic(&run_dir, &state).unwrap();
        std::fs::create_dir_all(top.join("tests/sub")).unwrap();
        std::fs::write(top.join("tests/sub/a.rs"), "synthetic frozen test").unwrap();
        adlc_packs::freeze::freeze(&top, &["tests/sub/a.rs".into()])
            .unwrap()
            .save(&top, &run_dir)
            .unwrap();
        #[cfg(unix)]
        let absolute = top.display().to_string();
        // Bash treats backslashes as escapes. Use the same canonical spelling
        // as the rule root, not the temporary directory's possible 8.3 alias.
        #[cfg(windows)]
        let absolute = format!("\"{}\"", repo.top.to_string_lossy().replace('\\', "/"));
        for command in [
            format!("rm -rf {absolute}"),
            format!("rm -rf {absolute}/"),
            format!("rm -rf {absolute}/."),
            format!("cd / && rm -rf {absolute}"),
            "rm -r .".into(),
            "rm -rf ./".into(),
            "rm -rf tests".into(),
            "rm -rf tests/sub".into(),
            "mv tests x".into(),
        ] {
            let reply = engine.handle(&json!({"session":"s", "op":"tool-before", "tool":"bash", "args":{"command":command}}));
            assert_eq!(reply["decision"], "deny", "{command}: {reply}");
        }
        for command in [
            "echo x > a.rs",
            "touch new.rs",
            "mkdir -p tests/new",
            "echo x > tests/new.rs",
            "cargo test",
        ] {
            let reply = engine.handle(&json!({"session":"s", "op":"tool-before", "tool":"bash", "args":{"command":command}}));
            assert_eq!(reply["decision"], "allow", "{command}: {reply}");
        }
    }

    #[test]
    fn canonical_windows_shell_spelling_matches_the_frozen_root() {
        use adlc_paths::decide::{StepContext, decide};
        let root = r"C:\Users\Fixture User\repo";
        let ctx = StepContext {
            harness: "opencode".into(),
            root: root.into(),
            step: "build".into(),
            may_write: vec!["**".into()],
            frozen: vec!["".into()],
            harness_owned: vec![],
            scratchpad: None,
        };
        let absolute = format!("\"{}\"", root.replace('\\', "/"));
        for command in [
            format!("rm -rf {absolute}"),
            format!("rm -rf {absolute}/"),
            format!("rm -rf {absolute}/."),
            format!("cd / && rm -rf {absolute}"),
        ] {
            let reply = decide(&ctx, "bash", &json!({"command":command})).to_json();
            assert_eq!(reply["decision"], "deny", "{command}: {reply}");
            assert!(
                reply["reason"].as_str().unwrap().contains("frozen"),
                "{reply}"
            );
        }
        let reply = decide(
            &ctx,
            "bash",
            &json!({"command":r#"echo x > "C:/Users/Fixture User/repo/new.rs""#}),
        )
        .to_json();
        assert_eq!(reply["decision"], "allow", "{reply}");
    }

    fn commit_all(top: &std::path::Path) {
        crate::testutil::git(top, &["commit", "--quiet", "--allow-empty", "-m", "base"]).unwrap();
    }

    #[test]
    fn an_unrelated_session_reads_but_cannot_write_while_a_run_is_open_here() {
        let top = temp_repo("outside-session-writes");
        commit_all(&top);
        let engine = Engine::new(top.to_path_buf(), steps::build_steps());
        let call = |session: &str, tool: &str, args: serde_json::Value| {
            engine.handle(&json!({"session":session, "parentSession":null, "op":"tool-before", "tool":tool, "args":args}))
        };
        let before = call(
            "other",
            "write",
            json!({"filePath":"src/lib.rs", "content":"x"}),
        );
        assert_eq!(before["decision"], "allow", "{before}");
        let started =
            engine.handle(&json!({"session":"holder", "op":"start", "request":"Add a check"}));
        assert_eq!(started["ok"], true, "{started}");
        let run = started["run"].as_str().unwrap().to_string();
        let notes = "tests/new_check.rs";
        let holder = engine.handle(&json!({"session":"holder", "op":"tool-before", "tool":"write", "args":{"filePath":notes, "content":"x"}}));
        assert_eq!(holder["decision"], "allow", "{holder}");
        for (tool, args) in [
            ("write", json!({"filePath":"src/lib.rs", "content":"x"})),
            ("write", json!({"filePath":notes, "content":"x"})),
            (
                "edit",
                json!({"filePath":"README.md", "oldString":"a", "newString":"b"}),
            ),
            ("bash", json!({"command":"echo x > notes.txt"})),
            ("bash", json!({"command":"rm README.md"})),
            ("mcp_files_write", json!({"path":"src/lib.rs"})),
        ] {
            let reply = call("other", tool, args.clone());
            assert_eq!(reply["decision"], "deny", "{tool} {args}: {reply}");
            let reason = reply["reason"].as_str().unwrap();
            assert!(reason.contains(&run), "{reason}");
            assert!(reason.contains("outside its session tree"), "{reason}");
            let next = reply["next"].as_str().unwrap();
            for part in ["`next` action", "adlc-next stop", "another worktree"] {
                assert!(next.contains(part), "{next}");
            }
            // A subagent of the unrelated session is outside the run too.
            let child = engine.handle(&json!({"session":"other-child", "parentSession":"other", "op":"tool-before", "tool":tool, "args":args}));
            assert_eq!(child["decision"], "deny", "{tool} {args}: {child}");
        }
        for (tool, args) in [
            ("read", json!({"filePath":"README.md"})),
            ("grep", json!({"pattern":"check"})),
            ("bash", json!({"command":"git status"})),
            ("adlc_next", json!({"action":"next"})),
        ] {
            let reply = call("other", tool, args.clone());
            assert_eq!(reply["decision"], "allow", "{tool} {args}: {reply}");
        }
        // Personal settings are not files of the run, so the settings rules still decide.
        let core = std::env::current_exe().unwrap();
        let core = core.to_str().unwrap();
        let setting = call(
            "other",
            "bash",
            json!({"command":format!("'{core}' settings set owner.away off")}),
        );
        assert_eq!(setting["decision"], "allow", "{setting}");
        // After next adopts the session, the open step's normal rules apply.
        let adopted = engine.handle(&json!({"session":"other", "op":"next"}));
        assert_eq!(adopted["ok"], true, "{adopted}");
        let allowed = call("other", "write", json!({"filePath":notes, "content":"x"}));
        assert_eq!(allowed["decision"], "allow", "{allowed}");
        let denied = call(
            "other",
            "write",
            json!({"filePath":"src/lib.rs", "content":"x"}),
        );
        assert_eq!(denied["decision"], "deny", "{denied}");
        assert!(
            !denied["reason"]
                .as_str()
                .unwrap()
                .contains("outside its session tree"),
            "{denied}"
        );
    }

    #[test]
    fn an_unrelated_session_in_another_worktree_is_not_held_by_the_run() {
        let top = temp_repo("outside-session-worktree");
        commit_all(&top);
        let engine = Engine::new(top.to_path_buf(), steps::build_steps());
        let started =
            engine.handle(&json!({"session":"holder", "op":"start", "request":"Add a check"}));
        assert_eq!(started["ok"], true, "{started}");
        let linked = top.join("linked");
        crate::testutil::git(
            &top,
            &[
                "worktree",
                "add",
                "--quiet",
                "-b",
                "other-work",
                linked.to_str().unwrap(),
            ],
        )
        .unwrap();
        let other = Engine::new(linked.clone(), steps::build_steps());
        let reply = other.handle(&json!({"session":"other", "parentSession":null, "op":"tool-before", "tool":"write", "args":{"filePath":"src/lib.rs", "content":"x"}}));
        assert_eq!(reply["decision"], "allow", "{reply}");
        let here = engine.handle(&json!({"session":"other", "parentSession":null, "op":"tool-before", "tool":"write", "args":{"filePath":"src/lib.rs", "content":"x"}}));
        assert_eq!(here["decision"], "deny", "{here}");
    }

    #[test]
    fn an_unrelated_session_cannot_write_in_a_broad_step() {
        let top = temp_repo("outside-session-broad");
        commit_all(&top);
        let engine = Engine::new(top.to_path_buf(), steps::build_steps());
        let started =
            engine.handle(&json!({"session":"holder", "op":"start", "request":"Add a check"}));
        let run = started["run"].as_str().unwrap();
        let repo = crate::git::discover(&top).unwrap();
        let table = steps::build_steps();
        let build = table.index_of("build").unwrap();
        let mut state = crate::state::load(&repo.common_dir, run).unwrap();
        state.open = build;
        crate::state::save_atomic(&crate::state::run_dir(&repo.common_dir, run), &state).unwrap();
        let holder = engine.handle(&json!({"session":"holder", "op":"tool-before", "tool":"write", "args":{"filePath":"src/lib.rs", "content":"x"}}));
        assert_eq!(holder["decision"], "allow", "{holder}");
        for (tool, args) in [
            ("write", json!({"filePath":"src/lib.rs", "content":"x"})),
            ("bash", json!({"command":"some-tool --fix"})),
        ] {
            let reply = engine.handle(&json!({"session":"other", "parentSession":null, "op":"tool-before", "tool":tool, "args":args}));
            assert_eq!(reply["decision"], "deny", "{tool}: {reply}");
        }
        let read = engine.handle(&json!({"session":"other", "parentSession":null, "op":"tool-before", "tool":"read", "args":{"filePath":"src/lib.rs"}}));
        assert_eq!(read["decision"], "allow", "{read}");
    }

    #[test]
    fn a_detached_head_fails_closed_unless_the_run_branch_is_checked_out_elsewhere() {
        let top = temp_repo("outside-session-detached");
        commit_all(&top);
        let engine = Engine::new(top.to_path_buf(), steps::build_steps());
        let started =
            engine.handle(&json!({"session":"holder", "op":"start", "request":"Add a check"}));
        assert_eq!(started["ok"], true, "{started}");
        let write = json!({"session":"other", "parentSession":null, "op":"tool-before", "tool":"write", "args":{"filePath":"src/lib.rs", "content":"x"}});
        // A linked worktree on a detached HEAD while the run's branch is checked out here.
        let linked = top.join("linked");
        crate::testutil::git(
            &top,
            &[
                "worktree",
                "add",
                "--quiet",
                "--detach",
                linked.to_str().unwrap(),
            ],
        )
        .unwrap();
        let other = Engine::new(linked.clone(), steps::build_steps());
        let reply = other.handle(&write);
        assert_eq!(reply["decision"], "allow", "{reply}");
        // The run's own worktree on a detached HEAD: no worktree names the branch.
        crate::testutil::git(&top, &["checkout", "--quiet", "--detach"]).unwrap();
        for engine in [&engine, &other] {
            let reply = engine.handle(&write);
            assert_eq!(reply["decision"], "deny", "{reply}");
            let reason = reply["reason"].as_str().unwrap();
            assert!(reason.contains("at step `test-first`"), "{reason}");
        }
    }

    #[test]
    fn a_subagent_of_the_holder_is_a_member_and_not_outside() {
        let top = temp_repo("outside-session-member");
        commit_all(&top);
        let engine = Engine::new(top.to_path_buf(), steps::build_steps());
        let started =
            engine.handle(&json!({"session":"holder", "op":"start", "request":"Add a check"}));
        assert_eq!(started["ok"], true, "{started}");
        let call = |path: &str| {
            engine.handle(&json!({"session":"holder-child", "parentSession":"holder", "op":"tool-before", "tool":"write", "args":{"filePath":path, "content":"x"}}))
        };
        let allowed = call("tests/new_check.rs");
        assert_eq!(allowed["decision"], "allow", "{allowed}");
        let denied = call("src/lib.rs");
        assert_eq!(denied["decision"], "deny", "{denied}");
        let reason = denied["reason"].as_str().unwrap();
        assert!(!reason.contains("outside its session tree"), "{reason}");
        assert!(reason.contains("may write only"), "{reason}");
    }
}
