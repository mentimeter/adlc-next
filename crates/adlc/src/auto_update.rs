//! Automatic updates between runs (contract §7.1, "Automatic updates").
//!
//! - At `start`, ADLC decides from the update check whether to install a newer release. It
//!   never installs inside the request: it starts `adlc-next __auto-update <tag>` as a detached
//!   process after the reply is ready, and the next request uses the new core.
//! - The install works as the confirmation page's install does: the release checksum, the
//!   version check, the atomic swap with a kept build, and doctor. It asks nothing and removes no
//!   worktree.
//! - The next `start` says once what happened: `Updated to v<x>.`, or why the install failed.

use crate::release_advisories::{Advisory, Kind, Published};
use crate::update::{self, Failure, Release, TempFolder, UpdateLock};
use serde_json::{Value, json};
use std::path::{Path, PathBuf};
use std::time::Duration;

/// The hidden verb that installs one release, in a process of its own.
pub const VERB: &str = "__auto-update";

/// How long ADLC waits after a failed install before it tries the same release again.
pub(crate) const BACKOFF_SECONDS: i64 = 6 * 3600;

/// How long doctor may run after the install.
const DOCTOR_LIMIT: Duration = Duration::from_secs(60);

/// The schema of the state file in the personal state folder.
const STATE_SCHEMA: &str = "adlc.auto-update/1";

/// The state file's name in the personal state folder.
const STATE_FILE: &str = "auto-update.json";

/// What the person and the repository chose, and what this process is.
#[derive(Debug, Clone)]
pub(crate) struct Facts {
    /// `update.auto` and `.adlc/updates.json` turn automatic updates on.
    pub on: bool,
    /// The running core is an official release build: no build commit, and a baked release commit.
    pub release_build: bool,
    /// Something stops every update here: an eval, an empty `ADLC_NEXT_REPOS`, cargo, an npm
    /// install, a link, or a computer that `adlc-next update` refuses.
    pub refused: bool,
    /// The version of the running core.
    pub core: String,
    /// The time now, in Unix seconds.
    pub now: i64,
    /// `waitHours` of `.adlc/updates.json`.
    pub wait_hours: u32,
}

/// What ADLC does at a `start`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Decision {
    /// Something stops every update here, or this ADLC is not a release build.
    Never,
    /// Automatic updates are off.
    Off,
    /// No published release is newer than this ADLC and free of a `bad` advisory.
    NoTarget,
    /// The target waits until its publish time plus the wait.
    Wait(String),
    /// The last install of the target failed less than 6 hours ago.
    Backoff(String),
    /// Install this release, after the reply.
    Install(String),
}

/// The decision for one `start`. `releases` are newest first; `failed` is the last failed
/// target and its time.
pub(crate) fn decide(
    facts: &Facts,
    releases: &[Published],
    advisories: &[Advisory],
    failed: Option<(&str, i64)>,
) -> Decision {
    if facts.refused || !facts.release_build {
        return Decision::Never;
    }
    if !facts.on {
        return Decision::Off;
    }
    let Some(target) = crate::release_advisories::target(&facts.core, releases, advisories) else {
        return Decision::NoTarget;
    };
    // This ADLC has a known problem that the target fixes, or it is below the minimum: no wait.
    let urgent = advisories.iter().any(|advisory| match &advisory.kind {
        Kind::Bad {
            versions,
            fixed_in: Some(fixed),
        } => *fixed == target.version && versions.contains(&facts.core),
        Kind::Bad { .. } => false,
        Kind::Minimum { .. } => crate::release_advisories::names(advisory, &facts.core, true),
    });
    let waited = target.published.is_some_and(|published| {
        facts.now >= published.saturating_add(i64::from(facts.wait_hours) * 3600)
    });
    if !urgent && !waited {
        return Decision::Wait(target.tag.clone());
    }
    if failed.is_some_and(|(tag, at)| {
        tag == target.tag && facts.now.saturating_sub(at) < BACKOFF_SECONDS
    }) {
        return Decision::Backoff(target.tag.clone());
    }
    Decision::Install(target.tag.clone())
}

/// The state file: the last install and the last failure, each with whether a `start` said it.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct State {
    /// The tag, the first line of its notes, and whether a start said it.
    pub installed: Option<(String, Option<String>, bool)>,
    /// The tag, the time, why, and whether a start said it.
    pub failed: Option<(String, i64, String, bool)>,
}

impl State {
    pub(crate) fn read(path: &Path) -> Self {
        let Some(value) = std::fs::read(path)
            .ok()
            .and_then(|bytes| serde_json::from_slice::<Value>(&bytes).ok())
            .filter(|value| value["schema"].as_str() == Some(STATE_SCHEMA))
        else {
            return Self::default();
        };
        let tag = |value: &Value| {
            value["tag"]
                .as_str()
                .filter(|tag| update::is_release_tag(tag))
                .map(str::to_owned)
        };
        let text = |value: &Value| {
            value
                .as_str()
                .map(|text| text.chars().filter(|c| !c.is_control()).take(300).collect())
        };
        Self {
            installed: tag(&value["installed"]).map(|tag| {
                (
                    tag,
                    text(&value["installed"]["notes"]),
                    value["installed"]["said"].as_bool().unwrap_or(true),
                )
            }),
            failed: tag(&value["failed"]).and_then(|tag| {
                Some((
                    tag,
                    value["failed"]["at"].as_i64()?,
                    text(&value["failed"]["why"]).unwrap_or_default(),
                    value["failed"]["said"].as_bool().unwrap_or(true),
                ))
            }),
        }
    }

    pub(crate) fn write(&self, path: &Path) {
        let value = json!({
            "schema": STATE_SCHEMA,
            "installed": self.installed.as_ref().map(|(tag, notes, said)| json!({"tag": tag, "notes": notes, "said": said})),
            "failed": self.failed.as_ref().map(|(tag, at, why, said)| json!({"tag": tag, "at": at, "why": why, "said": said})),
        });
        if let Some(folder) = path.parent()
            && std::fs::create_dir_all(folder).is_ok()
        {
            let _ = adlc_evidence::write_atomic(path, value.to_string().as_bytes());
        }
    }

    /// The notice that a `start` shows once, and the state after it. `core` is the running
    /// version: an install notice shows only on the ADLC that it installed.
    pub(crate) fn notice(mut self, core: &str) -> (Option<String>, Self) {
        let mut lines = Vec::new();
        if let Some((tag, notes, said)) = &mut self.installed
            && !*said
            && tag.strip_prefix('v') == Some(core)
        {
            *said = true;
            lines.push(match notes {
                Some(notes) => format!("Updated to {tag}. {notes}"),
                None => format!("Updated to {tag}."),
            });
        }
        if let Some((tag, _, why, said)) = &mut self.failed
            && !*said
        {
            *said = true;
            lines.push(format!(
                "The automatic update to {tag} failed: {why} This core stays installed, and ADLC tries {tag} again after 6 hours."
            ));
        }
        ((!lines.is_empty()).then(|| lines.join(" ")), self)
    }
}

/// The state file in the personal state folder.
fn state_file() -> Option<PathBuf> {
    crate::dashboard::repos::state_folder().map(|folder| folder.join(STATE_FILE))
}

/// What this process is, for the cases where an automatic update never runs.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Process {
    /// The update check may run: no eval run, a personal state folder, and not under cargo.
    pub check_allowed: bool,
    /// The process is an eval process.
    pub eval: bool,
    /// The computer is macOS or Linux.
    pub unix: bool,
    /// The program was started under the name `adlc-next`, not through a link of another name.
    pub named_core: bool,
    /// The binary is in an npm platform package.
    pub npm: bool,
}

impl Process {
    fn current(eval: bool) -> Self {
        Self {
            check_allowed: crate::stale_adlc::check_allowed(eval),
            eval: eval || crate::eval::process_env().is_some(),
            unix: cfg!(unix),
            named_core: update::started_as_core(),
            npm: update::running_exe().map_or(true, |exe| update::installed_by_npm(&exe)),
        }
    }

    /// Whether `adlc-next update` would refuse in this process, or the process must never update:
    /// an eval, an empty `ADLC_NEXT_REPOS` or cargo (as for the update check), a computer other
    /// than macOS or Linux, an npm install, or a program started under another name, such as a
    /// link.
    pub(crate) fn refused(self) -> bool {
        !self.check_allowed || self.eval || !self.unix || !self.named_core || self.npm
    }
}

/// At `start`: the notice of the last automatic update, and the release to install after the
/// reply. The run base's `.adlc/updates.json` and the personal `update.auto` decide.
/// `settings` and `check` are what `start` read once at the run base, for every notice.
pub(crate) fn at_start(
    st: &crate::state::RunState,
    personal: Option<bool>,
    settings: &crate::update_settings::UpdateSettings,
    check: Option<&crate::stale_adlc::Check>,
) -> (Option<String>, Option<String>) {
    if !crate::stale_adlc::check_allowed(st.eval) {
        return (None, None);
    }
    let Some(file) = state_file() else {
        return (None, None);
    };
    let core = crate::version();
    let (notice, state) = State::read(&file).notice(core);
    if notice.is_some() {
        state.write(&file);
    }
    let facts = Facts {
        on: settings.auto_on(personal),
        release_build: crate::build_info::release_build(),
        refused: Process::current(st.eval).refused(),
        core: core.to_owned(),
        now: jiff::Timestamp::now().as_second(),
        wait_hours: settings.wait_hours,
    };
    // Nothing to read when nothing can install.
    if facts.refused || !facts.release_build || !facts.on {
        return (notice, None);
    }
    let Some(check) = check else {
        return (notice, None);
    };
    let failed = state
        .failed
        .as_ref()
        .map(|(tag, at, _, _)| (tag.as_str(), *at));
    let decision = decide(
        &facts,
        check.releases.as_deref().unwrap_or_default(),
        &check.advisories(),
        failed,
    );
    match decision {
        Decision::Install(tag) => (notice, Some(tag)),
        _ => (notice, None),
    }
}

/// Start `adlc-next __auto-update <tag> <repository> <sha256>` as a process of its own, in a
/// neutral working folder, so a relative `PATH` entry cannot name a program of the repository.
/// `<sha256>` is the hash of the installed binary now: the install changes nothing when another
/// install replaced it first. ADLC does not wait for the process: the reply goes out at once.
/// Any failure to start is silent.
pub(crate) fn spawn(top: &Path, tag: &str) {
    if !update::is_release_tag(tag) {
        return;
    }
    let Ok(exe) = update::running_exe() else {
        return;
    };
    let Ok(expected) = update::sha256_file(&exe) else {
        return;
    };
    let mut command = std::process::Command::new(exe);
    command
        .arg(VERB)
        .arg(tag)
        .arg(top)
        .arg(expected)
        .current_dir(std::path::MAIN_SEPARATOR_STR)
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null());
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;
        // Its own process group: a stop of the harness's process group does not stop an
        // install halfway. The atomic rename keeps the binary whole in any case.
        command.process_group(0);
    }
    if let Ok(mut child) = command.spawn() {
        // A long-running `serve` reaps the child when it ends.
        let _ = std::thread::Builder::new().spawn(move || child.wait());
    }
}

/// How long each `gh` and `tar` of an automatic update may run. Nobody watches the install, so a
/// program that hangs must not hold the install lock forever.
const TOOL_LIMIT: Duration = Duration::from_secs(600);

/// The `gh` and `tar` that an automatic update runs, by the trusted lookup: absolute `PATH`
/// folders outside the repository's checkout, owned by the person or the system, and the `gh`
/// that `ADLC_NEXT_GH` names.
pub(crate) fn resolve_tools(
    repo: &Path,
    paths: Vec<PathBuf>,
    explicit_gh: Option<&Path>,
) -> Result<Vec<(&'static str, PathBuf)>, Failure> {
    let failed =
        |error: adlc_base::Error| Failure::new(error.message.trim_end(), error.next.trim_end());
    adlc_base::program::with_working_directory(repo, || {
        let gh = adlc_base::program::trusted_program_on_path(
            "gh",
            repo,
            paths.clone(),
            false,
            explicit_gh,
        )
        .map_err(failed)?;
        let tar = adlc_base::program::trusted_program_on_path("tar", repo, paths, false, None)
            .map_err(failed)?;
        Ok(vec![("gh", gh.executable), ("tar", tar.executable)])
    })
}

/// What one install did.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Done {
    Installed,
    /// Nothing changed, and nothing is said: another install holds the lock or replaced the binary
    /// first, an open run would go back a step or be refused, the new build did not say what it
    /// does with the open runs, the target is not newer, or the last failure is recent.
    Skipped(&'static str),
    /// Nothing changed, or the old core is back. The next `start` says why once.
    Failed(String),
}

/// One install of the release `tag` in place of `exe`.
pub(crate) struct Install<'a> {
    pub tag: &'a str,
    /// The version of the running core.
    pub core: &'a str,
    pub exe: &'a Path,
    /// The SHA-256 of the binary at `exe` when `start` decided. Another binary there means that
    /// another install finished first.
    pub expected: &'a str,
    /// The repository whose open runs the new build must keep.
    pub repo: &'a Path,
    pub state: &'a Path,
    pub now: i64,
    /// The first line of the release notes, from the update check.
    pub notes: Option<String>,
    /// The `gh` and `tar` to run, found by [`resolve_tools`].
    pub tools: &'a dyn Fn() -> Result<Vec<(&'static str, PathBuf)>, Failure>,
    /// How long each `gh` and `tar` may run: [`TOOL_LIMIT`].
    pub limit: Duration,
}

impl Install<'_> {
    pub(crate) fn run(&self) -> Done {
        let mut state = State::read(self.state);
        if state.failed.as_ref().is_some_and(|(tag, at, _, _)| {
            tag == self.tag && self.now.saturating_sub(*at) < BACKOFF_SECONDS
        }) {
            return Done::Skipped("failed recently");
        }
        let done = match self.install() {
            Ok(done) => done,
            Err(failure) => Done::Failed(format!("{} {}", failure.message, failure.next)),
        };
        match &done {
            Done::Installed => {
                state.installed = Some((self.tag.to_owned(), self.notes.clone(), false));
                state.failed = None;
                state.write(self.state);
            }
            Done::Failed(why) => {
                state.failed = Some((self.tag.to_owned(), self.now, why.clone(), false));
                state.write(self.state);
            }
            Done::Skipped(_) => {}
        }
        done
    }

    fn install(&self) -> Result<Done, Failure> {
        // Another install holds the lock: it wins, and this one says nothing.
        let Some(_lock) = UpdateLock::try_take(self.exe)? else {
            return Ok(Done::Skipped("another install runs"));
        };
        // Another install finished before this one took the lock: its core stays.
        if update::sha256_file(self.exe)? != self.expected {
            return Ok(Done::Skipped("another install replaced the binary"));
        }
        let tools = (self.tools)()?;
        let _pinned = update::Pinned::new(&tools);
        let _limited = update::Limited::new(self.limit);
        let release: Release = update::release_by_tag(self.tag)?;
        // Never an older release, and never the same one.
        if update::compare_versions(&release.version, self.core)
            != Some(std::cmp::Ordering::Greater)
        {
            return Ok(Done::Skipped("not newer"));
        }
        let folder = TempFolder::new()?;
        let fetched = update::fetch_release(&release, &folder.0, &mut |_| {})?;
        update::check_version(&fetched.binary, Some(&release.version))?;
        // The new build must say that it keeps every open run of this repository where it is.
        match crate::update_preview::answer(&fetched.binary, Some(self.repo)) {
            Some(runs) if runs.is_array() && !crate::update_preview::holds_back(&runs) => {}
            Some(runs) if runs.is_array() => {
                return Ok(Done::Skipped("an open run would go back or be refused"));
            }
            _ => {
                return Ok(Done::Skipped(
                    "the new build did not answer about open runs",
                ));
            }
        }
        // A copy of the running build, to put back when doctor fails.
        let old = folder.0.join("previous-adlc-next");
        std::fs::copy(self.exe, &old).map_err(|error| {
            Failure::new(
                format!("Cannot copy the installed adlc-next: {error}."),
                "Check the temporary folder.",
            )
        })?;
        update::swap_checked_for(&fetched.binary, self.exe, &fetched.binary_sha256, self.repo)?;
        // Each doctor writes its log in a folder of its own.
        let doctor_folder = |name: &str| {
            let path = folder.0.join(name);
            std::fs::create_dir(&path).map(|()| path).map_err(|error| {
                Failure::new(
                    format!("Cannot make a folder for doctor's log: {error}."),
                    "Check the temporary folder.",
                )
            })
        };
        let (passed, output) = update::doctor_quiet(self.exe, &doctor_folder("new")?, DOCTOR_LIMIT);
        if passed {
            return Ok(Done::Installed);
        }
        let why: String = output
            .chars()
            .filter(|c| !c.is_control())
            .take(300)
            .collect();
        if let Err(failure) = update::put_back(&old, self.exe) {
            // The new core stays: its doctor must not run again, and the old one is not there.
            return Err(Failure::new(
                format!(
                    "doctor of {} reported a problem: {why} The old core could not be put back: {}",
                    self.tag, failure.message
                ),
                "Run adlc-next doctor.",
            ));
        }
        // The old core's doctor puts its own plugin code back.
        let (old_passed, old_output) =
            update::doctor_quiet(self.exe, &doctor_folder("old")?, DOCTOR_LIMIT);
        Err(if old_passed {
            Failure::new(
                format!("doctor of {} reported a problem: {why}", self.tag),
                "The old core is back.",
            )
        } else {
            let old_why: String = old_output
                .chars()
                .filter(|c| !c.is_control())
                .take(300)
                .collect();
            Failure::new(
                format!(
                    "doctor of {} reported a problem: {why} The old core is back, but its doctor reported a problem too: {old_why}",
                    self.tag
                ),
                "Run adlc-next doctor.",
            )
        })
    }
}

/// The hidden verb `__auto-update <tag> <repository> <sha256>`: install `tag` when this process
/// may. It prints nothing and exits 0, so a detached run leaves no trace but the state file.
pub fn main(args: &[String]) -> i32 {
    let [tag, repo, expected] = args else {
        return 2;
    };
    let repo = Path::new(repo);
    if !update::is_release_tag(tag)
        || !repo.is_absolute()
        || !crate::kept_build::is_sha256(expected)
        || Process::current(false).refused()
        || !crate::build_info::release_build()
    {
        return 0;
    }
    let (Some(state), Ok(exe)) = (state_file(), update::running_exe()) else {
        return 0;
    };
    let tools = || {
        let explicit = crate::github_token::explicit_gh()
            .map_err(|why| Failure::new(format!("{why}."), "Fix ADLC_NEXT_GH."))?;
        resolve_tools(
            repo,
            std::env::split_paths(&std::env::var_os("PATH").unwrap_or_default()).collect(),
            explicit.as_deref(),
        )
    };
    Install {
        tag,
        core: crate::version(),
        exe: &exe,
        expected,
        repo,
        state: &state,
        now: jiff::Timestamp::now().as_second(),
        notes: crate::stale_adlc::release_notes(tag),
        tools: &tools,
        limit: TOOL_LIMIT,
    }
    .run();
    0
}

#[cfg(test)]
#[path = "auto_update_tests.rs"]
mod tests;
