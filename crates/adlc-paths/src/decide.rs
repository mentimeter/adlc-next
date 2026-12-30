//! The `tool-before` decision (contract section 8).
//!
//! After the guard's other checks, a write is checked path by path, in this order:
//!
//! 1. outside the repository: deny;
//! 2. protected: deny, even when the step may write it;
//! 3. harness-owned: allow, in every step;
//! 4. inside the step's `mayWrite`: allow;
//! 5. anything else: deny.
//!
//! One denied path denies the whole call. A denial always says why and what
//! to do next (contract 7.2).
//!
//! A shell command with unknown writes passes in a broad step unless the broad
//! scan finds a risk. A narrow step, or one with protected files, denies it. In
//! `test-first`, `build`, `static-checks` and `mutation`, plain calls to unlisted
//! programs get the broad scan instead, after the known writes on the same line
//! pass their checks (contract 8, "Unlisted programs").

use crate::normalise::{PathError, fold_windows_names};
use crate::resolve::{ResolveError, resolve};
use crate::tools::{Access, Target};
use crate::{glob, shell};
use serde_json::{Value, json};

/// The deepest chain of parent sessions that [`decide_for_session`] follows.
pub const MAX_SESSION_DEPTH: usize = 32;

/// What ADLC knows about the open step of a run.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StepContext {
    pub harness: String,
    pub root: String,
    pub step: String,
    pub may_write: Vec<String>,
    pub protected: Vec<String>,
    pub harness_owned: Vec<String>,
    /// The harness's own per-session notes folder, as its hook input names it.
    /// Plain writes may land inside it (contract 8, "Agent notes").
    pub scratchpad: Option<String>,
}

/// Extra guard permissions that do not change the public step packet.
pub struct GuardedStep {
    pub context: StepContext,
    pub test_config_repair: TestConfigRepair,
    /// The restore that an open review refusal asks for, if any.
    pub restore: Option<crate::restore::PendingRestore>,
    /// The configured test commands that the guard may skip at a builder step, and their
    /// limited commands for the changed tests.
    pub broad_test: Option<BroadTestCommands>,
    /// Origin's default branch while a base-sync conflict is open at `pull-request`.
    pub base_sync_default: Option<String>,
    /// The open run's folder name in the repository's run-data directory. When set, staging or
    /// committing any foldable step file inside it (`adlc_base::run_data::folds`) is denied.
    pub run_folder: Option<String>,
}

/// How the guard treats configured broad test commands at a builder step.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BroadTestCommands {
    pub mode: crate::config::BroadTestCommand,
    /// Whether CI runs the broad tests (`test.broadTests` is `"ci"`).
    pub ci: bool,
    pub entries: Vec<BroadTestEntry>,
}

/// One configured test command with a limited form for the changed tests.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BroadTestEntry {
    pub command: String,
    pub limited: String,
}

impl BroadTestCommands {
    fn entry(&self, command: &str) -> Option<&BroadTestEntry> {
        let runner = crate::shell::simple_runner(command)?;
        self.entries.iter().find(|entry| {
            crate::shell::simple_runner(&entry.command).is_some_and(|configured| {
                configured.words == runner.words && configured.program_word == runner.program_word
            })
        })
    }

    fn message(&self, entry: &BroadTestEntry) -> String {
        let ci = if self.ci {
            " The CI checks run the broad tests (test.broadTests is \"ci\")."
        } else {
            ""
        };
        format!(
            "The configured test command `{}` was skipped because it has no filter. Run `{}` for the changed tests instead. ADLC runs `{}` itself at done.{ci}",
            entry.command, entry.limited, entry.command
        )
    }
}

#[derive(Clone, Copy, Default, PartialEq, Eq)]
pub enum TestConfigRepair {
    #[default]
    Inactive,
    /// The repair is open, but the config is not a safe file to edit.
    Blocked,
    Writable,
}

pub const TEST_CONFIG_PATH: &str = ".adlc/config.json";

/// A configured command, split into literal words and standalone file placeholders.
pub struct Listed {
    pub words: Vec<ListedWord>,
    /// The number of leading environment assignments, before the program.
    pub assignments: usize,
    /// Words to remove before applying runner path checks to a wrapped command.
    pub runner_prefix: usize,
    /// A direct form that must use the configured wrapper instead.
    pub requires_wrapper: bool,
}

/// A literal command word or a placeholder for one or more file arguments.
pub enum ListedWord {
    Fixed(String),
    Files,
    Cargo,
}

/// The answer to a tool call.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Decision {
    Allow,
    AllowWithWarning { warning: String },
    Deny { reason: String, next: String },
}

impl Decision {
    /// `{"decision":"allow"}` with an optional `warning`, or
    /// `{"decision":"deny","reason":…,"next":…}`.
    pub fn to_json(&self) -> Value {
        match self {
            Decision::Allow => json!({"decision": "allow"}),
            Decision::AllowWithWarning { warning } => {
                json!({"decision": "allow", "warning": warning})
            }
            Decision::Deny { reason, next } => {
                json!({"decision": "deny", "reason": reason, "next": next})
            }
        }
    }
}

/// When and how the run branch reaches origin while a run is open (contract §9.1, "The run
/// branch at done", and §7.2, "`certificate`"). The agent may push it only in the plain form of
/// section 8, "`git push`".
macro_rules! run_branch_origin {
    () => {
        "ADLC puts the run branch on origin itself: after each `done` when `publication.pushRunBranch` allows it (by default only in a Claude Code cloud session), and at the certificate step, in one push with the run's evidence, before the pull-request step."
    };
}

/// When and how the run branch reaches origin while a run is open. Refusals of `git push`
/// and the turn-end nudge share this sentence.
pub const RUN_BRANCH_ORIGIN: &str = run_branch_origin!();

/// The next action of a refused `git fetch` (contract section 8, "`git fetch`"). The guard
/// reads a fetch only as one command with plain words. A refspec may not write below
/// `refs/adlc/` or the branch that this worktree has checked out.
pub const GIT_FETCH_NEXT: &str = "Run `git fetch` as one command, or joined by `&&` to commands that pass on their own, in the form `git fetch [--prune] [--tags] [--no-tags] [--dry-run] [-q] [<remote> [<refspec>...]]`. Write the remote as its name, such as `origin`, and every word literally. A refspec may not write below `refs/adlc/` or the branch that this worktree has checked out; write a destination in full, such as `refs/remotes/origin/main`.";

/// The next action of a refused `git worktree add` (contract section 8, "A separate worktree").
pub const WORKTREE_ADD_NEXT: &str = "Run it as one command in this form: `git worktree add [-b <new-branch>] [--detach] <folder> [<commit>]`, with literal words, no redirect and no other command on the line. Name a folder beside this worktree, such as `../<name>`, and base it on a ref such as `origin/main`. Run `git fetch origin` first when that ref may be old.";

/// The next action when an agent tries to force a push.
pub const RUN_PUSH_NEXT: &str = concat!(
    "Push without a force option, such as `git push origin HEAD`. ",
    run_branch_origin!()
);

fn deny(reason: String, next: String) -> Decision {
    Decision::Deny { reason, next }
}

/// Why a call counts as a possible write to a protected file.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ProtectedWrite {
    /// The scan found a write whose target is, or contains, the protected file.
    Named,
    /// The scan found no such write, but could not prove there is none. The cause can be an
    /// unreadable line, an unknown folder or an uncertain worktree, not only a Git command.
    Unproven,
}

/// Match visible writes to a protected file, even outside the repository.
pub fn writes_protected_file(
    root: &std::path::Path,
    protected: &std::path::Path,
    tool: &str,
    args: &Value,
) -> bool {
    protected_file_write(root, protected, tool, args).is_some()
}

/// The same scan as [`writes_protected_file`], with the reason. A named write wins over an unproven one
/// when the scan can read that write. A line that cannot be read in full may hide a named write, and
/// then it stays `Unproven`. A shell line's `~` and `$HOME` name [`home_folder`]. A write to a
/// path that depends on any other expansion is `Unproven`.
pub fn protected_file_write(
    root: &std::path::Path,
    protected: &std::path::Path,
    tool: &str,
    args: &Value,
) -> Option<ProtectedWrite> {
    protected_write(root, home_folder().as_deref(), protected, false, tool, args)
}

/// The same scan as [`protected_file_write`] for a protected folder: a write to the folder,
/// to any path below it, or to a folder that holds it is named.
pub fn protected_folder_write(
    root: &std::path::Path,
    protected: &std::path::Path,
    tool: &str,
    args: &Value,
) -> Option<ProtectedWrite> {
    protected_write(root, home_folder().as_deref(), protected, true, tool, args)
}

/// The same scan as [`protected_file_write`], with `home` as the folder that `~` and `$HOME`
/// name. With no home, a write to a path that starts with them is `Unproven`.
pub fn protected_file_write_with_home(
    root: &std::path::Path,
    home: Option<&std::path::Path>,
    protected: &std::path::Path,
    tool: &str,
    args: &Value,
) -> Option<ProtectedWrite> {
    protected_write(root, home, protected, false, tool, args)
}

/// The same scan as [`protected_folder_write`], with `home` as the folder that `~` and
/// `$HOME` name.
pub fn protected_folder_write_with_home(
    root: &std::path::Path,
    home: Option<&std::path::Path>,
    protected: &std::path::Path,
    tool: &str,
    args: &Value,
) -> Option<ProtectedWrite> {
    protected_write(root, home, protected, true, tool, args)
}

/// The folder that a shell expands `~` and `$HOME` to: `HOME`, or `USERPROFILE` when `HOME`
/// is not set.
pub fn home_folder() -> Option<std::path::PathBuf> {
    ["HOME", "USERPROFILE"]
        .into_iter()
        .find_map(|name| std::env::var_os(name).filter(|value| !value.is_empty()))
        .map(std::path::PathBuf::from)
}

fn protected_write(
    root: &std::path::Path,
    home: Option<&std::path::Path>,
    protected: &std::path::Path,
    folder: bool,
    tool: &str,
    args: &Value,
) -> Option<ProtectedWrite> {
    let protected = protected.to_str()?;
    // Each spelling of the protected path, with the volume it is read from. On Windows,
    // `\\?\C:\x` and `C:\x` are the same file, so the scan compares both forms.
    // A Windows path that ADLC cannot place (a short name it cannot spell, or a network
    // or device path outside the root) may name the file. Fail closed: such a protected
    // spelling, or such a written path, counts as a match.
    let unplaced = |error: &ResolveError| {
        matches!(
            error,
            ResolveError::Path(PathError::ShortName { .. } | PathError::NetworkPath { .. })
        )
    };
    let mut files = Vec::new();
    let mut file_unplaced = false;
    for spelling in windows_spellings(protected) {
        let Some(volume) = std::path::Path::new(&spelling)
            .ancestors()
            .last()
            .and_then(std::path::Path::to_str)
            .map(str::to_string)
        else {
            continue;
        };
        match resolve(&volume, None, &spelling) {
            Ok(file) => files.push((volume, file)),
            Err(error) => file_unplaced |= unplaced(&error),
        }
    }
    if files.is_empty() && !file_unplaced {
        return None;
    }
    let windows_root = root.to_str().is_some_and(crate::normalise::is_windows_root);
    let matches = |target: &Target, subtree: bool| {
        if file_unplaced {
            return true;
        }
        let path = root
            .join(target.cwd.as_deref().unwrap_or(""))
            .join(&target.raw);
        let Some(path) = path.to_str() else {
            return false;
        };
        // Each group is one reading of the written path: the joined path with its other
        // spellings, and the Git Bash reading of a shell path. Git Bash reads a rooted `/c/x`
        // as the drive path `C:/x`; `Path::join` on Windows reads it as `C:\c\x`.
        let mut groups = vec![windows_spellings(path)];
        if windows_root
            && let Some(drive_path) =
                crate::normalise::git_bash_reading(target.cwd.as_deref(), &target.raw)
        {
            groups.push(vec![drive_path]);
        }
        // A written path counts when a spelling names the file. It also counts when one
        // reading cannot be placed in any of its spellings: then that reading may name the
        // file, whatever the other reading does.
        groups.iter().any(|spellings| {
            let mut placed = false;
            let mut unproven = false;
            for path in spellings {
                for (volume, file) in &files {
                    match resolve(volume, None, path) {
                        Ok(path) => {
                            placed = true;
                            if path.text.iter().chain(&path.written).any(|written| {
                                file.text.iter().chain(&file.written).any(|file| {
                                    written.eq_ignore_ascii_case(file)
                                        || (subtree && at_or_below(file, written))
                                        || (folder && at_or_below(written, file))
                                })
                            }) {
                                return true;
                            }
                        }
                        Err(error) if unplaced(&error) => unproven = true,
                        Err(_) => placed = true,
                    }
                }
            }
            unproven && !placed
        })
    };
    if tool.eq_ignore_ascii_case("bash") || tool.eq_ignore_ascii_case("shell") {
        let (Some(command), Some(root)) = (args["command"].as_str(), root.to_str()) else {
            return None;
        };
        let workdir = args["workdir"].as_str();
        // On Windows a shell writes the home folder in its plain form with `/`, as in
        // `C:/Users/x`, even when the guard reads it as `\\?\C:\Users\x`.
        let home = home.and_then(std::path::Path::to_str).map(|home| {
            if cfg!(windows) {
                crate::verbatim::shell_home(home)
            } else {
                home.to_string()
            }
        });
        let expanded = home.and_then(|home| shell::expand_home(command, &home));
        let command = expanded.as_deref().unwrap_or(command);
        let unresolved =
            || shell::unresolved_write(command, workdir, root).then_some(ProtectedWrite::Unproven);
        let Some(line) = shell::known_writes(command, workdir, root) else {
            return unresolved();
        };
        let named = line.commands.iter().any(|cmd| {
            cmd.targets.iter().any(|target| matches(target, false))
                || cmd.links.iter().any(|link| {
                    link.places.iter().any(|place| {
                        matches(&place.path, false)
                            || (!link.symbolic && matches(&place.target, false))
                    })
                })
                || cmd
                    .subtrees
                    .iter()
                    .chain(&cmd.bsd_subtrees)
                    .chain(&cmd.removed)
                    .chain(&cmd.restored_below)
                    .chain(&cmd.hard_link_sources)
                    .any(|target| matches(target, true))
                || cmd.restored.iter().any(|target| matches(target, false))
                || (cmd.restores_worktree
                    && matches(
                        &Target {
                            raw: ".".into(),
                            cwd: None,
                        },
                        true,
                    ))
        });
        if named {
            return Some(ProtectedWrite::Named);
        }
        let unproven = line.protected_worktree_unknown
            || line
                .commands
                .iter()
                .any(|cmd| cmd.protected_worktree_unknown);
        return unproven
            .then_some(ProtectedWrite::Unproven)
            .or_else(unresolved);
    }
    matches!(crate::tools::classify("opencode", tool, args), Access::Write(targets)
        if targets.iter().any(|target| matches(target, false)))
    .then_some(ProtectedWrite::Named)
}

/// The spellings of `path` that name the same place: the path itself and, on Windows, its
/// form without the `\\?\` prefix.
fn windows_spellings(path: &str) -> Vec<String> {
    let mut spellings = vec![path.to_string()];
    if cfg!(windows)
        && let Some(plain) = crate::verbatim::without_verbatim_prefix(path)
    {
        spellings.push(plain);
    }
    spellings
}

/// True when no `mayWrite` pattern matches every path.
pub fn is_narrow(may_write: &[String]) -> bool {
    !may_write.iter().any(|p| glob::matches_every_path(p))
}

/// Decides one tool call against the open step.
pub fn decide(ctx: &StepContext, tool: &str, args: &Value) -> Decision {
    decide_with(ctx, &[], tool, args)
}

/// Decides one tool call, with the commands listed for this run.
pub fn decide_with(ctx: &StepContext, listed: &[Listed], tool: &str, args: &Value) -> Decision {
    decide_guarded(ctx, listed, tool, args, TestConfigRepair::Inactive, None)
}

pub(crate) fn decide_guarded(
    ctx: &StepContext,
    listed: &[Listed],
    tool: &str,
    args: &Value,
    test_config_repair: TestConfigRepair,
    base_sync_default: Option<&str>,
) -> Decision {
    decide_guarded_broad(
        ctx,
        listed,
        tool,
        args,
        test_config_repair,
        None,
        base_sync_default,
        None,
    )
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn decide_guarded_broad(
    ctx: &StepContext,
    listed: &[Listed],
    tool: &str,
    args: &Value,
    test_config_repair: TestConfigRepair,
    broad_test: Option<&BroadTestCommands>,
    base_sync_default: Option<&str>,
    run_folder: Option<&str>,
) -> Decision {
    if let Some(broad) = broad_test
        && matches!(tool.to_ascii_lowercase().as_str(), "bash" | "shell")
        && let Some(command) = args.get("command").and_then(Value::as_str)
        && let Some(entry) = broad.entry(command)
    {
        let message = broad.message(entry);
        match broad.mode {
            crate::config::BroadTestCommand::Skip => {
                return deny(
                    message,
                    format!(
                        "Run `{}` for the changed tests, then continue. Do not run `{}` by hand.",
                        entry.limited, entry.command
                    ),
                );
            }
            crate::config::BroadTestCommand::Warn => {
                let decision = decide_at_home(
                    ctx,
                    listed,
                    tool,
                    args,
                    test_config_repair,
                    home_folder().as_deref(),
                    base_sync_default,
                    run_folder,
                );
                return match decision {
                    Decision::Allow => Decision::AllowWithWarning { warning: message },
                    other => other,
                };
            }
            crate::config::BroadTestCommand::Allow => {}
        }
    }
    decide_at_home(
        ctx,
        listed,
        tool,
        args,
        test_config_repair,
        home_folder().as_deref(),
        base_sync_default,
        run_folder,
    )
}

/// [`decide_guarded`] with `home` as the folder that a leading `$HOME` names. A shell writes
/// the home folder in place of a leading `$HOME`, `${HOME}` or `"$HOME"` before it opens a
/// redirect's file, so the line is judged with that folder in its place, as a leading `~` is
/// (contract section 8, "Writes outside the worktree"). A line that names `HOME` in another
/// place, or any other variable, stays as it is.
#[allow(clippy::too_many_arguments)]
fn decide_at_home(
    ctx: &StepContext,
    listed: &[Listed],
    tool: &str,
    args: &Value,
    test_config_repair: TestConfigRepair,
    home: Option<&std::path::Path>,
    base_sync_default: Option<&str>,
    run_folder: Option<&str>,
) -> Decision {
    if matches!(tool.to_ascii_lowercase().as_str(), "bash" | "shell")
        && let Some(command) = args.get("command").and_then(Value::as_str)
        && shell::home_starts_redirect_targets_only(command)
        && let Some(expanded) = home
            .and_then(std::path::Path::to_str)
            .map(|home| {
                if cfg!(windows) {
                    crate::verbatim::shell_home(home)
                } else {
                    home.to_string()
                }
            })
            .and_then(|home| shell::expand_home(command, &home))
    {
        let mut expanded_args = args.clone();
        expanded_args["command"] = Value::String(expanded);
        return decide_expanded(
            ctx,
            listed,
            tool,
            &expanded_args,
            test_config_repair,
            base_sync_default,
            run_folder,
        );
    }
    decide_expanded(
        ctx,
        listed,
        tool,
        args,
        test_config_repair,
        base_sync_default,
        run_folder,
    )
}

fn decide_expanded(
    ctx: &StepContext,
    listed: &[Listed],
    tool: &str,
    args: &Value,
    test_config_repair: TestConfigRepair,
    base_sync_default: Option<&str>,
    run_folder: Option<&str>,
) -> Decision {
    // A `PATH` prefix of allowed folders leaves the command to decide on its own (contract
    // section 8, "A `PATH` prefix").
    if matches!(tool.to_ascii_lowercase().as_str(), "bash" | "shell")
        && let Some(command) = args.get("command").and_then(Value::as_str)
    {
        // Another `PATH` assignment keeps the decision of the other rules, such as a runner's,
        // and a refusal names this rule.
        let refused = match crate::path_prefix::read(command) {
            crate::path_prefix::Prefix::None => None,
            crate::path_prefix::Prefix::Other => Some(None),
            crate::path_prefix::Prefix::Form { folders, rest } => {
                match crate::path_prefix::refused_folder(
                    &folders,
                    &ctx.root,
                    ctx.scratchpad.as_deref(),
                ) {
                    Some(folder) => Some(Some(folder)),
                    None => {
                        let mut rest_args = args.clone();
                        rest_args["command"] = Value::String(rest.to_owned());
                        return decide_expanded(
                            ctx,
                            listed,
                            tool,
                            &rest_args,
                            test_config_repair,
                            base_sync_default,
                            run_folder,
                        );
                    }
                }
            }
        };
        if let Some(folder) = refused {
            return match decide_unprefixed(
                ctx,
                listed,
                tool,
                args,
                test_config_repair,
                base_sync_default,
                run_folder,
            ) {
                Decision::Allow => Decision::Allow,
                Decision::AllowWithWarning { warning } => Decision::AllowWithWarning { warning },
                Decision::Deny { reason, .. } => deny(
                    format!(
                        "{} The other rules also say: {reason}",
                        crate::path_prefix::reason(folder)
                    ),
                    crate::path_prefix::NEXT.into(),
                ),
            };
        }
    }
    decide_unprefixed(
        ctx,
        listed,
        tool,
        args,
        test_config_repair,
        base_sync_default,
        run_folder,
    )
}

fn decide_unprefixed(
    ctx: &StepContext,
    listed: &[Listed],
    tool: &str,
    args: &Value,
    test_config_repair: TestConfigRepair,
    base_sync_default: Option<&str>,
    run_folder: Option<&str>,
) -> Decision {
    // A commit never skips the repository's hooks, in any step (contract section 8, "Commit
    // hooks").
    if matches!(tool.to_ascii_lowercase().as_str(), "bash" | "shell")
        && args
            .get("command")
            .and_then(Value::as_str)
            .is_some_and(crate::shell::skips_commit_hooks)
    {
        return deny(
            "Skipping the repository's commit hooks with `git commit --no-verify` or `-n` is refused in every step.".into(),
            "Commit without it and fix what the hook reports. When the hook needs a program that your shell does not find first, such as a newer Bash, put its folder before the command: `PATH=/opt/homebrew/bin:$PATH git commit -m \"<message>\" -- <paths>`.".into(),
        );
    }
    // Folded run files stay off the run branch: `done` takes them from the working tree
    // (contract section 7.2, "Folded run files", and section 8).
    if let Some(folder) = run_folder
        && let Some(denial) = folded_commit_denial(ctx, folder, tool, args)
    {
        return denial;
    }
    // A planning step judges the command that a plain literal `timeout` prefix wraps (contract
    // section 8, "Commands under `timeout`").
    if planning_step(ctx)
        && matches!(tool.to_ascii_lowercase().as_str(), "bash" | "shell")
        && let Some(inner) = args
            .get("command")
            .and_then(Value::as_str)
            .and_then(crate::shell::without_plain_timeout)
    {
        let mut inner_args = args.clone();
        inner_args["command"] = Value::String(inner);
        return decide_unprefixed(
            ctx,
            listed,
            tool,
            &inner_args,
            test_config_repair,
            base_sync_default,
            run_folder,
        );
    }
    let decision = decide_line(
        ctx,
        listed,
        tool,
        args,
        test_config_repair,
        base_sync_default,
    );
    if decision == Decision::Allow
        || !matches!(tool.to_ascii_lowercase().as_str(), "bash" | "shell")
    {
        return decision;
    }
    // A list of commands passes when each part passes on its own and none of them can
    // change what a later part's decision reads (contract section 8, "Command lists").
    let Some(command) = args.get("command").and_then(Value::as_str) else {
        return decision;
    };
    if shell_signing_denial(command).is_some() {
        return decision;
    }
    // An agent verb, as the Claude Code adapter maps it, optionally piped into `head`
    // or `tail` (contract section 8, "Agent verbs in a command list").
    let agent_verb = |text: &str| {
        (ctx.harness == "claude-code")
            .then(|| crate::shell::agent_verb_pipeline(text))
            .flatten()
    };
    let agent_tool = |verb: &str| {
        decide_line(
            ctx,
            listed,
            "adlc_next",
            &serde_json::json!({ "action": verb }),
            test_config_repair,
            base_sync_default,
        )
    };
    if let Some(verb) = agent_verb(command) {
        return agent_tool(verb);
    }
    let Some(mut parts) = crate::shell::top_level_parts(command) else {
        // A leading `cd` to the repository root, joined by `&&` to a line that only the
        // read-only proof can read, such as a loop: the line is judged at the root on its
        // own. Every later separator is `&&`, so if the `cd` fails, nothing runs in the old
        // folder (contract section 8, "Command lists").
        if let Some((folder, rest)) = crate::shell::leading_cd(command)
            && same_folder(&folder, &ctx.root)
            && crate::read_only::proven_and_list(rest, true)
        {
            let mut rest_args = args.clone();
            rest_args["command"] = Value::String(rest.to_owned());
            rest_args["workdir"] = Value::String(ctx.root.clone());
            if decide_line(
                ctx,
                listed,
                tool,
                &rest_args,
                test_config_repair,
                base_sync_default,
            ) == Decision::Allow
            {
                return Decision::Allow;
            }
        }
        return decision;
    };
    // A leading `cd` to the repository root, joined by `&&`, moves the later parts to the
    // root (contract section 8, "Command lists").
    let mut args = args.clone();
    if let Some(folder) = parts.first().and_then(|part| crate::shell::cd_target(part))
        && same_folder(&folder, &ctx.root)
        // If the `cd` fails, no later part may run in the old folder.
        && crate::shell::and_list(command)
    {
        parts.remove(0);
        args["workdir"] = Value::String(ctx.root.clone());
    }
    // A planning step judges the command that a plain literal `timeout` prefix wraps (contract
    // section 8, "Commands under `timeout`").
    if planning_step(ctx) {
        for part in &mut parts {
            if let Some(inner) = crate::shell::without_plain_timeout(part) {
                *part = inner;
            }
        }
    }
    let every_part_passes = parts.iter().enumerate().all(|(index, part)| {
        // The verb changes the run's step, which a later part's decision reads. So it
        // comes once, and only parts that read no state of the run may follow it, such as
        // `date` (contract section 8, "Agent verbs in a command list").
        if let Some(verb) = agent_verb(part)
            && parts[index + 1..]
                .iter()
                .all(|later| crate::shell::reads_no_state(later))
        {
            return agent_tool(verb) == Decision::Allow;
        }
        // A verb that did not pass the check above is not a read part, whatever the
        // read rules say about `adlc-next status`: it comes once.
        if agent_verb(part).is_some() {
            return false;
        }
        let mut part_args = args.clone();
        part_args["command"] = Value::String(part.clone());
        // A read part writes nothing, not even through a redirect: a written file could
        // change what a later part's decision reads, such as a Python module at the root.
        let writes_nothing = !crate::shell::has_write_redirect(part);
        // In the build steps, a read part may also be a build form of the read proof
        // or `cargo fmt --check` (contract section 8, "Read-only forms in build steps").
        let build_read = (build_step(ctx)
            && crate::read_only::proven_in_build_without_assignments(part))
            || crate::shell::cargo_fmt_check(part);
        let kind = crate::shell::planning_commit(part).is_some()
            || (writes_nothing
                && (matches!(
                    crate::shell::worktree_add(part),
                    crate::shell::Lone::Form(_)
                ) || matches!(crate::shell::git_fetch(part), crate::shell::Lone::Form(_))
                    || crate::shell::read_only_programs_with(
                        part,
                        ctx.scratchpad.as_deref(),
                        Some(&ctx.root),
                        false,
                    )
                    || crate::read_only::proven_without_assignments(part)
                    || bare_json_tool_read(ctx, &part_args)
                    || build_read));
        kind && decide_line(
            ctx,
            listed,
            tool,
            &part_args,
            test_config_repair,
            base_sync_default,
        ) == Decision::Allow
    });
    if every_part_passes {
        Decision::Allow
    } else {
        decision
    }
}

/// Whether the step is a planning step, before the owner approves the plan.
fn planning_step(ctx: &StepContext) -> bool {
    matches!(ctx.step.as_str(), "plan" | "questions" | "plan-approval")
}

/// Whether the step is one of the four build steps of "Read-only forms in build steps".
fn build_step(ctx: &StepContext) -> bool {
    matches!(
        ctx.step.as_str(),
        "test-first" | "build" | "static-checks" | "mutation"
    )
}

/// Whether two absolute folder names name the same folder, ignoring trailing separators.
fn same_folder(a: &str, b: &str) -> bool {
    let trim = |text: &str| {
        let trimmed = text.trim_end_matches(['/', '\\']);
        if trimmed.is_empty() {
            text.to_string()
        } else {
            trimmed.to_string()
        }
    };
    !b.is_empty() && trim(a) == trim(b)
}

/// `python3 -m json.tool` without `-I`, alone on the line, in a step that waits for the
/// owner, at the repository root, when the root holds no Python module that the call
/// could import in place of a standard one (contract section 8, "Read forms").
fn bare_json_tool_read(ctx: &StepContext, args: &Value) -> bool {
    matches!(ctx.step.as_str(), "questions" | "plan-approval")
        && root_workdir(&ctx.root, args)
        && args["command"]
            .as_str()
            .is_some_and(crate::shell::bare_json_tool)
        && !crate::shell::python_modules_in(std::path::Path::new(&ctx.root))
}

/// The decision for a lone `git worktree add` into a folder outside this worktree (contract
/// section 8, "A separate worktree"), or `None` when the line is another command or the
/// broad step's own rules apply. A broad step keeps its old rules for what this check
/// cannot prove, so it stays as free as before.
fn decide_worktree_add(ctx: &StepContext, tool: &str, args: &Value) -> Option<Decision> {
    if !matches!(tool.to_ascii_lowercase().as_str(), "bash" | "shell") {
        return None;
    }
    let command = args.get("command").and_then(Value::as_str)?;
    let broad = !is_narrow(&ctx.may_write);
    let form = match shell::worktree_add(command) {
        shell::Lone::Other => return None,
        shell::Lone::Refused(_) if broad => return None,
        shell::Lone::Refused(why) => {
            return Some(deny(
                format!("Cannot read this `git worktree add`: {why}."),
                WORKTREE_ADD_NEXT.into(),
            ));
        }
        shell::Lone::Form(form) => form,
    };
    let workdir = match args.get("workdir") {
        None | Some(Value::Null) => None,
        Some(Value::String(dir)) => Some(dir.as_str()),
        Some(_) => return None,
    };
    let refuse = |why: String| {
        (!broad).then(|| {
            deny(
                format!(
                    "Step `{}` allows `git worktree add` only into a folder outside this worktree and its git folder: {why}.",
                    ctx.step
                ),
                WORKTREE_ADD_NEXT.into(),
            )
        })
    };
    match shell::separate_place(&ctx.root, workdir, &form.path) {
        Ok(()) => Some(Decision::Allow),
        Err(why) => refuse(why),
    }
}

/// The decision for a lone `git fetch` (contract section 8, "`git fetch`"), or `None` when
/// the line is another command, or a form that a broad step judges by its own rules.
fn decide_fetch(ctx: &StepContext, tool: &str, args: &Value) -> Option<Decision> {
    if !matches!(tool.to_ascii_lowercase().as_str(), "bash" | "shell") {
        return None;
    }
    let command = args.get("command").and_then(Value::as_str)?;
    let broad = !is_narrow(&ctx.may_write);
    let fetch = match shell::git_fetch(command) {
        shell::Lone::Other => return None,
        shell::Lone::Refused(_) if broad => return None,
        shell::Lone::Refused(why) => {
            return Some(deny(
                format!("Cannot read this `git fetch`: {why}."),
                GIT_FETCH_NEXT.into(),
            ));
        }
        shell::Lone::Form(fetch) => fetch,
    };
    let workdir = match args.get("workdir") {
        None | Some(Value::Null) => None,
        Some(Value::String(dir)) => Some(dir.as_str()),
        Some(_) => return None,
    };
    let refuse = |why: String| {
        deny(
            format!(
                "Step `{}` does not allow this `git fetch`: {why}.",
                ctx.step
            ),
            GIT_FETCH_NEXT.into(),
        )
    };
    if let Err(why) = shell::checked_workdir(&ctx.root, workdir) {
        return Some(refuse(why));
    }
    Some(match shell::fetch_refusal(&ctx.root, &fetch) {
        Ok(()) => Decision::Allow,
        Err(why) => refuse(why),
    })
}

fn decide_line(
    ctx: &StepContext,
    listed: &[Listed],
    tool: &str,
    args: &Value,
    test_config_repair: TestConfigRepair,
    base_sync_default: Option<&str>,
) -> Decision {
    if let Some(denial) = eval_boundary(tool, args, &[]) {
        return denial;
    }
    let wrapper_active = listed.iter().any(|entry| entry.requires_wrapper);
    if matches!(tool.to_ascii_lowercase().as_str(), "bash" | "shell")
        && let Some(command) = args.get("command").and_then(Value::as_str)
    {
        if let Some(denial) = shell_signing_denial(command) {
            return signing_denial(denial, &ctx.harness);
        }
        if shell::merges_pull_request(command) {
            return deny(
                "Merging a pull request is reserved for the owner.".into(),
                "Tell the owner that the pull request is ready. The owner merges it.".into(),
            );
        }
        if ctx.step == "pull-request" && !ctx.may_write.is_empty() {
            match shell::base_sync_resolution(command, base_sync_default) {
                shell::Lone::Other => {}
                shell::Lone::Form(()) => return Decision::Allow,
                shell::Lone::Refused(why) => {
                    return deny(
                        format!(
                            "While the base-sync conflict is open, this git command is not allowed: {why}."
                        ),
                        "Run only `git merge origin/<default>`, `git merge --abort`, or a plain `git commit` with `--no-edit` or `-m` (and `-a` to stage the resolved files).".into(),
                    );
                }
            }
        }
        // The owner has not approved the plan yet, so these steps only read GitHub (contract
        // section 8, "GitHub before plan approval"). A home path to `gh` is read by its name,
        // as the rule for unknown lines reads it.
        if matches!(ctx.step.as_str(), "plan" | "questions" | "plan-approval")
            && let Some(form) = shell::gh_github_write(command)
                .or_else(|| {
                    shell::program_path_as_name(command)
                        .and_then(|named| shell::gh_github_write(&named))
                })
                .map(|form| format!("`{form}`"))
                .or_else(|| shell::github_http_write(command))
        {
            return deny(
                format!("Step `{}` only reads GitHub; {form} can change GitHub.", ctx.step),
                "Read GitHub with `gh issue view|list|status`, `gh pr view|list|diff|checks|status`, `gh repo view`, `gh release view|list`, `gh run view|list` or `gh api` with GET. Put the GitHub change in the plan; it runs in a later step, after the owner approves the plan.".into(),
            );
        }
    }
    if !crate::tools::supported_harness(&ctx.harness) {
        return deny(
            format!("The harness `{}` is not supported.", ctx.harness),
            "Run this change in opencode or Claude Code; only opencode and claude-code are supported.".into(),
        );
    }
    if matches!(tool.to_ascii_lowercase().as_str(), "bash" | "shell")
        && listed.iter().any(|entry| entry.requires_wrapper)
        && let Some(command) = args.get("command").and_then(Value::as_str)
        && (shell::has_cargo_command(command)
            || shell::simple_runner(command).is_some_and(|runner| {
                listed
                    .iter()
                    .any(|entry| entry.requires_wrapper && entry.matches(ctx, &runner))
            }))
        && !shell::simple_runner(command).is_some_and(|runner| {
            listed
                .iter()
                .any(|entry| entry.runner_prefix > 0 && entry.matches(ctx, &runner))
        })
    {
        return deny(
            "Direct Cargo commands are blocked while the test wrapper is active.".into(),
            "Run configured Cargo tests through the exact listed wrapper command. Use the step's configured checks for other Cargo work.".into(),
        );
    }
    if test_config_repair == TestConfigRepair::Inactive
        && let Some(decision) =
            decide_worktree_add(ctx, tool, args).or_else(|| decide_fetch(ctx, tool, args))
    {
        return decision;
    }
    // Build steps without a narrow scope or protected files keep the broad rule.
    let needs_scoped_commit = is_narrow(&ctx.may_write)
        || test_config_repair != TestConfigRepair::Inactive
        || !ctx.protected.is_empty()
        || matches!(
            ctx.step.as_str(),
            "plan" | "questions" | "plan-approval" | "premortem" | "review" | "second-opinion"
        );
    if scoped_commit_step(&ctx.step)
        && needs_scoped_commit
        && matches!(tool.to_ascii_lowercase().as_str(), "bash" | "shell")
        && let Some((paths, hooks_off)) = args["command"].as_str().and_then(shell::planning_commit)
        && (!hooks_off || ctx.step == "minimal")
    {
        return decide_scoped_commit(ctx, args, &paths, test_config_repair);
    }
    if ctx.step == "minimal"
        && matches!(tool.to_ascii_lowercase().as_str(), "bash" | "shell")
        && let Some(plan) = args["command"].as_str().and_then(shell::plain_commit)
        && (!plan.has_hooks_prefix || needs_scoped_commit)
    {
        return decide_minimal_commit(ctx, args, &plan);
    }
    let mut access = crate::tools::classify_for_step(
        &ctx.harness,
        tool,
        args,
        Some(std::path::Path::new(&ctx.root)),
    );
    // A line that the shell reader cannot read may still be proven read-only:
    // substitutions, plain assignments and loops around listed reads. A proven line
    // writes nothing from any folder, so in the build steps it may run outside the root,
    // such as in the run folder under `.git` (contract section 8, "Read-only forms in
    // build steps").
    if matches!(access, Access::Unknown { .. })
        && matches!(tool.to_ascii_lowercase().as_str(), "bash" | "shell")
        && args["command"].as_str().is_some_and(|command| {
            (root_workdir(&ctx.root, args) && crate::read_only::proven(command))
                // Only the build steps take the build forms, such as a wait loop.
                || if build_step(ctx) {
                    crate::read_only::proven_in_build(command)
                } else {
                    crate::read_only::proven(command)
                }
        })
    {
        access = Access::Read;
    }
    if matches!(access, Access::Unknown { .. })
        && matches!(tool.to_ascii_lowercase().as_str(), "bash" | "shell")
        && bare_json_tool_read(ctx, args)
    {
        access = Access::Read;
    }
    if matches!(tool.to_ascii_lowercase().as_str(), "bash" | "shell")
        && windows_root(&ctx.root)
        && args["command"]
            .as_str()
            .is_some_and(crate::shell::has_unquoted_backslash)
    {
        return deny(
            "This command has an unquoted `\\`, which bash reads as an escape and cmd reads as a folder separator.".into(),
            "Quote the word that holds `\\`, such as `';'`, or write paths with `/`.".into(),
        );
    }
    match access {
        Access::Read => Decision::Allow,
        Access::Unreadable { why } => deny(
            format!("Cannot read this `{tool}` call: {why}."),
            "Send the call again in the form the tool expects, or use write, edit or apply_patch."
                .into(),
        ),
        Access::Unknown { why } => {
            if matches!(tool.to_ascii_lowercase().as_str(), "bash" | "shell")
                && let Some(command) = args["command"].as_str()
                && let Err(error) =
                    shell::read_checked_for_step(command, args["workdir"].as_str(), Some(&ctx.root))
            {
                match error {
                    shell::ReadError::Link(why) => return unreadable_link(&why),
                    shell::ReadError::Directory(why) => return uncertain_directory(&why),
                    shell::ReadError::LogicalDirectory(why) => {
                        return uncertain_logical_directory(&why);
                    }
                    shell::ReadError::GitEnvironment => return git_environment_denial(),
                    shell::ReadError::Unknown(_) => {}
                }
            }
            if test_config_repair != TestConfigRepair::Inactive
                && matches!(tool.to_ascii_lowercase().as_str(), "bash" | "shell")
            {
                return deny(
                    "Only scoped Git commands may write from the shell during test config repair.".into(),
                    "Use a file edit tool, then stage and commit the file with scoped Git commands.".into(),
                );
            }
            if !listed.is_empty()
                && matches!(
                    ctx.step.as_str(),
                    "test-first" | "build" | "mutation" | "review" | "second-opinion"
                )
                && matches!(tool.to_ascii_lowercase().as_str(), "bash" | "shell")
                && root_workdir(&ctx.root, args)
                && let Some(command) = args["command"].as_str()
                && let Some(runner) = shell::simple_runner(command)
                && let Some(entry) = listed.iter().find(|entry| entry.matches(ctx, &runner))
            {
                if entry.runner_prefix == 0 {
                    return check_runners(ctx, [&runner]).unwrap_or(Decision::Allow);
                }
                let Some(inner) = shell::simple_command_after(command, entry.runner_prefix) else {
                    return deny(
                        "Cannot check the configured Cargo test wrapper command.".into(),
                        "Use the exact wrapper command from the repository test configuration."
                            .into(),
                    );
                };
                let line = match shell::read_checked_for_step(
                    &inner,
                    args["workdir"].as_str(),
                    Some(&ctx.root),
                ) {
                    Ok(line) => line,
                    Err(error) => {
                        return match error {
                            shell::ReadError::Link(why) => unreadable_link(&why),
                            shell::ReadError::Directory(why) => uncertain_directory(&why),
                            shell::ReadError::LogicalDirectory(why) => {
                                uncertain_logical_directory(&why)
                            }
                            shell::ReadError::GitEnvironment => git_environment_denial(),
                            shell::ReadError::Unknown(why) => deny(
                                format!("Cannot check the configured Cargo command: {why}."),
                                "Use a literal Cargo test command with paths inside the worktree."
                                    .into(),
                            ),
                        };
                    }
                };
                let runners = line
                    .commands
                    .iter()
                    .filter_map(|command| command.runner.as_ref())
                    .collect::<Vec<_>>();
                if runners.is_empty() {
                    return deny(
                        "The configured wrapper did not contain a checked Cargo command.".into(),
                        "Use the exact configured Cargo test command through its wrapper.".into(),
                    );
                }
                return check_runners(ctx, runners).unwrap_or(Decision::Allow);
            }
            // A tool that runs what the guard cannot read still writes its path-like
            // values. Those writes pass the normal rules first.
            if !matches!(tool.to_ascii_lowercase().as_str(), "bash" | "shell") {
                let targets =
                    crate::tools::guessed_targets(args, Some(std::path::Path::new(&ctx.root)));
                if !targets.is_empty()
                    && let Some(denial) = check_line_writes(ctx, None, targets, test_config_repair)
                {
                    return denial;
                }
            }
            decide_unknown(ctx, tool, &why, args, wrapper_active)
        }
        Access::Write(targets) => {
            let line = if matches!(tool.to_ascii_lowercase().as_str(), "bash" | "shell") {
                if test_config_repair != TestConfigRepair::Inactive {
                    if ctx.step == "test-first"
                        && targets.is_empty()
                        && shell_line_only_reads(&ctx.root, args)
                    {
                        return Decision::Allow;
                    }
                    return deny(
                        "Only scoped Git commands may write from the shell during test config repair.".into(),
                        "Use a file edit tool, then stage and commit the file with scoped Git commands.".into(),
                    );
                }
                match shell::read_checked_for_step(
                    args["command"].as_str().unwrap_or(""),
                    args["workdir"].as_str(),
                    Some(&ctx.root),
                ) {
                    Ok(line) => {
                        if let Some(denial) = check_step_runners(
                            ctx,
                            line.commands.iter().filter_map(|cmd| cmd.runner.as_ref()),
                        ) {
                            return denial;
                        }
                        Some(line)
                    }
                    Err(shell::ReadError::Link(why)) => return unreadable_link(&why),
                    Err(shell::ReadError::GitEnvironment) => return git_environment_denial(),
                    Err(shell::ReadError::Directory(why)) => return uncertain_directory(&why),
                    Err(shell::ReadError::LogicalDirectory(why)) => {
                        return uncertain_logical_directory(&why);
                    }
                    Err(shell::ReadError::Unknown(why)) => {
                        return decide_unknown(ctx, tool, &why, args, wrapper_active);
                    }
                }
            } else {
                None
            };
            // Link operands may name a directory rather than the file made in it.
            // Check their actual places and sources below, not that directory.
            let targets = match &line {
                Some(line) => line
                    .commands
                    .iter()
                    .flat_map(|cmd| &cmd.targets)
                    .cloned()
                    .collect(),
                None => targets,
            };
            check_line_writes(ctx, line.as_ref(), targets, test_config_repair)
                .unwrap_or(Decision::Allow)
        }
    }
}

/// The denial for the writes of a read line, or `None` when every write may happen.
fn check_line_writes(
    ctx: &StepContext,
    line: Option<&shell::Line>,
    targets: Vec<Target>,
    test_config_repair: TestConfigRepair,
) -> Option<Decision> {
    // Name a link transfer's concrete risk before a directory operand
    // gets a generic mayWrite refusal. Both checks must still pass.
    if let Some(line) = line
        && let Some(denial) = check_links(ctx, line)
    {
        return Some(denial);
    }
    if let Some(line) = line {
        for cmd in &line.commands {
            if cmd.restores_worktree
                && let Some(denial) = check_subtree(
                    ctx,
                    &Target {
                        raw: ".".into(),
                        cwd: None,
                    },
                    SubtreeAction::Restore {
                        whole_worktree: true,
                    },
                )
            {
                return Some(denial);
            }
        }
    }
    // A plain removal of build output that git ignores and does not track passes the
    // step's write list. Protected files are still checked below.
    let ignored = line.map_or_else(Vec::new, |line| ignored_removals(ctx, line));
    // A folder that `mkdir` makes is covered by the write list `a/**` when it is `a`.
    let made = |target: &Target| {
        line.is_some_and(|line| {
            line.commands
                .iter()
                .any(|cmd| cmd.made_folders.contains(target))
        })
    };
    for target in &targets {
        if let Some(denial) = check_write_target_of(
            ctx,
            target,
            made(target),
            test_config_repair,
            true,
            ignored.contains(target),
        ) {
            return Some(denial);
        }
    }
    if let Some(line) = line {
        for subtree in line.commands.iter().flat_map(|cmd| {
            cmd.subtrees
                .iter()
                .chain(&cmd.bsd_subtrees)
                .chain(&cmd.hard_link_sources)
        }) {
            if let Some(denial) = check_subtree(ctx, subtree, SubtreeAction::Transfer) {
                return Some(denial);
            }
        }
        for cmd in &line.commands {
            for removed in &cmd.removed {
                if ignored.contains(removed) {
                    continue;
                }
                if let Some(denial) = check_subtree(ctx, removed, SubtreeAction::Remove) {
                    return Some(denial);
                }
            }
            for restored in &cmd.restored {
                if let Some(denial) = check_subtree(
                    ctx,
                    restored,
                    SubtreeAction::Restore {
                        whole_worktree: false,
                    },
                ) {
                    return Some(denial);
                }
            }
            for restored in &cmd.restored_below {
                let paths = match resolve(&ctx.root, restored.cwd.as_deref(), &restored.raw) {
                    Ok(paths) => paths,
                    Err(error) if outside_write(ctx, restored, &error) => continue,
                    Err(error) => return Some(resolution_denial(ctx, error)),
                };
                for path in &paths.written {
                    if !ctx
                        .may_write
                        .iter()
                        .chain(&ctx.harness_owned)
                        .any(|pattern| glob::covers_below(pattern, path))
                    {
                        return Some(deny(
                            format!(
                                "A checkout or restore of {} can write paths outside step `{}`, which may write only {}.",
                                place(path),
                                ctx.step,
                                allowed_near(&ctx.may_write, path)
                            ),
                            SubtreeAction::Restore {
                                whole_worktree: false,
                            }
                            .next()
                            .into(),
                        ));
                    }
                }
            }
        }
    }
    // Last, so that the rule-specific denials above name their own risk.
    let Some(line) = line else {
        return targets
            .iter()
            .find_map(|target| check_held_protected(ctx, target, false));
    };
    for cmd in &line.commands {
        for target in &cmd.targets {
            // A git restore path is checked as a restore above, where `.git` never counts as a
            // protected path in the worktree.
            if cmd.restored.contains(target) {
                continue;
            }
            // A transfer into an existing folder writes the new entry, which
            // has its own target. It does not write the folder itself.
            if transfer_folder(ctx, cmd, target) {
                continue;
            }
            // A transfer moves or reads a source. A link source stays a link.
            let lexical = cmd.sources.contains(target);
            if let Some(denial) = check_held_protected(ctx, target, lexical) {
                return Some(denial);
            }
        }
        for target in &cmd.redirects {
            if let Some(denial) = check_held_protected(ctx, target, false) {
                return Some(denial);
            }
        }
    }
    None
}

/// The operands of the plain `rm` commands of `line` whose every operand is build output:
/// ignored by git, holding no tracked file, and inside the repository. A command with any
/// other operand contributes none.
fn ignored_removals(ctx: &StepContext, line: &shell::Line) -> Vec<Target> {
    let mut found = Vec::new();
    // Git must read the root as the top of its own worktree, so a parent repository's
    // ignore rules never decide for a folder that is not a repository.
    if !line.commands.iter().any(|cmd| cmd.plain_removal)
        || !git_top_is(std::path::Path::new(&ctx.root), &ctx.root)
    {
        return found;
    }
    for cmd in &line.commands {
        if !cmd.plain_removal
            || cmd.targets.is_empty()
            || cmd.targets.iter().any(|target| target.raw.is_empty())
        {
            continue;
        }
        let all = cmd.targets.iter().all(|target| {
            resolve(&ctx.root, target.cwd.as_deref(), &target.raw).is_ok_and(|paths| {
                !paths.written.is_empty()
                    && paths
                        .written
                        .iter()
                        .all(|path| ignored_untracked(&ctx.root, path))
            })
        });
        if all {
            found.extend(cmd.targets.iter().cloned());
            found.extend(cmd.removed.iter().cloned());
        }
    }
    found
}

/// Whether `path`, relative to the repository `root`, is ignored by git and neither it
/// nor anything below it is tracked. The root itself, `.git` and an unreadable answer give
/// `false`.
fn ignored_untracked(root: &str, path: &str) -> bool {
    let path = path.trim_end_matches('/');
    if path.is_empty()
        || path == "."
        || path
            .split('/')
            .any(|part| part.eq_ignore_ascii_case(".git") || part == "..")
    {
        return false;
    }
    let git = || {
        let mut command = std::process::Command::new("git");
        command.args(["-C", root]);
        command
    };
    // `check-ignore` takes paths, and refuses pathspec magic such as a leading `:`.
    let ignored = git()
        .args(["check-ignore", "-q", "--"])
        .arg(path)
        .output()
        .is_ok_and(|output| output.status.code() == Some(0));
    ignored
        && git()
            .args(["--literal-pathspecs", "ls-files", "-z", "--cached", "--"])
            .arg(path)
            .output()
            .is_ok_and(|output| output.status.success() && output.stdout.is_empty())
}

/// Whether `target` is an existing folder that this command puts an entry into.
fn transfer_folder(ctx: &StepContext, cmd: &shell::CommandWrites, target: &Target) -> bool {
    let folder = target.raw.trim_end_matches('/');
    !folder.is_empty()
        && cmd.targets.iter().any(|entry| {
            entry.cwd == target.cwd
                && entry
                    .raw
                    .strip_prefix(folder)
                    .is_some_and(|rest| rest.starts_with('/') && rest.len() > 1)
        })
        && resolve(&ctx.root, target.cwd.as_deref(), &target.raw).is_ok_and(|paths| {
            !paths.written.is_empty()
                && paths.written.iter().all(|path| {
                    std::fs::metadata(std::path::Path::new(&ctx.root).join(path))
                        .is_ok_and(|metadata| metadata.is_dir())
                })
        })
}

/// The one commit form that steps with a commit scope accept from the shell.
const SCOPED_COMMIT_NEXT: &str = "Stage and commit in this exact form: `git add -- <paths>`, then `git commit -m \"<message>\" -- <paths>`. Run them from the repository root, alone or joined by `&&`, with no other options. A second `-m` may hold only `Key: value` trailer lines. Put a body paragraph inside the first `-m`. Name files or a folder inside this step's mayWrite.";

/// A git add or commit in another form, in a step that accepts only the scoped form.
fn scoped_commit_attempt(ctx: &StepContext, tool: &str, args: &Value) -> bool {
    scoped_commit_step(&ctx.step)
        && ctx.step != "minimal"
        && matches!(tool.to_ascii_lowercase().as_str(), "bash" | "shell")
        && args["command"]
            .as_str()
            .is_some_and(shell::stages_or_commits)
}

const SEPARATE_LINK_COMMANDS: &str = "Run the commands separately: make the link in one command, then write through it in the next, so ADLC can follow the link.";
const SEPARATE_CARRY_COMMANDS: &str = "Run the commands separately: copy or move the link in one command, then write through it in the next, so ADLC can follow the link.";
const SEPARATE_RESTORE_COMMANDS: &str = "Run the commands separately: restore or check out in one command, then write in the next, so ADLC can follow any link it brings back.";

#[derive(Clone, Copy, PartialEq, Eq)]
enum Origin {
    Made,
    Carried,
    Restored,
}

fn restored_link_denial(path: &str, at: &str) -> Decision {
    deny(
        format!(
            "{} may go through {}, which `git restore`/`checkout` in this call may bring back as a link.",
            place_first(path),
            place(at)
        ),
        SEPARATE_RESTORE_COMMANDS.into(),
    )
}

fn uncertain_directory(why: &str) -> Decision {
    deny(
        format!("Cannot establish the cd folder: {why}."),
        "Write the cd target as ./folder, using the actual folder name, or run the commands separately so ADLC can check the folder.".into(),
    )
}

fn uncertain_logical_directory(why: &str) -> Decision {
    deny(
        format!("Cannot establish the cd folder: {why}."),
        "Spell the cd folder from the repository root.".into(),
    )
}

fn git_environment_denial() -> Decision {
    deny(
        "Git environment assignments can change which repository or worktree this command writes."
            .into(),
        "Run git without GIT_WORK_TREE or GIT_DIR.".into(),
    )
}

/// The signing denial of a shell line. An update of ADLC is not one: the agent may run it
/// (contract section 8, "The signing check").
/// The denial of a shell call that starts ADLC's request interface, `adlc-next serve` or
/// `adlc-next mcp`, or that the guard cannot read well enough to rule that out. The step guard
/// denies these for the sessions of a run; this applies the same rule to a session outside a
/// run, where a request through the interface could name another session.
pub fn request_interface_denial(tool: &str, args: &Value) -> Option<Decision> {
    if !matches!(tool.to_ascii_lowercase().as_str(), "bash" | "shell") {
        return None;
    }
    let command = args.get("command").and_then(Value::as_str)?;
    match shell_signing_denial(command)? {
        denial @ (shell::SigningDenial::ServeVerb
        | shell::SigningDenial::McpServer
        | shell::SigningDenial::UnreadProgram
        | shell::SigningDenial::VariableVerb
        | shell::SigningDenial::TooDeep) => Some(signing_denial(denial, "")),
        _ => None,
    }
}

fn shell_signing_denial(command: &str) -> Option<shell::SigningDenial> {
    crate::shell::signing_denial(command)
        .filter(|denial| !matches!(denial, shell::SigningDenial::Update))
}

/// The reason for a command whose `$(…)`, backticks or here-document hold reserved words. The
/// words alone cause the denial, so the reason says that plain notes count too.
pub const PARSE_ERROR_REASON: &str = "Cannot read this shell command containing reserved signing text. Text inside $(…), backticks or a here-document names a reserved action or ref, such as adlc-next with approve, refs/adlc or update-ref. ADLC does not read that text, so these words cause the denial even in plain notes or a commit message.";

/// The next action for [`PARSE_ERROR_REASON`]: a route for data, and a route for a command.
pub const PARSE_ERROR_NEXT: &str = "Rewrite a command without $(…), backticks or a here-document, so ADLC can read it. For notes or a message, write the text to a file with the write tool, then pass the file, such as `git commit -F <file>` where the step allows it.";

fn signing_denial(denial: shell::SigningDenial, harness: &str) -> Decision {
    match denial {
        shell::SigningDenial::Eval => eval_denial(EVAL_VARIABLE_NEXT),
        shell::SigningDenial::Grant => grant_denial(),
        shell::SigningDenial::LaunchPath => launch_path_denial(),
        // Claude Code's adlc_next tool has no confirm action, so its owner reaches ADLC's
        // pages from an OpenCode chat, and relays chat words with approve or chat-stop.
        shell::SigningDenial::GrantVerb if harness == "claude-code" => deny("Granting a run is reserved for the person.".into(), "The owner grants the run on ADLC's page from an OpenCode chat of this repository: confirm kind grant with params scope, expires and, for a standing grant, standing. Otherwise the owner runs adlc-next grant in their terminal.".into()),
        shell::SigningDenial::RemoteAnswerVerb if harness == "claude-code" => deny("Answering an owner question from another machine is reserved for the person.".into(), "Ask the owner to answer the open question in this chat. From another clone, the owner answers on ADLC's page from an OpenCode chat on their own clone: confirm kind remote-decision with the params in answerElsewhere. Otherwise the owner runs the answerElsewhere command there. Then call next.".into()),
        shell::SigningDenial::DelegateVerb if harness == "claude-code" => deny("Delegating a run's signer key is reserved for the person.".into(), "The owner delegates on ADLC's page from an OpenCode chat on their own clone: confirm kind remote-decision with the params in the start reply's delegateElsewhere. Otherwise the owner runs the delegateElsewhere command there. Then call next.".into()),
        shell::SigningDenial::CountersignVerb if harness == "claude-code" => deny("Countersigning a run's certificate is reserved for the person.".into(), "Tell the owner that the trusted base requires their countersignature. The owner countersigns on ADLC's page from an OpenCode chat on their own clone: confirm kind remote-decision with params action countersign and the run id. Otherwise the owner runs adlc-next countersign --remote --run <id> there.".into()),
        shell::SigningDenial::ArchiveVerb if harness == "claude-code" => deny("Archiving a run from the command line is reserved for the person.".into(), "The owner archives the run on ADLC's page from an OpenCode chat of this repository: confirm kind archive, or kind remote-decision with action archive. Otherwise the owner runs adlc-next archive --remote in their terminal.".into()),
        shell::SigningDenial::Stop if harness == "claude-code" => deny("Stopping a run is reserved for the person.".into(), "When the owner says in chat to stop the run, call adlc_next with action chat-stop, the id of the open question as question and their words verbatim as reply.".into()),
        shell::SigningDenial::GrantVerb => deny("Granting a run is reserved for the person.".into(), "Ask the owner to grant the run on ADLC's page: call confirm with kind grant and params scope, expires and, for a standing grant, standing. Otherwise the owner runs adlc-next grant in their terminal.".into()),
        shell::SigningDenial::ReopenVerb => deny("Reopening a run for a feedback round is reserved for the person.".into(), "Show the person the items from adlc-next feedback. When the person says in chat which items to address, call adlc_next with action approve, the run id as run, the reopen question from adlc-next feedback as question, the item ids as items and their words verbatim as reply. ADLC's page (confirm kind reopen) is another way.".into()),
        shell::SigningDenial::RemoteAnswerVerb => deny("Answering an owner question from another machine is reserved for the person.".into(), "Ask the owner to answer the open question in the chat that holds the run. From another clone, the owner answers on ADLC's page: confirm kind remote-decision with the params in answerElsewhere, in an OpenCode chat on their own clone. Otherwise the owner runs the answerElsewhere command there. Then call next.".into()),
        shell::SigningDenial::DelegateVerb => deny("Delegating a run's signer key is reserved for the person.".into(), "Ask the owner to delegate on ADLC's page: confirm kind remote-decision with the params in the start reply's delegateElsewhere, in an OpenCode chat on their own clone. Otherwise the owner runs the delegateElsewhere command there. Then call next.".into()),
        shell::SigningDenial::RepinVerb => deny("Re-pinning a run's routes is reserved for the person.".into(), "Show the owner the route-changed refusal. When the owner accepts the re-pin in chat, call adlc_next with action approve, the routes- question as question and their words verbatim as reply. ADLC's page (confirm kind repin) is another way. Otherwise the owner runs adlc-next repin in their terminal, or signs the repin --remote command in their own clone, or stops the run.".into()),
        shell::SigningDenial::CountersignVerb => deny("Countersigning a run's certificate is reserved for the person.".into(), "Tell the owner that the trusted base requires their countersignature. The owner countersigns on ADLC's page: confirm kind remote-decision with params action countersign and the run id, in an OpenCode chat on their own clone. Otherwise the owner runs adlc-next countersign --remote --run <id> there.".into()),
        shell::SigningDenial::ArchiveVerb => deny("Archiving a run from the command line is reserved for the person.".into(), "When the owner asks in chat to archive the run, call confirm with kind archive, then relay their go-ahead verbatim in reply; or show ADLC's page. From another clone, the owner confirms kind remote-decision with action archive. Otherwise the owner runs adlc-next archive --remote in their terminal.".into()),
        shell::SigningDenial::TooDeep => deny("This command is nested too deeply to read.".into(), "Flatten the command: remove nested shells and wrappers, or run the commands separately.".into()),
        shell::SigningDenial::GitEnvironment => git_environment_denial(),
        shell::SigningDenial::Stop => deny("Stopping a run is reserved for the person.".into(), "When the owner asks in chat to stop the run, call confirm with kind stop, then relay their go-ahead verbatim in reply; or show ADLC's page.".into()),
        // An update passes: `shell_signing_denial` leaves it out.
        shell::SigningDenial::Update => Decision::Allow,
        shell::SigningDenial::Completion => deny("`adlc-next __complete` is for shell completion, not for the agent.".into(), "Use adlc-next status or next to read the run.".into()),
        shell::SigningDenial::HookCommand => deny("`adlc-next hook` is the command that Claude Code's hooks run, not an agent command.".into(), "Call the adlc_next tool, or run the agent verb in the shell, such as adlc-next next. The owner answers prompts in Claude Code itself.".into()),
        shell::SigningDenial::HookCopy => deny("This command passes a Claude Code hook event to a script or a renamed program, as Claude Code's hooks do. Only Claude Code runs the adapter's hook.".into(), "Call the adlc_next tool, or run the agent verb in the shell, such as adlc-next next. The owner answers prompts in Claude Code itself.".into()),
        shell::SigningDenial::UnreadProgram => deny("Cannot read the program name of this command, and an argument names a reserved adlc-next verb or hook event.".into(), "Spell the program literally, such as cargo or git in place of $CARGO or $GIT. If it is adlc-next: hook and mcp are for Claude Code, and grant, archive, reopen and answer --remote are for the owner, who decides in the chat or on ADLC's page.".into()),
        shell::SigningDenial::ServeVerb => deny("`adlc-next serve` is the request interface that a harness plugin starts, not an agent command.".into(), "Call the adlc_next tool, or run the agent verb in the shell, such as adlc-next next.".into()),
        shell::SigningDenial::McpServer => deny("`adlc-next mcp` is the MCP server that Claude Code starts, not an agent command.".into(), "Call the adlc_next tool, or run the agent verb in the shell, such as adlc-next next.".into()),
        shell::SigningDenial::VariableVerb => deny("Cannot establish that this adlc-next command avoids a reserved action.".into(), "Write the verb and reserved arguments literally. For an owner decision, relay the owner's chat words, or use the `confirm` action with the appropriate kind, such as `stop`, `archive`, `reopen`, `grant`, `repin`, `move` or `remote-decision`.".into()),
        // Under Claude Code, the native prompt is the other way to approve.
        shell::SigningDenial::Command if harness == "claude-code" => deny("Signing approvals and writing certificate refs are reserved for ADLC.".into(), "If the owner approves in chat, call adlc_next with action approve, the id of the plan they approved as question and their words verbatim as reply. The approval prompt, when the packet's nativeQuestion offers it, is another way. Do not answer approval prompts or write refs/adlc/ from the agent.".into()),
        shell::SigningDenial::Command => deny("Signing approvals and writing certificate refs are reserved for ADLC.".into(), "If the owner approves in chat, call adlc_next with action approve, the id of the plan they approved as question and their words verbatim as reply. If the id is stale or you cannot identify the plan, ask for approval of the current plan. Do not answer approval prompts or write refs/adlc/ from the agent.".into()),
        shell::SigningDenial::ParseError => deny(PARSE_ERROR_REASON.into(), PARSE_ERROR_NEXT.into()),
        shell::SigningDenial::ProgramConfig => deny("Git config keys that name a program for git or the signer are reserved for the owner.".into(), "Ask the owner to set the key in their global git config. Reads with `git config --get` stay allowed.".into()),
        shell::SigningDenial::HiddenCode => deny("Cannot read code supplied to this command.".into(), "Write the command out in the shell call, or run a script file, so ADLC can read it.".into()),
    }
}

fn unreadable_link(why: &str) -> Decision {
    deny(
        format!("Cannot read this link command: {why}."),
        "Rewrite the link command with plain options, or run the commands separately so ADLC can check each path.".into(),
    )
}

/// Non-ASCII names may fold case or normalize differently on disk. Without
/// Unicode tables, treat those segments as aliases, not the whole path.
fn at_or_below(path: &str, ancestor: &str) -> bool {
    if ancestor.is_empty() {
        return true;
    }
    let mut parts = path.split('/').filter(|part| !part.is_empty());
    ancestor.split('/').all(|ancestor| {
        parts.next().is_some_and(|part| {
            part.eq_ignore_ascii_case(ancestor) || !part.is_ascii() || !ancestor.is_ascii()
        })
    })
}

/// Check all orders: pipes and background commands may run at the same time.
fn check_links(ctx: &StepContext, line: &shell::Line) -> Option<Decision> {
    #[cfg(unix)]
    let carried_links = {
        let mut budget = crate::broad::MAX_DISK_WORK;
        let mut links = Vec::new();
        for (command, cmd) in line.commands.iter().enumerate() {
            for carried in &cmd.carried {
                match crate::carry::carried_links(&ctx.root, carried, &mut budget) {
                    Ok(found) => links.extend(found.into_iter().map(|link| (command, link))),
                    Err(shell::ReadError::Directory(why)) => return Some(uncertain_directory(&why)),
                    Err(shell::ReadError::LogicalDirectory(why)) => return Some(uncertain_logical_directory(&why)),
                    Err(shell::ReadError::GitEnvironment) => return Some(git_environment_denial()),
                    Err(shell::ReadError::Unknown(why) | shell::ReadError::Link(why)) => return Some(deny(
                        format!("Cannot check the links that `{}` carries: {why}.", carried.source.raw),
                        "Use a smaller source with readable UTF-8 paths and link targets, or run the commands separately so ADLC can check each path.".into(),
                    )),
                }
            }
        }
        links
    };
    let links: Vec<_> = line
        .commands
        .iter()
        .enumerate()
        .flat_map(|(command, cmd)| {
            cmd.links
                .iter()
                .map(move |link| (command, link, Origin::Made))
        })
        .collect();
    #[cfg(unix)]
    let links: Vec<_> = links
        .into_iter()
        .chain(
            carried_links
                .iter()
                .map(|(command, link)| (*command, link, Origin::Carried)),
        )
        .collect();
    if links.is_empty()
        && line
            .commands
            .iter()
            .all(|cmd| cmd.restored.is_empty() && !cmd.restores_worktree)
    {
        return None;
    }
    let mut paths = Vec::new();
    let mut new_links = Vec::new();
    for (owner, (command, link, origin)) in links.iter().enumerate() {
        for place in &link.places {
            let directory_target = link.symbolic
                && matches!(place.target.raw.rsplit('/').next(), Some("" | "." | ".."));
            for (target, directory) in [(&place.path, false), (&place.target, directory_target)] {
                if let Some(denial) = check_target_kind(ctx, target, directory) {
                    return Some(denial);
                }
                // A hard-link copy may also carry a symlink. Its destination
                // operand is not a later write through that carried link.
                paths.push((Some(owner), (!link.symbolic).then_some(*command), target));
            }
            if link.symbolic {
                let resolved = match resolve(&ctx.root, place.path.cwd.as_deref(), &place.path.raw)
                {
                    Ok(paths) => paths,
                    Err(error) if outside_write(ctx, &place.path, &error) => continue,
                    Err(_) => return Some(unresolved_link_path(&place.path.raw)),
                };
                for path in resolved.text.into_iter().chain(resolved.written) {
                    new_links.push((Some(owner), *command, path, *origin));
                }
            }
        }
    }
    for (command, cmd) in line.commands.iter().enumerate() {
        for place in &cmd.restored {
            let resolved = match resolve(&ctx.root, place.cwd.as_deref(), &place.raw) {
                Ok(paths) => paths,
                Err(error) => return Some(resolution_denial(ctx, error)),
            };
            for path in resolved.text.into_iter().chain(resolved.written) {
                new_links.push((None, command, path, Origin::Restored));
            }
        }
        if cmd.restores_worktree {
            new_links.push((None, command, String::new(), Origin::Restored));
        }
    }
    paths.extend(line.commands.iter().enumerate().flat_map(|(command, cmd)| {
        cmd.targets
            .iter()
            .map(move |path| (None, Some(command), path))
    }));
    // Redirects in the transfer's own simple command are not its destination
    // operand; they must not inherit the own-command exemption.
    paths.extend(
        line.commands
            .iter()
            .flat_map(|cmd| cmd.redirects.iter().map(|path| (None, None, path))),
    );
    for (owner, command, target) in paths {
        let resolved = match resolve(&ctx.root, target.cwd.as_deref(), &target.raw) {
            Ok(paths) => paths,
            Err(error) if outside_write(ctx, target, &error) => continue,
            Err(_) => {
                return Some(
                    check_target(ctx, target).unwrap_or_else(|| unresolved_link_path(&target.raw)),
                );
            }
        };
        for path in resolved
            .visited
            .iter()
            .chain(&resolved.written)
            .chain(resolved.text.iter())
        {
            for (maker, maker_command, link, origin) in &new_links {
                if (maker.is_some() && owner == *maker)
                    || (*origin != Origin::Made && command == Some(*maker_command))
                {
                    continue;
                }
                if at_or_below(path, link) {
                    if *origin == Origin::Restored {
                        return Some(restored_link_denial(&target.raw, link));
                    }
                    return Some(deny(
                        format!(
                            "`{}` goes through the link `{link}`, which this command makes. ADLC checks paths before the command runs, so it can't see where the link leads.",
                            target.raw
                        ),
                        if *origin == Origin::Carried {
                            SEPARATE_CARRY_COMMANDS
                        } else {
                            SEPARATE_LINK_COMMANDS
                        }
                        .into(),
                    ));
                }
            }
        }
    }
    for (command, source) in line
        .commands
        .iter()
        .enumerate()
        .flat_map(|(command, cmd)| cmd.sources.iter().map(move |source| (command, source)))
    {
        let resolved = match resolve(&ctx.root, source.cwd.as_deref(), &source.raw) {
            Ok(paths) => paths,
            Err(error) if outside_write(ctx, source, &error) => continue,
            Err(_) => return Some(unresolved_link_path(&source.raw)),
        };
        for path in resolved.text.iter().chain(&resolved.written) {
            if let Some((_, _, link, origin)) = new_links
                .iter()
                .find(|(_, maker, link, _)| *maker != command && at_or_below(link, path))
            {
                if *origin == Origin::Restored {
                    return Some(restored_link_denial(&source.raw, link));
                }
                return Some(deny(
                    format!(
                        "`{}` may move or copy the link `{link}` or its parent, which this command makes. Moving the folder can change where a relative link leads.",
                        source.raw
                    ),
                    "Make the link after the move or copy, in a separate command. Run the commands separately so ADLC can follow each path.".into(),
                ));
            }
        }
    }
    None
}

fn unresolved_link_path(path: &str) -> Decision {
    deny(
        format!("Cannot resolve `{path}` while checking links made by this command."),
        SEPARATE_LINK_COMMANDS.into(),
    )
}

/// A shell line from the repository root that only reads: it names only read-only
/// programs (or scoped Git reads), writes no target, and starts no runner. This is the
/// proof that test config repair and [`only_reads`] share.
fn shell_line_only_reads(root: &str, args: &Value) -> bool {
    if root_workdir(root, args)
        && let Some(command) = args["command"].as_str()
        && shell::repair_reads(command)
        && let Ok(line) =
            shell::read_checked_for_step(command, args["workdir"].as_str(), Some(root))
    {
        line.targets().is_empty() && line.commands.iter().all(|command| command.runner.is_none())
    } else {
        false
    }
}

/// Whether the call only reads, so that it cannot change a run that ADLC cannot judge
/// (contract section 8, "A run under another step table").
///
/// A call only reads when the tool map reads it as a read, or when it is a shell line that
/// passes the same proof as test config repair: from the repository root, read-only
/// programs, no redirect, no background job and no runner.
pub fn only_reads(harness: &str, tool: &str, args: &Value, root: &std::path::Path) -> bool {
    match crate::tools::classify_at(harness, tool, args, root) {
        Access::Read => true,
        Access::Write(targets) => {
            targets.is_empty()
                && matches!(tool.to_ascii_lowercase().as_str(), "bash" | "shell")
                && root
                    .to_str()
                    .is_some_and(|root| shell_line_only_reads(root, args))
        }
        Access::Unknown { .. } | Access::Unreadable { .. } => false,
    }
}

pub(crate) fn root_workdir(root: &str, args: &Value) -> bool {
    let cwd = match args.get("workdir") {
        None | Some(Value::Null) => "",
        Some(Value::String(cwd)) => cwd,
        _ => return false,
    };
    if let Ok(canonical_root) = std::fs::canonicalize(root) {
        return std::fs::canonicalize(std::path::Path::new(root).join(cwd))
            .is_ok_and(|path| path == canonical_root);
    }
    // Conformance also uses synthetic and Windows roots that do not exist on
    // this machine. Keep the same text-only fallback as the path resolver.
    crate::normalise::normalise(root, Some(cwd), ".").is_ok_and(|path| path.is_empty())
}

impl Listed {
    fn matches(&self, ctx: &StepContext, runner: &shell::Runner) -> bool {
        let offset = if self.requires_wrapper {
            let Some(offset) = runner.program_word.checked_sub(self.assignments) else {
                return false;
            };
            offset
        } else {
            if self.assignments != runner.program_word {
                return false;
            }
            0
        };
        if offset > runner.words.len() || self.words.len() > runner.words.len() - offset {
            return false;
        }
        if !self
            .words
            .iter()
            .any(|word| matches!(word, ListedWord::Files))
        {
            let words = &runner.words[offset..];
            return (self.requires_wrapper || self.words.len() == words.len())
                && self
                    .words
                    .iter()
                    .zip(words)
                    .enumerate()
                    .all(|(index, (pattern, word))| match pattern {
                        ListedWord::Fixed(expected) => expected == word,
                        ListedWord::Cargo => index == self.assignments && cargo_program_word(word),
                        ListedWord::Files => false,
                    });
        }
        let Ok(root) = std::fs::canonicalize(&ctx.root) else {
            return false;
        };
        let protected = protected_spellings(ctx, true);
        // Track the matching prefixes after each listed word. A file placeholder
        // can extend its own match, but must first consume at least one file.
        let mut prefixes = vec![false; runner.words.len() + 1];
        let mut files = vec![None; runner.words.len()];
        prefixes[0] = true;
        for pattern in &self.words {
            match pattern {
                ListedWord::Fixed(expected) => {
                    for (i, word) in runner.words.iter().enumerate().rev() {
                        prefixes[i + 1] = prefixes[i] && expected == word;
                    }
                    prefixes[0] = false;
                }
                ListedWord::Files => {
                    let mut previous = std::mem::replace(&mut prefixes[0], false);
                    for (i, word) in runner.words.iter().enumerate() {
                        let matches = (previous || prefixes[i])
                            && *files[i]
                                .get_or_insert_with(|| listed_file(ctx, &root, &protected, word));
                        previous = std::mem::replace(&mut prefixes[i + 1], matches);
                    }
                }
                ListedWord::Cargo => return false,
            }
        }
        prefixes[runner.words.len()]
    }
}

fn cargo_program_word(word: &str) -> bool {
    std::path::Path::new(word)
        .file_name()
        .and_then(std::ffi::OsStr::to_str)
        .is_some_and(shell::cargo_program_name)
}

fn listed_file(
    ctx: &StepContext,
    root: &std::path::Path,
    protected: &[String],
    word: &str,
) -> bool {
    let metadata_dir = |part: &str| crate::broad::is_git_dir(part);
    if word.starts_with(['-', '@', '+', '/', '\\'])
        || shell::has_drive(word)
        || word
            .split(['/', '\\'])
            .any(|part| part == ".." || metadata_dir(part))
    {
        return false;
    }
    let Ok(path) = root.join(word).canonicalize() else {
        return false;
    };
    let Ok(relative) = path.strip_prefix(root) else {
        return false;
    };
    if relative
        .iter()
        .any(|part| metadata_dir(&part.to_string_lossy()))
        || !path.is_file()
    {
        return false;
    }
    let Ok(mut paths) = resolve(&ctx.root, None, word) else {
        return false;
    };
    // Check the real spelling too, even on hosts where resolve is text-only.
    paths.written.push(
        relative
            .to_string_lossy()
            .replace(std::path::MAIN_SEPARATOR, "/"),
    );
    !protected_paths(ctx, &paths)
        .iter()
        .any(|path| glob::any_match(protected, path))
        && !paths.text.iter().chain(&paths.written).any(|path| {
            glob::any_match(&ctx.may_write, path) || glob::any_match(&ctx.harness_owned, path)
        })
}

/// Whether the step may write only answer files in the `.adlc/` folder, or nothing.
fn answer_only(ctx: &StepContext) -> bool {
    ctx.may_write
        .iter()
        .all(|pattern| pattern.starts_with(".adlc/"))
}

/// The runner checks for a command the agent chose. In a step that may write
/// only answer files, a Cargo command must be a form that writes only its
/// build output. A command from the repository's test config skips this check.
fn check_step_runners<'a>(
    ctx: &StepContext,
    runners: impl IntoIterator<Item = &'a shell::Runner>,
) -> Option<Decision> {
    let runners = runners.into_iter().collect::<Vec<_>>();
    if answer_only(ctx)
        && let Some(runner) = runners.iter().find(|runner| runner.cargo_may_edit)
    {
        let command = runner.words[runner.program_word..].join(" ");
        return Some(deny(
            format!(
                "`{command}` is not a known read-only Cargo form, and step `{}` may write only {}.",
                ctx.step,
                list_or_none(&ctx.may_write)
            ),
            "Use a read-only form, such as `cargo fmt --check`, `cargo clippy` without `--fix`, or `cargo test`. Write the answer file with write, edit or apply_patch.".into(),
        ));
    }
    check_runners(ctx, runners)
}

fn check_runners<'a>(
    ctx: &StepContext,
    runners: impl IntoIterator<Item = &'a shell::Runner>,
) -> Option<Decision> {
    let mut disk_work = crate::broad::MAX_DISK_WORK;
    for runner in runners {
        for folder in &runner.folders {
            let risk = if runner.ansi_escape {
                Some("contains an ANSI-C quoted word with a path-character escape".into())
            } else {
                crate::broad::runner_risk_with_budget(
                    runner,
                    folder.as_deref(),
                    &ctx.root,
                    &mut disk_work,
                )
            };
            if let Some(risk) = risk {
                let next = if runner.ansi_escape {
                    "Write the path out without `$'…'` escapes."
                } else {
                    "Keep the runner's paths and folder out of `.git`, such as `--target-dir target/other`."
                };
                return Some(deny(
                    format!(
                        "`{}` {risk}; step `{}` never writes in `.git`.",
                        runner.program, ctx.step
                    ),
                    next.into(),
                ));
            }
        }
    }
    None
}

fn scoped_commit_step(step: &str) -> bool {
    matches!(
        step,
        "minimal"
            | "plan"
            | "questions"
            | "plan-approval"
            | "premortem"
            | "test-first"
            | "base-proof"
            | "build"
            | "static-checks"
            | "mutation"
            | "review"
            | "second-opinion"
    )
}

/// Denies `git add` / `git commit` calls that would stage or commit a folded run file of
/// `run_folder` (contract §7.2, "Folded run files").
fn folded_commit_denial(
    ctx: &StepContext,
    run_folder: &str,
    tool: &str,
    args: &Value,
) -> Option<Decision> {
    if !matches!(tool.to_ascii_lowercase().as_str(), "bash" | "shell") {
        return None;
    }
    let command = args.get("command").and_then(Value::as_str)?;
    let mut workdir = args
        .get("workdir")
        .and_then(Value::as_str)
        .map(str::to_owned);
    let parts = crate::shell::top_level_parts(command).unwrap_or_else(|| vec![command.to_owned()]);
    let deny_path = |folded_path: String| {
        deny(
            format!(
                "`{folded_path}` is a folded run file; ADLC takes it off the branch at `done`."
            ),
            format!(
                "Leave `{folded_path}` uncommitted in the working tree (run `git reset -- {folded_path}` if it is staged). Commit only your code or test changes, then call done."
            ),
        )
    };
    for part in parts {
        if let Some(dir) = crate::shell::cd_target(&part) {
            workdir = Some(dir);
            continue;
        }
        let mut paths = Vec::new();
        if let Some((scoped, _)) = shell::planning_commit(&part) {
            paths.extend(scoped.into_iter().map(|entry| entry.path));
        } else if let Some(plan) = shell::plain_commit(&part) {
            paths.extend(plan.added);
            if let Some(commit) = plan.commit {
                if commit.paths.is_empty() {
                    if let Ok(staged) = crate::staged::paths(&ctx.root, commit.all) {
                        paths.extend(staged);
                    }
                } else {
                    paths.extend(commit.paths);
                }
            }
        } else if shell::git_add_all(&part) {
            if let Some(folded_path) = folded_run_file_in_path(&ctx.root, run_folder, "") {
                return Some(deny_path(folded_path));
            }
            continue;
        } else {
            continue;
        }
        for raw in paths {
            let Ok(resolved) = resolve(&ctx.root, workdir.as_deref(), &raw) else {
                continue;
            };
            for candidate in resolved.written.iter().chain(&resolved.text) {
                if let Some(folded_path) = folded_run_file_in_path(&ctx.root, run_folder, candidate)
                {
                    return Some(deny_path(folded_path));
                }
            }
        }
    }
    None
}

/// Returns the repository-relative path of a folded run file when `path` names one directly,
/// or when `path` is a folder covering the run folder and a folded run file exists on disk there.
fn folded_run_file_in_path(root: &str, run_folder: &str, path: &str) -> Option<String> {
    // adlc-lint-ignore run-data-reference -- The commit guard checks folded step files in the open run folder.
    let prefix = format!(".adlc/changes/{run_folder}");
    let with_slash = format!("{prefix}/");
    if let Some(name) = path.strip_prefix(&with_slash) {
        return (!name.contains('/') && adlc_base::run_data::folds(name)).then(|| path.to_owned());
    }
    let covers_folder = path.is_empty()
        || path == "."
        || path == prefix
        || prefix
            .strip_prefix(path)
            .is_some_and(|rest| rest.starts_with('/'));
    if !covers_folder {
        return None;
    }
    let mut names: Vec<String> = std::fs::read_dir(std::path::Path::new(root).join(&prefix))
        .ok()?
        .filter_map(|entry| entry.ok())
        .filter_map(|entry| entry.file_name().into_string().ok())
        .filter(|name| adlc_base::run_data::folds(name))
        .collect();
    names.sort();
    names
        .into_iter()
        .next()
        .map(|name| format!("{with_slash}{name}"))
}

fn decide_scoped_commit(
    ctx: &StepContext,
    args: &Value,
    paths: &[shell::ScopedCommitPath],
    test_config_repair: TestConfigRepair,
) -> Decision {
    let next = "Run git add -- <paths> or git commit -m \"chore(adlc): commit step files\" -- <paths> from the repository root, alone or joined by `&&`, using only unprotected paths in this step's mayWrite. Name changed files, not a folder that holds a protected file.";
    if !root_workdir(&ctx.root, args) {
        return deny(
            "Scoped commits must run from the repository root.".into(),
            next.into(),
        );
    }
    let names: Vec<String> = paths.iter().map(|path| path.path.clone()).collect();
    let decision = check_commit_paths(ctx, &names, next, test_config_repair);
    if decision != Decision::Allow {
        return decision;
    }
    for path in paths {
        if path.path.contains(['[', ']'])
            && !crate::bracket_commit::is_single_path(&ctx.root, &path.path, path.shell_glob)
        {
            return deny(
                format!("Cannot prove `{}` names only that file for the shell and git.", path.path),
                "Name an existing or tracked file whose bracket path matches no other file. Quote the path to prevent shell expansion.".into(),
            );
        }
    }
    Decision::Allow
}

fn check_commit_paths(
    ctx: &StepContext,
    paths: &[String],
    next: &str,
    test_config_repair: TestConfigRepair,
) -> Decision {
    for path in paths {
        let resolved = match resolve(&ctx.root, None, path) {
            Ok(paths) => paths,
            Err(error) => return resolution_denial(ctx, error),
        };
        if let Some(denial) = protected_resolved_denial(ctx, &resolved, next) {
            return denial;
        }
        match repair_path(ctx, &resolved, test_config_repair) {
            Ok(true) => continue,
            Ok(false) => {}
            Err(denial) => return denial,
        }
        for path in &resolved.written {
            let is_dir = std::fs::symlink_metadata(std::path::Path::new(&ctx.root).join(path))
                .is_ok_and(|metadata| metadata.is_dir());
            if !ctx.may_write.iter().any(|pattern| {
                (!is_dir && glob::matches(pattern, path)) || glob::covers_below(pattern, path)
            }) {
                return deny(
                    format!(
                        "Step `{}` may commit only {}; {} is outside it.",
                        ctx.step,
                        allowed_near(&ctx.may_write, path),
                        place(path)
                    ),
                    next.into(),
                );
            }
        }
    }
    Decision::Allow
}

/// A denial when `path`, or anything below it, is protected or in `.git`.
pub(crate) fn protected_or_git_denial(
    ctx: &StepContext,
    path: &str,
    next: &str,
) -> Option<Decision> {
    match resolve(&ctx.root, None, path) {
        Ok(resolved) => protected_resolved_denial(ctx, &resolved, next),
        Err(error) => Some(resolution_denial(ctx, error)),
    }
}

fn protected_resolved_denial(
    ctx: &StepContext,
    resolved: &crate::resolve::Paths,
    next: &str,
) -> Option<Decision> {
    let protected = protected_spellings(ctx, true);
    protected_paths(ctx, resolved)
        .into_iter()
        .find(|path| {
            crate::broad::is_git_dir(path)
                || protected
                    .iter()
                    .any(|pattern| glob::may_match_below(pattern, path))
        })
        .map(|path| {
            deny(
                format!(
                    "{} is protected or may contain protected paths in step `{}`.",
                    place_first(&path),
                    ctx.step
                ),
                next.into(),
            )
        })
}

fn decide_minimal_commit(ctx: &StepContext, args: &Value, plan: &shell::CommitPlan) -> Decision {
    let next = "Run git add -- <paths> and git commit -m \"<message>\" -- <paths> instead.";
    if !root_workdir(&ctx.root, args) {
        return deny(
            "Minimal commits must run from the repository root.".into(),
            next.into(),
        );
    }
    let mut named = plan.added.clone();
    if let Some(commit) = &plan.commit {
        named.extend(commit.paths.iter().cloned());
    }
    let decision = check_commit_paths(ctx, &named, next, TestConfigRepair::Inactive);
    if decision != Decision::Allow {
        return decision;
    }
    if let Some(commit) = &plan.commit
        && commit.paths.is_empty()
    {
        let mut included = match crate::staged::paths(&ctx.root, commit.all) {
            Ok(paths) => paths,
            Err(reason) => return deny(reason, next.into()),
        };
        included.extend(plan.added.iter().cloned());
        let protected = protected_spellings(ctx, true);
        for path in &included {
            let resolved = match resolve(&ctx.root, None, path) {
                Ok(paths) => paths,
                Err(error) => return resolution_denial(ctx, error),
            };
            for path in protected_paths(ctx, &resolved) {
                if crate::broad::is_git_dir(&path)
                    || protected
                        .iter()
                        .any(|pattern| glob::matches(pattern, &path))
                {
                    return deny(
                        format!("This commit would include protected {} in step `minimal`.", place(&path)),
                        "Name the unprotected paths to commit: git commit -m \"<message>\" -- <paths>. Paths named this way leave other staged files out of the commit.".into(),
                    );
                }
            }
        }
        return check_commit_paths(ctx, &included, next, TestConfigRepair::Inactive);
    }
    Decision::Allow
}

/// The denial of the broad-step scan for a shell command with unknown writes.
fn broad_denial(ctx: &StepContext, why: &str, risk: &str) -> Decision {
    let next = if risk == crate::broad::WRAPPED_TRANSFER_RISK {
        "Run cp or mv on its own line, without a wrapper, so ADLC can check the links it copies."
    } else if risk == crate::broad::ANSI_PATH_RISK {
        "Write the path out without `$'…'` escapes."
    } else {
        "Run the commands separately, or without bash -c."
    };
    deny(
        format!(
            "Cannot find what this shell command writes ({why}). The line also {risk}, and step `{}` never writes in `.git`.",
            ctx.step
        ),
        next.into(),
    )
}

/// A call with unknown writes (contract section 8, "Unknown writes").
///
/// A tool call that is not the shell passes: the guard has already checked the paths that
/// its arguments name. A push passes unless it forces. A broad step allows any other shell
/// line that passes the broad scan. Any step allows a line whose only unknown parts are
/// plain calls to unlisted programs, when its known writes pass their own checks and the
/// line passes the broad scan. `done` checks the step's result from git.
fn decide_unknown(
    ctx: &StepContext,
    tool: &str,
    why: &str,
    args: &Value,
    wrapper_active: bool,
) -> Decision {
    if !matches!(tool.to_ascii_lowercase().as_str(), "bash" | "shell") {
        return unknown_tool_decision(ctx, tool, args);
    }
    let Some(command) = args["command"].as_str() else {
        return Decision::Allow;
    };
    if let Some(named) = core_path_as_name(ctx, command) {
        let mut args = args.clone();
        args["command"] = Value::String(named);
        return decide(ctx, tool, &args);
    }
    // A line with an expansion that holds `push` may push too, when the reader cannot read it.
    let may_push = shell::pushes(command)
        || (command.contains("push")
            && command.contains(['$', '`'])
            && shell::read(command, args["workdir"].as_str()).is_err());
    if may_push {
        if shell::force_push(command) {
            return deny(
                format!("`git push` may not force a push in step `{}`.", ctx.step),
                RUN_PUSH_NEXT.into(),
            );
        }
        return Decision::Allow;
    }
    // While a Cargo test wrapper is active, Cargo runs only through it.
    if wrapper_active && shell::names_cargo_anywhere(command) {
        return deny(
            "Direct Cargo commands are blocked while the test wrapper is active.".into(),
            "Run configured Cargo tests through the exact listed wrapper command. Use the step's configured checks for other Cargo work.".into(),
        );
    }
    if !is_narrow(&ctx.may_write) {
        // The writes that the reader can see still pass their own checks, such as a
        // redirect into a protected file or into `.git`.
        if let Some(line) = shell::known_writes(command, args["workdir"].as_str(), &ctx.root) {
            let targets = line
                .commands
                .iter()
                .flat_map(|cmd| &cmd.targets)
                .cloned()
                .collect();
            if let Some(denial) = check_line_writes(ctx, None, targets, TestConfigRepair::Inactive)
            {
                return denial;
            }
        } else if root_workdir(&ctx.root, args) {
            // The reader cannot read the line, but a literal redirect target is still a write.
            for raw in written_words(command) {
                if raw.contains(['$', '`', '*', '?', '[', '{', '~']) {
                    continue;
                }
                let target = Target { raw, cwd: None };
                if let Some(denial) =
                    check_write_target(ctx, &target, false, TestConfigRepair::Inactive, false)
                {
                    return denial;
                }
            }
        }
        return match crate::broad::risk(command, args["workdir"].as_str(), &ctx.root) {
            Some(risk) => broad_denial(ctx, why, &risk),
            None => Decision::Allow,
        };
    }
    // A first program given by its path outside the worktree is read by its name.
    let named = shell::program_path_as_name(command);
    if let Some(command) = named.as_deref().or(Some(command))
        && let Some(line) = shell::plain_unlisted_line(command, args["workdir"].as_str(), &ctx.root)
    {
        if let Some(denial) = check_step_runners(
            ctx,
            line.commands.iter().filter_map(|cmd| cmd.runner.as_ref()),
        ) {
            return denial;
        }
        let targets = line
            .commands
            .iter()
            .flat_map(|cmd| &cmd.targets)
            .cloned()
            .collect();
        if let Some(denial) =
            check_line_writes(ctx, Some(&line), targets, TestConfigRepair::Inactive)
        {
            return denial;
        }
        return match crate::broad::risk(command, args["workdir"].as_str(), &ctx.root) {
            Some(risk) => broad_denial(ctx, why, &risk),
            None => Decision::Allow,
        };
    }
    let limit = format!("may write only {}", list_or_none(&ctx.may_write));
    // The guard reads `git fetch` only as one command with plain words (contract section 8,
    // "`git fetch`"). Another line that holds a fetch keeps this denial.
    if why == "git fetch" {
        return deny(
            format!(
                "Cannot read this `git fetch`: it is not one command with plain words, and step `{}` {limit}.",
                ctx.step
            ),
            GIT_FETCH_NEXT.into(),
        );
    }
    if scoped_commit_attempt(ctx, tool, args) {
        return deny(
            format!(
                "Cannot find what this shell command writes ({why}), and step `{}` {limit}.",
                ctx.step
            ),
            SCOPED_COMMIT_NEXT.into(),
        );
    }
    // The guard does not read inline interpreter code for its writes (contract section 8,
    // "Inline interpreter writes"). The file tools can change a path that the step may write.
    if let Some(name) = shell::inline_interpreter(command) {
        let mut next = "Use write, edit or apply_patch for that path instead of inline code. These tools change a file that the step may write.".to_string();
        if name.starts_with("python") {
            next.push_str(INLINE_PYTHON_NEXT);
        }
        return deny(
            format!(
                "Cannot find what this shell command writes: ADLC does not read inline `{name}` code for the files it writes, and step `{}` {limit}.",
                ctx.step
            ),
            next,
        );
    }
    let next = writable_path_named(ctx, command)
        .map(|path| {
            format!(
                "To change `{path}`, use {}, or a plain command that names its targets, such as `cmd > file`.",
                file_tools(&ctx.harness)
            )
        })
        .or_else(|| scratchpad_output_next(ctx, command));
    deny(
        format!(
            "Cannot find what this shell command writes ({why}), and step `{}` {limit}.",
            ctx.step
        ),
        next.unwrap_or_else(|| {
            "Use write, edit or apply_patch, or a plain command that names its targets, such as `cmd > file`."
                .into()
        }),
    )
}

/// The line with its first word read as `adlc-next`, when that word is a literal path outside
/// the worktree to a program named `adlc-next`. ADLC prints its own commands with its
/// absolute path, such as the `apply` commands of `settings`, and single-quotes a path that needs
/// it. The agent-verb and signing rules then decide the line as they decide the bare name
/// (contract section 8, "Unlisted programs"). A program inside the worktree may be one that the
/// agent built, so it keeps the rule for unknown commands.
fn core_path_as_name(ctx: &StepContext, command: &str) -> Option<String> {
    let line = command.trim_start();
    let (word, rest) = match line.strip_prefix('\'') {
        Some(quoted) => {
            let end = quoted.find('\'')?;
            (&quoted[..end], &quoted[end + 1..])
        }
        None => {
            let end = line.find(char::is_whitespace).unwrap_or(line.len());
            let (word, rest) = line.split_at(end);
            let plain = word
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b"/._-+~".contains(&b));
            (plain.then_some(word)?, rest)
        }
    };
    if !rest.is_empty() && !rest.starts_with(char::is_whitespace) {
        return None;
    }
    let rooted = word.starts_with('/') || word.starts_with("~/") || shell::has_drive(word);
    let name = word.rsplit(['/', '\\']).next()?;
    let outside = matches!(
        resolve(&ctx.root, None, word),
        Err(ResolveError::Path(
            PathError::OutsideRoot { .. } | PathError::Home { .. }
        ))
    );
    (rooted && outside && (name == "adlc-next" || name.eq_ignore_ascii_case("adlc-next.exe")))
        .then(|| format!("adlc-next{rest}"))
}

/// The decision for a tool call that is not the shell and whose writes the guard cannot
/// read. It passes, unless a command in its arguments names a `.git` folder. OpenCode Code
/// Mode `execute` and the `openchamber` tool always pass (contract section 8, "Tools the
/// guard cannot read").
fn unknown_tool_decision(ctx: &StepContext, tool: &str, args: &Value) -> Decision {
    if ctx.harness == "opencode"
        && (tool.eq_ignore_ascii_case("execute") || tool.eq_ignore_ascii_case("openchamber"))
    {
        return Decision::Allow;
    }
    let Ok(commands) = crate::tools::command_texts(args) else {
        return Decision::Allow;
    };
    // The command may be PowerShell, cmd or code, so the check also reads it without their
    // escapes, and with the common escapes of a `.` decoded.
    let spellings = |command: &str| {
        let unescaped: String = command
            .chars()
            .filter(|c| !matches!(c, '`' | '^'))
            .collect();
        let mut decoded = unescaped.to_ascii_lowercase();
        for escape in ["\\x2e", "\\u002e", "\\056", "%2e"] {
            decoded = decoded.replace(escape, ".");
        }
        [command.to_string(), unescaped, decoded]
    };
    let named = commands
        .iter()
        .flat_map(|command| spellings(command))
        .find_map(|text| {
            text.split(|c: char| c.is_whitespace() || "'\"=,;(){}<>|&+".contains(c))
                .find(|word| crate::broad::names_git_folder(word))
                .map(str::to_owned)
        });
    match named {
        Some(word) => deny(
            format!(
                "The command of this `{tool}` call names a `.git` folder in `{word}`, and step `{}` never writes in `.git`.",
                ctx.step
            ),
            "Leave `.git` folders as they are. Use git commands in the shell for the repository's history.".into(),
        ),
        None => Decision::Allow,
    }
}

/// The next action for a refused shell line that saves its output in the harness's
/// scratchpad, or `None`. The guard cannot see what the line's program writes, so the
/// redirect does not make the line pass. The action names where the output may be
/// saved instead: a file tool write in the scratchpad (contract section 8, "Agent
/// notes"). It changes only the text of the denial.
fn scratchpad_output_next(ctx: &StepContext, command: &str) -> Option<String> {
    let raw = ctx.scratchpad.as_deref()?;
    let path = written_words(command).into_iter().rev().find(|word| {
        std::path::Path::new(word).is_absolute()
            && !word.contains(['$', '`', '\\', '*', '?', '[', '{', '}', '='])
            && !word.chars().any(char::is_control)
            && scratchpad_write(
                ctx,
                &Target {
                    raw: word.clone(),
                    cwd: None,
                },
                false,
            )
    })?;
    Some(format!(
        "Saving output to `{path}` does not make this line pass, because the guard cannot see what its program writes. To save run output, run the command without saving it, then put the output in a new file in your scratchpad folder {raw} with {}.",
        file_tools(&ctx.harness)
    ))
}

/// The tools of `harness` that change a file.
fn file_tools(harness: &str) -> &'static str {
    if harness == "claude-code" {
        "Write or Edit"
    } else {
        "write, edit or apply_patch"
    }
}

/// The last literal word of a refused shell `command` that names a file the line writes
/// and the step may write: inside `mayWrite`, not protected and not under `.git`. A written
/// word is a write redirect target or an operand of a file writer, such as `mv` or
/// `sed`. The denial names the file tools for it (contract section 8, "File tools for a
/// refused shell write"). The words are read loosely: the guard has already refused
/// the line, and the path only fills the next action.
fn writable_path_named(ctx: &StepContext, command: &str) -> Option<String> {
    let protected = protected_spellings(ctx, true);
    let mut found = None;
    for word in written_words(command) {
        if word.starts_with('-')
            || word.contains(['$', '`', '\\', '*', '?', '[', '{', '}', '='])
            || word.chars().any(char::is_control)
        {
            continue;
        }
        let Ok(path) = crate::normalise::normalise(&ctx.root, None, &word) else {
            continue;
        };
        if path.is_empty()
            || path == "."
            || !glob::any_match(&ctx.may_write, &path)
            || glob::any_match(&protected, &path)
            || protected
                .iter()
                .any(|pattern| holds_protected(&ctx.root, pattern, &path))
        {
            continue;
        }
        found = Some(path);
    }
    found
}

/// Programs whose operands the next action of a refused shell write may name.
const FILE_WRITERS: &[&str] = &[
    "mv", "cp", "sed", "perl", "tee", "touch", "truncate", "install",
];

/// The words of a shell line that it may write: the target of a `>` redirect, and the
/// operands of a [`FILE_WRITERS`] program. Quotes are removed, and the line is split at
/// blanks and operators.
fn written_words(command: &str) -> Vec<String> {
    let mut written = Vec::new();
    let mut word = String::new();
    let mut quote = None;
    // The program of the current command, and whether the last operator was `>`.
    let mut program: Option<String> = None;
    let mut redirect = false;
    let mut end_word = |word: &mut String, program: &mut Option<String>, redirect: &mut bool| {
        if word.is_empty() {
            return;
        }
        let text = std::mem::take(word);
        if *redirect {
            *redirect = false;
            written.push(text);
        } else if let Some(name) = program.as_deref() {
            if FILE_WRITERS.contains(&name) {
                written.push(text);
            }
        } else {
            *program = Some(text);
        }
    };
    for c in command.chars() {
        match quote {
            Some(q) if c == q => quote = None,
            Some(_) => word.push(c),
            None if c == '\'' || c == '"' => quote = Some(c),
            None if c.is_whitespace() || ";&|<>()".contains(c) => {
                end_word(&mut word, &mut program, &mut redirect);
                match c {
                    '>' => redirect = true,
                    ';' | '&' | '|' | '(' | ')' | '\n' => {
                        program = None;
                        redirect = false;
                    }
                    '<' => redirect = false,
                    _ => {}
                }
            }
            None => word.push(c),
        }
    }
    end_word(&mut word, &mut program, &mut redirect);
    written
}

/// `a, b`, or `nothing` for an empty list.
fn list_or_none(patterns: &[String]) -> String {
    if patterns.is_empty() {
        "nothing".to_string()
    } else if patterns.len() > LISTED_WRITES {
        "the paths in the step packet's write lists".to_string()
    } else {
        patterns.join(", ")
    }
}

/// The most `mayWrite` entries that a refusal lists in full. A longer list, such as the
/// `test-first` list of files with inline test modules, would bury the reason, so a refusal
/// names the closest entry and points to the step packet instead.
pub const LISTED_WRITES: usize = 8;

/// What `mayWrite` allows, as a refusal of `path` says it: the whole list when it is short,
/// or else the closest entry and a pointer to the step packet.
fn allowed_near(patterns: &[String], path: &str) -> String {
    if patterns.len() <= LISTED_WRITES {
        return list_or_none(patterns);
    }
    match closest_entry(patterns, path) {
        Some(near) => format!("the paths in the step packet's write lists, such as {near}"),
        None => list_or_none(patterns),
    }
}

/// The `mayWrite` entry that shares the most leading folders with `path`, as written.
/// Globs win a tie, then shorter entries.
fn closest_entry(patterns: &[String], path: &str) -> Option<String> {
    let shared = |pattern: &str| {
        pattern
            .split('/')
            .zip(path.split('/'))
            .take_while(|(a, b)| a == b && !a.contains('*'))
            .count()
    };
    let best = patterns.iter().max_by(|a, b| {
        shared(a)
            .cmp(&shared(b))
            .then_with(|| a.contains('*').cmp(&b.contains('*')))
            .then_with(|| b.len().cmp(&a.len()))
            .then_with(|| b.cmp(a))
    })?;
    Some(format!("`{best}`"))
}

/// The denial for one written path, or `None` when the path may be written.
fn check_target(ctx: &StepContext, target: &Target) -> Option<Decision> {
    check_target_kind(ctx, target, false)
}

fn protected_spellings(ctx: &StepContext, include_git: bool) -> Vec<String> {
    let mut patterns = ctx.protected.clone();
    if include_git {
        patterns.extend([".git".into(), ".git/**".into()]);
    }
    for pattern in &ctx.protected {
        if let Ok(Some(folded)) = fold_windows_names(pattern) {
            patterns.push(folded);
        }
    }
    if case_folding_root(&ctx.root) {
        let lower: Vec<_> = patterns.iter().map(|p| p.to_ascii_lowercase()).collect();
        patterns.extend(lower);
    }
    patterns
}

fn windows_root(root: &str) -> bool {
    root.starts_with("\\\\") || crate::shell::has_drive(root)
}

fn case_folding_root(root: &str) -> bool {
    windows_root(root) || case_insensitive_disk(root)
}

fn case_insensitive_disk(root: &str) -> bool {
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        let root = std::path::Path::new(root);
        if let (Ok(lower), Ok(upper)) = (
            std::fs::metadata(root.join(".git")),
            std::fs::metadata(root.join(".GIT")),
        ) {
            return lower.dev() == upper.dev() && lower.ino() == upper.ino();
        }
    }
    #[cfg(not(unix))]
    let _ = root;
    false
}

#[cfg(test)]
mod case_tests {
    #[test]
    fn case_folding_off_for_synthetic_roots() {
        assert!(!super::case_folding_root("/synthetic-missing-repo/root"));
    }
}

/// Windows and case-insensitive disk roots also try lower case; mayWrite stays as written.
fn protected_paths(ctx: &StepContext, paths: &crate::resolve::Paths) -> Vec<String> {
    let mut all: Vec<String> = paths.text.iter().chain(&paths.written).cloned().collect();
    if case_folding_root(&ctx.root) {
        let lower: Vec<_> = all.iter().map(|p| p.to_ascii_lowercase()).collect();
        all.extend(lower);
    }
    all
}

/// How a denial names a path: the root itself is "the repository root".
fn place(path: &str) -> String {
    if path.is_empty() {
        "the repository root".into()
    } else {
        format!("`{path}`")
    }
}

/// [`place`] at the start of a sentence.
fn place_first(path: &str) -> String {
    if path.is_empty() {
        "The repository root".into()
    } else {
        place(path)
    }
}

fn protected_denial(ctx: &StepContext, path: &str, reason: String) -> Decision {
    let next = if ctx.may_write.is_empty() {
        format!(
            "Leave {} unchanged; this step writes no files; do its work without writing, then call done; call next to reread the step.",
            place(path)
        )
    } else {
        format!(
            "Leave {} unchanged and change files inside {}, then call done.",
            place(path),
            allowed_near(&ctx.may_write, path)
        )
    };
    deny(reason, next)
}

/// The words of a denial for a written folder that holds a protected path, after the folder.
/// A guard that acts only on a write in its own folder reads them to tell such a denial apart.
pub const HOLDS_PROTECTED: &str = "holds protected";

/// The denial for a written folder that holds a protected path. Such a folder is
/// protected too: a write to it, such as `chmod -R`, can change what it holds.
/// With `lexical`, only the path as written counts, not a link's target.
fn check_held_protected(ctx: &StepContext, target: &Target, lexical: bool) -> Option<Decision> {
    let mut paths = match resolve(&ctx.root, target.cwd.as_deref(), &target.raw) {
        Ok(paths) => paths,
        // The scratchpad is outside the repository, so it holds no protected file.
        Err(ResolveError::Path(PathError::OutsideRoot { .. }))
            if !lexical && scratchpad_write(ctx, target, false) =>
        {
            return None;
        }
        Err(error) if outside_write(ctx, target, &error) => {
            return switched_copy_denial(ctx, target);
        }
        Err(error) => return Some(resolution_denial(ctx, error)),
    };
    if lexical && paths.text.is_some() {
        paths.written.clear();
    }
    let protected = protected_spellings(ctx, true);
    for path in &protected_paths(ctx, &paths) {
        if let Some(pattern) = protected
            .iter()
            .find(|pattern| holds_protected(&ctx.root, pattern, path))
        {
            return Some(protected_denial(
                ctx,
                path,
                format!(
                    "{} {HOLDS_PROTECTED} {}, so it is protected in step `{}` too; protected files stay as they are.",
                    place_first(path),
                    place(pattern),
                    ctx.step
                ),
            ));
        }
    }
    None
}

/// Whether the folder `path` holds a path that the protected `pattern` matches.
/// The literal folders above a pattern always count, the root included. A
/// glob counts below any folder on disk where it could match.
fn holds_protected(root: &str, pattern: &str, path: &str) -> bool {
    if pattern.is_empty() {
        return false;
    }
    if path.is_empty() {
        return true;
    }
    match std::fs::symlink_metadata(std::path::Path::new(root).join(path)) {
        // A file or a link holds nothing. Links get their own checks.
        Ok(metadata) => metadata.is_dir() && glob::may_match_below(pattern, path),
        // A missing path, or a root that is not on disk: the literal folders
        // above the pattern still count.
        Err(_) => pattern
            .strip_prefix(path)
            .is_some_and(|rest| rest.starts_with('/')),
    }
}

/// Whether `target` is a plain write inside the harness's scratchpad folder, or inside the
/// system temp folder outside any checkout and ADLC's own files.
fn scratchpad_write(ctx: &StepContext, target: &Target, directory: bool) -> bool {
    (crate::scratchpad::allows(
        &ctx.root,
        ctx.scratchpad.as_deref(),
        target.cwd.as_deref(),
        &target.raw,
        directory,
    ) || crate::scratchpad::temp_allows(&ctx.root, target.cwd.as_deref(), &target.raw, directory))
        && !crate::switched_copy::denies(&ctx.root, target.cwd.as_deref(), &target.raw)
}

/// The denial of a write outside the worktree into the switched copy of this checkout's
/// mutation runs (contract section 8, "Writes outside the worktree"). `None` for any other
/// write outside the worktree, which passes.
fn switched_copy_denial(ctx: &StepContext, target: &Target) -> Option<Decision> {
    crate::switched_copy::denies(&ctx.root, target.cwd.as_deref(), &target.raw).then(|| {
        deny(
            crate::switched_copy::REASON.into(),
            crate::switched_copy::NEXT.into(),
        )
    })
}

/// The check for a link's place and target. It never uses the scratchpad.
fn check_target_kind(ctx: &StepContext, target: &Target, directory: bool) -> Option<Decision> {
    check_write_target(ctx, target, directory, TestConfigRepair::Inactive, false)
}

/// The denial for one written path, or `None` when it may be written. With
/// `scratchpad`, a plain write into the harness's notes folder passes too. A link
/// passes no `scratchpad`, so no link is made in that folder.
fn check_write_target(
    ctx: &StepContext,
    target: &Target,
    directory: bool,
    test_config_repair: TestConfigRepair,
    scratchpad: bool,
) -> Option<Decision> {
    check_write_target_of(
        ctx,
        target,
        directory,
        test_config_repair,
        scratchpad,
        false,
    )
}

/// [`check_write_target`]. With `ignored_output`, the path is build output that git ignores
/// and does not track, so the step's write list does not apply. The protected, git folder and
/// Cargo config checks still do.
fn check_write_target_of(
    ctx: &StepContext,
    target: &Target,
    directory: bool,
    test_config_repair: TestConfigRepair,
    scratchpad: bool,
    ignored_output: bool,
) -> Option<Decision> {
    let paths = match resolve(&ctx.root, target.cwd.as_deref(), &target.raw) {
        Ok(paths) => paths,
        Err(ResolveError::Path(PathError::OutsideRoot { .. }))
            if scratchpad && scratchpad_write(ctx, target, directory) =>
        {
            return None;
        }
        Err(error) if outside_write(ctx, target, &error) => {
            return switched_copy_denial(ctx, target);
        }
        Err(error) => return Some(resolution_denial(ctx, error)),
    };
    let protected = protected_spellings(ctx, false);
    let with_git = protected_spellings(ctx, true);
    for path in &protected_paths(ctx, &paths) {
        if glob::any_match(&protected, path) {
            return Some(protected_denial(
                ctx,
                path,
                format!(
                    "{} is protected in step `{}`; protected files stay as they are.",
                    place_first(path),
                    ctx.step
                ),
            ));
        }
        if glob::any_match(&with_git, path) || crate::broad::is_git_dir(path) {
            return Some(git_dir_denial(ctx, path));
        }
    }
    match repair_path(ctx, &paths, test_config_repair) {
        Ok(true) => return None,
        Ok(false) => {}
        Err(denial) => return Some(denial),
    }
    if ignored_output {
        return None;
    }
    for path in &paths.written {
        let allowed = |patterns: &[String]| {
            glob::any_match(patterns, path)
                // `src/**` includes the folder named by a `.` link target,
                // but does not grant ordinary writes to `src` itself.
                || (directory && glob::any_match(patterns, &format!("{path}/")))
        };
        if allowed(&ctx.harness_owned) || allowed(&ctx.may_write) {
            continue;
        }
        return Some(outside_step(ctx, path));
    }
    None
}

/// Whether git reads `root` as the top folder of the worktree that holds `folder`.
fn git_top_is(folder: &std::path::Path, root: &str) -> bool {
    let Ok(output) = std::process::Command::new("git")
        .arg("-C")
        .arg(folder)
        .args(["rev-parse", "--show-toplevel"])
        .output()
    else {
        return false;
    };
    let Ok(top) = String::from_utf8(output.stdout) else {
        return false;
    };
    output.status.success()
        && match (
            std::fs::canonicalize(top.trim_end_matches(['\n', '\r'])),
            std::fs::canonicalize(root),
        ) {
            (Ok(top), Ok(root)) => top == root,
            _ => false,
        }
}

fn writable_repair_path(paths: &crate::resolve::Paths, mode: TestConfigRepair) -> bool {
    mode == TestConfigRepair::Writable
        && paths.text.as_deref() == Some(TEST_CONFIG_PATH)
        && paths.written.iter().all(|path| path == TEST_CONFIG_PATH)
}

/// Whether the commit guard's test-command repair exception covers this path.
pub fn test_config_repair_path(root: &str, path: &str, mode: TestConfigRepair) -> bool {
    mode == TestConfigRepair::Writable
        && resolve(root, None, path).is_ok_and(|paths| writable_repair_path(&paths, mode))
}

fn repair_path(
    ctx: &StepContext,
    paths: &crate::resolve::Paths,
    mode: TestConfigRepair,
) -> Result<bool, Decision> {
    if writable_repair_path(paths, mode) {
        return Ok(true);
    }
    // Resolution catches symbolic links, not hard links. A permitted test
    // path must not authorize writes through an existing hard link to config.
    #[cfg(unix)]
    if mode == TestConfigRepair::Blocked {
        use std::os::unix::fs::MetadataExt;
        let root = std::path::Path::new(&ctx.root);
        if let Ok(config) = std::fs::symlink_metadata(root.join(TEST_CONFIG_PATH))
            && config.is_file()
            && config.nlink() > 1
            && paths.written.iter().any(|path| {
                std::fs::metadata(root.join(path))
                    .is_ok_and(|file| file.dev() == config.dev() && file.ino() == config.ino())
            })
        {
            return Err(deny(
                "This path is hard-linked to .adlc/config.json.".into(),
                "Remove the hard link before editing or committing either file.".into(),
            ));
        }
    }
    #[cfg(not(unix))]
    let _ = ctx;
    Ok(false)
}

/// The next action for a write outside the repository. Agents often reach for a scratch folder
/// such as the system temp folder, so the action names where notes may go instead.
/// The part of the next action for refused inline Python that names the fixed read forms
/// (contract section 8, "Inline interpreter writes").
const INLINE_PYTHON_NEXT: &str = " To read JSON, use `jq` or `python3 -I -m json.tool <file>`; the guard does not read inline Python code.";

/// When the harness names a usable scratchpad, the action names it first.
fn outside_next(ctx: &StepContext) -> String {
    let scratchpad = ctx
        .scratchpad
        .as_deref()
        .filter(|raw| crate::scratchpad::folder(&ctx.root, raw).is_some())
        .map(|raw| {
            format!("For notes, use a new file in your scratchpad folder {raw}. Otherwise, ")
        })
        .unwrap_or_else(|| "For notes, ".into());
    format!(
        "Use a path inside {}. {scratchpad}use a folder that `harnessOwned` in .adlc/config.json lists, or keep them in your reply.",
        ctx.root
    )
}

/// Whether a write that the resolver places outside the repository may happen. The guard
/// allows a write anywhere outside the worktree, but never into a `.git` folder: one of
/// this repository's other checkouts, or of any other repository (contract section 8,
/// "Writes outside the worktree").
fn outside_write(ctx: &StepContext, target: &Target, error: &ResolveError) -> bool {
    let outside = match error {
        ResolveError::Path(PathError::OutsideRoot { .. } | PathError::Home { .. }) => true,
        #[cfg(unix)]
        ResolveError::Disk(_) => true,
        _ => false,
    };
    if !outside {
        return false;
    }
    let path = match target.raw.strip_prefix('~') {
        Some(rest) if rest.is_empty() || rest.starts_with(['/', '\\']) => {
            let Some(home) = home_folder() else {
                return false;
            };
            home.join(rest.trim_start_matches(['/', '\\']))
        }
        Some(_) => return false,
        None => std::path::Path::new(&ctx.root)
            .join(target.cwd.as_deref().unwrap_or(""))
            .join(&target.raw),
    };
    let real = real_path(&path);
    let root = std::fs::canonicalize(&ctx.root).unwrap_or_else(|_| ctx.root.clone().into());
    !names_git_folder(&path) && !names_git_folder(&real) && !real.starts_with(&root)
}

/// Whether a part of `path` is a `.git` folder, in any letter case, with trailing dots or
/// spaces.
fn names_git_folder(path: &std::path::Path) -> bool {
    path.components().any(|part| {
        part.as_os_str().to_str().is_some_and(|name| {
            name.trim_end_matches(['.', ' '])
                .eq_ignore_ascii_case(".git")
        })
    })
}

/// `path` with its deepest existing folder resolved through its links, and the rest
/// appended. `..` parts after that folder go up as written.
fn real_path(path: &std::path::Path) -> std::path::PathBuf {
    let mut parts = Vec::new();
    let mut current = path.to_path_buf();
    let lexical = |path: std::path::PathBuf| {
        let mut out = std::path::PathBuf::new();
        for part in path.components() {
            match part {
                std::path::Component::ParentDir => {
                    out.pop();
                }
                std::path::Component::CurDir => {}
                other => out.push(other),
            }
        }
        out
    };
    loop {
        if let Ok(real) = std::fs::canonicalize(&current) {
            return lexical(parts.iter().rev().fold(real, |path, part| path.join(part)));
        }
        match (
            current.file_name().map(std::ffi::OsStr::to_os_string),
            current.parent(),
        ) {
            (Some(name), Some(parent)) => {
                parts.push(name);
                current = parent.to_path_buf();
            }
            _ => return lexical(path.to_path_buf()),
        }
    }
}

fn resolution_denial(ctx: &StepContext, error: ResolveError) -> Decision {
    match error {
        ResolveError::Path(PathError::OutsideRoot { raw }) => deny(
            format!("`{raw}` is outside the repository {}.", ctx.root),
            outside_next(ctx),
        ),
        ResolveError::Path(PathError::Home { raw }) => deny(
            format!(
                "`{raw}` starts with `~`, which ADLC does not expand, so it is not known to be inside the repository {}.",
                ctx.root
            ),
            outside_next(ctx),
        ),
        ResolveError::Path(error @ PathError::DotsOnly { .. }) => deny(
            format!("{error}."),
            "Name the path without a part made only of dots and spaces.".into(),
        ),
        ResolveError::Path(
            error @ (PathError::ShortName { .. } | PathError::NetworkPath { .. }),
        ) => deny(
            format!(
                "{error}, so it is not known to be inside the repository {}.",
                ctx.root
            ),
            format!(
                "Write the path with its long folder names, as `dir` shows them, inside {}.",
                ctx.root
            ),
        ),
        ResolveError::Path(error @ PathError::GitBashDrive { .. }) => deny(
            format!("{error}."),
            format!(
                "Write the path with its drive letter, such as `C:/...`, inside {}.",
                ctx.root
            ),
        ),
        ResolveError::Path(error @ PathError::DriveRelative { .. }) => deny(
            format!("{error}."),
            format!(
                "Use an absolute path inside {}, or a path without a drive prefix.",
                ctx.root
            ),
        ),
        #[cfg(unix)]
        ResolveError::Disk(reason) | ResolveError::NotDirectory(reason) => deny(
            reason,
            format!(
                "Use the file's real path inside {}, or fix the symlink.",
                ctx.root
            ),
        ),
    }
}

#[derive(Clone, Copy)]
enum SubtreeAction {
    Transfer,
    Remove,
    Restore { whole_worktree: bool },
}

impl SubtreeAction {
    fn next(self) -> &'static str {
        match self {
            Self::Transfer => {
                "Copy into a new folder named in full, such as `cp -r src/a tests/unit/a`, or copy single files."
            }
            Self::Remove => {
                "Remove single files, or a folder that holds no protected files, such as `rm -r src/tmp`."
            }
            Self::Restore { .. } => {
                "Check out or restore single paths outside the protected files, such as `git checkout main -- src/a.rs`; switch branches in a step without protected files."
            }
        }
    }
}

fn subtree_protected_pattern(pattern: &str, protected: &[String], action: SubtreeAction) -> bool {
    if matches!(action, SubtreeAction::Transfer) {
        return true;
    }
    if matches!(action, SubtreeAction::Restore { .. })
        && pattern.split('/').any(|part| part == ".git")
    {
        return false;
    }
    // A literal ancestor protects its own entry in plain target checks. Only
    // the actual protected descendants add risks to a subtree check.
    pattern.contains('*')
        || !protected.iter().any(|other| {
            if pattern.is_empty() {
                !other.is_empty()
            } else {
                other
                    .strip_prefix(pattern)
                    .is_some_and(|suffix| suffix.starts_with('/'))
            }
        })
}

fn check_subtree(ctx: &StepContext, target: &Target, action: SubtreeAction) -> Option<Decision> {
    let paths = match resolve(&ctx.root, target.cwd.as_deref(), &target.raw) {
        Ok(paths) => paths,
        // A hypothetical dest/name cannot be written below an existing file.
        // The destination itself and all ordinary targets are still checked.
        #[cfg(unix)]
        Err(ResolveError::NotDirectory(_)) => return None,
        Err(error) if outside_write(ctx, target, &error) => {
            return switched_copy_denial(ctx, target);
        }
        Err(error) => return Some(resolution_denial(ctx, error)),
    };
    // Restores ignore metadata. Keep their declared-protected ancestor rules too:
    // implicit metadata must not make a caller's protected root redundant.
    let protected = protected_spellings(ctx, !matches!(action, SubtreeAction::Restore { .. }));
    for path in &protected_paths(ctx, &paths) {
        if let Some(pattern) = protected.iter().find(|pattern| {
            subtree_protected_pattern(pattern, &protected, action)
                && glob::may_match_below(pattern, path)
        }) {
            let at = place_first(path);
            let protected_place = place(pattern);
            let reason = match action {
                SubtreeAction::Transfer => format!(
                    "{at} may hold protected {protected_place}; a folder copy or move there can overwrite or remove it."
                ),
                SubtreeAction::Remove => format!(
                    "{at} may hold protected {protected_place}; a recursive removal can remove it."
                ),
                SubtreeAction::Restore { .. } => format!(
                    "{at} may hold protected {protected_place}; a checkout or restore can overwrite it."
                ),
            };
            return Some(deny(reason, action.next().into()));
        }
    }
    if let SubtreeAction::Restore { whole_worktree } = action {
        return (whole_worktree && is_narrow(&ctx.may_write)).then(|| deny(
            format!("A checkout or restore of the repository root can write outside step `{}`, which may write only {}.", ctx.step, list_or_none(&ctx.may_write)),
            action.next().into(),
        ));
    }
    for path in &paths.written {
        if !ctx
            .may_write
            .iter()
            .chain(&ctx.harness_owned)
            .any(|pattern| glob::covers_below(pattern, path))
        {
            if matches!(action, SubtreeAction::Remove) {
                return Some(deny(
                    format!(
                        "A recursive removal of {} can remove paths outside step `{}`, which may write only {}.",
                        place(path),
                        ctx.step,
                        allowed_near(&ctx.may_write, path)
                    ),
                    action.next().into(),
                ));
            }
            return Some(outside_step(ctx, path));
        }
    }
    None
}

/// The note in a `test-first` denial for a write outside the test globs: a file that a test
/// needs, such as new data or a schema, lands at `build`.
pub const TEST_FIRST_DATA_NEXT: &str = "A data file outside the test globs, such as a vector file, waits for build. So does a schema, a protected file or other code that a test needs. A test that names the missing piece fails at test-first, so write the test now and that file at build.";

/// The denial for a write into git's own folder that no protected path covers. Such a path is
/// outside every step's write list, even when a write-list pattern would match it.
fn git_dir_denial(ctx: &StepContext, path: &str) -> Decision {
    let (reason, next) = match outside_step(ctx, path) {
        Decision::Deny { reason, next } => (reason, next),
        // `outside_step` always denies. Should that change, the `.git` folder stays closed.
        Decision::Allow | Decision::AllowWithWarning { .. } => (
            format!("{} is inside the `.git` folder.", place_first(path)),
            format!("Call next to see what step `{}` may write.", ctx.step),
        ),
    };
    deny(
        format!("{reason} No step writes inside the `.git` folder."),
        next,
    )
}

fn outside_step(ctx: &StepContext, path: &str) -> Decision {
    let (reason, next) = if ctx.may_write.is_empty() {
        (
            format!(
                "Step `{}` may write no files; {} is outside it.",
                ctx.step,
                place(path)
            ),
            "This step writes no files; do its work without writing, then call done; call next to reread the step.".to_string(),
        )
    } else {
        let allowed = allowed_near(&ctx.may_write, path);
        (
            format!(
                "Step `{}` may write only {allowed}; {} is outside it.",
                ctx.step,
                place(path)
            ),
            if ctx.step == "test-first" {
                format!(
                    "Write only inside {allowed}, or call next to see the open step. {TEST_FIRST_DATA_NEXT}"
                )
            } else {
                format!("Write only inside {allowed}, or call next to see the open step.")
            },
        )
    };
    deny(reason, next)
}

/// Adjust a tool call so that a guard rooted at `worktree` judges it, or `None` when the call
/// does not write inside `worktree`. Relative paths are read from `caller_root`, as the caller's
/// own guard reads them.
pub fn args_for_worktree(
    harness: &str,
    tool: &str,
    args: &Value,
    caller_root: &std::path::Path,
    worktree: &std::path::Path,
) -> Option<Value> {
    let root = canonical_path(caller_root);
    let wt = canonical_path(worktree);
    let mut replacements: Vec<(String, String)> = Vec::new();
    let mut touches = false;
    let workdir_abs = args.get("workdir").and_then(Value::as_str).and_then(|dir| {
        let abs = absolute_path(&root, None, dir)?;
        let canon = canonical_path(&abs);
        let text = canon.to_str()?.to_string();
        if canon.starts_with(&wt) {
            touches = true;
            replacements.push((dir.to_string(), text));
        }
        Some(canon)
    });
    match crate::tools::classify_at(harness, tool, args, caller_root) {
        Access::Read => return None,
        Access::Write(targets) => {
            for target in targets {
                let Some(abs) = absolute_path(&root, target.cwd.as_deref(), &target.raw) else {
                    continue;
                };
                let canon = canonical_path(&abs);
                if canon.starts_with(&wt) {
                    touches = true;
                    if let Some(text) = canon.to_str()
                        && !target.raw.is_empty()
                    {
                        replacements.push((target.raw.clone(), text.to_string()));
                    }
                }
            }
        }
        Access::Unknown { .. } | Access::Unreadable { .. } => {
            // Only shell commands have path tokens the guard can compare with a worktree.
            // Opaque tools such as Code Mode's `execute` carry code, not file paths.
            if !matches!(tool.to_ascii_lowercase().as_str(), "bash" | "shell") {
                return None;
            }
            let mut tokens = Vec::new();
            path_tokens(args, &mut tokens);
            for token in tokens {
                let base_cwd = workdir_abs.as_deref().and_then(|dir| dir.to_str());
                let Some(abs) = absolute_path(&root, base_cwd, &token) else {
                    continue;
                };
                let canon = canonical_path(&abs);
                if canon.starts_with(&wt) {
                    touches = true;
                    if let Some(text) = canon.to_str() {
                        replacements.push((token, text.to_string()));
                    }
                }
            }
        }
    }
    if !touches {
        return None;
    }
    replacements.sort_by_key(|entry| std::cmp::Reverse(entry.0.len()));
    replacements.dedup_by(|a, b| a.0 == b.0);
    let mut adjusted = args.clone();
    replace_strings(&mut adjusted, &replacements);
    Some(adjusted)
}

fn canonical_path(path: &std::path::Path) -> std::path::PathBuf {
    if let Ok(canon) = path.canonicalize() {
        return canon;
    }
    let abs = std::path::absolute(path).unwrap_or_else(|_| path.to_path_buf());
    let mut missing = Vec::new();
    let mut current = abs.as_path();
    while let Some(parent) = current.parent() {
        if let Some(name) = current.file_name() {
            missing.push(name.to_os_string());
        }
        if let Ok(canon) = parent.canonicalize() {
            let mut result = canon;
            for part in missing.iter().rev() {
                result.push(part);
            }
            return result;
        }
        current = parent;
    }
    clean_path(&abs)
}

fn clean_path(path: &std::path::Path) -> std::path::PathBuf {
    use std::path::Component;
    let mut out = std::path::PathBuf::new();
    for component in path.components() {
        match component {
            Component::CurDir => {}
            Component::ParentDir => {
                out.pop();
            }
            other => out.push(other.as_os_str()),
        }
    }
    out
}

fn absolute_path(
    root: &std::path::Path,
    cwd: Option<&str>,
    raw: &str,
) -> Option<std::path::PathBuf> {
    if raw.is_empty() || raw.starts_with('~') {
        return None;
    }
    let raw_path = std::path::Path::new(raw);
    let joined = if raw_path.is_absolute() {
        raw_path.to_path_buf()
    } else {
        let mut base = match cwd.filter(|cwd| !cwd.is_empty()) {
            Some(cwd) if std::path::Path::new(cwd).is_absolute() => std::path::PathBuf::from(cwd),
            Some(cwd) => root.join(cwd),
            None => root.to_path_buf(),
        };
        base.push(raw_path);
        base
    };
    std::path::absolute(&joined)
        .ok()
        .map(|path| clean_path(&path))
}

fn path_tokens(value: &Value, out: &mut Vec<String>) {
    match value {
        Value::String(text) => {
            let mut force = false;
            for token in text.split_whitespace() {
                let token = token.trim_matches(|c: char| {
                    matches!(
                        c,
                        '\'' | '"'
                            | '`'
                            | '('
                            | ')'
                            | '['
                            | ']'
                            | '{'
                            | '}'
                            | ';'
                            | '|'
                            | '&'
                            | '<'
                            | '>'
                            | ','
                            | ':'
                    )
                });
                if token.is_empty() {
                    continue;
                }
                let code_punctuation = token.chars().any(|c| {
                    matches!(
                        c,
                        '\'' | '"'
                            | '`'
                            | '('
                            | ')'
                            | '['
                            | ']'
                            | '{'
                            | '}'
                            | ';'
                            | '|'
                            | '&'
                            | '<'
                            | '>'
                            | '='
                    )
                });
                let looks_path = !code_punctuation
                    && (force
                        || token.contains('/')
                        || token.contains('\\')
                        || token.starts_with('.')
                        || token.starts_with('~'));
                if looks_path {
                    out.push(token.to_string());
                }
                force = matches!(
                    token.to_ascii_lowercase().as_str(),
                    "cd" | "pushd" | "--directory"
                ) || token.ends_with('=');
            }
        }
        Value::Array(values) => {
            for value in values {
                path_tokens(value, out);
            }
        }
        Value::Object(map) => {
            for (key, value) in map {
                let lower = key.replace('_', "").to_ascii_lowercase();
                if matches!(
                    lower.as_str(),
                    "content" | "contents" | "oldstring" | "newstring"
                ) {
                    continue;
                }
                path_tokens(value, out);
            }
        }
        _ => {}
    }
}

fn replace_strings(value: &mut Value, replacements: &[(String, String)]) {
    match value {
        Value::String(text) => {
            for (raw, abs) in replacements {
                if !raw.is_empty() && raw != abs && text.contains(raw.as_str()) {
                    *text = text.replace(raw.as_str(), abs);
                }
            }
        }
        Value::Array(values) => {
            for value in values {
                replace_strings(value, replacements);
            }
        }
        Value::Object(map) => {
            for (key, value) in map {
                let lower = key.replace('_', "").to_ascii_lowercase();
                if matches!(
                    lower.as_str(),
                    "content" | "contents" | "oldstring" | "newstring"
                ) {
                    continue;
                }
                replace_strings(value, replacements);
            }
        }
        _ => {}
    }
}

/// A run that governs a call only when the call writes inside a worktree. The call's path
/// arguments are rewritten against that worktree, so its step rules are read at that root.
pub struct ScopedStep {
    pub guarded: GuardedStep,
    pub args: Value,
}

/// Finds each distinct open run anywhere in a caller's parent chain.
pub trait RunLookup {
    /// Run ids and their open steps, in decision order, without duplicate ids.
    /// Refuses a loop or an overlong caller chain, even if a run was found earlier.
    fn runs_for_session(&self, session: &str) -> Result<Vec<(String, StepContext)>, Decision>;

    /// Runs that govern only calls that write inside their worktree, with the call's arguments
    /// adjusted to that worktree. Empty for a lookup with no such runs.
    fn scoped_runs_for_call(
        &self,
        _session: &str,
        _tool: &str,
        _args: &Value,
    ) -> Result<Vec<(String, ScopedStep)>, Decision> {
        Ok(Vec::new())
    }

    /// Per-run options for the guard, captured with its step context.
    fn guarded_runs_for_session(
        &self,
        session: &str,
    ) -> Result<Vec<(String, GuardedStep)>, Decision> {
        self.runs_for_session(session).map(|runs| {
            runs.into_iter()
                .map(|(run, context)| {
                    (
                        run,
                        GuardedStep {
                            context,
                            test_config_repair: TestConfigRepair::Inactive,
                            restore: None,
                            broad_test: None,
                            base_sync_default: None,
                            run_folder: None,
                        },
                    )
                })
                .collect()
        })
    }

    /// Commands that this run's open step may list for shell calls.
    fn listed_commands(&self, _run: &str) -> Vec<Listed> {
        Vec::new()
    }
}

/// Reads a caller's whole chain once. Loops and chains deeper than 32 deny.
pub fn session_chain(
    session: &str,
    mut parent_of: impl FnMut(&str) -> Option<String>,
) -> Result<std::collections::BTreeSet<String>, Decision> {
    let mut chain = std::collections::BTreeSet::new();
    let mut current = session.to_string();
    for _ in 0..=MAX_SESSION_DEPTH {
        if !chain.insert(current.clone()) {
            break;
        }
        match parent_of(&current) {
            Some(parent) => current = parent,
            None => return Ok(chain),
        }
    }
    Err(deny(
        "Cannot find the run of this session: its parent chain loops or exceeds the depth limit.".into(),
        "Call adlc_next from the session that started the run, or ask the owner to run /adlc-next again.".into(),
    ))
}

/// Every distinct run found in the caller's whole chain must allow the call.
/// The first denial wins; with several runs, its reason names the denying run.
pub fn decide_for_session(
    runs: &impl RunLookup,
    session: &str,
    tool: &str,
    args: &Value,
) -> Decision {
    if let Some(denial) = eval_boundary(tool, args, &[]) {
        return denial;
    }
    let steps = match runs.guarded_runs_for_session(session) {
        Ok(steps) => steps,
        Err(denial) => return denial,
    };
    let scoped = match runs.scoped_runs_for_call(session, tool, args) {
        Ok(scoped) => scoped,
        Err(denial) => return denial,
    };
    if let Some(denial) = foreign_session_denial(session, tool, args) {
        return denial;
    }
    let multiple = steps.len() + scoped.len() > 1;
    let shell = matches!(tool.to_ascii_lowercase().as_str(), "bash" | "shell");
    let mut warning: Option<String> = None;
    for (
        run,
        GuardedStep {
            context,
            test_config_repair,
            restore,
            broad_test,
            base_sync_default,
            run_folder,
        },
        call_args,
    ) in steps
        .into_iter()
        .map(|(run, step)| (run, step, args.clone()))
        .chain(scoped.into_iter().map(|(run, step)| {
            let ScopedStep { guarded, args } = step;
            let GuardedStep {
                context,
                test_config_repair,
                restore,
                broad_test,
                base_sync_default,
                run_folder,
            } = guarded;
            (
                run,
                GuardedStep {
                    context,
                    test_config_repair,
                    restore,
                    broad_test,
                    base_sync_default,
                    run_folder,
                },
                args,
            )
        }))
    {
        let listed = if shell {
            runs.listed_commands(&run)
        } else {
            Vec::new()
        };
        // The pending review restore is an exact line.
        let decision = crate::restore::check(&context, restore.as_ref(), tool, &call_args)
            .unwrap_or_else(|| {
                decide_guarded_broad(
                    &context,
                    &listed,
                    tool,
                    &call_args,
                    test_config_repair,
                    broad_test.as_ref(),
                    base_sync_default.as_deref(),
                    run_folder.as_deref(),
                )
            });
        match decision {
            Decision::Deny { reason, mut next } => {
                if test_config_repair != TestConfigRepair::Inactive {
                    next.push_str(" For repair, set `test.command` in a regular `.adlc/config.json` and commit it separately.");
                }
                return Decision::Deny {
                    reason: if multiple {
                        format!("Run {run}: {reason}")
                    } else {
                        reason
                    },
                    next,
                };
            }
            Decision::AllowWithWarning { warning: message } => {
                warning = Some(match warning {
                    Some(previous) => format!("{previous} {message}"),
                    None => message,
                });
            }
            Decision::Allow => {}
        }
    }
    match warning {
        Some(warning) => Decision::AllowWithWarning { warning },
        None => Decision::Allow,
    }
}

/// The denial of a shell command that runs an `adlc-next` agent verb with a `--session`
/// value other than the calling session, or that the guard cannot read while it names both
/// `adlc-next` and `--session`. This holds outside every run too, since such a call can name
/// another session.
fn foreign_session_denial(session: &str, tool: &str, args: &Value) -> Option<Decision> {
    if !matches!(tool.to_ascii_lowercase().as_str(), "bash" | "shell") {
        return None;
    }
    let command = args.get("command").and_then(Value::as_str)?;
    match crate::shell::foreign_session(command, session)? {
        crate::shell::ForeignSession::Named(other) => Some(deny(
            format!(
                "This shell command runs `adlc-next` as session `{other}`, not as the calling session `{session}`. A shell command runs an agent verb only as its own session."
            ),
            format!(
                "Run the agent verb without `--session`, or with your own session id `{}`.",
                crate::quote::shell_quote(session)
            ),
        )),
        crate::shell::ForeignSession::Unreadable => Some(deny(
            "Cannot read this shell command that names `adlc-next` and `--session`, so the guard cannot tell which session it runs as.".into(),
            "Run the agent verb as one literal `adlc-next` command, without `--session`.".into(),
        )),
    }
}

const EVAL_VARIABLE_NEXT: &str =
    "Run the command without ADLC_NEXT_EVAL; only the eval harness sets it.";

fn grant_denial() -> Decision {
    deny(
        "A launch grant is set only by the process that starts ADLC.".into(),
        "Run the command without ADLC_NEXT_GRANT; ask the person who starts the harness to set it."
            .into(),
    )
}

fn launch_path_denial() -> Decision {
    deny(
        "ADLC_NEXT_REPOS, ADLC_NEXT_SETTINGS and ADLC_NEXT_GH are set only by the process that starts ADLC.".into(),
        "Run the command without these variables; ask the person who starts the harness to set them.".into(),
    )
}

fn eval_denial(next: &str) -> Decision {
    deny(
        "Eval mode is set only by the process that starts ADLC.".into(),
        next.into(),
    )
}

/// Whether the renderer asks someone to answer.
pub fn rendered_page_asks_for_answer(tool: &str, args: &Value) -> bool {
    crate::tools::is_render_tool(tool)
        && [args, &args["parameters"]].into_iter().any(|flags| {
            flags["awaitAnswer"].as_bool() == Some(true)
                || flags["answerLater"].as_bool() == Some(true)
                || (flags["share"].is_object()
                    && flags["share"]["expectAnswer"].as_bool() != Some(false))
        })
}

/// Denies answer-seeking harness prompts in a governed eval run.
pub fn eval_question_denial(tool: &str, args: &Value) -> Option<Decision> {
    if is_question(tool) {
        Some(deny(
            "Eval runs cannot ask a person through the harness question tool.".into(),
            "Decide for yourself or call done to report what is blocked.".into(),
        ))
    } else if rendered_page_asks_for_answer(tool, args) {
        Some(deny(
            "Eval runs cannot ask a person through a rendered page.".into(),
            "Decide for yourself or call done to report what is blocked.".into(),
        ))
    } else {
        None
    }
}

fn is_question(tool: &str) -> bool {
    tool.eq_ignore_ascii_case("question")
}

/// Global checks apply even without an open run. File contents are not commands.
pub fn eval_boundary(tool: &str, args: &Value, folders: &[std::path::PathBuf]) -> Option<Decision> {
    eval_boundary_at(std::path::Path::new("."), tool, args, folders)
}

pub fn eval_boundary_at(
    root: &std::path::Path,
    tool: &str,
    args: &Value,
    folders: &[std::path::PathBuf],
) -> Option<Decision> {
    // A question's arguments are prompt text, not commands or paths.
    if is_question(tool) {
        return None;
    }
    let commands = if matches!(tool.to_ascii_lowercase().as_str(), "bash" | "shell") {
        vec![args["command"].as_str().unwrap_or("").to_string()]
    } else if crate::tools::check_command_arguments(tool) {
        match crate::tools::command_texts(args) {
            Ok(commands) => commands,
            Err(why) => {
                return Some(deny(
                    format!("Cannot read this tool call's command text: {why}."),
                    "Send a smaller, shallower call so the reserved-command guard can read it."
                        .into(),
                ));
            }
        }
    } else {
        vec![]
    };
    if commands.iter().any(|s| shell::names_eval_variable(s)) {
        return Some(eval_denial(EVAL_VARIABLE_NEXT));
    }
    if commands.iter().any(|s| shell::names_grant_variable(s)) {
        return Some(grant_denial());
    }
    if commands
        .iter()
        .any(|s| shell::names_launch_path_variable(s))
    {
        return Some(launch_path_denial());
    }
    if folders.is_empty() {
        return None;
    }
    // Join each operand with every folder that the call may run from: the
    // `workdir` and each literal `cd`, `pushd` or folder-option target.
    // A folder that the scan cannot name fails closed (see `names`).
    let workdir = args["workdir"].as_str().or(args["cwd"].as_str());
    let start = crate::eval_folders::start_folder(root, workdir);
    let scan = crate::eval_folders::folders(
        start.clone().unwrap_or_else(|| root.to_path_buf()),
        &commands,
    );
    let unknown = start.is_none() || scan.unknown;
    let file_content = matches!(
        tool.to_ascii_lowercase().as_str(),
        "write" | "edit" | "multiedit"
    );
    // Compare the shell parser's quote-removed words too, so that quotes and
    // escapes around whole path segments do not hide a folder.
    let (simple, overflow) = crate::eval_folders::simple_commands(&commands);
    let quote_removed = Value::Array(
        simple
            .iter()
            .flatten()
            .map(|(word, _)| Value::String(word.clone()))
            .collect(),
    );
    // A recursive reader, or the grep, glob or list tool, reads every eval
    // folder under its root. A root that the scan cannot name fails closed.
    let mut roots = crate::eval_folders::command_roots(&simple);
    let tool_roots = crate::eval_folders::tool_roots(tool, args);
    roots.unknown |= tool_roots.unknown;
    roots.roots.extend(tool_roots.roots);
    let walks_a_folder = roots.unknown
        || roots.roots.iter().any(|root| {
            (unknown && !std::path::Path::new(root).has_root())
                || scan.folders.iter().any(|cwd| {
                    let root = crate::eval_folders::fold(&cwd.join(root));
                    folders
                        .iter()
                        .any(|folder| crate::eval_folders::holds(&root, folder))
                })
        });
    let reached = overflow
        || walks_a_folder
        || scan.folders.iter().any(|cwd| {
            names(args, cwd, folders, unknown, 0, file_content)
                || names(&quote_removed, cwd, folders, unknown, 0, false)
        });
    reached.then(|| {
        eval_denial("Leave the eval folders unchanged and continue the step without them.")
    })
}

/// Whether a string in `value` names an eval folder when read from `cwd`. With
/// an `unknown` working folder, a relative word that may reach a folder counts.
fn names(
    value: &Value,
    cwd: &std::path::Path,
    folders: &[std::path::PathBuf],
    unknown: bool,
    depth: usize,
    file_content: bool,
) -> bool {
    if depth > 8 {
        return true;
    }
    match value {
        Value::String(s) => {
            if folders.iter().any(|folder| {
                s.replace('\\', "/")
                    .to_lowercase()
                    .contains(&folder.to_string_lossy().replace('\\', "/").to_lowercase())
            }) {
                return true;
            }
            // Resolve visible path operands too: relative paths, .. and existing links.
            std::iter::once(s.as_str())
                .chain(s.split_whitespace())
                .take(1024)
                .any(|word| {
                    let word = word.trim_matches(['\'', '"', ';', ',', '(', ')']);
                    if word.is_empty() {
                        return false;
                    }
                    let path = cwd.join(word);
                    let folded = crate::eval_folders::fold(&path);
                    folders.iter().any(|folder| {
                        crate::eval_folders::inside(&folded, folder)
                            || (unknown
                                && crate::eval_folders::may_reach_from_unknown(word, folder))
                    }) || path
                        .ancestors()
                        .find_map(|p| p.canonicalize().ok())
                        .is_some_and(|path| folders.iter().any(|folder| path.starts_with(folder)))
                })
        }
        Value::Array(values) => values
            .iter()
            .any(|v| names(v, cwd, folders, unknown, depth + 1, file_content)),
        Value::Object(values) => values
            .iter()
            .filter(|(key, _)| {
                !file_content
                    || !matches!(
                        key.replace('_', "").to_ascii_lowercase().as_str(),
                        "content" | "contents" | "oldstring" | "newstring"
                    )
            })
            .any(|(_, v)| names(v, cwd, folders, unknown, depth + 1, file_content)),
        _ => false,
    }
}

#[cfg(test)]
mod git_dir_tests {
    use super::*;

    #[test]
    fn the_git_folder_denial_always_denies() {
        for may_write in [vec![], vec!["**".to_string()], vec![".git/**".to_string()]] {
            let ctx = StepContext {
                harness: "opencode".into(),
                root: "/work/repo".into(),
                step: "build".into(),
                may_write,
                protected: vec![],
                harness_owned: vec![],
                scratchpad: None,
            };
            match git_dir_denial(&ctx, "/work/repo/.git/config") {
                Decision::Deny { reason, next } => {
                    assert!(reason.contains("No step writes inside the `.git` folder."));
                    assert!(!next.is_empty());
                }
                Decision::Allow | Decision::AllowWithWarning { .. } => {
                    panic!("the .git folder was opened")
                }
            }
        }
    }
}

#[cfg(test)]
mod windows_home_tests {
    use super::*;

    #[test]
    fn only_windows_adds_the_plain_spelling() {
        let spellings = windows_spellings(r"\\?\C:\Users\x");
        if cfg!(windows) {
            assert_eq!(spellings, [r"\\?\C:\Users\x", r"C:\Users\x"]);
        } else {
            assert_eq!(spellings, [r"\\?\C:\Users\x"]);
        }
        assert_eq!(windows_spellings("/home/x"), ["/home/x"]);
    }

    /// The guard reads the home folder as `\\?\C:\Users\x`. The shell writes it as
    /// `C:/Users/x`. Each home spelling still names the same protected file.
    #[cfg(windows)]
    #[test]
    fn a_verbatim_home_names_the_same_protected_writes() {
        let root = std::path::Path::new(r"C:\adlc-test-missing\repo");
        let home = std::path::Path::new(r"\\?\C:\adlc-test-missing\home");
        let settings = home.join(r".config\adlc\settings.json");
        let hooks = home.join(r".claude\adlc-next");
        let file = |command: &str| {
            protected_file_write_with_home(
                root,
                Some(home),
                &settings,
                "bash",
                &serde_json::json!({ "command": command }),
            )
        };
        let folder = |command: &str| {
            protected_folder_write_with_home(
                root,
                Some(home),
                &hooks,
                "bash",
                &serde_json::json!({ "command": command }),
            )
        };
        for form in ["~/", "$HOME/", "${HOME}/", "\"$HOME\"/"] {
            for command in [
                format!("echo '{{}}' > {form}.config/adlc/settings.json"),
                format!("cp /tmp/x {form}.config/adlc/settings.json"),
                format!("mv /tmp/x {form}.config/adlc/settings.json"),
                format!("rm -rf {form}.config/adlc"),
            ] {
                assert_eq!(file(&command), Some(ProtectedWrite::Named), "{command}");
            }
            let command = format!("echo x > {form}.claude/adlc-next/hook.mjs");
            assert_eq!(folder(&command), Some(ProtectedWrite::Named), "{command}");
            for command in [
                format!("echo x > {form}notes/a.txt"),
                format!("cat {form}.config/adlc/settings.json"),
            ] {
                assert_eq!(file(&command), None, "{command}");
            }
        }
        // The guard's own spelling of the home folder names it too.
        let command = format!("echo x > '{}'", settings.display());
        assert_eq!(file(&command), Some(ProtectedWrite::Named), "{command}");
    }
}

#[cfg(test)]
mod home_variable_tests {
    use super::*;

    /// A leading `$HOME` names the home folder. When that folder is the repository, the path
    /// gets the repository rules: the step's write list decides, and `.git` stays closed.
    #[test]
    fn a_home_path_inside_the_repository_gets_the_repository_rules() {
        let scratch = adlc_conformance::fixture::Scratch::temp("home-in-repo");
        let root = scratch.path.canonicalize().unwrap();
        std::fs::create_dir_all(root.join(".adlc/changes/T-x")).unwrap();
        std::fs::create_dir_all(root.join("src")).unwrap();
        let ctx = StepContext {
            harness: "opencode".into(),
            root: root.to_str().unwrap().into(),
            step: "plan-approval".into(),
            may_write: vec![".adlc/changes/T-x/**".into()],
            protected: vec![],
            harness_owned: vec![],
            scratchpad: None,
        };
        let rows = [
            (
                "a file outside the write list",
                "echo x > \"$HOME/src/a.rs\"",
                false,
            ),
            (
                "a file in the write list",
                "echo x > ${HOME}/.adlc/changes/T-x/notes.md",
                true,
            ),
            (
                "a git hook",
                "echo x > \"$HOME/.git/hooks/pre-commit\"",
                false,
            ),
        ];
        for (name, command, allowed) in rows {
            let decision = decide_at_home(
                &ctx,
                &[],
                "bash",
                &serde_json::json!({ "command": command }),
                TestConfigRepair::Inactive,
                Some(&root),
                None,
                None,
            );
            assert_eq!(decision == Decision::Allow, allowed, "{name}: {decision:?}");
        }
    }
}

#[cfg(test)]
mod folded_commit_tests {
    use super::*;

    #[test]
    fn guard_denies_staging_or_committing_folded_run_files_across_steps() {
        let scratch = adlc_conformance::fixture::Scratch::temp("adlc-paths-folded-commit");
        let root = scratch.path.canonicalize().unwrap();
        // adlc-lint-ignore run-data-reference -- Synthetic run folder for guard unit test.
        let run_dir = root.join(".adlc/changes/t-run1");
        std::fs::create_dir_all(&run_dir).unwrap();
        std::fs::create_dir_all(root.join("src")).unwrap();
        std::fs::write(root.join("src/a.rs"), "pub fn a() {}\n").unwrap();
        std::fs::write(run_dir.join("spec.md"), "# Spec\n").unwrap();
        std::fs::write(run_dir.join("ticket.json"), "{}\n").unwrap();
        std::fs::write(run_dir.join("practices.json"), "{}\n").unwrap();
        std::fs::write(run_dir.join("questions.json"), "[]\n").unwrap();
        std::fs::write(run_dir.join("review-verdicts.json"), "{}\n").unwrap();
        std::fs::write(run_dir.join("premortem-cover.json"), "{}\n").unwrap();
        std::fs::write(run_dir.join("mutation.json"), "{}\n").unwrap();

        let root_str = root.to_string_lossy().into_owned();
        // adlc-lint-ignore run-data-reference -- Synthetic run folder paths for guard unit tests.
        let run_rel = ".adlc/changes/t-run1";
        let path = |file: &str| format!("{run_rel}/{file}");
        let rows = [
            // Narrow steps: writing folded files is allowed, committing them is denied.
            (
                "review verifier writes verdicts",
                "review",
                vec![path("review-verdicts.json")],
                "write",
                serde_json::json!({"filePath": path("review-verdicts.json"), "content": "{}"}),
                true,
            ),
            (
                "review verifier commits verdicts",
                "review",
                vec![path("review-verdicts.json")],
                "bash",
                serde_json::json!({"command": format!("git commit -m Review -- {}", path("review-verdicts.json")), "workdir": root_str}),
                false,
            ),
            (
                "review verifier stages verdicts",
                "review",
                vec![path("review-verdicts.json")],
                "bash",
                serde_json::json!({"command": format!("git add -- {}", path("review-verdicts.json")), "workdir": root_str}),
                false,
            ),
            (
                "plan commits questions.json",
                "plan",
                vec![format!("{run_rel}/**")],
                "bash",
                serde_json::json!({"command": format!("git add -- {} && git commit -m Plan -- {}", path("questions.json"), path("questions.json")), "workdir": root_str}),
                false,
            ),
            (
                "plan commits kept files only",
                "plan",
                vec![format!("{run_rel}/**")],
                "bash",
                serde_json::json!({"command": format!("git add -- {} {} {}", path("spec.md"), path("ticket.json"), path("practices.json")), "workdir": root_str}),
                true,
            ),
            (
                "plan commits whole folder containing questions.json",
                "plan",
                vec![format!("{run_rel}/**")],
                "bash",
                serde_json::json!({"command": format!("git add -- {run_rel}"), "workdir": root_str}),
                false,
            ),
            (
                "mutation commits mutation.json",
                "mutation",
                vec!["tests/**".into(), path("mutation.json")],
                "bash",
                serde_json::json!({"command": format!("git commit -m Notes -- {}", path("mutation.json")), "workdir": root_str}),
                false,
            ),
            // Broad step (`build`): code commit allowed; staging folded file or whole tree with folded file denied.
            (
                "build commits code",
                "build",
                vec!["**".into()],
                "bash",
                serde_json::json!({"command": "git add -- src/a.rs && git commit -m Build -- src/a.rs", "workdir": root_str}),
                true,
            ),
            (
                "build stages premortem-cover.json",
                "build",
                vec!["**".into()],
                "bash",
                serde_json::json!({"command": format!("git add -- {}", path("premortem-cover.json")), "workdir": root_str}),
                false,
            ),
            (
                "build runs git add . with folded files present",
                "build",
                vec!["**".into()],
                "bash",
                serde_json::json!({"command": "git add .", "workdir": root_str}),
                false,
            ),
            (
                "build runs git add -A with folded files present",
                "build",
                vec!["**".into()],
                "bash",
                serde_json::json!({"command": "git add -A", "workdir": root_str}),
                false,
            ),
            (
                "run-record.json removal commit is not treated as folded",
                "build",
                vec!["**".into()],
                "bash",
                serde_json::json!({"command": format!("git commit -m Clean -- {}", path("run-record.json")), "workdir": root_str}),
                true,
            ),
        ];
        for (name, step, may_write, tool, args, allowed) in rows {
            let ctx = StepContext {
                harness: "opencode".into(),
                root: root_str.clone(),
                step: step.into(),
                may_write,
                protected: vec![],
                harness_owned: vec![],
                scratchpad: None,
            };
            let decision = decide_guarded_broad(
                &ctx,
                &[],
                tool,
                &args,
                TestConfigRepair::Inactive,
                None,
                None,
                Some("t-run1"),
            );
            assert_eq!(decision == Decision::Allow, allowed, "{name}: {decision:?}");
        }
    }
}
