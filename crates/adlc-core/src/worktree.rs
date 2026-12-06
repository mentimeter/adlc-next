//! New work in its own worktree (contract 7.1, "New work in a worktree").
//!
//! The core decides whether a `/adlc-next <request>` is new work that should move, then creates
//! or reuses a managed worktree. The adapter cannot move a session yet, so the reply hands the
//! owner a command that opens the harness there with the request.

use crate::settings::WorktreeMode;
use crate::state::{self, RunStatus};
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

/// The file in a worktree's own git folder that marks it as made by adlc-next.
pub const MARKER: &str = "adlc-next-worktree";
/// A handed-off worktree stays reserved this long while no run has started in it.
pub const HOLD: Duration = Duration::from_secs(12 * 60 * 60);
/// The longest wait for `git fetch` of origin's default branch.
pub const FETCH_LIMIT: Duration = Duration::from_secs(20);

mod carry;
pub mod choice;

pub use carry::carried;

/// Why a request runs where the session is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Here {
    /// `worktree.mode` is `off`.
    Off,
    /// The folder is not in a git checkout.
    NoRepository,
    /// The session already works in a linked worktree.
    LinkedWorktree,
    /// HEAD is detached.
    Detached,
    /// The branch has an open run.
    OpenRun,
    /// There is no local ref of origin's default branch.
    NoOrigin,
    /// Eval mode never moves a run.
    Eval,
    /// Creating, reusing or filling the worktree failed. The text says why.
    Failed,
}

/// What a hand-off moves.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Work {
    /// New work: a worktree at the latest origin default branch.
    New,
    /// The current branch: a worktree on that branch, with its uncommitted changes.
    ThisBranch,
}

/// The one question the core asks before it moves a request.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Choice {
    /// `worktree.mode` is `ask`: run here, or as new work in a worktree.
    HereOrNew,
    /// The request does not say whether it is for this branch or new work.
    BranchOrNew,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HandOff {
    pub path: PathBuf,
    pub reused: bool,
    /// Origin's default branch for new work, or the carried branch.
    pub branch: String,
    /// The commit that the worktree has checked out.
    pub base: String,
    /// Set when the fetch of origin's default branch failed.
    pub notice: Option<String>,
    /// True when the worktree holds the session's branch and its uncommitted changes.
    pub carried: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Decision {
    Here(Here, Option<String>),
    HandOff(HandOff),
    Ask(Choice),
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
struct Marker {
    /// Seconds since the Unix epoch when the core last handed the worktree off.
    claimed: u64,
    /// The commit that the hand-off checked out.
    base: String,
    /// Set when the hand-off carried a branch and its changes.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    carried: Option<Carried>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
struct Carried {
    branch: String,
    request: String,
}

/// One worktree that adlc-next made.
#[derive(Debug, Clone)]
pub struct Managed {
    /// The worktree's own folder in the shared git folder.
    admin: PathBuf,
    pub path: PathBuf,
    marker: Option<Marker>,
}

/// The state that lets a request move.
struct Facts {
    repo: crate::git::Repo,
    branch: String,
    /// Origin's default branch, for example `main`.
    default: String,
}

fn facts(cwd: &Path) -> Result<Facts, Here> {
    let repo = crate::git::discover(cwd).map_err(|_| Here::NoRepository)?;
    // A linked worktree, or a submodule, has a `.git` file instead of a folder.
    if !repo.top.join(".git").is_dir() {
        return Err(Here::LinkedWorktree);
    }
    let branch = repo.branch.clone().ok_or(Here::Detached)?;
    let default = default_branch(&repo.top).ok_or(Here::NoOrigin)?;
    if state::find_run(&repo.common_dir, &branch).is_some_and(|run| run.status == RunStatus::Open) {
        return Err(Here::OpenRun);
    }
    Ok(Facts {
        repo,
        branch,
        default,
    })
}

/// Reads whether a request on a branch other than the default says what it is for. Only
/// complete, plain directions count. Anything else is unclear, and the core asks.
pub fn about(request: &str) -> Option<Work> {
    let text = request
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
        .to_ascii_lowercase();
    let text = text.strip_suffix('.').unwrap_or(&text);
    match text {
        "this branch"
        | "continue"
        | "continue this branch"
        | "continue on this branch"
        | "finish this"
        | "finish this branch"
        | "keep working on this branch" => return Some(Work::ThisBranch),
        "new work" => return Some(Work::New),
        _ => {}
    }
    use crate::existing_work::relation::{Relation, directive};
    match directive(request)? {
        Relation::Related => Some(Work::ThisBranch),
        Relation::Unrelated => Some(Work::New),
        Relation::Unclear => None,
    }
}

/// Decides where a new request runs and prepares the worktree for a hand-off.
pub fn decide(cwd: &Path, mode: WorktreeMode, request: &str, now: u64) -> Decision {
    if mode == WorktreeMode::Off {
        return Decision::Here(Here::Off, None);
    }
    let facts = match facts(cwd) {
        Ok(facts) => facts,
        Err(here) => return Decision::Here(here, None),
    };
    if mode == WorktreeMode::Ask {
        return Decision::Ask(Choice::HereOrNew);
    }
    let work = if facts.branch == facts.default {
        Work::New
    } else {
        match about(request) {
            Some(work) => work,
            None => return Decision::Ask(Choice::BranchOrNew),
        }
    };
    act(&facts, work, mode, request, now)
}

/// Moves a request as `work` after the owner chose it. The checks of `decide` run again.
pub fn hand_off_as(
    cwd: &Path,
    work: Work,
    mode: WorktreeMode,
    request: &str,
    now: u64,
) -> Decision {
    if mode == WorktreeMode::Off {
        return Decision::Here(Here::Off, None);
    }
    match facts(cwd) {
        Ok(facts) => act(&facts, work, mode, request, now),
        Err(here) => Decision::Here(here, None),
    }
}

fn act(facts: &Facts, work: Work, mode: WorktreeMode, request: &str, now: u64) -> Decision {
    let result = match work {
        Work::New => new_work(&facts.repo, &facts.default, mode, now),
        Work::ThisBranch => carry::hand_off(&facts.repo, &facts.branch, mode, request, now),
    };
    match result {
        Ok(hand_off) => Decision::HandOff(hand_off),
        Err(why) => Decision::Here(Here::Failed, Some(why)),
    }
}

/// Takes the lock that serializes hand-offs in one repository.
fn lock(repo: &crate::git::Repo) -> Result<crate::file_lock::Held, String> {
    let dir = repo.common_dir.join("adlc-next");
    std::fs::create_dir_all(&dir)
        .map_err(|error| format!("cannot create {}: {error}", dir.display()))?;
    let lock_path = dir.join("worktrees.lock");
    let lock = std::fs::OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .open(&lock_path)
        .map_err(|error| format!("cannot open {}: {error}", lock_path.display()))?;
    lock.lock()
        .map_err(|error| format!("cannot lock {}: {error}", lock_path.display()))?;
    Ok(crate::file_lock::Held::new(lock))
}

fn new_work(
    repo: &crate::git::Repo,
    branch: &str,
    mode: WorktreeMode,
    now: u64,
) -> Result<HandOff, String> {
    let _lock = lock(repo)?;
    let notice = fetch(&repo.top, branch).err().map(|why| {
        format!(
            "Could not fetch origin's {branch} ({why}). The worktree starts from the local origin/{branch}; run git fetch origin there if start reports a stale base."
        )
    });
    let tracking = format!("refs/remotes/origin/{branch}");
    let base = read(
        &repo.top,
        &[
            "rev-parse",
            "--verify",
            "--quiet",
            &format!("{tracking}^{{commit}}"),
        ],
    )
    .ok_or_else(|| format!("cannot read {tracking}"))?;
    // `ask` reuses like `reuse` once the owner chose a worktree.
    if mode != WorktreeMode::New {
        for managed in list(&repo.common_dir) {
            if !idle(&managed, &repo.common_dir, now) {
                continue;
            }
            // The tree is clean, so a detached checkout loses nothing.
            if run_git(&managed.path, &["checkout", "--quiet", "--detach", &base]).is_ok() {
                claim(&managed.admin, &base, now, None)?;
                return Ok(HandOff {
                    path: managed.path,
                    reused: true,
                    branch: branch.into(),
                    base,
                    notice,
                    carried: false,
                });
            }
        }
    }
    let (path, admin) = add(repo, &base)?;
    claim(&admin, &base, now, None)?;
    Ok(HandOff {
        path,
        reused: false,
        branch: branch.into(),
        base,
        notice,
        carried: false,
    })
}

/// Adds a managed worktree with a detached HEAD at `base`. Returns its folder and git folder.
fn add(repo: &crate::git::Repo, base: &str) -> Result<(PathBuf, PathBuf), String> {
    let path = new_path(&repo.top).ok_or("the repository folder has no parent folder")?;
    let text = path
        .to_str()
        .ok_or_else(|| format!("{} is not UTF-8", path.display()))?;
    run_git(
        &repo.top,
        &["worktree", "add", "--quiet", "--detach", text, base],
    )?;
    let admin = read(&path, &["rev-parse", "--absolute-git-dir"])
        .map(PathBuf::from)
        .ok_or_else(|| format!("cannot read the git folder of {}", path.display()))?;
    Ok((path, admin))
}

/// The name of origin's default branch, from its local ref.
fn default_branch(top: &Path) -> Option<String> {
    let reference = match adlc_evidence::default_base(top).ok()? {
        adlc_evidence::DefaultBase::Found(reference) => reference,
        _ => return None,
    };
    let tracking = if reference == "refs/remotes/origin/HEAD" {
        read(top, &["symbolic-ref", "--quiet", reference])?
    } else {
        reference.to_owned()
    };
    tracking
        .strip_prefix("refs/remotes/origin/")
        .filter(|branch| !branch.is_empty() && *branch != "HEAD")
        .map(str::to_owned)
}

/// The first free `<checkout>.worktrees/<n>` folder beside the main checkout.
fn new_path(top: &Path) -> Option<PathBuf> {
    let name = top.file_name()?;
    let mut folder = name.to_os_string();
    folder.push(".worktrees");
    let parent = top.parent()?.join(folder);
    (1..)
        .map(|n| parent.join(n.to_string()))
        .find(|path| std::fs::symlink_metadata(path).is_err())
}

/// The worktrees that adlc-next made, ordered by path.
pub fn list(common_dir: &Path) -> Vec<Managed> {
    let Ok(entries) = std::fs::read_dir(common_dir.join("worktrees")) else {
        return Vec::new();
    };
    let mut found: Vec<_> = entries
        .flatten()
        .filter_map(|entry| {
            let admin = entry.path();
            let marker = std::fs::read_to_string(admin.join(MARKER)).ok()?;
            let gitdir = std::fs::read_to_string(admin.join("gitdir")).ok()?;
            // Git for Windows writes `/` separators; the path is shown in the native form.
            let path = crate::git::native_path(gitdir.trim())
                .parent()?
                .to_path_buf();
            Some(Managed {
                admin,
                path,
                marker: serde_json::from_str(&marker).ok(),
            })
        })
        .collect();
    found.sort_by(|a, b| a.path.cmp(&b.path));
    found
}

/// A worktree is idle when its tree is clean, no run is open on its branch, origin holds its
/// commits and no recent hand-off still waits for a run.
pub fn idle(managed: &Managed, common_dir: &Path, now: u64) -> bool {
    if managed.admin.join("locked").exists() || !managed.path.is_dir() {
        return false;
    }
    let Some(marker) = &managed.marker else {
        return false;
    };
    let Ok(reader) = adlc_evidence::GitReader::open(&managed.path) else {
        return false;
    };
    let mut status = reader.command();
    status.args([
        "status",
        "--porcelain",
        "--untracked-files=normal",
        "--ignore-submodules=none",
    ]);
    match output(&mut status) {
        Some(text) if text.is_empty() => {}
        _ => return false,
    }
    let Some(head) = read(&managed.path, &["rev-parse", "--verify", "--quiet", "HEAD"]) else {
        return false;
    };
    let branch = read(
        &managed.path,
        &["symbolic-ref", "--short", "--quiet", "HEAD"],
    );
    if let Some(branch) = &branch
        && state::find_run(common_dir, branch).is_some_and(|run| run.status == RunStatus::Open)
    {
        return false;
    }
    // A commit that no ref of origin holds is unpushed work.
    match read_text(
        &managed.path,
        &["rev-list", "-n", "1", "HEAD", "--not", "--remotes=origin"],
    ) {
        Some(text) if text.trim().is_empty() => {}
        _ => return false,
    }
    // A hand-off waits for its run: HEAD is still at the hand-off commit, detached or on the
    // carried branch.
    let on_hand_off_branch = match (&branch, &marker.carried) {
        (None, _) => true,
        (Some(branch), Some(carried)) => *branch == carried.branch,
        (Some(_), None) => false,
    };
    let waiting = on_hand_off_branch
        && head == marker.base
        && now.saturating_sub(marker.claimed) < HOLD.as_secs();
    !waiting
}

fn claim(admin: &Path, base: &str, now: u64, carried: Option<Carried>) -> Result<(), String> {
    let marker = Marker {
        claimed: now,
        base: base.into(),
        carried,
    };
    let text = serde_json::to_string(&marker).expect("serializable marker");
    let path = admin.join(MARKER);
    adlc_evidence::write_atomic(&path, text.as_bytes())
        .map_err(|error| format!("cannot write {}: {error}", path.display()))
}

fn fetch(top: &Path, branch: &str) -> Result<(), String> {
    let mut command = adlc_evidence::git_publish_command(top).map_err(|error| error.message)?;
    command
        .args([
            "fetch",
            "--quiet",
            "--no-tags",
            "origin",
            &format!("+refs/heads/{branch}:refs/remotes/origin/{branch}"),
        ])
        .env("GIT_TERMINAL_PROMPT", "0")
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    let start = Instant::now();
    let mut child = command.spawn().map_err(|error| error.to_string())?;
    loop {
        match child.try_wait() {
            Ok(Some(status)) if status.success() => return Ok(()),
            Ok(Some(status)) => return Err(format!("git fetch exited with {status}")),
            Ok(None) if start.elapsed() < FETCH_LIMIT => {
                std::thread::sleep(Duration::from_millis(20));
            }
            Ok(None) => {
                let _ = child.kill();
                let _ = child.wait();
                return Err(format!(
                    "git fetch did not finish within {} s",
                    FETCH_LIMIT.as_secs()
                ));
            }
            Err(error) => return Err(error.to_string()),
        }
    }
}

/// A trusted ref or object read; `None` on failure or empty output.
fn read(dir: &Path, args: &[&str]) -> Option<String> {
    read_text(dir, args)
        .map(|text| text.trim().to_owned())
        .filter(|text| !text.is_empty())
}

fn read_text(dir: &Path, args: &[&str]) -> Option<String> {
    let mut command = adlc_evidence::git_read_command(dir).ok()?;
    command.args(args);
    output(&mut command)
}

fn output(command: &mut Command) -> Option<String> {
    command.stdin(Stdio::null());
    let out = adlc_evidence::git_output(command, &[]).ok()?;
    out.status
        .success()
        .then(|| String::from_utf8(out.stdout).ok())
        .flatten()
}

/// Worktree writes use the person's git, as the person would, so the repository's own
/// checkout hooks run. The global and system attributes files stay out: the core compares the
/// files it writes here with the trusted reader, which reads neither file, so a person's `eol`
/// or `binary` attribute cannot make the copy differ on one computer only.
fn run_git(dir: &Path, args: &[&str]) -> Result<(), String> {
    let mut command = Command::new("git");
    without_global_attributes(&mut command);
    let out = command
        .args(args)
        .current_dir(dir)
        .env("GIT_TERMINAL_PROMPT", "0")
        .stdin(Stdio::null())
        .output()
        .map_err(|error| format!("cannot run git: {error}"))?;
    if out.status.success() {
        Ok(())
    } else {
        Err(format!(
            "git {} failed: {}",
            args.first().copied().unwrap_or_default(),
            String::from_utf8_lossy(&out.stderr).trim()
        ))
    }
}

/// Makes `command`, a git command, read no global or system attributes file. The repository's
/// own `.gitattributes` files and `info/attributes` still apply, as they do for the trusted
/// reader. Place it before the git subcommand.
fn without_global_attributes(command: &mut Command) -> &mut Command {
    command
        .env("GIT_ATTR_NOSYSTEM", "1")
        .arg("-c")
        .arg(if cfg!(windows) {
            "core.attributesFile=NUL"
        } else {
            "core.attributesFile=/dev/null"
        })
}

/// The command that opens OpenCode in `path` with `/adlc-next <request>`. The second value is
/// false when the request cannot go on a command line, so the owner pastes it.
pub fn open_command(path: &Path, request: &str) -> Option<(String, bool)> {
    let folder = path.to_str()?;
    if folder.chars().any(char::is_control) {
        return None;
    }
    fn quote(value: &str) -> String {
        if cfg!(windows) {
            format!("'{}'", value.replace('\'', "''"))
        } else {
            format!("'{}'", value.replace('\'', "'\\''"))
        }
    }
    let carried = !request
        .chars()
        .any(|c| c.is_control() && !matches!(c, '\n' | '\t'));
    let open = if carried {
        format!(
            "opencode --prompt {}",
            quote(&format!("/adlc-next {request}"))
        )
    } else {
        "opencode".into()
    };
    let command = if cfg!(windows) {
        format!("Set-Location -LiteralPath {}; {open}", quote(folder))
    } else {
        format!("cd {} && {open}", quote(folder))
    };
    Some((command, carried))
}

/// The `command` reply text for a hand-off.
pub fn hand_off_text(hand_off: &HandOff, request: &str) -> String {
    let short = &hand_off.base[..hand_off.base.len().min(12)];
    let how = if hand_off.reused { "reused" } else { "created" };
    let mut text = if hand_off.carried {
        format!(
            "This request continues the branch {branch}, so it runs in its own worktree on that branch. Do not call start here. adlc-next {how} {path} on {branch} at {short} and copied the uncommitted changes there. Ignored files, such as .env files and build output, were not copied; copy the ones the work needs to {path} by hand. This checkout keeps its own copy of the changes, with HEAD detached at {short}, so the branch can be checked out in the worktree. Work on in the worktree.",
            branch = hand_off.branch,
            path = hand_off.path.display(),
        )
    } else {
        format!(
            "This request is new work, so it runs in its own worktree. Do not call start here. adlc-next {how} {} at origin's {} ({short}).",
            hand_off.path.display(),
            hand_off.branch
        )
    };
    if let Some(notice) = &hand_off.notice {
        text.push(' ');
        text.push_str(notice);
    }
    match open_command(&hand_off.path, request) {
        Some((command, true)) => text.push_str(&format!(
            "\n\nGive the owner this command word for word. It opens OpenCode there with the request:\n\n{command}\n\nIn OpenChamber, the owner opens that folder and sends /adlc-next with the same request."
        )),
        Some((command, false)) => text.push_str(&format!(
            "\n\nGive the owner this command word for word. It opens OpenCode there:\n\n{command}\n\nThe request holds characters that a command line cannot carry, so the owner sends /adlc-next with the request there."
        )),
        None => text.push_str(
            "\n\nTell the owner to open that folder in OpenCode or OpenChamber and send /adlc-next with the same request there.",
        ),
    }
    text
}

/// The total size of the regular files under `path`, without following links.
pub fn disk_size(path: &Path) -> u64 {
    let mut total = 0;
    let mut stack = vec![path.to_path_buf()];
    while let Some(folder) = stack.pop() {
        let Ok(entries) = std::fs::read_dir(&folder) else {
            continue;
        };
        for entry in entries.flatten() {
            let Ok(metadata) = entry.metadata() else {
                continue;
            };
            if metadata.is_dir() {
                stack.push(entry.path());
            } else if metadata.is_file() {
                total += metadata.len();
            }
        }
    }
    total
}

fn human_size(bytes: u64) -> String {
    const UNITS: [&str; 4] = ["KiB", "MiB", "GiB", "TiB"];
    if bytes < 1024 {
        return format!("{bytes} B");
    }
    let mut value = bytes as f64 / 1024.0;
    let mut unit = 0;
    while value >= 1024.0 && unit + 1 < UNITS.len() {
        value /= 1024.0;
        unit += 1;
    }
    format!("{value:.1} {}", UNITS[unit])
}

/// The `worktrees:` line of `doctor`.
pub fn doctor_line(common_dir: &Path, now: u64) -> String {
    let managed = list(common_dir);
    if managed.is_empty() {
        return "worktrees: none made by adlc-next".into();
    }
    let size: u64 = managed.iter().map(|m| disk_size(&m.path)).sum();
    let idle: Vec<_> = managed
        .iter()
        .filter(|m| idle(m, common_dir, now))
        .map(|m| m.path.display().to_string())
        .collect();
    let idle = if idle.is_empty() {
        "none".into()
    } else {
        idle.join(", ")
    };
    format!(
        "worktrees: {} made by adlc-next, {} on disk; idle: {idle}. Removing them stays your action: git worktree remove <path>",
        managed.len(),
        human_size(size)
    )
}

/// Whole seconds since the Unix epoch.
pub fn now_secs() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |time| time.as_secs())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sizes_read_in_binary_units() {
        assert_eq!(human_size(512), "512 B");
        assert_eq!(human_size(2048), "2.0 KiB");
        assert_eq!(human_size(3 * 1024 * 1024 * 1024), "3.0 GiB");
    }

    #[test]
    fn the_command_carries_the_request_in_one_quoted_word() {
        let (command, carried) =
            open_command(Path::new("/w/repo.worktrees/1"), "Fix the user's\nexport").unwrap();
        assert!(carried);
        if cfg!(windows) {
            assert!(
                command.contains("'/adlc-next Fix the user''s\nexport'"),
                "{command}"
            );
        } else {
            assert_eq!(
                command,
                "cd '/w/repo.worktrees/1' && opencode --prompt '/adlc-next Fix the user'\\''s\nexport'"
            );
        }
        let (command, carried) = open_command(Path::new("/w/1"), "a\u{1b}b").unwrap();
        assert!(!carried);
        assert!(!command.contains("--prompt"), "{command}");
        assert!(open_command(Path::new("/w/\u{7}"), "x").is_none());
    }
}
