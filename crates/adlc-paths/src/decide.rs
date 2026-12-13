//! The `tool-before` decision (contract section 8).
//!
//! After the guard's other checks, a write is checked path by path, in this order:
//!
//! 1. outside the repository: deny;
//! 2. frozen: deny, even when the step may write it;
//! 3. harness-owned: allow, in every step;
//! 4. inside the step's `mayWrite`: allow;
//! 5. anything else: deny.
//!
//! One denied path denies the whole call. A denial always says why and what
//! to do next (contract 7.2).
//!
//! A shell command with unknown writes passes in a broad step unless the broad
//! scan finds a risk. A narrow step, or one with frozen files, denies it. In
//! `test-first`, `build`, `static-checks` and `mutation`, plain calls to unlisted
//! programs get the broad scan instead, after the known writes on the same line
//! pass their checks (contract 8, "Unlisted programs in build steps").

use crate::normalise::{PathError, fold_windows_names};
use crate::resolve::{ResolveError, resolve};
use crate::tools::{Access, Target};
use crate::{glob, shell};
use serde_json::{Value, json};

/// The deepest chain of parent sessions that [`decide_for_session`] follows.
pub const MAX_SESSION_DEPTH: usize = 32;

/// What the core knows about the open step of a run.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StepContext {
    pub harness: String,
    pub root: String,
    pub step: String,
    pub may_write: Vec<String>,
    pub frozen: Vec<String>,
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
    /// Existing tests that `done` refuses to see changed in this step.
    pub existing_tests: crate::existing_tests::ExistingTests,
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
    Deny { reason: String, next: String },
}

impl Decision {
    /// `{"decision":"allow"}` or `{"decision":"deny","reason":…,"next":…}`.
    pub fn to_json(&self) -> Value {
        match self {
            Decision::Allow => json!({"decision": "allow"}),
            Decision::Deny { reason, next } => {
                json!({"decision": "deny", "reason": reason, "next": next})
            }
        }
    }
}

/// The next action for Code Mode code in a step with a narrow write list or frozen files.
const SESSION_CALL_NEXT: &str = "Use read, grep, glob or the file tools for this step's work. For a session call, send it alone as the whole execute code, with data only: no names, spreads or other statements. To name this task: `return await tools.openchamber({action: \"work.name\", parameters: {title: \"Login fix\"}})`. To link a pull request or issue: `return await tools.openchamber({action: \"session.link\", parameters: {link: {url: \"https://…\", title: \"…\", kind: \"change\"}}})`. Read-only session actions such as `session.list` and `return search({namespace: \"openchamber\"})` pass in the same form. Do not pass `branch` or `sessionId`.";

const PLANNING_PACKET_NEXT: &str =
    "Follow the current step packet. If you do not have it, ask the run's holder for it.";

/// The next action of a planning-step denial. It names only tools of `harness`.
fn planning_tools_next(harness: &str) -> String {
    if harness == "claude-code" {
        let mut next = format!(
            "{PLANNING_PACKET_NEXT} When the packet permits, use Read, Glob or Grep to inspect files, and AskUserQuestion to ask the owner."
        );
        for tool in crate::tools::message_tools(harness) {
            next.push_str(&format!(
                " To send a message to a person or another session, use `{tool}`."
            ));
        }
        let reads: Vec<_> = crate::tools::harness_read_tools(harness)
            .map(|tool| format!("`{tool}`"))
            .collect();
        if !reads.is_empty() {
            next.push_str(&format!(
                " To load a deferred tool or read queued notifications, use {}.",
                reads.join(" or ")
            ));
        }
        return next;
    }
    format!(
        "{PLANNING_PACKET_NEXT} When the packet permits, use read, glob or grep to inspect files. To discover the session tool in an allowed turn, send `return search({{\"namespace\":\"openchamber\"}})` as the whole execute code. To look for sessions in an allowed turn, send one literal read-only call such as `return await tools.openchamber({{\"action\": \"session.list\", \"parameters\": {{}}}})`. To name this task, send `return await tools.openchamber({{action: \"work.name\", parameters: {{title: \"Login fix\"}}}})` the same way; `session.link` with only its `link` passes too."
    )
}

/// The reason of a planning-step denial for a tool outside the allowed set.
fn planning_tools_reason(ctx: &StepContext) -> String {
    let mut reason = format!(
        "Step `{}` allows only the read, write, shell and adlc_next tools",
        ctx.step
    );
    let messages: Vec<_> = crate::tools::message_tools(&ctx.harness)
        .map(|tool| format!("`{tool}`"))
        .collect();
    if !messages.is_empty() {
        reason.push_str(&format!(", and the message tool {}", messages.join(", ")));
    }
    let reads: Vec<_> = crate::tools::harness_read_tools(&ctx.harness)
        .map(|tool| format!("`{tool}`"))
        .collect();
    if !reads.is_empty() {
        reason.push_str(&format!(
            ". It also allows the harness read tools {}",
            reads.join(" and ")
        ));
    }
    reason.push('.');
    reason
}

/// When and how the run branch reaches origin while a run is open (contract §9.1, "The run
/// branch at done", and §7.2, "`certificate`"). The agent may push it only in the plain form of
/// section 8, "`git push`".
macro_rules! run_branch_origin {
    () => {
        "The core puts the run branch on origin itself: after each `done` when `publication.pushRunBranch` allows it (by default only in a Claude Code cloud session), and at the certificate step, in one push with the run's evidence, before the pull-request step."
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

/// The next action when an agent tries to push while the run waits for the owner.
pub const OWNER_WAIT_PUSH_NEXT: &str = concat!(
    "Do not push while the run waits for the owner. Pushing waits until a later step: the core pushes the run branch itself when the owner needs it. ",
    run_branch_origin!(),
    " If a hook asks you to push now, reply that the push waits for a later step of this run, and end your turn."
);

/// The next action when an agent tries to push in a step that limits its writes.
pub const RUN_PUSH_NEXT: &str = concat!(
    "To put this branch on origin now, run `git push origin HEAD`, with `-u` or `-q` if you need them, as one command. ",
    "Other push forms are not allowed while the run is open. ",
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
    // A Windows path that the core cannot place (a short name it cannot spell, or a network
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
    decide_guarded(
        ctx,
        listed,
        tool,
        args,
        None,
        TestConfigRepair::Inactive,
        false,
    )
}

pub(crate) fn decide_guarded(
    ctx: &StepContext,
    listed: &[Listed],
    tool: &str,
    args: &Value,
    number: Option<u64>,
    test_config_repair: TestConfigRepair,
    hooks_confirmed: bool,
) -> Decision {
    let decision = decide_line(
        ctx,
        listed,
        tool,
        args,
        number,
        test_config_repair,
        hooks_confirmed,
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
    if crate::shell::signing_denial(command).is_some()
        || crate::shell::core_update_denial(command).is_some()
    {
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
            number,
            test_config_repair,
            hooks_confirmed,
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
            && crate::read_only::proven_and_list(rest, runs_unlisted_programs(&ctx.step))
        {
            let mut rest_args = args.clone();
            rest_args["command"] = Value::String(rest.to_owned());
            rest_args["workdir"] = Value::String(ctx.root.clone());
            if decide_line(
                ctx,
                listed,
                tool,
                &rest_args,
                number,
                test_config_repair,
                hooks_confirmed,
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
        let build_read = runs_unlisted_programs(&ctx.step)
            && (crate::read_only::proven_in_build_without_assignments(part)
                || crate::shell::cargo_fmt_check(part));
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
            number,
            test_config_repair,
            hooks_confirmed,
        ) == Decision::Allow
    });
    if every_part_passes {
        Decision::Allow
    } else {
        decision
    }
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

/// Whether a shell line is exactly `adlc-next doctor`: those two words, separated and
/// surrounded only by spaces, with no flag, assignment, redirect or other command. The
/// doctor flags run repository commands, so they stay refused.
fn owner_wait_doctor(command: &str) -> bool {
    command
        .bytes()
        .all(|byte| byte == b' ' || byte.is_ascii_lowercase() || byte == b'-')
        && command
            .split(' ')
            .filter(|word| !word.is_empty())
            .eq(["adlc-next", "doctor"])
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

fn decide_line(
    ctx: &StepContext,
    listed: &[Listed],
    tool: &str,
    args: &Value,
    number: Option<u64>,
    test_config_repair: TestConfigRepair,
    hooks_confirmed: bool,
) -> Decision {
    let decision = decide_line_by_rules(
        ctx,
        listed,
        tool,
        args,
        number,
        test_config_repair,
        hooks_confirmed,
    );
    // A step that is not broad refuses a variable that changes the code a program
    // loads at start-up. An earlier denial keeps its reason (contract section 8,
    // "Start-up variables in steps that are not broad").
    if decision == Decision::Allow
        && let Some(denial) = start_up_variable_denial(ctx, listed, tool, args)
    {
        return denial;
    }
    // A checkout or restore may not change a Cargo config file in a step that is not
    // broad. An earlier denial keeps its reason (contract section 8, "Cargo config
    // folders in steps that are not broad").
    if decision == Decision::Allow
        && let Some(denial) = cargo_restore_line_denial(ctx, tool, args)
    {
        return denial;
    }
    // A forced or orphan branch moves a ref or leaves the run's branch. Only a step
    // that may write the whole worktree may do that. An earlier denial keeps its reason.
    if decision == Decision::Allow
        && matches!(tool.to_ascii_lowercase().as_str(), "bash" | "shell")
        && !ctx.may_write.iter().any(|pattern| pattern == "**")
        && args
            .get("command")
            .and_then(Value::as_str)
            .is_some_and(crate::shell::moves_or_orphans_branch)
    {
        return deny(
            format!(
                "Step `{}` may not force-create a branch or make an orphan branch.",
                ctx.step
            ),
            "Create a new branch with `git checkout -b <name>`, or stay on the branch of the run."
                .into(),
        );
    }
    decision
}

/// The denial for a shell line that sets a start-up variable in a step that is not
/// broad, or `None`. A command from the repository's test configuration, as the
/// listed commands match it, skips this check.
fn start_up_variable_denial(
    ctx: &StepContext,
    listed: &[Listed],
    tool: &str,
    args: &Value,
) -> Option<Decision> {
    if !matches!(tool.to_ascii_lowercase().as_str(), "bash" | "shell")
        || (!is_narrow(&ctx.may_write) && ctx.frozen.is_empty())
    {
        return None;
    }
    let command = args.get("command").and_then(Value::as_str)?;
    let (name, family) = shell::start_up_setting(command)?;
    let configured = root_workdir(&ctx.root, args)
        && shell::simple_runner(command)
            .is_some_and(|runner| listed.iter().any(|entry| entry.matches(ctx, &runner)));
    if configured {
        return None;
    }
    Some(deny(
        format!(
            "`{name}` is {family}. It can change the code that a program loads without a change to a guarded file, and step `{}` is not broad.",
            ctx.step
        ),
        format!(
            "Run the command without `{name}`. If the tests need it, ask the person to add the command to the repository's test configuration."
        ),
    ))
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
    let broad = !is_narrow(&ctx.may_write) && ctx.frozen.is_empty();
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
    if form.forced && !ctx.may_write.iter().any(|pattern| pattern == "**") {
        return Some(deny(
            format!(
                "Step `{}` may not force-create a branch, and `git worktree add -B` resets one.",
                ctx.step
            ),
            "Create a new branch with `git worktree add -b <name> <folder>`.".into(),
        ));
    }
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
    if matches!(ctx.step.as_str(), "questions" | "plan-approval") && !root_workdir(&ctx.root, args)
    {
        return refuse("this step runs shell commands only at the repository root".into());
    }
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
    let broad = !is_narrow(&ctx.may_write) && ctx.frozen.is_empty();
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
    if matches!(ctx.step.as_str(), "questions" | "plan-approval") && !root_workdir(&ctx.root, args)
    {
        return Some(refuse(
            "this step runs shell commands only at the repository root".into(),
        ));
    }
    if let Err(why) = shell::checked_workdir(&ctx.root, workdir) {
        return Some(refuse(why));
    }
    Some(match shell::fetch_refusal(&ctx.root, &fetch) {
        Ok(()) => Decision::Allow,
        Err(why) => refuse(why),
    })
}

fn decide_line_by_rules(
    ctx: &StepContext,
    listed: &[Listed],
    tool: &str,
    args: &Value,
    number: Option<u64>,
    test_config_repair: TestConfigRepair,
    hooks_confirmed: bool,
) -> Decision {
    if let Some(denial) = eval_boundary(tool, args, &[]) {
        return denial;
    }
    let wrapper_active = listed.iter().any(|entry| entry.requires_wrapper);
    if matches!(tool.to_ascii_lowercase().as_str(), "bash" | "shell")
        && let Some(command) = args.get("command").and_then(Value::as_str)
    {
        if let Some(denial) = crate::shell::signing_denial(command) {
            return signing_denial(denial, &ctx.harness);
        }
        if let Some(denial) = crate::shell::core_update_denial(command) {
            return core_update_denial(denial, &ctx.harness);
        }
    }
    // A page or a message can carry signing text to a person or another session, so
    // every string of its arguments passes the signing scan.
    // A page or a message can carry signing text to a person or another session, so
    // every string of its arguments passes the signing scan. A message is read for
    // signing actions, not for words that only name them (contract section 8,
    // "Message tools").
    let message = crate::tools::is_message_tool(&ctx.harness, tool)
        || crate::tools::has_message_ids(&ctx.harness, tool);
    if (crate::tools::scans_as_page(tool) || message)
        && let Some(denial) = signing_scan(ctx, args, message)
    {
        return denial;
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
    if crate::tools::check_command_arguments(tool) {
        // Planning steps allow one literal OpenChamber session call, and the message
        // and read tools of the harness in use. All still pass the signing scan below.
        let planning_session = if !crate::tools::known_tool(tool)
            && !crate::tools::is_message_tool(&ctx.harness, tool)
            && !crate::tools::is_harness_read_tool(&ctx.harness, tool, args)
            && matches!(ctx.step.as_str(), "questions" | "plan-approval")
        {
            let call = if ctx.harness == "opencode" {
                crate::session_tools::session_call(tool, args)
            } else {
                None
            };
            match call {
                Some(call) => Some(call),
                None => {
                    return deny(
                        planning_tools_reason(ctx),
                        planning_tools_next(&ctx.harness),
                    );
                }
            }
        } else {
            None
        };
        let commands = match crate::tools::command_texts(args) {
            Ok(commands) => commands,
            Err(why) => {
                return deny(
                    format!("Cannot read this tool call's arguments: {why}."),
                    "Send a smaller, shallower call, or write the command out in a shell call."
                        .into(),
                );
            }
        };
        let code_mode = ctx.harness == "opencode" && tool.eq_ignore_ascii_case("execute");
        for command in commands {
            let denial = if code_mode {
                shell::code_mode_signing_denial(&command)
            } else {
                shell::signing_denial(&command)
            };
            if let Some(denial) = denial {
                return signing_denial(denial, &ctx.harness);
            }
        }
        if planning_session == Some(crate::session_tools::SessionCall::Other) {
            return deny(
                format!(
                    "Step `{}` allows only read-only session actions: session.list, session.status, session.messages, projects.list and file.open, and the metadata actions work.name with only a title and session.link or session.unlink with only their link. Starting, messaging or changing sessions is not allowed in this step, because a new session is outside this run's guard.",
                    ctx.step
                ),
                format!(
                    "{PLANNING_PACKET_NEXT} When the packet permits, tell the owner what you found. If they want a session action now, they can do it in OpenChamber themselves. Retry only in a step that permits it."
                ),
            );
        }
    }
    if test_config_repair == TestConfigRepair::Inactive
        && let Some(decision) =
            decide_worktree_add(ctx, tool, args).or_else(|| decide_fetch(ctx, tool, args))
    {
        return decision;
    }
    // Build steps without a narrow scope or frozen files keep the broad rule.
    let needs_scoped_commit = is_narrow(&ctx.may_write)
        || test_config_repair != TestConfigRepair::Inactive
        || !ctx.frozen.is_empty()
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
        if ctx.step == "minimal"
            && let Some(denial) = check_minimal_hooks(ctx, hooks_off, hooks_confirmed)
        {
            return denial;
        }
        return decide_scoped_commit(ctx, args, &paths, test_config_repair);
    }
    if ctx.step == "minimal"
        && matches!(tool.to_ascii_lowercase().as_str(), "bash" | "shell")
        && let Some(plan) = args["command"].as_str().and_then(shell::plain_commit)
        && (!plan.has_hooks_prefix || needs_scoped_commit)
    {
        if needs_scoped_commit
            && let Some(denial) = check_minimal_hooks(ctx, plan.hooks_off, hooks_confirmed)
        {
            return denial;
        }
        return decide_minimal_commit(ctx, args, &plan);
    }
    // While the run waits for the owner, the agent may check its setup with the exact
    // `adlc-next doctor` (contract section 8, "Planning steps").
    if matches!(ctx.step.as_str(), "questions" | "plan-approval")
        && matches!(tool.to_ascii_lowercase().as_str(), "bash" | "shell")
        && args
            .get("command")
            .and_then(Value::as_str)
            .is_some_and(owner_wait_doctor)
        && root_workdir(&ctx.root, args)
    {
        return Decision::Allow;
    }
    if matches!(ctx.step.as_str(), "questions" | "plan-approval")
        && matches!(tool.to_ascii_lowercase().as_str(), "bash" | "shell")
        && args
            .get("command")
            .and_then(Value::as_str)
            .is_some_and(|command| {
                !(crate::shell::read_only_programs_with(
                    command,
                    ctx.scratchpad.as_deref(),
                    Some(&ctx.root),
                    matches!(ctx.step.as_str(), "questions" | "plan-approval"),
                ) || crate::read_only::proven_without_assignments(command)
                    || bare_json_tool_read(ctx, args))
                    || !root_workdir(&ctx.root, args)
            })
    {
        if args["command"].as_str().is_some_and(shell::pushes) {
            return deny(
                format!(
                    "Step `{}` waits for the owner, and `git push` is not allowed in it.",
                    ctx.step
                ),
                OWNER_WAIT_PUSH_NEXT.into(),
            );
        }
        if scoped_commit_attempt(ctx, tool, args) {
            return deny(
                format!(
                    "Step `{}` accepts git add and git commit only in the scoped form.",
                    ctx.step
                ),
                SCOPED_COMMIT_NEXT.into(),
            );
        }
        if args["command"]
            .as_str()
            .is_some_and(crate::shell::bare_json_tool)
        {
            return deny(
                format!(
                    "Step `{}` cannot prove that `python3 -m json.tool` only reads here: Python imports modules from the working folder first.",
                    ctx.step
                ),
                "Run `python3 -I -m json.tool <file>` from the repository root, or `jq . <file>`."
                    .into(),
            );
        }
        let reason = format!(
            "Step `{}` allows only listed read-only shell programs at the repository root, without environment assignments.",
            ctx.step
        );
        // A refused shell write to a file the step may write names the file tools
        // (contract section 8, "File tools for a refused shell write").
        if let Some(path) = writable_path_named(ctx, args["command"].as_str().unwrap_or("")) {
            return deny(
                reason,
                format!(
                    "To change `{path}`, use {}; in this step the shell only reads. To read it, use {} or a listed read-only command such as cat, from the repository root without assignments.",
                    file_tools(&ctx.harness),
                    if ctx.harness == "claude-code" {
                        "Read"
                    } else {
                        "read"
                    }
                ),
            );
        }
        return deny(reason, "Use read, write, edit or apply_patch for the plan files, or a listed read-only command such as cat, from the repository root without assignments.".into());
    }
    let pull_request = (ctx.step == "pull-request").then_some(shell::PullRequest { number });
    let mut access = crate::tools::classify_for_step(
        &ctx.harness,
        tool,
        args,
        pull_request,
        Some(std::path::Path::new(&ctx.root)),
    );
    // A literal read-only session call, catalog lookup or metadata call is proven to run nothing
    // else ("Session discovery in planning steps"). Its code keeps the path reading only.
    let proven_session_call = ctx.harness == "opencode"
        && matches!(
            crate::session_tools::session_call(tool, args),
            Some(
                crate::session_tools::SessionCall::ReadOnly
                    | crate::session_tools::SessionCall::Discovery
                    | crate::session_tools::SessionCall::Metadata
            )
        );
    if matches!(access, Access::Unknown { .. }) && proven_session_call {
        let targets = crate::tools::guessed_targets(args, Some(std::path::Path::new(&ctx.root)));
        access = if targets.is_empty() {
            Access::Read
        } else {
            Access::Write(targets)
        };
    }
    // A line that the shell reader cannot read may still be proven read-only:
    // substitutions, plain assignments and loops around listed reads. A proven line
    // writes nothing from any folder, so in the build steps it may run outside the root,
    // such as in the run folder under `.git` (contract section 8, "Read-only forms in
    // build steps").
    if matches!(access, Access::Unknown { .. })
        && matches!(tool.to_ascii_lowercase().as_str(), "bash" | "shell")
        && args["command"].as_str().is_some_and(|command| {
            (root_workdir(&ctx.root, args) && crate::read_only::proven(command))
                || (runs_unlisted_programs(&ctx.step) && crate::read_only::proven_in_build(command))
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
    // A narrow step, or one with frozen files, allows only tools that the guard knows. An
    // unlisted tool can write or run under argument names that the guard does not read
    // (contract section 8, "Unlisted tools in narrow steps").
    if matches!(access, Access::Read)
        && !proven_session_call
        && (is_narrow(&ctx.may_write) || !ctx.frozen.is_empty())
        && crate::tools::unlisted_tool(&ctx.harness, tool, args)
    {
        return deny(
            format!(
                "`{tool}` is not on the guard's tool lists, and step `{}` {}, so it allows only tools the guard knows. An unlisted tool can write or run under argument names that the guard does not read.",
                ctx.step,
                if is_narrow(&ctx.may_write) {
                    "writes only some paths"
                } else {
                    "has frozen files"
                }
            ),
            format!(
                "Use {} for this step's work, or call done. If the owner needs this tool in such a step, ask them to add it to the guard's tool lists.",
                if ctx.harness == "claude-code" {
                    "Read, Grep, Glob, WebSearch, WebFetch or the file tools"
                } else {
                    "read, grep, glob, webfetch or the file tools"
                }
            ),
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
                && let Err(error) = shell::read_checked_for_step(
                    command,
                    args["workdir"].as_str(),
                    Some(&ctx.root),
                    pull_request,
                )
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
                    pull_request,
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
                        && root_workdir(&ctx.root, args)
                        && let Some(command) = args["command"].as_str()
                        && shell::repair_reads(command)
                        && let Ok(line) = shell::read_checked_for_step(
                            command,
                            args["workdir"].as_str(),
                            Some(&ctx.root),
                            pull_request,
                        )
                        && line.targets().is_empty()
                        && line.commands.iter().all(|command| command.runner.is_none())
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
                    pull_request,
                ) {
                    // Known runners can write through their own code even
                    // when the parser finds no explicit write targets.
                    Ok(_)
                        if !is_narrow(&ctx.may_write)
                            && ctx.frozen.is_empty()
                            && crate::broad::risk("", args["workdir"].as_str(), &ctx.root)
                                .is_some() =>
                    {
                        return decide_unknown(
                            ctx,
                            tool,
                            "the workdir is not inside the worktree",
                            args,
                            wrapper_active,
                        );
                    }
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
                    Err(shell::ReadError::Directory(why)) => return uncertain_directory(&why),
                    Err(shell::ReadError::LogicalDirectory(why)) => {
                        return uncertain_logical_directory(&why);
                    }
                    Err(shell::ReadError::GitEnvironment) => return git_environment_denial(),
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
    // step's write list. Frozen files are still checked below.
    let ignored = line.map_or_else(Vec::new, |line| ignored_removals(ctx, line));
    for target in &targets {
        if let Some(denial) = check_write_target_of(
            ctx,
            target,
            false,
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
            .find_map(|target| check_held_frozen(ctx, target, false));
    };
    for cmd in &line.commands {
        for target in &cmd.targets {
            // A transfer into an existing folder writes the new entry, which
            // has its own target. It does not write the folder itself.
            if transfer_folder(ctx, cmd, target) {
                continue;
            }
            // A transfer moves or reads a source. A link source stays a link.
            let lexical = cmd.sources.contains(target);
            if let Some(denial) = check_held_frozen(ctx, target, lexical) {
                return Some(denial);
            }
        }
        for target in &cmd.redirects {
            if let Some(denial) = check_held_frozen(ctx, target, false) {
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

/// The next action when a broad step denies a tool call whose command it cannot read.
const BROAD_TOOL_NEXT: &str = "Run the command with the shell tool, so the core can read it. Name only paths inside the worktree, and none in `.git`.";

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

const SEPARATE_LINK_COMMANDS: &str = "Run the commands separately: make the link in one command, then write through it in the next, so the core can follow the link.";
const SEPARATE_CARRY_COMMANDS: &str = "Run the commands separately: copy or move the link in one command, then write through it in the next, so the core can follow the link.";
const SEPARATE_RESTORE_COMMANDS: &str = "Run the commands separately: restore or check out in one command, then write in the next, so the core can follow any link it brings back.";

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
        "Write the cd target as ./folder, using the actual folder name, or run the commands separately so the core can check the folder.".into(),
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

/// The signing scan of every string of a page's or a message's arguments.
fn signing_scan(ctx: &StepContext, args: &Value, message: bool) -> Option<Decision> {
    struct Scan {
        count: usize,
        starts: usize,
        message: bool,
    }
    fn scan(value: &Value, depth: usize, state: &mut Scan) -> Result<shell::MessageSigning, ()> {
        state.count += 1;
        if depth > 8 || state.count > 1024 {
            return Err(());
        }
        let values: Vec<&Value> = match value {
            Value::String(text) if state.message => {
                return Ok(shell::message_signing(text, &mut state.starts));
            }
            Value::String(text) => {
                return Ok(
                    if shell::signing_markers(text) || shell::reserved_signing(text) {
                        shell::MessageSigning::Action
                    } else {
                        shell::MessageSigning::None
                    },
                );
            }
            Value::Array(values) => values.iter().collect(),
            Value::Object(values) => values.values().collect(),
            _ => return Ok(shell::MessageSigning::None),
        };
        for value in values {
            let found = scan(value, depth + 1, state)?;
            if found != shell::MessageSigning::None {
                return Ok(found);
            }
        }
        Ok(shell::MessageSigning::None)
    }
    let mut state = Scan {
        count: 0,
        starts: 0,
        message,
    };
    match scan(args, 0, &mut state) {
        Ok(shell::MessageSigning::None) => None,
        Ok(shell::MessageSigning::Action) if message => Some(message_signing_denial()),
        Ok(shell::MessageSigning::Action) => Some(signing_denial(
            shell::SigningDenial::Command,
            &ctx.harness,
        )),
        Ok(shell::MessageSigning::TooLong) => Some(deny(
            "Cannot read this message: it names adlc-next, git or a program that runs another program too often, or one line of it is too long.".into(),
            "Send a shorter message, or break it into shorter lines.".into(),
        )),
        Err(()) if message => Some(deny(
            "Cannot read this message's arguments.".into(),
            "Send a smaller, shallower message.".into(),
        )),
        Err(()) => Some(deny(
            "Cannot read this page's arguments.".into(),
            "Send a smaller, shallower page.".into(),
        )),
    }
}

/// The harness and tool that resume a subagent by its id.
const RESUME_TOOL: (&str, &str) = ("claude-code", "SendMessage");

/// Claude Code's `SendMessage` in `questions` or `plan-approval`, when it resumes the
/// caller's own subagent (contract 8, "Resuming the run's subagent"). `own` says whether
/// an agent id names such a subagent in a step whose packet dispatches it now, or why it
/// does not. `None` leaves the call to the other rules. Any other `SendMessage` call in
/// these steps gets the step's denial, with the first resume rule that fails first.
pub fn own_agent_resume(
    ctx: &StepContext,
    tool: &str,
    args: &Value,
    own: impl Fn(&str) -> Result<(), String>,
) -> Option<Decision> {
    if (ctx.harness.as_str(), tool) != RESUME_TOOL
        || !matches!(ctx.step.as_str(), "questions" | "plan-approval")
    {
        return None;
    }
    let object = args.as_object()?;
    let to = object.get("to").and_then(Value::as_str);
    let checked = resume_form(object).and_then(|agent| own(agent).map(|()| agent));
    match checked {
        Ok(_) => Some(signing_scan(ctx, args, true).unwrap_or(Decision::Allow)),
        Err(why) => Some(resume_denial(ctx, tool, args, to, &why)),
    }
}

/// The agent id of a call in the resume form, or the first rule of the form that fails.
fn resume_form(object: &serde_json::Map<String, Value>) -> Result<&str, String> {
    if let Some((key, _)) = object.iter().find(|(key, value)| match key.as_str() {
        "to" | "message" | "summary" => !value.is_string(),
        // An idle notice without a message changes nothing the guard reads.
        "notify_when_idle" => value.as_bool() != Some(false),
        _ => true,
    }) {
        return Err(format!(
            "The call has the argument `{key}`. A resume takes only `to`, `message` and an optional `summary`, all text."
        ));
    }
    if !object.contains_key("message") {
        return Err("The call has no `message`.".into());
    }
    let Some(agent) = object.get("to").and_then(Value::as_str) else {
        return Err("The call has no `to`.".into());
    };
    if !own_agent_id(agent) {
        return Err(
            "`to` is not an agent id: an agent id has only letters, digits, `-` and `_`, at most 128 characters. A name with a ` [ref]` or a session is not the run's planner."
                .into(),
        );
    }
    Ok(agent)
}

/// The step's denial for a `SendMessage` call that does not resume the run's planner. A
/// signing denial stays as it is.
fn resume_denial(
    ctx: &StepContext,
    tool: &str,
    args: &Value,
    to: Option<&str>,
    why: &str,
) -> Decision {
    if let Some(denial) = signing_scan(ctx, args, true) {
        return denial;
    }
    // A `to` longer than an agent id is not repeated, so the reason stays short.
    let target = to
        .filter(|to| to.len() <= 128)
        .map_or_else(|| "an agent".to_string(), |to| format!("`{to}`"));
    match decide_guarded(
        ctx,
        &[],
        tool,
        args,
        None,
        TestConfigRepair::Inactive,
        false,
    ) {
        Decision::Deny { reason, next } => Decision::Deny {
            reason: format!("SendMessage cannot resume {target} here: {why} {reason}"),
            next: format!("{next} {RESUME_NEXT}"),
        },
        other => other,
    }
}

/// How to resume the run's planner, for a `SendMessage` denial in `questions` and
/// `plan-approval`.
pub const RESUME_NEXT: &str = "To resume the planner that this session dispatched, call SendMessage with only `to`, `message` and an optional `summary`. Set `to` to the agent id from the planner's dispatch result, not its name. If the run waits for the owner, resume it after the owner answers and the packet dispatches the planner.";

/// An agent id as Claude Code reports it: letters, digits, `-` and `_`, at most 128.
pub fn own_agent_id(agent: &str) -> bool {
    !agent.is_empty()
        && agent.len() <= 128
        && agent
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_'))
}

/// The denial for a message that holds a signing action. The session that receives the
/// message could run it, and that session may hold the owner's signing key.
fn message_signing_denial() -> Decision {
    deny(
        "This message holds a command that signs an approval, writes certificate refs or takes an action reserved for the owner. The session that receives it could run it.".into(),
        "Do not send such commands to another session or agent. Describe the step in words instead, such as \"the owner approves in their terminal\" or \"the approveElsewhere command in the packet\", without writing the command itself. Naming a ref, a verb or a folder is fine.".into(),
    )
}

/// The reason for a command whose `$(…)`, backticks or here-document hold reserved words. The
/// words alone cause the denial, so the reason says that plain notes count too.
pub const PARSE_ERROR_REASON: &str = "Cannot read this shell command containing reserved signing text. Text inside $(…), backticks or a here-document names a reserved action or ref, such as adlc-next with approve, refs/adlc or update-ref. The core does not read that text, so these words cause the denial even in plain notes or a commit message.";

/// The next action for [`PARSE_ERROR_REASON`]: a route for data, and a route for a command.
pub const PARSE_ERROR_NEXT: &str = "Rewrite a command without $(…), backticks or a here-document, so the core can read it. For notes or a message, write the text to a file with the write tool, then pass the file, such as `git commit -F <file>` where the step allows it.";

fn signing_denial(denial: shell::SigningDenial, harness: &str) -> Decision {
    match denial {
        shell::SigningDenial::Eval => eval_denial(EVAL_VARIABLE_NEXT),
        shell::SigningDenial::Grant => grant_denial(),
        shell::SigningDenial::LaunchPath => launch_path_denial(),
        shell::SigningDenial::GrantVerb => deny("Granting a run is reserved for the person.".into(), "Ask the owner to run adlc-next grant in their terminal.".into()),
        shell::SigningDenial::ReopenVerb => deny("Reopening a run for a feedback round is reserved for the person.".into(), "Show the person the items from adlc-next feedback, and ask them to run adlc-next reopen with the ids to address in their terminal.".into()),
        shell::SigningDenial::RemoteAnswerVerb => deny("Answering an owner question from another machine is reserved for the person.".into(), "Show the owner the open question and the commands in answerElsewhere, and ask them to run one in their own terminal. Then call next.".into()),
        shell::SigningDenial::DelegateVerb => deny("Delegating a run's signer key is reserved for the person.".into(), "Give the owner the command from the start reply's delegateElsewhere, and ask them to run it in their own terminal, in their own clone. Then call next.".into()),
        shell::SigningDenial::RepinVerb => deny("Re-pinning a run's routes is reserved for the person.".into(), "Show the owner the route-changed refusal. The owner runs adlc-next repin in their own terminal, or signs the repin --remote command in their own clone, or stops the run.".into()),
        shell::SigningDenial::CountersignVerb => deny("Countersigning a run's certificate is reserved for the person.".into(), "Tell the owner that the trusted base requires their countersignature, and ask them to run adlc-next countersign --remote --run <id> in their own terminal, in their own clone.".into()),
        shell::SigningDenial::ArchiveVerb => deny("Archiving a run from the command line is reserved for the person.".into(), "Ask the owner to use the `confirm` action with kind `archive`, or to run adlc-next archive --remote in their terminal.".into()),
        shell::SigningDenial::TooDeep => deny("This command is nested too deeply to read.".into(), "Flatten the command: remove nested shells and wrappers, or run the commands separately.".into()),
        shell::SigningDenial::GitEnvironment => git_environment_denial(),
        shell::SigningDenial::Stop => deny("Stopping a run is reserved for the person.".into(), "Ask the owner to use the `confirm` action with kind `stop` to stop the run.".into()),
        shell::SigningDenial::Update => core_update_denial(shell::CoreUpdateDenial::Update, harness),
        shell::SigningDenial::Completion => deny("`adlc-next __complete` is for shell completion, not for the agent.".into(), "Use adlc-next status or next to read the run.".into()),
        shell::SigningDenial::HookCommand => deny("`adlc-next hook` is the command that Claude Code's hooks run, not an agent command.".into(), "Call the adlc_next tool, or run the agent verb in the shell, such as adlc-next next. The owner answers prompts in Claude Code itself.".into()),
        shell::SigningDenial::HookCopy => deny("This command passes a Claude Code hook event to a script or a renamed program, as Claude Code's hooks do. Only Claude Code runs the adapter's hook.".into(), "Call the adlc_next tool, or run the agent verb in the shell, such as adlc-next next. The owner answers prompts in Claude Code itself.".into()),
        shell::SigningDenial::UnreadProgram => deny("Cannot read the program name of this command, and an argument names a reserved adlc-next verb or hook event.".into(), "Spell the program literally, such as cargo or git in place of $CARGO or $GIT. If it is adlc-next: hook and mcp are for Claude Code, and update, grant, archive, reopen and answer --remote are for the owner.".into()),
        shell::SigningDenial::ServeVerb => deny("`adlc-next serve` is the request interface that a harness plugin starts, not an agent command.".into(), "Call the adlc_next tool, or run the agent verb in the shell, such as adlc-next next.".into()),
        shell::SigningDenial::McpServer => deny("`adlc-next mcp` is the MCP server that Claude Code starts, not an agent command.".into(), "Call the adlc_next tool, or run the agent verb in the shell, such as adlc-next next.".into()),
        shell::SigningDenial::VariableVerb => deny("Cannot establish that this adlc-next command avoids a reserved action.".into(), "Write the verb and reserved arguments literally. For an owner decision, use the `confirm` action with the appropriate kind: `stop`, `setting`, `archive`, `skip-team-review`, `resume-run`, or `refreeze-tests`.".into()),
        // Claude Code's adlc_next tool has no approve action, so the owner approves outside it.
        shell::SigningDenial::Command if harness == "claude-code" => deny("Signing approvals and writing certificate refs are reserved for the core.".into(), "The adlc_next tool has no approve action. Ask the owner to approve the current plan with adlc-next approve in their terminal, with the approveElsewhere command from their own clone, or in the approval prompt when the packet's nativeQuestion offers it. Do not answer approval prompts or write refs/adlc/ from the agent.".into()),
        shell::SigningDenial::Command => deny("Signing approvals and writing certificate refs are reserved for the core.".into(), "If the owner approves in chat, call adlc_next with action approve, the id of the plan they approved as question and their words verbatim as reply. If the id is stale or you cannot identify the plan, ask for approval of the current plan. Do not answer approval prompts or write refs/adlc/ from the agent.".into()),
        shell::SigningDenial::ParseError => deny(PARSE_ERROR_REASON.into(), PARSE_ERROR_NEXT.into()),
        shell::SigningDenial::ProgramConfig => deny("Git config keys that name a program for git or the signer are reserved for the owner.".into(), "Ask the owner to set the key in their global git config. Reads with `git config --get` stay allowed.".into()),
        shell::SigningDenial::HiddenCode => deny("Cannot read code supplied to this command.".into(), "Write the command out in the shell call, or run a script file, so the core can read it.".into()),
    }
}

/// The next action for any denied core update, under a harness whose tool has the `confirm` action.
pub const CORE_UPDATE_NEXT: &str = "Ask the owner to confirm it on the core's page: use the `confirm` action with kind `update-core` and params target `release` (with an optional tag) or `main`. The owner can also run `adlc-next update` in their terminal. Without a page, the `updateElsewhere` field of `adlc-next status` gives the owner's command to sign a release install from another machine. For a core built from a run's base, the owner builds from main just before `start`, which bases the run on the newest main. `start` reports a core whose build commit differs from the run's base. A run never rebuilds or replaces its own core.";

/// The next action for any denied core update under Claude Code. Its `adlc_next` tool has no
/// `confirm` action, so the text names only routes that exist there. Claude Code's own question
/// prompt is not a route: a process that the guard does not see could forge its hooks, and an
/// install runs code on this machine.
pub const CORE_UPDATE_NEXT_CLAUDE_CODE: &str = "The adlc_next tool has no confirm action, and the agent cannot update the core. Ask the owner for one of these routes. In a local session, the owner runs `adlc-next update` in their own terminal. For a release build in a run, the owner runs the `adlc-next update --remote` command from the `updateElsewhere` field of `adlc-next status` on their own machine. Otherwise, the owner starts a new session in an environment that builds from main. For a core built from a run's base, the owner builds from main just before `start`, which bases the run on the newest main. `start` reports a core whose build commit differs from the run's base. A run never rebuilds or replaces its own core.";

/// The next action for a denied core update under `harness`.
pub fn core_update_next(harness: &str) -> &'static str {
    if harness == "claude-code" {
        CORE_UPDATE_NEXT_CLAUDE_CODE
    } else {
        CORE_UPDATE_NEXT
    }
}

/// The denial for an agent command that updates the installed core, or may update it.
pub fn core_update_denial(denial: shell::CoreUpdateDenial, harness: &str) -> Decision {
    let next = core_update_next(harness);
    match denial {
        shell::CoreUpdateDenial::Update => deny(
            "Updating adlc-next is reserved for the owner.".into(),
            next.into(),
        ),
        shell::CoreUpdateDenial::Unreadable => deny(
            "Cannot establish that this command does not update adlc-next.".into(),
            format!(
                "Write the adlc-next verb literally, without $(…), backticks or hidden code. {next}"
            ),
        ),
    }
}

fn unreadable_link(why: &str) -> Decision {
    deny(
        format!("Cannot read this link command: {why}."),
        "Rewrite the link command with plain options, or run the commands separately so the core can check each path.".into(),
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
                        "Use a smaller source with readable UTF-8 paths and link targets, or run the commands separately so the core can check each path.".into(),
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
                            "`{}` goes through the link `{link}`, which this command makes. The core checks paths before the command runs, so it can't see where the link leads.",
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
                    "Make the link after the move or copy, in a separate command. Run the commands separately so the core can follow each path.".into(),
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
        let frozen = frozen_spellings(ctx, true);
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
                                .get_or_insert_with(|| listed_file(ctx, &root, &frozen, word));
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

fn listed_file(ctx: &StepContext, root: &std::path::Path, frozen: &[String], word: &str) -> bool {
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
    !frozen_paths(ctx, &paths)
        .iter()
        .any(|path| glob::any_match(frozen, path))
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
                let next = if risk.starts_with("contains a named variable") {
                    "Write the variable's value out in the command, such as `--target-dir target/other`."
                } else if runner.ansi_escape {
                    "Write the path out without `$'…'` escapes."
                } else {
                    "Keep the runner's paths and folder inside the worktree, such as `--target-dir target/other`."
                };
                return Some(deny(
                    format!(
                        "`{}` {risk}; step `{}` may write only inside the worktree.",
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
            | "build"
            | "static-checks"
            | "mutation"
            | "review"
            | "second-opinion"
    )
}

/// `confirmed` means the owner confirmed this exact command with its current hooks.
fn check_minimal_hooks(ctx: &StepContext, hooks_off: bool, confirmed: bool) -> Option<Decision> {
    if confirmed {
        return None;
    }
    let config_next = "Ask the person to commit this change, or to remove the `hook.*` entries from git config, then call done.";
    match crate::hooks::config_hooks_would_run(&ctx.root) {
        Ok(true) => return Some(deny(
            "This repository defines git hooks in its git config, which `-c core.hooksPath=/dev/null` does not turn off, and `minimal` runs no project code.".into(),
            config_next.into(),
        )),
        Err(reason) => return Some(deny(reason, config_next.into())),
        Ok(false) => {}
    }
    if hooks_off {
        return None;
    }
    let reason = match crate::hooks::hooks_would_run(&ctx.root) {
        Ok(false) => return None,
        Ok(true) => "This repository runs git hooks, and `minimal` runs no project code.".into(),
        Err(reason) => reason,
    };
    Some(deny(
        reason,
        "Run the same command as `git -c core.hooksPath=/dev/null add …` or `git -c core.hooksPath=/dev/null commit -m \"<message>\" …` from the repository root. If the hooks must run, ask the owner with the `confirm` action, kind `commit-with-hooks` and this command in `params.command`.".into(),
    ))
}

fn decide_scoped_commit(
    ctx: &StepContext,
    args: &Value,
    paths: &[String],
    test_config_repair: TestConfigRepair,
) -> Decision {
    let next = "Run git add -- <paths> or git commit -m \"Step files\" -- <paths> from the repository root, alone or joined by `&&`, using only unfrozen paths in this step's mayWrite. Name changed files, not a folder that holds a frozen file.";
    if !root_workdir(&ctx.root, args) {
        return deny(
            "Scoped commits must run from the repository root.".into(),
            next.into(),
        );
    }
    check_commit_paths(ctx, paths, next, test_config_repair)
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
        if let Some(denial) = frozen_resolved_denial(ctx, &resolved, next) {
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

/// A denial when `path`, or anything below it, is frozen or in `.git`.
pub(crate) fn frozen_or_git_denial(ctx: &StepContext, path: &str, next: &str) -> Option<Decision> {
    match resolve(&ctx.root, None, path) {
        Ok(resolved) => frozen_resolved_denial(ctx, &resolved, next),
        Err(error) => Some(resolution_denial(ctx, error)),
    }
}

fn frozen_resolved_denial(
    ctx: &StepContext,
    resolved: &crate::resolve::Paths,
    next: &str,
) -> Option<Decision> {
    let frozen = frozen_spellings(ctx, true);
    frozen_paths(ctx, resolved)
        .into_iter()
        .find(|path| {
            crate::broad::is_git_dir(path)
                || frozen
                    .iter()
                    .any(|pattern| glob::may_match_below(pattern, path))
        })
        .map(|path| {
            deny(
                format!(
                    "{} is frozen or may contain frozen paths in step `{}`.",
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
        let frozen = frozen_spellings(ctx, true);
        for path in &included {
            let resolved = match resolve(&ctx.root, None, path) {
                Ok(paths) => paths,
                Err(error) => return resolution_denial(ctx, error),
            };
            for path in frozen_paths(ctx, &resolved) {
                if crate::broad::is_git_dir(&path)
                    || frozen.iter().any(|pattern| glob::matches(pattern, &path))
                {
                    return deny(
                        format!("This commit would include frozen {} in step `minimal`.", place(&path)),
                        "Name the unfrozen paths to commit: git commit -m \"<message>\" -- <paths>. Paths named this way leave other staged files out of the commit.".into(),
                    );
                }
            }
        }
        return check_commit_paths(ctx, &included, next, TestConfigRepair::Inactive);
    }
    Decision::Allow
}

/// The steps where a plain call to an unlisted program gets the broad-step scan,
/// even when the step is narrow or has frozen files. The core checks their
/// result again at `done`. `pull-request` is one of them: it waits for CI with
/// `scripts/wait-checks.sh`, `sleep` and `make`, and its write list still applies to the
/// writes that the reader finds.
fn runs_unlisted_programs(step: &str) -> bool {
    matches!(
        step,
        "test-first" | "build" | "static-checks" | "mutation" | "pull-request"
    )
}

/// The denial of the broad-step scan for a shell command with unknown writes.
fn broad_denial(ctx: &StepContext, why: &str, risk: &str) -> Decision {
    let next = if risk == crate::broad::WRAPPED_TRANSFER_RISK {
        "Run cp or mv on its own line, without a wrapper, so the core can check the links it copies."
    } else if risk == crate::broad::ANSI_PATH_RISK {
        "Write the path out without `$'…'` escapes."
    } else {
        "Run the commands separately, or without bash -c."
    };
    deny(
        format!(
            "Cannot find what this shell command writes ({why}), and it {risk}; step `{}` may write only inside {}.",
            ctx.step, ctx.root
        ),
        next.into(),
    )
}

/// A call with unknown writes: broad steps still check visible shell risks.
///
/// A narrow step, or one with frozen files, denies it. One exception: in
/// `test-first`, `build`, `static-checks` and `mutation`, a shell line whose only
/// unknown parts are plain calls to unlisted programs passes when its known
/// writes pass their own checks and the line passes the broad-step scan.
fn decide_unknown(
    ctx: &StepContext,
    tool: &str,
    why: &str,
    args: &Value,
    wrapper_active: bool,
) -> Decision {
    let narrow = is_narrow(&ctx.may_write);
    if !narrow && ctx.frozen.is_empty() {
        if matches!(tool.to_ascii_lowercase().as_str(), "bash" | "shell")
            && let Some(command) = args["command"].as_str()
            && let Some(risk) = crate::broad::risk(command, args["workdir"].as_str(), &ctx.root)
        {
            return broad_denial(ctx, why, &risk);
        }
        // Another tool with a command key gets the same scan, and fails closed where the
        // guard cannot read the command's language (contract section 8, "Broad steps:
        // tools the guard cannot read"). A tool with no command key stays allowed.
        if !matches!(tool.to_ascii_lowercase().as_str(), "bash" | "shell") {
            let mut texts = match crate::tools::exec_texts(args) {
                Ok(texts) => texts,
                Err(read) => return deny(read, BROAD_TOOL_NEXT.into()),
            };
            // Code Mode code reaches a path only through a string, so the scan reads the
            // string literals. Code that does not lex keeps the whole-text scan.
            if ctx.harness == "opencode"
                && tool.eq_ignore_ascii_case("execute")
                && let Some(strings) = texts
                    .iter()
                    .map(|text| crate::code_mode::string_literals(text))
                    .collect::<Option<Vec<_>>>()
            {
                texts = strings
                    .into_iter()
                    .flatten()
                    .filter(|s| !s.trim().is_empty())
                    .collect();
            }
            if texts.is_empty() {
                return Decision::Allow;
            }
            let lower = tool.to_ascii_lowercase();
            let windows = lower.contains("powershell") || lower.contains("pwsh") || lower == "cmd";
            let mut workdirs: Vec<Option<&str>> = crate::tools::workdir_values(args)
                .into_iter()
                .map(Some)
                .collect();
            if workdirs.len() > 4 {
                return deny(
                    format!(
                        "This tool call names {} working folders, and step `{}` scans at most 4.",
                        workdirs.len(),
                        ctx.step
                    ),
                    BROAD_TOOL_NEXT.into(),
                );
            }
            let denial = |risk: String| {
                let risk: String = if risk.chars().count() > 300 {
                    risk.chars().take(300).chain("…".chars()).collect()
                } else {
                    risk
                };
                deny(
                    format!(
                        "Cannot find what this tool call writes ({why}), and its command {risk}; step `{}` may write only inside {} and never in `.git`.",
                        ctx.step, ctx.root
                    ),
                    BROAD_TOOL_NEXT.into(),
                )
            };
            for dir in workdirs.iter().flatten() {
                // A working folder set by a variable or a home path is not known.
                if dir.contains(['$', '%', '~']) {
                    return denial(format!(
                        "has a working folder `{dir}` not known to be inside the worktree"
                    ));
                }
                if let Some(risk) = crate::broad::tool_command_risk(dir, None, &ctx.root, windows) {
                    return denial(risk);
                }
            }
            if workdirs.is_empty() {
                workdirs.push(None);
            }
            for text in &texts {
                for dir in &workdirs {
                    if let Some(risk) =
                        crate::broad::tool_command_risk(text, *dir, &ctx.root, windows)
                    {
                        return denial(risk);
                    }
                }
            }
        }
        return Decision::Allow;
    }
    // A first program given by its path outside the worktree is read by its name.
    let named = args["command"]
        .as_str()
        .and_then(shell::program_path_as_name);
    if runs_unlisted_programs(&ctx.step)
        && matches!(tool.to_ascii_lowercase().as_str(), "bash" | "shell")
        && let Some(command) = named.as_deref().or(args["command"].as_str())
        // While a Cargo test wrapper is active, Cargo runs only through it.
        && !(wrapper_active && shell::names_cargo_anywhere(command))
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
    let what = if matches!(tool.to_ascii_lowercase().as_str(), "bash" | "shell") {
        "shell command"
    } else {
        "tool call"
    };
    let limit = if narrow {
        format!("may write only {}", list_or_none(&ctx.may_write))
    } else {
        "has frozen files".to_string()
    };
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
    if matches!(tool.to_ascii_lowercase().as_str(), "bash" | "shell")
        && args["command"].as_str().is_some_and(shell::pushes)
    {
        // A plain push of the checked-out branch writes no file and keeps the run's records
        // (contract section 8, "`git push`"). The person may want the branch on origin early.
        if args["command"].as_str().is_some_and(shell::plain_head_push) {
            return Decision::Allow;
        }
        return deny(
            format!(
                "`git push` is not allowed in step `{}`, which {limit}.",
                ctx.step
            ),
            RUN_PUSH_NEXT.into(),
        );
    }
    if scoped_commit_attempt(ctx, tool, args) {
        return deny(
            format!(
                "Cannot find what this {what} writes ({why}), and step `{}` {limit}.",
                ctx.step
            ),
            SCOPED_COMMIT_NEXT.into(),
        );
    }
    // Code Mode code can run any tool, so a narrow step proves only the literal session calls
    // (contract section 8, "Session discovery in planning steps"). The next action names them.
    if ctx.harness == "opencode"
        && (tool.eq_ignore_ascii_case("execute") || tool.eq_ignore_ascii_case("openchamber"))
    {
        return deny(
            format!(
                "Cannot find what this {what} writes ({why}), and step `{}` {limit}. Code Mode code can run any tool, so this step allows only one literal session call.",
                ctx.step
            ),
            SESSION_CALL_NEXT.into(),
        );
    }
    // The guard does not read inline interpreter code for its writes (contract section 8,
    // "Inline interpreter writes"). The file tools can change a path that the step may write.
    if what == "shell command"
        && let Some(name) = args["command"].as_str().and_then(shell::inline_interpreter)
    {
        let mut next = "Use write, edit or apply_patch for that path instead of inline code. These tools change a file that the step may write.".to_string();
        if name.starts_with("python") {
            next.push_str(INLINE_PYTHON_NEXT);
        }
        return deny(
            format!(
                "Cannot find what this shell command writes: the core does not read inline `{name}` code for the files it writes, and step `{}` {limit}.",
                ctx.step
            ),
            next,
        );
    }
    let next = match args["command"].as_str().filter(|_| what == "shell command") {
        Some(command) => writable_path_named(ctx, command)
            .map(|path| {
                format!(
                    "To change `{path}`, use {}, or a plain command that names its targets, such as `cmd > file`.",
                    file_tools(&ctx.harness)
                )
            })
            .or_else(|| scratchpad_output_next(ctx, command)),
        None => None,
    };
    deny(
        format!(
            "Cannot find what this {what} writes ({why}), and step `{}` {limit}.",
            ctx.step
        ),
        next.unwrap_or_else(|| {
            "Use write, edit or apply_patch, or a plain command that names its targets, such as `cmd > file`."
                .into()
        }),
    )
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
/// and the step may write: inside `mayWrite`, not frozen and not under `.git`. A written
/// word is a write redirect target or an operand of a file writer, such as `mv` or
/// `sed`. The denial names the file tools for it (contract section 8, "File tools for a
/// refused shell write"). The words are read loosely: the guard has already refused
/// the line, and the path only fills the next action.
fn writable_path_named(ctx: &StepContext, command: &str) -> Option<String> {
    let frozen = frozen_spellings(ctx, true);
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
            || glob::any_match(&frozen, &path)
            || frozen
                .iter()
                .any(|pattern| holds_frozen(&ctx.root, pattern, &path))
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

/// The `mayWrite` entry that shares the most leading folders with `path`, as a glob or,
/// for a plain path, as its folder. Globs win a tie, then shorter entries.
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
    Some(if best.contains('*') {
        format!("`{best}`")
    } else {
        match best.rsplit_once('/') {
            Some((folder, _)) => format!("files in `{folder}/`"),
            None => format!("`{best}`"),
        }
    })
}

/// The denial for one written path, or `None` when the path may be written.
fn check_target(ctx: &StepContext, target: &Target) -> Option<Decision> {
    check_target_kind(ctx, target, false)
}

fn frozen_spellings(ctx: &StepContext, include_git: bool) -> Vec<String> {
    let mut patterns = ctx.frozen.clone();
    if include_git {
        patterns.extend([".git".into(), ".git/**".into()]);
    }
    for pattern in &ctx.frozen {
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
fn frozen_paths(ctx: &StepContext, paths: &crate::resolve::Paths) -> Vec<String> {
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

fn frozen_denial(ctx: &StepContext, path: &str, reason: String) -> Decision {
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

/// The denial for a written folder that holds a frozen path. Such a folder is
/// frozen too: a write to it, such as `chmod -R`, can change what it holds.
/// With `lexical`, only the path as written counts, not a link's target.
fn check_held_frozen(ctx: &StepContext, target: &Target, lexical: bool) -> Option<Decision> {
    let mut paths = match resolve(&ctx.root, target.cwd.as_deref(), &target.raw) {
        Ok(paths) => paths,
        // The scratchpad is outside the repository, so it holds no frozen file.
        Err(ResolveError::Path(PathError::OutsideRoot { .. }))
            if !lexical && scratchpad_write(ctx, target, false) =>
        {
            return None;
        }
        Err(error) => return Some(resolution_denial(ctx, error)),
    };
    if lexical && paths.text.is_some() {
        paths.written.clear();
    }
    let frozen = frozen_spellings(ctx, true);
    for path in &frozen_paths(ctx, &paths) {
        if let Some(pattern) = frozen
            .iter()
            .find(|pattern| holds_frozen(&ctx.root, pattern, path))
        {
            return Some(frozen_denial(
                ctx,
                path,
                format!(
                    "{} holds frozen {}, so it is frozen in step `{}` too; frozen files stay as they are.",
                    place_first(path),
                    place(pattern),
                    ctx.step
                ),
            ));
        }
    }
    None
}

/// Whether the folder `path` holds a path that the frozen `pattern` matches.
/// The literal folders above a pattern always count, the root included. A
/// glob counts below any folder on disk where it could match.
fn holds_frozen(root: &str, pattern: &str, path: &str) -> bool {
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
/// system temp folder outside any checkout and the core's own files.
fn scratchpad_write(ctx: &StepContext, target: &Target, directory: bool) -> bool {
    crate::scratchpad::allows(
        &ctx.root,
        ctx.scratchpad.as_deref(),
        target.cwd.as_deref(),
        &target.raw,
        directory,
    ) || crate::scratchpad::temp_allows(&ctx.root, target.cwd.as_deref(), &target.raw, directory)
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
/// and does not track, so the step's write list does not apply. The frozen, git folder and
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
            return cargo_config_denial(ctx, &target.raw);
        }
        Err(error) => return Some(resolution_denial(ctx, error)),
    };
    let frozen = frozen_spellings(ctx, false);
    let with_git = frozen_spellings(ctx, true);
    for path in &frozen_paths(ctx, &paths) {
        if glob::any_match(&frozen, path) {
            return Some(frozen_denial(
                ctx,
                path,
                format!(
                    "{} is frozen in step `{}`; frozen files stay as they are.",
                    place_first(path),
                    ctx.step
                ),
            ));
        }
        if glob::any_match(&with_git, path) || crate::broad::is_git_dir(path) {
            return Some(git_dir_denial(ctx, path));
        }
    }
    for path in std::iter::once(&target.raw).chain(&frozen_paths(ctx, &paths)) {
        if let Some(denial) = cargo_config_denial(ctx, path) {
            return Some(denial);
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

/// Whether a segment of `path` names a Cargo config folder: `.cargo`, or its short name
/// `cargo~N`, in any letter case, with trailing dots or spaces, or with a `:` stream suffix.
fn names_cargo_config_folder(path: &str) -> bool {
    path.split(['/', '\\']).any(|segment| {
        let name = segment
            .split(':')
            .next()
            .unwrap_or_default()
            .trim_end_matches(['.', ' '])
            .to_ascii_lowercase();
        name == ".cargo"
            || name.strip_prefix("cargo~").is_some_and(|number| {
                !number.is_empty() && number.bytes().all(|b| b.is_ascii_digit())
            })
    })
}

/// The denial for a write under a Cargo config folder in a step that is not broad, or
/// `None`. A Cargo config file can set the same wrapper, runner and linker options as the
/// refused start-up variables (contract section 8, "Cargo config folders in steps that
/// are not broad").
fn cargo_config_denial(ctx: &StepContext, path: &str) -> Option<Decision> {
    if (!is_narrow(&ctx.may_write) && ctx.frozen.is_empty()) || !names_cargo_config_folder(path) {
        return None;
    }
    Some(deny(
        format!(
            "`{path}` is in a Cargo config folder (`.cargo`). A Cargo config file can set a wrapper, runner or linker without a change to a guarded file, and step `{}` is not broad.",
            ctx.step
        ),
        "Leave `.cargo` folders unchanged in this step. If the change needs a Cargo config file, ask the person to make that change.".into(),
    ))
}

/// The denial for a shell line whose `git checkout` or `git restore` can change a Cargo
/// config file in a step that is not broad, or `None`.
fn cargo_restore_line_denial(ctx: &StepContext, tool: &str, args: &Value) -> Option<Decision> {
    if !matches!(tool.to_ascii_lowercase().as_str(), "bash" | "shell")
        || (!is_narrow(&ctx.may_write) && ctx.frozen.is_empty())
    {
        return None;
    }
    let command = args.get("command").and_then(Value::as_str)?;
    let line = shell::known_writes(
        command,
        args.get("workdir").and_then(Value::as_str),
        &ctx.root,
    )?;
    line.commands
        .iter()
        .flat_map(|cmd| &cmd.restore_pathspecs)
        .find_map(|pathspec| cargo_restore_denial(ctx, pathspec))
}

/// The denial for one `git checkout` or `git restore` pathspec that can change a Cargo
/// config file, or `None`. Pathspec magic always counts. Otherwise the core lists the
/// Cargo config entries below the pathspec, or below the literal folder in front of its
/// first glob character, in each source. A source whose entries differ from `HEAD`
/// counts, and so does a list that git cannot give (contract section 8, "Cargo config
/// folders in steps that are not broad").
fn cargo_restore_denial(ctx: &StepContext, pathspec: &shell::RestorePathspec) -> Option<Decision> {
    let raw = &pathspec.place.raw;
    let next = "Restore files by literal paths, and leave Cargo config files as they are in HEAD. If the work needs another Cargo config file, ask the person to make that change.";
    let refuse = |what: String| {
        Some(deny(
            format!(
                "{what}, so the checkout or restore can change a Cargo config file (`.cargo`). Step `{}` is not broad.",
                ctx.step
            ),
            next.into(),
        ))
    };
    if raw.starts_with(':') {
        return refuse(format!("The pathspec `{raw}` has pathspec magic"));
    }
    let literal =
        match raw.find(['*', '?', '[', '\\']) {
            Some(glob) => {
                if raw[glob..].split('/').any(|part| part == "..") {
                    return refuse(format!(
                        "The pathspec `{raw}` has a `..` part after a glob character"
                    ));
                }
                raw[..glob].rsplit_once('/').map_or(".", |(folder, _)| {
                    if folder.is_empty() { "/" } else { folder }
                })
            }
            None => raw.as_str(),
        };
    // The guard runs at the top of a git worktree. Only a root that is not one skips
    // the check: the vectors and tests use such roots, and git has nothing there to
    // restore from.
    if !maybe_worktree(&ctx.root) {
        return None;
    }
    // Git finds the repository from the command's folder upward. A list from a
    // repository with another top folder, such as a nested clone that a `cd` enters,
    // says nothing about what the command restores.
    let folder = match &pathspec.place.cwd {
        Some(cwd) => std::path::Path::new(&ctx.root).join(cwd),
        None => std::path::PathBuf::from(&ctx.root),
    };
    if !git_top_is(&folder, &ctx.root) {
        return refuse(format!(
            "The git top folder of {} is not the repository root {}, so the core cannot list the Cargo config files there",
            place(pathspec.place.cwd.as_deref().unwrap_or_default()),
            ctx.root
        ));
    }
    let paths = match resolve(&ctx.root, pathspec.place.cwd.as_deref(), literal) {
        Ok(paths) => paths,
        Err(error) => return Some(resolution_denial(ctx, error)),
    };
    let mut sources: Vec<(Option<&str>, bool)> = pathspec
        .sources
        .iter()
        .map(|source| (Some(source.as_str()), true))
        .collect();
    if let Some(source) = &pathspec.maybe_source {
        sources.push((Some(source), false));
    }
    if pathspec.sources.is_empty() {
        // Without a named source, git restores from the index.
        sources.push((None, true));
    }
    for path in paths.text.iter().chain(&paths.written) {
        let Ok(head) = cargo_config_entries(&ctx.root, Some("HEAD"), path) else {
            return refuse(format!(
                "Cannot list the Cargo config files below {} in HEAD",
                place(path)
            ));
        };
        let head = head.unwrap_or_default();
        for (source, required) in &sources {
            let name = source.unwrap_or("the index");
            let entries = match cargo_config_entries(&ctx.root, *source, path) {
                Ok(Some(entries)) => entries,
                Ok(None) if !required => continue,
                Ok(None) | Err(()) => {
                    return refuse(format!(
                        "Cannot list the Cargo config files below {} in `{name}`",
                        place(path)
                    ));
                }
            };
            if let Some(changed) = entries.symmetric_difference(&head).next() {
                let changed = changed.rsplit('\t').next().unwrap_or(changed);
                return refuse(format!(
                    "`{changed}` below {} in `{name}` is not as in HEAD",
                    place(path)
                ));
            }
        }
    }
    None
}

/// Whether `root` may be a git worktree. It is one when its `.git` is a link, a file (a
/// linked worktree) or a folder that holds `HEAD`, or when git finds a repository at the
/// root without looking above it. Each test fails only for a root that git cannot read
/// as a repository.
fn maybe_worktree(root: &str) -> bool {
    let root = std::path::Path::new(root);
    if !std::fs::metadata(root).is_ok_and(|metadata| metadata.is_dir()) {
        return false;
    }
    let git = root.join(".git");
    if std::fs::symlink_metadata(&git).is_ok_and(|metadata| metadata.file_type().is_symlink())
        || std::fs::metadata(&git).is_ok_and(|metadata| {
            metadata.is_file() || (metadata.is_dir() && git.join("HEAD").exists())
        })
    {
        return true;
    }
    let ceiling = root.parent().unwrap_or(root);
    std::process::Command::new("git")
        .arg("-C")
        .arg(root)
        .args(["rev-parse", "--git-dir"])
        .env("GIT_CEILING_DIRECTORIES", ceiling)
        .output()
        .map_or(true, |output| output.status.success())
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

/// The Cargo config entries at and below `path`, as `mode object<TAB>path`, in the
/// revision `source`, or in the index when `source` is `None`. `Ok(None)` when `source`
/// names no tree. `Err` when git cannot list them.
fn cargo_config_entries(
    root: &str,
    source: Option<&str>,
    path: &str,
) -> Result<Option<std::collections::BTreeSet<String>>, ()> {
    let path = if path.is_empty() { "." } else { path };
    let git = || {
        let mut command = std::process::Command::new("git");
        command.args(["-C", root, "--literal-pathspecs"]);
        command
    };
    let output = match source {
        None => git()
            .args(["ls-files", "-z", "--cached", "--stage", "--", path])
            .output(),
        Some(source) => {
            if source.starts_with('-') {
                return Err(());
            }
            let tree = git()
                .args(["rev-parse", "--verify", "--quiet", "--end-of-options"])
                .arg(format!("{source}^{{tree}}"))
                .output()
                .map_err(|_| ())?;
            if !tree.status.success() {
                return Ok(None);
            }
            let tree = String::from_utf8(tree.stdout).map_err(|_| ())?;
            git()
                .args([
                    "ls-tree",
                    "-r",
                    "-z",
                    "--full-tree",
                    tree.trim(),
                    "--",
                    path,
                ])
                .output()
        }
    }
    .map_err(|_| ())?;
    if !output.status.success() {
        return Err(());
    }
    let text = String::from_utf8(output.stdout).map_err(|_| ())?;
    let mut entries = std::collections::BTreeSet::new();
    for record in text.split('\0').filter(|record| !record.is_empty()) {
        let (meta, name) = record.split_once('\t').ok_or(())?;
        if !names_cargo_config_folder(name) {
            continue;
        }
        // ls-files: mode object stage; ls-tree: mode type object.
        let fields: Vec<&str> = meta.split(' ').collect();
        let (mode, object) = match (source, fields.as_slice()) {
            (None, [mode, object, _]) | (Some(_), [mode, _, object]) => (*mode, *object),
            _ => return Err(()),
        };
        entries.insert(format!("{mode} {object}\t{name}"));
    }
    Ok(Some(entries))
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

fn resolution_denial(ctx: &StepContext, error: ResolveError) -> Decision {
    match error {
        ResolveError::Path(PathError::OutsideRoot { raw }) => deny(
            format!("`{raw}` is outside the repository {}.", ctx.root),
            outside_next(ctx),
        ),
        ResolveError::Path(PathError::Home { raw }) => deny(
            format!(
                "`{raw}` starts with `~`, which the core does not expand, so it is not known to be inside the repository {}.",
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
                "Remove single files, or a folder that holds no frozen files, such as `rm -r src/tmp`."
            }
            Self::Restore { .. } => {
                "Check out or restore single paths outside the frozen files, such as `git checkout main -- src/a.rs`; switch branches in a step without frozen files."
            }
        }
    }
}

fn subtree_frozen_pattern(pattern: &str, frozen: &[String], action: SubtreeAction) -> bool {
    if matches!(action, SubtreeAction::Transfer) {
        return true;
    }
    if matches!(action, SubtreeAction::Restore { .. })
        && (pattern == ".git" || pattern.starts_with(".git/"))
    {
        return false;
    }
    // A literal ancestor protects its own entry in plain target checks. Only
    // the actual frozen descendants add risks to a subtree check.
    pattern.contains('*')
        || !frozen.iter().any(|other| {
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
        Err(error) => return Some(resolution_denial(ctx, error)),
    };
    // Restores ignore metadata. Keep their declared-frozen ancestor rules too:
    // implicit metadata must not make a caller's frozen root redundant.
    let frozen = frozen_spellings(ctx, !matches!(action, SubtreeAction::Restore { .. }));
    for path in &frozen_paths(ctx, &paths) {
        if let Some(pattern) = frozen.iter().find(|pattern| {
            subtree_frozen_pattern(pattern, &frozen, action) && glob::may_match_below(pattern, path)
        }) {
            let at = place_first(path);
            let frozen_place = place(pattern);
            let reason = match action {
                SubtreeAction::Transfer => format!(
                    "{at} may hold frozen {frozen_place}; a folder copy or move there can overwrite or remove it."
                ),
                SubtreeAction::Remove => format!(
                    "{at} may hold frozen {frozen_place}; a recursive removal can remove it."
                ),
                SubtreeAction::Restore { .. } => format!(
                    "{at} may hold frozen {frozen_place}; a checkout or restore can overwrite it."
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

/// The denial for a write into git's own folder that no frozen path covers. Such a path is
/// outside every step's write list, even when a write-list pattern would match it.
fn git_dir_denial(ctx: &StepContext, path: &str) -> Decision {
    let (reason, next) = match outside_step(ctx, path) {
        Decision::Deny { reason, next } => (reason, next),
        // `outside_step` always denies. Should that change, the `.git` folder stays closed.
        Decision::Allow => (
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

/// Finds each distinct open run anywhere in a caller's parent chain.
pub trait RunLookup {
    /// Run ids and their open steps, in decision order, without duplicate ids.
    /// Refuses a loop or an overlong caller chain, even if a run was found earlier.
    fn runs_for_session(&self, session: &str) -> Result<Vec<(String, StepContext)>, Decision>;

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
                            existing_tests: Default::default(),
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

    /// The pull request recorded by team review, when there is one.
    fn pull_request_number(&self, _run: &str) -> Option<u64> {
        None
    }

    /// Whether `session` may resume its own subagent `agent` with Claude Code's
    /// `SendMessage` in this run's open step (contract 8, "Resuming the run's subagent"),
    /// or the reason that it may not. The default finds none.
    fn resumes_own_agent(&self, _run: &str, _session: &str, _agent: &str) -> Result<(), String> {
        Err("The core does not know this agent as the session's own planner.".into())
    }

    /// The exact command the owner confirmed to run with git hooks in `minimal`,
    /// while the hooks still match the confirmation.
    fn confirmed_hook_command(&self, _run: &str, _session: &str) -> Option<String> {
        None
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
    let multiple = steps.len() > 1;
    let shell = matches!(tool.to_ascii_lowercase().as_str(), "bash" | "shell");
    for (
        run,
        GuardedStep {
            context,
            test_config_repair,
            restore,
            existing_tests,
        },
    ) in steps
    {
        let listed = if shell {
            runs.listed_commands(&run)
        } else {
            Vec::new()
        };
        let number = if shell && context.step == "pull-request" {
            runs.pull_request_number(&run)
        } else {
            None
        };
        let hooks_confirmed = shell
            && context.step == "minimal"
            && args["command"].as_str().is_some_and(|command| {
                runs.confirmed_hook_command(&run, session).as_deref() == Some(command)
            });
        // The pending review restore is an exact line; existing-test checks still apply.
        let decision = crate::restore::check(&context, restore.as_ref(), tool, args)
            .or_else(|| {
                own_agent_resume(&context, tool, args, |agent| {
                    runs.resumes_own_agent(&run, session, agent)
                })
            })
            .unwrap_or_else(|| {
                decide_guarded(
                    &context,
                    &listed,
                    tool,
                    args,
                    number,
                    test_config_repair,
                    hooks_confirmed,
                )
            });
        let decision = match decision {
            Decision::Allow => {
                crate::existing_tests::check(&context.root, &existing_tests, tool, args)
                    .unwrap_or(Decision::Allow)
            }
            denial => denial,
        };
        if let Decision::Deny { reason, mut next } = decision {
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
    }
    Decision::Allow
}

const EVAL_VARIABLE_NEXT: &str =
    "Run the command without ADLC_NEXT_EVAL; only the eval harness sets it.";

fn grant_denial() -> Decision {
    deny(
        "A launch grant is set only by the process that starts the core.".into(),
        "Run the command without ADLC_NEXT_GRANT; ask the person who starts the harness to set it."
            .into(),
    )
}

fn launch_path_denial() -> Decision {
    deny(
        "ADLC_NEXT_REPOS, ADLC_NEXT_SETTINGS and ADLC_NEXT_GH are set only by the process that starts the core.".into(),
        "Run the command without these variables; ask the person who starts the harness to set them.".into(),
    )
}

fn eval_denial(next: &str) -> Decision {
    deny(
        "Eval mode is set only by the process that starts the core.".into(),
        next.into(),
    )
}

/// Whether text that the core puts on its own page holds a signing marker or a
/// reserved signing command on any one line. The render scan reads each argument
/// string whole, so the core's `Approve` button and a link that names `adlc-next`
/// match together. This check reads only the text, line by line.
pub fn page_text_has_signing(text: &str) -> bool {
    text.lines()
        .any(|line| shell::signing_markers(line) || shell::reserved_signing(line))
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
                frozen: vec![],
                harness_owned: vec![],
                scratchpad: None,
            };
            match git_dir_denial(&ctx, "/work/repo/.git/config") {
                Decision::Deny { reason, next } => {
                    assert!(reason.contains("No step writes inside the `.git` folder."));
                    assert!(!next.is_empty());
                }
                Decision::Allow => panic!("the .git folder was opened"),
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
