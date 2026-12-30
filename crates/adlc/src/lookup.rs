//! The run store seen through its sessions (contract 8): ADLC's side of
//! [`RunLookup`], so the run's whole session tree is held to its open step.
//!
//! The trait lives in `adlc-paths`, which does not know ADLC. ADLC
//! depends on it and implements the trait here, over the state on disk.

use crate::git::Repo;
use crate::refusal::Refusal;
use crate::state;
use crate::steps::StepTable;
use adlc_packs::static_commands::{Resolver, Source};
use adlc_paths::config;
use adlc_paths::decide::{
    BroadTestCommands, BroadTestEntry, Decision, GuardedStep, Listed, ListedWord, RunLookup,
    StepContext, TestConfigRepair,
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
    /// Child runs that govern this caller only for writes inside their worktree.
    scoped: Vec<(state::RunState, Repo)>,
    /// The eval mode of the process, which decides how approvals verify.
    eval: Option<&'a crate::eval::EvalMode>,
    /// The harness that sent the call. It picks the harness's message tools and the tool
    /// names in denials.
    harness: &'a str,
    /// The harness's per-session notes folder, as its hook input names it.
    scratchpad: Option<&'a str>,
}

#[derive(Clone, Default)]
struct LinkInfo {
    parent: Option<String>,
    leader: Option<String>,
}

#[derive(Clone, Copy, Default)]
struct RunRelation {
    /// The session holds the run, belongs to it, or is a subagent of one.
    direct: bool,
    /// The session is a subagent of the run's root session, without a run of its own.
    inherited: bool,
    /// The session is a lead chat, or a subagent of one, for this child run.
    scoped: bool,
}

impl<'a> StoreLookup<'a> {
    pub fn new(
        repo: &'a Repo,
        table: &'a StepTable,
        session: &'a str,
        parent: Option<&'a str>,
    ) -> Self {
        Self::for_guard(repo, table, session, parent, false).0
    }

    /// Keep known runs when only newer writers prevent other states from loading.
    pub(crate) fn for_guard(
        repo: &'a Repo,
        table: &'a StepTable,
        session: &'a str,
        parent: Option<&'a str>,
        allow_stale: bool,
    ) -> (Self, Option<Refusal>) {
        // Cache both links so binding and decision use the same ancestry snapshot.
        let cache = std::cell::RefCell::new(BTreeMap::<String, LinkInfo>::new());
        let get = |current: &str| -> std::io::Result<LinkInfo> {
            if let Some(found) = cache.borrow().get(current) {
                return Ok(found.clone());
            }
            let parent_link = if current == session {
                match parent {
                    Some(parent) => Some(parent.to_string()),
                    None => state::parent_checked(&repo.common_dir, current)?,
                }
            } else {
                state::parent_checked(&repo.common_dir, current)?
            };
            let leader = state::leader_checked(&repo.common_dir, current)?;
            let info = LinkInfo {
                parent: parent_link,
                leader,
            };
            cache.borrow_mut().insert(current.to_string(), info.clone());
            Ok(info)
        };
        let mut links = |current: &str| -> std::io::Result<Vec<String>> {
            let info = get(current)?;
            let mut found: Vec<String> = info.parent.into_iter().collect();
            if let Some(leader) = info.leader
                && !found.contains(&leader)
            {
                found.push(leader);
            }
            Ok(found)
        };
        let mut parent_links = |current: &str| -> std::io::Result<Vec<String>> {
            Ok(get(current)?.parent.into_iter().collect())
        };
        let denial = |error: std::io::Error| Decision::Deny {
            reason: format!("Cannot read the session's parent chain: {error}."),
            next: "Repair the session ancestry, then retry.".into(),
        };
        let evaluated = state::checked_ancestors(session, &mut links)
            .map_err(denial)
            .and_then(|ordered| {
                let chain: BTreeSet<_> = ordered.into_iter().collect();
                let session_parent_chain: BTreeSet<_> =
                    state::checked_ancestors(session, &mut parent_links)
                        .map_err(denial)?
                        .into_iter()
                        .collect();
                let mut seen = BTreeSet::new();
                let mut evaluated = Vec::new();
                for run in state::open_runs(&repo.common_dir) {
                    let seeds = run
                        .sessions
                        .iter()
                        .cloned()
                        .chain(std::iter::once(run.session.clone()))
                        .collect::<BTreeSet<_>>();
                    let members = expand_members(seeds, &mut links).map_err(denial)?;
                    let dir = state::run_dir(&repo.common_dir, &run.run);
                    if chain.is_disjoint(&members) {
                        // A damaged policy must not hide a session it previously named.
                        let indexed =
                            crate::adoption::mentions_any(&dir, &chain).map_err(|error| {
                                Decision::Deny {
                                    reason: error.message,
                                    next: error.next,
                                }
                            })?;
                        if indexed {
                            crate::adoption::Policy::load(&dir).map_err(|error| {
                                Decision::Deny {
                                    reason: error.message,
                                    next: error.next,
                                }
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
                    let mut relation =
                        run_relation(&run, session, &session_parent_chain, &mut |id| get(id))
                            .map_err(denial)?;
                    if !relation.direct && !relation.inherited && !relation.scoped {
                        let blocked_reachable =
                            policy.blocked.keys().any(|key| chain.contains(key));
                        if blocked_reachable
                            && covered_by_paths(session, &run, &policy, &members, &mut links)
                                .map_err(denial)?
                        {
                            relation.direct = true;
                        }
                    }
                    evaluated.push((run, relation));
                }
                let direct: Vec<state::RunState> = evaluated
                    .iter()
                    .filter(|(_, relation)| relation.direct)
                    .map(|(run, _)| run.clone())
                    .collect();
                let inherited: Vec<state::RunState> = evaluated
                    .iter()
                    .filter(|(_, relation)| !relation.direct && relation.inherited)
                    .map(|(run, _)| run.clone())
                    .collect();
                let mut runs = if !direct.is_empty() {
                    direct
                } else {
                    inherited
                };
                let mut scoped = Vec::new();
                if runs.is_empty() {
                    for (run, relation) in &evaluated {
                        if relation.scoped {
                            scoped.push(run.clone());
                        }
                    }
                }
                runs.sort_by_key(|run| {
                    std::cmp::Reverse((run.session == session, run.run.clone()))
                });
                scoped.sort_by_key(|run| run.run.clone());
                Ok((runs, scoped))
            });
        // A run that does not load may govern this caller. Deny, as for a damaged policy.
        let mut warning = None;
        let damaged = state::damaged_runs(&repo.common_dir).find(|refusal| {
            if allow_stale && refusal.code == "core-too-old" {
                warning.get_or_insert_with(|| refusal.clone());
                false
            } else {
                true
            }
        });
        let (runs, scoped_runs) = match damaged {
            Some(refusal) => (
                Err(Decision::Deny {
                    reason: refusal.message,
                    next: refusal.next,
                }),
                Vec::new(),
            ),
            None => match evaluated {
                Ok((runs, scoped)) => (Ok(runs), scoped),
                Err(denial) => (Err(denial), Vec::new()),
            },
        };
        let scoped = scoped_runs
            .into_iter()
            .filter_map(|run| run_worktree(repo, &run).map(|worktree| (run, worktree)))
            .collect();
        (
            Self {
                repo,
                table,
                session,
                runs,
                scoped,
                eval: None,
                harness: DEFAULT_HARNESS,
                scratchpad: None,
            },
            warning,
        )
    }

    /// Exclude only runs whose binding says this core is too old to judge them.
    pub(crate) fn skip_stale_bindings(&mut self) -> Option<Refusal> {
        let mut warning = None;
        if let Ok(runs) = &mut self.runs {
            let multiple = runs.len() > 1;
            runs.retain(|run| {
                let dir = state::run_dir(&self.repo.common_dir, &run.run);
                if let Some(saved) = crate::writer::saved_state(&dir.join("state.json"))
                    && let Err(mut refusal) =
                        crate::writer::check(&saved, &run.run, &crate::writer::Writer::current())
                    && refusal.code == "core-too-old"
                {
                    if multiple {
                        refusal.message = format!("Run {}: {}", run.run, refusal.message);
                    }
                    warning.get_or_insert(refusal);
                    return false;
                }
                true
            });
        }
        warning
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
        match self.table_binding_refusals().into_iter().next() {
            Some(refusal) => Err(refusal),
            None => Ok(()),
        }
    }

    /// The refusal of each governing run whose step table binding fails, in run order.
    pub(crate) fn table_binding_refusals(&self) -> Vec<Refusal> {
        self.binding_results()
            .into_iter()
            .filter_map(|(_, refusal)| refusal)
            .collect()
    }

    /// Leave out the runs whose step table refuses `table-mismatch`, for a call that only
    /// reads (contract section 8, "A run under another step table"). Returns the warning
    /// for the skipped runs and the refusals that still stand.
    ///
    /// Nothing is left out when any refusal has another code or belongs to an eval run:
    /// ADLC cannot judge such a run, so every refusal stands.
    pub(crate) fn skip_mismatched_bindings(&mut self) -> (Option<Refusal>, Vec<Refusal>) {
        let results = self.binding_results();
        let skippable = results.iter().all(|(run, refusal)| {
            refusal
                .as_ref()
                .is_none_or(|refusal| refusal.code == "table-mismatch" && !run.eval)
        });
        let mut skipped = Vec::new();
        let mut standing = Vec::new();
        for (run, refusal) in results {
            match refusal {
                Some(refusal) if skippable => skipped.push((run.run.clone(), refusal)),
                Some(refusal) => standing.push(refusal),
                None => {}
            }
        }
        if let Ok(runs) = &mut self.runs {
            runs.retain(|run| !skipped.iter().any(|(id, _)| *id == run.run));
        }
        (
            skipped.into_iter().next().map(|(_, refusal)| refusal),
            standing,
        )
    }

    /// Each governing run with its step table binding refusal, in run order. A refusal of
    /// one of several runs names the run.
    fn binding_results(&self) -> Vec<(&state::RunState, Option<Refusal>)> {
        let Ok(runs) = &self.runs else {
            // The decision returns the caller-chain denial unchanged.
            return Vec::new();
        };
        runs.iter()
            .map(|run| {
                let dir = state::run_dir(&self.repo.common_dir, &run.run);
                let refusal = self.table.check_binding(&dir).err().map(|mut refusal| {
                    if runs.len() > 1 {
                        refusal.message = format!("Run {}: {}", run.run, refusal.message);
                    }
                    refusal
                });
                (run, refusal)
            })
            .collect()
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

/// Judge each ancestry path separately so a blocked branch cannot hide coverage from
/// an independent parent or leader branch. The complete graph was checked above.
fn covered_by_paths(
    session: &str,
    run: &state::RunState,
    policy: &crate::adoption::Policy,
    members: &BTreeSet<String>,
    links: &mut impl FnMut(&str) -> std::io::Result<Vec<String>>,
) -> std::io::Result<bool> {
    let mut pending = vec![(
        session.to_owned(),
        Vec::<String>::new(),
        None::<BTreeSet<String>>,
        false,
    )];
    while let Some((current, mut path, mut prior, mut stopped)) = pending.pop() {
        path.push(current.clone());
        if !stopped {
            if current == run.session {
                stopped = true;
            } else if let Some(block) = policy.blocked.get(&current) {
                prior = Some(match prior {
                    Some(existing) => existing
                        .intersection(&block.prior_members)
                        .cloned()
                        .collect(),
                    None => block.prior_members.clone(),
                });
            } else if run.sessions.contains(&current) || policy.granted.contains(&current) {
                stopped = true;
            }
        }
        let next = links(&current)?;
        if next.is_empty() {
            let covered = match prior {
                Some(seeds) => expand_members(seeds, links)?,
                None => members.clone(),
            };
            if path.iter().any(|id| covered.contains(id)) {
                return Ok(true);
            }
        } else {
            for id in next {
                pending.push((id, path.clone(), prior.clone(), stopped));
            }
        }
    }
    Ok(false)
}

fn expand_members(
    mut members: BTreeSet<String>,
    links: &mut impl FnMut(&str) -> std::io::Result<Vec<String>>,
) -> std::io::Result<BTreeSet<String>> {
    for seed in members.clone() {
        members.extend(state::checked_ancestors(&seed, links)?);
    }
    Ok(members)
}

fn collect_combined(
    start: &str,
    link: &mut impl FnMut(&str) -> std::io::Result<LinkInfo>,
    out: &mut BTreeSet<String>,
) -> std::io::Result<()> {
    let mut pending = vec![(start.to_string(), 0usize)];
    while let Some((current, depth)) = pending.pop() {
        if depth > adlc_paths::decide::MAX_SESSION_DEPTH {
            return Err(std::io::Error::other("session ancestry exceeds the limit"));
        }
        if !out.insert(current.clone()) {
            continue;
        }
        let info = link(&current)?;
        if let Some(parent) = info.parent {
            pending.push((parent, depth + 1));
        }
        if let Some(leader) = info.leader {
            pending.push((leader, depth + 1));
        }
    }
    Ok(())
}

fn run_relation(
    run: &state::RunState,
    session: &str,
    session_parent_chain: &BTreeSet<String>,
    link: &mut impl FnMut(&str) -> std::io::Result<LinkInfo>,
) -> std::io::Result<RunRelation> {
    let mut holder_ancestors = BTreeSet::new();
    collect_combined(&run.session, link, &mut holder_ancestors)?;
    let mut seeds: BTreeSet<String> = run
        .sessions
        .iter()
        .filter(|member| !holder_ancestors.contains(*member))
        .cloned()
        .collect();
    seeds.insert(run.session.clone());
    let root_session = run
        .root_session
        .clone()
        .unwrap_or_else(|| run.session.clone());
    let mut owners: BTreeSet<String> = seeds.iter().cloned().collect();
    owners.insert(root_session.clone());
    for seed in &seeds {
        let mut current = seed.clone();
        for _ in 0..=adlc_paths::decide::MAX_SESSION_DEPTH {
            if current == root_session {
                break;
            }
            let info = link(&current)?;
            let Some(parent) = info.parent else {
                break;
            };
            owners.insert(parent.clone());
            if parent == root_session {
                break;
            }
            current = parent;
        }
    }
    let direct = session == root_session
        || seeds.contains(session)
        || session_parent_chain.iter().any(|id| seeds.contains(id));
    let inherited = !direct && session_parent_chain.iter().any(|id| owners.contains(id));
    let mut leaders = BTreeSet::new();
    for id in [run.session.as_str(), root_session.as_str()] {
        if let Some(leader) = link(id)?.leader {
            leaders.insert(leader);
        }
    }
    let scoped =
        !direct && !inherited && session_parent_chain.iter().any(|id| leaders.contains(id));
    Ok(RunRelation {
        direct,
        inherited,
        scoped,
    })
}

fn same_common(left: &Repo, right: &Repo) -> bool {
    match (
        left.common_dir.canonicalize(),
        right.common_dir.canonicalize(),
    ) {
        (Ok(left), Ok(right)) => left == right,
        _ => false,
    }
}

/// The worktree that checks out `run`'s branch. Falls back to the caller's checkout when no
/// other worktree holds the branch, so an older run without a separate worktree keeps its guard.
fn run_worktree(repo: &Repo, run: &state::RunState) -> Option<Repo> {
    if let Some(branch) = run.branch.as_deref() {
        let found: Vec<_> = crate::dashboard::worktrees(&repo.common_dir)
            .into_iter()
            .filter(|(_, checked_out)| checked_out.as_deref() == Some(branch))
            .map(|(path, _)| path)
            .collect();
        if let [path] = found.as_slice()
            && let Ok(worktree) = crate::git::discover(path)
            && same_common(&worktree, repo)
        {
            return Some(worktree);
        }
    }
    if let Some(folder) = state::session_folder(&repo.common_dir, &run.session)
        && let Ok(worktree) = crate::git::discover(&folder)
        && same_common(&worktree, repo)
    {
        return Some(worktree);
    }
    Some(repo.clone())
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

    fn scoped_runs_for_call(
        &self,
        session: &str,
        tool: &str,
        args: &serde_json::Value,
    ) -> Result<Vec<(String, adlc_paths::decide::ScopedStep)>, Decision> {
        if session != self.session {
            return StoreLookup::new(self.repo, self.table, session, None)
                .with_eval(self.eval)
                .with_harness(self.harness)
                .with_scratchpad(self.scratchpad)
                .scoped_runs_for_call(session, tool, args);
        }
        let mut touching = Vec::new();
        for (run, child_repo) in &self.scoped {
            if let Some(adjusted) = adlc_paths::decide::args_for_worktree(
                self.harness,
                tool,
                args,
                &self.repo.top,
                &child_repo.top,
            ) {
                touching.push((run, child_repo, adjusted));
            }
        }
        let multiple = touching.len() > 1;
        let mut out = Vec::new();
        for (run, child_repo, adjusted) in touching {
            let dir = state::run_dir(&self.repo.common_dir, &run.run);
            if let Err(refusal) = self.table.check_binding(&dir) {
                return Err(Decision::Deny {
                    reason: if multiple {
                        format!("Run {}: {}", run.run, refusal.message)
                    } else {
                        refusal.message
                    },
                    next: refusal.next,
                });
            }
            let Some(guarded) = self.context_for(child_repo, run) else {
                return Err(Decision::Deny {
                    reason: format!("Cannot find the open step of run {}.", run.run),
                    next: "Restore the run state and its original step table, then repeat the request."
                        .into(),
                });
            };
            out.push((
                run.run.clone(),
                adlc_paths::decide::ScopedStep {
                    guarded,
                    args: adjusted,
                },
            ));
        }
        Ok(out)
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
        let top = self
            .scoped
            .iter()
            .find(|(scoped, _)| scoped.run == run)
            .map_or(self.repo.top.as_path(), |(_, repo)| repo.top.as_path());
        read_listed_commands(top, &dir, review_like).unwrap_or_default()
    }
}

fn read_listed_commands(top: &Path, dir: &Path, review_like: bool) -> Option<Vec<Listed>> {
    let text = adlc_packs::config::run_config_text(top, dir).ok()??;
    let tests = adlc_packs::config::test_commands_from(&text).ok()?;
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
    let overrides = adlc_packs::config::static_checks_from(&text, packs).ok()?;
    let base = adlc_packs::changes::base(dir).ok()?;
    let resolver = Resolver::new(top, &base, &overrides);
    let checks = packs.iter().flat_map(|pack| {
        pack.static_checks.iter().filter_map(|check| {
            let resolved = resolver.resolve(&format!("{}/{}", pack.id, check.id), check);
            (resolved.source != Source::Unconfigured
                && (check.lint.is_none() || resolved.source != Source::Pack))
                .then_some(resolved.command)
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

/// The configured test commands that have a limited form for the run's changed tests.
/// `None` when no changed test file has one, so the guard lets the configured command run.
fn broad_test_commands(top: &Path, dir: &Path) -> Option<BroadTestCommands> {
    let text = adlc_packs::config::run_config_text(top, dir).ok()??;
    let mode = adlc_paths::config::broad_test_command_from(&text).ok()?;
    let ci = adlc_packs::config::ci_checks_from(&text)
        .ok()
        .flatten()
        .is_some();
    let commands = adlc_packs::config::test_commands_from(&text).ok()?;
    let base = adlc_packs::changes::base(dir).ok()?;
    let packs = adlc_packs::manifest::builtin().ok()?;
    let data = adlc_packs::test_data::TestData::at_base(top, &base).ok()?;
    let packs = data.with_tests(packs);
    let changed = adlc_packs::changes::changed_files_in(top, dir, &base).ok()?;
    let tests: Vec<String> = changed
        .into_iter()
        .filter(|path| {
            top.join(path).is_file() && adlc_packs::test_data::is_test_or_data(&packs, &data, path)
        })
        .collect();
    if tests.is_empty() {
        return None;
    }
    let entries: Vec<BroadTestEntry> = commands
        .into_iter()
        .filter_map(|command| {
            let selected = adlc_packs::config::SelectedTest {
                command: command.clone(),
                paths: None,
                more: Vec::new(),
                uncovered: Vec::new(),
                partial: Vec::new(),
                derived: false,
                skipped: false,
                ci_only: Vec::new(),
                config_keeps_tests: false,
            };
            let narrowed = adlc_packs::test_targets::for_changed_tests(top, &selected, &tests);
            (narrowed.command != command).then_some(BroadTestEntry {
                command,
                limited: narrowed.command,
            })
        })
        .collect();
    (!entries.is_empty()).then_some(BroadTestCommands { mode, ci, entries })
}

/// The harness-owned folders of the config at the run base. A later change to the config in
/// the worktree has no effect. A config that cannot be read, or that is invalid, holds no
/// folders.
fn base_harness_owned(repo: &crate::git::Repo, run: &state::RunState) -> Vec<String> {
    let Ok(base) = crate::signals::trusted_run_base(repo, run) else {
        return Vec::new();
    };
    let bytes = crate::signals::base_config(&repo.top, base.as_deref())
        .ok()
        .flatten();
    let Some(bytes) = bytes else {
        return Vec::new();
    };
    std::str::from_utf8(&bytes)
        .ok()
        .and_then(|text| config::harness_owned_folders(Some(text)).ok())
        .unwrap_or_default()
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
        self.context_for(self.repo, run)
    }

    fn context_for(&self, repo: &Repo, run: &state::RunState) -> Option<GuardedStep> {
        let step = crate::signals::step_at(
            &state::run_dir(&repo.common_dir, &run.run),
            self.table,
            run.open,
        )?;
        // An unreadable config holds no patterns, so fewer paths are allowed.
        let test_config_repair = test_config_repair_mode(repo, run, step.id);
        let test_repair = test_config_repair != TestConfigRepair::Inactive;
        let harness_owned = if test_repair {
            Vec::new()
        } else {
            base_harness_owned(repo, run)
        };
        let state_dir = state::run_dir(&repo.common_dir, &run.run);
        let ctx = crate::steps::CheckCtx {
            eval: None,
            top: &repo.top,
            run: &run.run,
            folder: run.folder(),
            state_dir: &state_dir,
            answers: &run.answers,
            on_done: false,
        };
        let broad_test = if matches!(
            step.id,
            "test-first" | "build" | "static-checks" | "mutation"
        ) {
            broad_test_commands(&repo.top, &state_dir)
        } else {
            None
        };
        let context = StepContext {
            harness: self.harness.to_string(),
            root: repo.top.to_string_lossy().into_owned(),
            step: step.id.to_string(),
            // Answer-only review phases (reviewer, verifier, dismissal, fix-review) may write
            // only their own answer files; the fixer keeps its allowed write scope (contract
            // section 8, "Review steps").
            may_write: if crate::second_opinion_step::review_like(step.id) {
                adlc_review::step::may_write_kind(
                    &state_dir,
                    run.folder(),
                    adlc_review::step::Kind::for_step(step.id),
                )
                .unwrap_or_default()
            } else if step.id == "plan-approval"
                && let Some(paths) = crate::planning::locked_approval_writes(&ctx)
            {
                paths
            } else if matches!(step.id, "test-first" | "base-proof" | "mutation") {
                crate::steps::test_step_may_write(
                    step,
                    &repo.top,
                    &state::run_dir(&repo.common_dir, &run.run),
                    &run.run,
                    run.folder(),
                )
            } else {
                step.may_write_for(&run.run, run.folder(), Some(&state_dir))
            },
            protected: Vec::new(),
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
        Some(GuardedStep {
            context,
            test_config_repair,
            restore,
            broad_test,
            base_sync_default: crate::pull_request_step::base_sync_conflict_default(&state_dir),
            run_folder: Some(run.folder().to_owned()),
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
            // A shell command that writes a folder above the packets writes them too.
            ("bash", json!({"command": "chmod -R 700 ."})),
            (
                "openchamber",
                json!({"action":"session.create","parameters":{"directory": top.join(".git/adlc-next/judge")}}),
            ),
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
        // A tool's working folder above the packets is no write in them.
        for (tool, args) in [
            (
                "openchamber",
                json!({"action":"session.create","parameters":{"directory": top.to_path_buf(),"worktree":"fix-a","startRef":"origin/main","title":"Fix A"}}),
            ),
            (
                "openchamber",
                json!({"action":"session.list","parameters":{"directory": top.to_path_buf(),"query":"fix"}}),
            ),
        ] {
            let reply = engine
                .handle(&json!({"session":"s", "op":"tool-before", "tool":tool, "args":args}));
            assert_eq!(reply["decision"], "allow", "{tool} {args}: {reply}");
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
            let linked = engine.handle(&json!({"session":holder, "parentSession":"root", "leaderSession":"root", "op":"tool-before", "tool":"read", "args":{"filePath":"README.md"}}));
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
            std::fs::write(top.join(frozen), "synthetic test").unwrap();
            runs.push(run);
        }
        let repo = crate::git::discover(&top).unwrap();
        (top, engine, repo, runs.try_into().unwrap())
    }

    #[test]
    fn an_inner_run_cannot_hide_an_outer_runs_table_binding() {
        let (_scratch, engine, repo, runs) = shared_root_runs("nested-run-binding");
        crate::state::record_parent(&repo.common_dir, "h2", "sibling").unwrap();
        crate::state::record_parent(&repo.common_dir, "sibling", "root").unwrap();
        steps::stubs()
            .bind(&crate::state::run_dir(&repo.common_dir, &runs[0]))
            .unwrap();
        let reply = engine.handle(&json!({"session":"sibling", "parentSession":"root", "op":"tool-before", "tool":"write", "args":{"filePath":"README.md", "content":"x"}}));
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

        let top = temp_repo("leader-session-guard");
        let engine = Engine::new(top.to_path_buf(), steps::build_steps());
        let hook = |extra: serde_json::Value| {
            let mut request =
                json!({"session":"holder", "op":"tool-before", "tool":"read", "args":{}});
            request
                .as_object_mut()
                .unwrap()
                .extend(extra.as_object().unwrap().clone());
            engine.handle(&request)
        };
        assert_eq!(
            hook(json!({"parentSession":null,"leaderSession":"leader"}))["decision"],
            "allow"
        );
        let started =
            engine.handle(&json!({"session":"holder", "op":"start", "request":"Add a check"}));
        assert_eq!(started["ok"], true, "{started}");
        let common = crate::git::discover(&top).unwrap().common_dir;
        let st = crate::state::load(&common, started["run"].as_str().unwrap()).unwrap();
        assert_eq!(st.session, "holder");
        assert_eq!(st.root_session.as_deref(), Some("holder"));
        for (session, ancestor) in [("leader", true), ("holder", true), ("stranger", false)] {
            assert_eq!(
                crate::state::is_self_or_ancestor(&common, "holder", session),
                ancestor,
                "{session}"
            );
        }
        assert!(!crate::state::is_self_or_parent_ancestor(
            &common, "holder", "leader"
        ));
        let write = |session| {
            engine.handle(&json!({"session":session,"op":"tool-before","tool":"write","args":{"filePath":"src/lib.rs","content":"x"}}))
        };
        assert_eq!(write("leader")["decision"], "deny");
        assert_eq!(write("stranger")["decision"], "allow");
        assert_eq!(hook(json!({}))["decision"], "allow");
        assert!(crate::state::is_self_or_ancestor(
            &common, "holder", "leader"
        ));
        assert_eq!(hook(json!({"leaderSession":null}))["decision"], "allow");
        assert!(!crate::state::is_self_or_ancestor(
            &common, "holder", "leader"
        ));
        let forged =
            engine.handle(&json!({"session":"holder", "op":"status", "leaderSession":"leader"}));
        assert_eq!(forged["ok"], false, "{forged}");
        assert!(!crate::state::is_self_or_ancestor(
            &common, "holder", "leader"
        ));
        for invalid in [json!("holder"), json!("../bad"), json!(12), json!("")] {
            let reply = hook(json!({"leaderSession":invalid}));
            assert_eq!(reply["ok"], false, "{reply}");
            assert!(!crate::state::is_self_or_ancestor(
                &common, "holder", "leader"
            ));
        }
        assert_eq!(
            hook(json!({"parentSession":"dispatcher","leaderSession":"leader"}))["decision"],
            "allow"
        );
        assert_eq!(
            crate::state::parent_of(&common, "holder").as_deref(),
            Some("dispatcher")
        );
        for ancestor in ["dispatcher", "leader"] {
            assert!(crate::state::is_self_or_ancestor(
                &common, "holder", ancestor
            ));
        }
        assert!(crate::state::is_self_or_parent_ancestor(
            &common,
            "holder",
            "dispatcher"
        ));
        assert!(!crate::state::is_self_or_parent_ancestor(
            &common, "holder", "leader"
        ));
        crate::state::record_parent(&common, "dispatcher", "leader").unwrap();
        assert!(
            crate::adoption::checked_chain(&common, "holder").is_ok(),
            "a shared ancestor is not a cycle"
        );
        let mut policy = crate::adoption::Policy::default();
        policy.blocked.insert(
            "blocked".into(),
            crate::adoption::Block {
                prior_members: std::collections::BTreeSet::from(["old-holder".into()]),
            },
        );
        let mut run = st.clone();
        run.session = "new-holder".into();
        run.sessions.clear();
        crate::state::record_parent(&common, "blocked", "new-holder").unwrap();
        crate::state::record_parent(&common, "probe", "blocked").unwrap();
        let members = std::collections::BTreeSet::from(["new-holder".into()]);
        let mut links = |id: &str| crate::state::ancestor_links(&common, id);
        for (leader, covered) in [("new-holder", true), ("outside", false)] {
            crate::state::record_leader(&common, "probe", leader).unwrap();
            assert_eq!(
                super::covered_by_paths("probe", &run, &policy, &members, &mut links).unwrap(),
                covered
            );
        }
        policy.granted.insert("dispatcher".into());
        crate::state::record_parent(&common, "probe", "dispatcher").unwrap();
        crate::state::record_leader(&common, "probe", "blocked").unwrap();
        assert!(policy.blocks_session(&common, &run, "probe").unwrap());
        crate::state::clear_leader(&common, "probe").unwrap();
        assert!(!policy.blocks_session(&common, &run, "probe").unwrap());

        crate::state::record_parent(&common, "leader", "holder").unwrap();
        assert!(!crate::state::is_self_or_ancestor(
            &common, "holder", "leader"
        ));
        assert!(crate::adoption::checked_chain(&common, "holder").is_err());
        assert_eq!(write("holder")["decision"], "deny");
    }

    struct ChildRuns {
        _scratch: Scratch,
        lead: Engine,
        child_a: Engine,
        child_b: Engine,
        main: std::path::PathBuf,
        worktree_a: std::path::PathBuf,
        worktree_b: std::path::PathBuf,
        folder_a: String,
        folder_b: String,
    }

    fn two_child_runs_at_plan(label: &str) -> ChildRuns {
        let scratch = crate::testutil::temp_dir(label);
        let main = scratch.path.join("main");
        std::fs::create_dir_all(&main).unwrap();
        crate::testutil::init_repo(&main);
        std::fs::write(main.join("README.md"), "synthetic\n").unwrap();
        crate::testutil::git(&main, &["add", "README.md"]).unwrap();
        crate::testutil::git(&main, &["commit", "-q", "--no-gpg-sign", "-m", "Base"]).unwrap();
        let worktree_a = scratch.path.join("wt-a");
        let worktree_b = scratch.path.join("wt-b");
        for (branch, worktree) in [("run-a", &worktree_a), ("run-b", &worktree_b)] {
            crate::testutil::git(
                &main,
                &[
                    "worktree",
                    "add",
                    "-q",
                    "-b",
                    branch,
                    worktree.to_str().unwrap(),
                ],
            )
            .unwrap();
        }
        let child_a = Engine::new(worktree_a.clone(), crate::steps::planning());
        let child_b = Engine::new(worktree_b.clone(), crate::steps::planning());
        let lead = Engine::new(main.clone(), crate::steps::planning());
        let mut folders = Vec::new();
        for (engine, holder) in [(&child_a, "h1"), (&child_b, "h2")] {
            let linked = engine.handle(&json!({
                "session": holder,
                "op": "tool-before",
                "tool": "read",
                "args": {"filePath": "README.md"},
                "leaderSession": "lead"
            }));
            assert_eq!(linked["decision"], "allow", "{linked}");
            let started =
                engine.handle(&json!({"session": holder, "op": "start", "request": "Add a check"}));
            assert_eq!(started["ok"], true, "{holder}: {started}");
            assert_eq!(started["step"], "plan", "{holder}: {started}");
            folders.push(started["folder"].as_str().unwrap().to_string());
        }
        ChildRuns {
            _scratch: scratch,
            lead,
            child_a,
            child_b,
            main,
            worktree_a,
            worktree_b,
            folder_a: folders.remove(0),
            folder_b: folders.remove(0),
        }
    }

    #[test]
    fn two_child_runs_under_one_lead_obey_only_their_own_run() {
        let fx = two_child_runs_at_plan("two-child-guards");
        for (engine, holder, own_folder, other_folder, sibling_worktree) in [
            (
                &fx.child_a,
                "h1",
                &fx.folder_a,
                &fx.folder_b,
                &fx.worktree_b,
            ),
            (
                &fx.child_b,
                "h2",
                &fx.folder_b,
                &fx.folder_a,
                &fx.worktree_a,
            ),
        ] {
            for (label, path, allowed) in [
                (
                    "own folder",
                    format!(".adlc/changes/{own_folder}/spec.md"),
                    true,
                ),
                (
                    "sibling folder",
                    format!(".adlc/changes/{other_folder}/spec.md"),
                    false,
                ),
                ("source", "src/lib.rs".into(), false),
                (
                    "sibling worktree",
                    sibling_worktree
                        .join("src/lib.rs")
                        .to_string_lossy()
                        .into_owned(),
                    true,
                ),
            ] {
                let reply = engine.handle(&json!({
                    "session": holder,
                    "op": "tool-before",
                    "tool": "write",
                    "args": {"filePath": path, "content": "x"}
                }));
                assert_eq!(
                    reply["decision"],
                    if allowed { "allow" } else { "deny" },
                    "{holder}, {label}, {path}: {reply}"
                );
            }
        }
    }

    #[test]
    fn the_lead_obeys_a_child_run_only_inside_its_worktree() {
        let fx = two_child_runs_at_plan("lead-scoped-guards");
        for (label, tool, args, allowed) in [
            (
                "write in child A plan folder",
                "write",
                json!({"filePath": fx.worktree_a.join(format!(".adlc/changes/{}/spec.md", fx.folder_a)), "content": "x"}),
                true,
            ),
            (
                "write in child A other folder",
                "write",
                json!({"filePath": fx.worktree_a.join(format!(".adlc/changes/{}/spec.md", fx.folder_b)), "content": "x"}),
                false,
            ),
            (
                "write in child A source",
                "write",
                json!({"filePath": fx.worktree_a.join("src/lib.rs"), "content": "x"}),
                false,
            ),
            (
                "relative write in child A source",
                "write",
                json!({"filePath": "../wt-a/src/lib.rs", "content": "x"}),
                false,
            ),
            (
                "relative write in child A plan folder",
                "write",
                json!({"filePath": format!("../wt-a/.adlc/changes/{}/spec.md", fx.folder_a), "content": "x"}),
                true,
            ),
            (
                "write in child B plan folder",
                "write",
                json!({"filePath": fx.worktree_b.join(format!(".adlc/changes/{}/spec.md", fx.folder_b)), "content": "x"}),
                true,
            ),
            (
                "write in child B source",
                "write",
                json!({"filePath": fx.worktree_b.join("src/lib.rs"), "content": "x"}),
                false,
            ),
            (
                "write in the lead worktree",
                "write",
                json!({"filePath": fx.main.join("notes.txt"), "content": "x"}),
                true,
            ),
            (
                "write outside every worktree",
                "write",
                json!({"filePath": fx.main.join("../outside.txt"), "content": "x"}),
                true,
            ),
            (
                "GitHub command",
                "bash",
                json!({"command": "gh issue create --title Synthetic --body Synthetic"}),
                true,
            ),
            (
                "opaque code tool",
                "execute",
                json!({"code": "fetch('/x')"}),
                true,
            ),
            (
                "opaque session tool",
                "openchamber",
                json!({"action": "session.create"}),
                true,
            ),
            ("git fetch", "bash", json!({"command": "git fetch"}), true),
            (
                "command substitution",
                "bash",
                json!({"command": "printf '%s\\n' \"$(date +%s)\""}),
                true,
            ),
            (
                "read-only tool in child A",
                "read",
                json!({"filePath": fx.worktree_a.join("README.md")}),
                true,
            ),
            (
                "read-only shell in child A",
                "bash",
                json!({"command": format!("ls {}", fx.worktree_a.display())}),
                true,
            ),
            (
                "shell write in child A source",
                "bash",
                json!({"command": format!("echo x > {}", fx.worktree_a.join("src/lib.rs").display())}),
                false,
            ),
            (
                "shell write in child A plan folder",
                "bash",
                json!({"command": format!("echo x > {}", fx.worktree_a.join(format!(".adlc/changes/{}/spec.md", fx.folder_a)).display())}),
                true,
            ),
            (
                "relative shell write in child A source",
                "bash",
                json!({"command": "echo x > ../wt-a/src/lib.rs"}),
                false,
            ),
            (
                "relative shell write in child A plan folder",
                "bash",
                json!({"command": format!("echo x > ../wt-a/.adlc/changes/{}/spec.md", fx.folder_a)}),
                true,
            ),
        ] {
            let reply = fx.lead.handle(&json!({
                "session": "lead",
                "op": "tool-before",
                "tool": tool,
                "args": args
            }));
            assert_eq!(
                reply["decision"],
                if allowed { "allow" } else { "deny" },
                "{label}: {reply}"
            );
        }
        // A parent or sibling session with no recorded leader link is not a lead chat.
        let reply = fx.lead.handle(&json!({
            "session": "stranger",
            "parentSession": "other-root",
            "op": "tool-before",
            "tool": "write",
            "args": {"filePath": fx.worktree_a.join("src/lib.rs"), "content": "x"}
        }));
        assert_eq!(reply["decision"], "allow", "{reply}");
    }

    #[test]
    fn a_holder_also_obeys_other_runs_it_belongs_to() {
        let (_scratch, engine, repo, runs) = shared_root_runs("holder-other-run");
        let mut state = crate::state::load(&repo.common_dir, &runs[1]).unwrap();
        state.sessions.insert("h1".into());
        state.open = 0;
        crate::state::save_atomic(&crate::state::run_dir(&repo.common_dir, &runs[1]), &state)
            .unwrap();
        let reply = engine.handle(&json!({"session":"h1", "op":"tool-before", "tool":"write", "args":{"filePath":"src/lib.rs", "content":"x"}}));
        assert_eq!(reply["decision"], "deny", "{reply}");
    }

    #[test]
    fn every_shared_run_has_its_table_binding_checked() {
        let (_scratch, engine, repo, runs) = shared_root_runs("shared-root-bindings");
        steps::stubs()
            .bind(&crate::state::run_dir(&repo.common_dir, &runs[0]))
            .unwrap();
        let reply = engine.handle(&json!({"session":"sibling", "parentSession":"root", "op":"tool-before", "tool":"write", "args":{"filePath":"README.md", "content":"x"}}));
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
        let reply = engine.handle(&json!({"session":"s0", "parentSession":"s1", "op":"tool-before", "tool":"write", "args":{"filePath":"README.md", "content":"x"}}));
        assert_eq!(reply["decision"], "deny", "{reply}");
        assert!(
            reply["reason"].as_str().unwrap().contains("step table"),
            "{reply}"
        );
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
    fn tool_before_denies_a_shell_agent_verb_for_another_session() {
        let top = temp_repo("foreign-session");
        let engine = Engine::new(top.to_path_buf(), steps::build_steps());
        let started =
            engine.handle(&json!({"session":"lead", "op":"start", "request":"Synthetic change"}));
        assert_eq!(started["ok"], true, "{started}");
        for (session, parent, command, allow) in [
            (
                "child",
                Some("lead"),
                "adlc-next --session lead done",
                false,
            ),
            (
                "child",
                Some("lead"),
                "adlc-next --session child status",
                true,
            ),
            ("stranger", None, "adlc-next --session lead done", false),
            (
                "stranger",
                None,
                "adlc-next --session stranger status",
                true,
            ),
            ("lead", None, "adlc-next --session stranger done", false),
        ] {
            let mut request = json!({
                "session": session, "op": "tool-before", "tool": "bash",
                "args": {"command": command}
            });
            if let Some(parent) = parent {
                request["parentSession"] = json!(parent);
            }
            let reply = engine.handle(&request);
            assert_eq!(
                reply["decision"] == "allow",
                allow,
                "{session}: {command}: {reply}"
            );
            if !allow {
                assert!(
                    reply["reason"]
                        .as_str()
                        .is_some_and(|reason| reason.contains("not as the calling session")),
                    "{session}: {command}: {reply}"
                );
            }
        }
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

    /// Each row: name, the open step, the repository config, the command, the decision, whether
    /// a warning is present, and a text the refusal or warning must hold.
    #[test]
    fn builder_broad_test_commands_follow_the_repository_setting() {
        use crate::steps::{Outcome, Step, StepTable};
        type Row = (
            &'static str,
            &'static str,
            &'static str,
            &'static str,
            &'static str,
            bool,
            &'static str,
        );
        let rows: &[Row] = &[
            (
                "the default skips the broad command",
                "build",
                r#"{"test":{"command":"cargo test --offline"}}"#,
                "cargo test --offline",
                "deny",
                false,
                "cargo test --offline --test foo",
            ),
            (
                "warn runs the command with a warning",
                "build",
                r#"{"test":{"command":"cargo test --offline","broadCommand":"warn"}}"#,
                "cargo test --offline",
                "allow",
                true,
                "cargo test --offline --test foo",
            ),
            (
                "allow runs the command with no warning",
                "build",
                r#"{"test":{"command":"cargo test --offline","broadCommand":"allow"}}"#,
                "cargo test --offline",
                "allow",
                false,
                "",
            ),
            (
                "a command with a filter runs as before",
                "build",
                r#"{"test":{"command":"cargo test --offline"}}"#,
                "cargo test --offline --test foo",
                "allow",
                false,
                "",
            ),
            (
                "a command the pack cannot limit runs as before",
                "build",
                r#"{"test":{"command":"make test"}}"#,
                "make test",
                "allow",
                false,
                "",
            ),
            (
                "a step with no test limit runs the configured command as before",
                "review",
                r#"{"test":{"command":"cargo test --offline"}}"#,
                "cargo test --offline",
                "allow",
                false,
                "",
            ),
        ];
        for &(name, step, config, command, want, warning, text) in rows {
            let top = temp_repo("broad-test-command");
            std::fs::create_dir_all(top.join(".adlc")).unwrap();
            std::fs::create_dir_all(top.join("tests")).unwrap();
            for (path, body) in [
                (
                    "Cargo.toml",
                    "[package]\nname = \"demo\"\nversion = \"0.1.0\"\n",
                ),
                ("tests/foo.rs", "#[test]\nfn old() {}\n"),
                (".adlc/config.json", config),
            ] {
                std::fs::write(top.join(path), body).unwrap();
            }
            crate::testutil::git(&top, &["add", "-A"]).unwrap();
            crate::testutil::git(&top, &["commit", "-qm", "base"]).unwrap();
            let table = StepTable::new(vec![
                Step {
                    id: step,
                    instruction: "Run the check.",
                    may_write: &["**"],
                    why: "Synthetic step",
                    check: |_| Outcome::Pass,
                    dispatch: None,
                },
                Step {
                    id: "plan",
                    instruction: "Run the check.",
                    may_write: &[],
                    why: "Synthetic step",
                    check: |_| Outcome::Pass,
                    dispatch: None,
                },
            ])
            .unwrap();
            let engine = Engine::new(top.to_path_buf(), table);
            let started =
                engine.handle(&json!({"session":"s", "op":"start", "request":"Synthetic change"}));
            assert_eq!(started["ok"], true, "{name}: {started}");
            std::fs::write(top.join("tests/foo.rs"), "#[test]\nfn changed() {}\n").unwrap();
            let reply = engine.handle(&json!({
                "session":"s", "op":"tool-before", "tool":"bash",
                "args":{"command": command}
            }));
            assert_eq!(reply["decision"], want, "{name}: {reply}");
            assert_eq!(
                reply["warning"].as_str().is_some_and(|w| !w.is_empty()),
                warning,
                "{name}: {reply}"
            );
            let shown = if want == "deny" {
                format!(
                    "{} {}",
                    reply["reason"].as_str().unwrap_or_default(),
                    reply["next"].as_str().unwrap_or_default()
                )
            } else {
                reply["warning"].as_str().unwrap_or_default().to_owned()
            };
            assert!(shown.contains(text), "{name}: {reply}");
            if want == "deny" {
                assert!(shown.contains("skipped"), "{name}: {reply}");
                assert!(shown.contains("done"), "{name}: {reply}");
            }
        }
    }
}
