//! The base test run (contract §6, "The base test run").
//!
//! `adlc-next doctor --run-base-tests` runs the build test command once on the tree at HEAD,
//! before a run starts from it. The result goes to `<git common dir>/adlc-next/base-tests.json`.
//! `start` copies a result whose tree is the run base's tree into the run folder. The build
//! handover for a failed test outside the change then says whether the same test already
//! failed there.
//!
//! The record only reports. It makes no check pass and skips none, and the gate does not
//! read it.
use crate::git::Repo;
use adlc_packs::command::{Exit, Kind, Limits};
use adlc_packs::test_targets::CargoProgress;
use serde_json::{Value, json};
use std::path::{Path, PathBuf};
use std::time::Duration;

/// The record's file name, in the shared state folder and in a run folder.
pub const FILE: &str = "base-tests.json";
/// The full log of the last base test run, in the shared state folder.
const LOG: &str = "base-tests.log";
const SCHEMA: &str = "adlc.base-tests/1";
/// The doctor flag that runs the base tests.
pub(crate) const FLAG: &str = "--run-base-tests";
/// The doctor flag that limits the base tests to the test command for a change to a path.
pub(crate) const SCOPE_FLAG: &str = "--scope";

/// How the base test run ended.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Outcome {
    /// The test command exited with code zero.
    Passed,
    /// The test command exited with another code.
    Failed,
    /// The core stopped the command at its time limit, or a signal ended it.
    Stopped,
}

impl Outcome {
    fn word(self) -> &'static str {
        match self {
            Self::Passed => "passed",
            Self::Failed => "failed",
            Self::Stopped => "stopped",
        }
    }

    fn parse(word: &str) -> Option<Self> {
        [Self::Passed, Self::Failed, Self::Stopped]
            .into_iter()
            .find(|outcome| outcome.word() == word)
    }
}

/// One base test run.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BaseRun {
    /// The commit at HEAD when the command ran.
    pub commit: String,
    /// The tree of that commit.
    pub tree: String,
    /// The test command, as build runs it.
    pub command: String,
    pub outcome: Outcome,
    /// The exit code, when the command exited by itself.
    pub exit: Option<i32>,
    /// How long the command ran, in whole seconds.
    pub seconds: u64,
    /// The failed Cargo test targets. `None` when a failed run named none that the core
    /// can read.
    pub failed: Option<Vec<String>>,
    /// The package of each failed target that the output named with `-p`, as
    /// `(target, package)` pairs, so the notices name the crate that failed.
    pub packages: Vec<(String, String)>,
    /// The Node major version that a failed test said it needs, when the log holds the
    /// message of a test that checks the Node version (`needs Node <n> or newer`).
    pub needs_node: Option<u64>,
    /// The paths of `--scope`, when they selected a `test.scopes` command and not
    /// `test.command`. Such a run tested only that scope.
    pub paths: Option<Vec<String>>,
}

/// Whether `path` can stand in a record and inside backticks in a notice.
fn scope_path(path: &str) -> bool {
    !path.is_empty() && path.len() <= 500 && !path.chars().any(|ch| ch == '`' || ch.is_control())
}

impl BaseRun {
    fn to_json(&self) -> Value {
        json!({
            "schema": SCHEMA,
            "commit": self.commit,
            "tree": self.tree,
            "command": self.command,
            "outcome": self.outcome.word(),
            "exit": self.exit,
            "seconds": self.seconds,
            "failed": self.failed,
            "packages": self
                .packages
                .iter()
                .map(|(target, package)| json!({"target": target, "package": package}))
                .collect::<Vec<_>>(),
            "needs_node": self.needs_node,
            "paths": self.paths,
        })
    }

    fn from_json(value: &Value) -> Option<Self> {
        if value["schema"] != SCHEMA {
            return None;
        }
        let id = |key: &str| -> Option<String> {
            let id = value[key].as_str()?;
            adlc_evidence::object_id(id).then(|| id.to_string())
        };
        let failed = match &value["failed"] {
            Value::Null => None,
            Value::Array(items) => Some(
                items
                    .iter()
                    .map(|item| {
                        item.as_str()
                            .filter(|name| adlc_packs::test_failure::target_name(name))
                            .map(str::to_string)
                    })
                    .collect::<Option<Vec<_>>>()?,
            ),
            _ => return None,
        };
        // Older records have no `packages` and no `needs_node`.
        let name = |item: &Value, key: &str| -> Option<String> {
            item[key]
                .as_str()
                .filter(|name| adlc_packs::test_failure::target_name(name))
                .map(str::to_string)
        };
        let packages = match &value["packages"] {
            Value::Null => Vec::new(),
            Value::Array(items) => items
                .iter()
                .map(|item| Some((name(item, "target")?, name(item, "package")?)))
                .collect::<Option<Vec<_>>>()?,
            _ => return None,
        };
        let needs_node = match &value["needs_node"] {
            Value::Null => None,
            major => Some(major.as_u64().filter(|major| *major <= 999)?),
        };
        // Older records have no `paths`: they ran `test.command`.
        let paths = match &value["paths"] {
            Value::Null => None,
            Value::Array(items) if !items.is_empty() && items.len() <= 64 => Some(
                items
                    .iter()
                    .map(|item| {
                        item.as_str()
                            .filter(|path| scope_path(path))
                            .map(str::to_string)
                    })
                    .collect::<Option<Vec<_>>>()?,
            ),
            _ => return None,
        };
        let command = value["command"].as_str()?;
        if command.is_empty() || command.len() > 1000 || command.chars().any(char::is_control) {
            return None;
        }
        Some(Self {
            commit: id("commit")?,
            tree: id("tree")?,
            command: command.to_string(),
            outcome: Outcome::parse(value["outcome"].as_str()?)?,
            exit: match &value["exit"] {
                Value::Null => None,
                exit => Some(i32::try_from(exit.as_i64()?).ok()?),
            },
            seconds: value["seconds"].as_u64()?,
            failed,
            packages,
            needs_node,
            paths,
        })
    }

    /// The failed targets, when the run failed and named them.
    fn named_failures(&self) -> Option<&[String]> {
        match (self.outcome, &self.failed) {
            (Outcome::Failed, Some(failed)) if !failed.is_empty() => Some(failed),
            _ => None,
        }
    }

    fn short_commit(&self) -> &str {
        &self.commit[..12]
    }

    /// The failed targets for people. A target whose package the output named reads as
    /// Cargo names it, `-p <package> --test <target>`, so `core` of one crate is not taken
    /// for another crate.
    fn targets_text(&self, failed: &[String]) -> String {
        let names: Vec<String> = failed
            .iter()
            .flat_map(|target| {
                let named: Vec<String> = self
                    .packages
                    .iter()
                    .filter(|(name, _)| name == target)
                    .map(|(_, package)| format!("-p {package} --test {target}"))
                    .collect();
                if named.is_empty() {
                    vec![target.clone()]
                } else {
                    named
                }
            })
            .collect();
        backticked(&names)
    }
}

/// The highest Node major version that a test in `log` says it needs, from the message
/// `needs Node <n> or newer` of a test that checks the Node version before it runs `node`.
fn node_requirement(log: &str) -> Option<u64> {
    const NEEDS: &str = "needs Node ";
    let mut needs = None;
    let mut rest = log;
    while let Some(at) = rest.find(NEEDS) {
        rest = &rest[at + NEEDS.len()..];
        let digits = rest.bytes().take_while(u8::is_ascii_digit).count();
        if digits == 0 || digits > 3 || !rest[digits..].starts_with(" or newer") {
            continue;
        }
        let major = rest[..digits].parse::<u64>().ok();
        needs = needs.max(major);
    }
    needs
}

/// The doctor line's sentence for a failure that a test said comes from the Node version.
fn node_cause(major: u64) -> String {
    format!(
        "The log says a test needs Node {major} or newer, so the cause can be the Node version on this machine and not the code. Fix: install Node {major} or newer and put it first on PATH, then run adlc-next doctor {FLAG} again."
    )
}

/// `<git common dir>/adlc-next`, where the shared record lives.
fn shared_dir(common_dir: &Path) -> PathBuf {
    common_dir.join("adlc-next")
}

fn read(path: &Path) -> Option<BaseRun> {
    let bytes = std::fs::read(path).ok()?;
    BaseRun::from_json(&serde_json::from_slice(&bytes).ok()?)
}

/// The run folder's copy of the base test run of its base, when `start` found one.
pub fn for_run(run_dir: &Path) -> Option<BaseRun> {
    read(&run_dir.join(FILE))
}

/// A duration for people: `42 s` or `3 min 5 s`.
pub fn took(seconds: u64) -> String {
    match (seconds / 60, seconds % 60) {
        (0, s) => format!("{s} s"),
        (m, 0) => format!("{m} min"),
        (m, s) => format!("{m} min {s} s"),
    }
}

fn backticked(names: &[String]) -> String {
    names
        .iter()
        .map(|name| format!("`{name}`"))
        .collect::<Vec<_>>()
        .join(", ")
}

/// Why doctor did not run the base tests, as the rest of its line.
fn not_run(what: &str, fix: &str) -> String {
    format!("base-tests: not run: {what}. Fix: {fix}, then run adlc-next doctor {FLAG} again")
}

/// The line that doctor prints before the command starts, so the owner knows what they
/// wait for and for how long at most.
fn start_line(
    command: &str,
    commit: &str,
    limit: Duration,
    last: Option<&BaseRun>,
    scope: &[String],
) -> String {
    let last = last.map_or_else(String::new, |last| {
        format!(" The last base test run here took {}.", took(last.seconds))
    });
    let change = if scope.is_empty() {
        String::new()
    } else {
        format!(" for a change to {}", backticked(scope))
    };
    format!(
        "base-tests: running `{command}` once on HEAD ({}), as build runs it{change}. It stops at the build step limit of {}.{last}",
        &commit[..12],
        took(limit.as_secs())
    )
}

/// How far a stopped command got, as sentences for the doctor line.
fn progress_text(progress: &CargoProgress) -> String {
    let Some(last) = &progress.last_started else {
        return "The output named no Cargo test target that started, so the core cannot say how far the tests got.".into();
    };
    let failed = if progress.failed {
        "a test failed before the stop"
    } else {
        "no failed test was seen before the stop"
    };
    format!(
        "The last test target that started was `{last}`. {} of {} started test targets finished, and {failed}.",
        progress.finished, progress.started
    )
}

/// The line that doctor prints for the finished run. `progress` is how far a stopped
/// command got.
fn result_line(run: &BaseRun, log: &Path, progress: &CargoProgress) -> String {
    let at = format!("in {} on {}", took(run.seconds), run.short_commit());
    let log = log.display();
    match (run.outcome, run.named_failures()) {
        (Outcome::Passed, _) => format!(
            "base-tests: ok (passed {at}; a run that starts from this tree keeps the result)"
        ),
        (Outcome::Failed, Some(failed)) => {
            let fix = run.needs_node.map_or_else(
                || format!("Fix: fix these tests on the base branch in a separate pull request, or fix this machine or its setup, then run adlc-next doctor {FLAG} again."),
                node_cause,
            );
            format!(
                "base-tests: failed {at}: test targets {} already fail before any change. A run that starts from this tree names them at start and in its build handover. {fix} Log: {log}",
                run.targets_text(failed)
            )
        }
        (Outcome::Failed, None) => {
            let cause = run
                .needs_node
                .map_or_else(String::new, |major| format!(" {}", node_cause(major)));
            format!(
                "base-tests: failed {at} with exit code {}, and the output named no failed test target that the core can read.{cause} Check: read the log {log}",
                run.exit.unwrap_or_default()
            )
        }
        (Outcome::Stopped, _) => {
            let smaller = if run.paths.is_none() {
                format!(
                    " To test only what build runs for a change, run adlc-next doctor {FLAG} {SCOPE_FLAG} <path>."
                )
            } else {
                String::new()
            };
            format!(
                "base-tests: stopped {at}: the command hit its time limit or ended by a signal, so the tests after the stop never ran. {} A build step has the same limit.{smaller} Check: read the log {log}",
                progress_text(progress)
            )
        }
    }
}

/// Runs the build test command once on the tree at HEAD and records the result, for
/// `doctor --run-base-tests`. With `scope` paths, it runs the test command that build
/// selects for a change to those paths instead. Writes the start line before the command
/// runs.
pub(crate) fn doctor(
    repo: &Repo,
    scope: &[String],
    out: &mut impl std::io::Write,
) -> std::io::Result<()> {
    // A core that runs inside another core's heavy check takes no machine lock (§13).
    // scratch: allow: the machine lock lives in the system temporary folder; no test folder.
    let locks = (!crate::machine_lock::inherited()).then(std::env::temp_dir);
    doctor_with_limit(
        repo,
        scope,
        adlc_packs::steps::STEP_BUDGET,
        locks.as_deref(),
        out,
    )
}

/// The commands to run, in order, and the scope paths when a `test.scopes` command was
/// selected. The selection is the one that build makes for a change to `scope`.
fn commands(repo: &Repo, scope: &[String]) -> Result<(Vec<String>, Option<Vec<String>>), String> {
    let missing = || {
        not_run(
            "the repository sets no test command",
            "set test.command in .adlc/config.json",
        )
    };
    let refused =
        |error: adlc_packs::PackError| not_run(error.message.trim_end_matches('.'), &error.next);
    if scope.is_empty() {
        return match adlc_packs::config::test_command(&repo.top) {
            Ok(Some(command)) => Ok((vec![command], None)),
            Ok(None) => Err(missing()),
            Err(error) => Err(refused(error)),
        };
    }
    if !scope.iter().all(|path| scope_path(path)) {
        return Err(not_run(
            &format!(
                "a {SCOPE_FLAG} path is empty, longer than 500 bytes, or holds a backtick or a control character"
            ),
            &format!("name each path in the repository after {SCOPE_FLAG}"),
        ));
    }
    match adlc_packs::config::select_test_command(&repo.top, scope) {
        Ok(Some(selected)) => {
            let paths = selected.paths.is_some().then(|| scope.to_vec());
            let commands = selected
                .commands()
                .into_iter()
                .map(str::to_string)
                .collect();
            Ok((commands, paths))
        }
        Ok(None) => Err(missing()),
        Err(error) => Err(refused(error)),
    }
}

/// `locks` is the folder of the machine-wide lock of heavy steps, or `None` to run
/// without it.
fn doctor_with_limit(
    repo: &Repo,
    scope: &[String],
    limit: Duration,
    locks: Option<&Path>,
    out: &mut impl std::io::Write,
) -> std::io::Result<()> {
    let (commands, paths) = match commands(repo, scope) {
        Ok(selected) => selected,
        Err(line) => return writeln!(out, "{line}"),
    };
    // Several selected scope commands run as build runs them: in order, and the first that
    // does not pass ends the run.
    let command = commands.join(" && ");
    let Ok(head) = adlc_evidence::subject(&repo.top, "HEAD", None) else {
        return writeln!(
            out,
            "{}",
            not_run("HEAD has no commit", "commit the project first")
        );
    };
    match crate::git::git(
        &repo.top,
        &["status", "--porcelain", "--untracked-files=no"],
    ) {
        Ok(status) if status.trim().is_empty() => {}
        Ok(_) => {
            return writeln!(
                out,
                "{}",
                not_run(
                    "the checkout has uncommitted changes to tracked files, so it is not the tree that a run starts from",
                    "commit or stash them"
                )
            );
        }
        Err(error) => {
            return writeln!(out, "{}", not_run(&error.message, "fix the repository"));
        }
    }
    // The base tests are a test suite: they take the machine-wide lock of heavy
    // steps, so they never run beside another run's build (§13).
    let _machine = match locks.map(|dir| {
        crate::machine_lock::acquire(
            dir,
            "doctor --run-base-tests",
            crate::machine_lock::WAIT_CAP,
            &mut |text| {
                // Say what doctor waits for before the wait starts.
                let _ = writeln!(out, "base-tests: waiting for the machine-wide lock. {text}");
                let _ = out.flush();
            },
        )
    }) {
        Some(Err(refusal)) => {
            return writeln!(
                out,
                "{}",
                not_run(
                    refusal.message.trim_end_matches('.'),
                    "let the other run's step finish"
                )
            );
        }
        Some(Ok(guard)) => guard,
        None => None,
    };
    let dir = shared_dir(&repo.common_dir);
    let record = dir.join(FILE);
    let log = dir.join(LOG);
    writeln!(
        out,
        "{}",
        start_line(
            &command,
            &head.git_commit,
            limit,
            read(&record).as_ref(),
            scope
        )
    )?;
    out.flush()?;
    let _ = std::fs::remove_file(&log);
    let started = std::time::Instant::now();
    let mut last = None;
    for (index, one) in commands.iter().enumerate() {
        // Each later command writes its own log, which goes at the end of the shared one.
        let own_log = if index == 0 {
            log.clone()
        } else {
            dir.join(format!("base-tests-{}.log", index + 1))
        };
        let limits = Limits {
            kind: Kind::Test,
            id: "base-tests".into(),
            timeout: limit.saturating_sub(started.elapsed()),
            tail_bytes: 64 * 1024,
            log: Some(own_log.clone()),
        };
        let ran = match adlc_packs::command::run_test_with_progress(&repo.top, one, &limits) {
            Ok(ran) => ran,
            Err(error) => {
                return writeln!(
                    out,
                    "{}",
                    not_run(error.message.trim_end_matches('.'), &error.next)
                );
            }
        };
        if index > 0 {
            if let Ok(bytes) = std::fs::read(&own_log) {
                use std::io::Write as _;
                let _ = std::fs::OpenOptions::new()
                    .append(true)
                    .open(&log)
                    .and_then(|mut file| file.write_all(&bytes));
            }
            let _ = std::fs::remove_file(&own_log);
        }
        let passed = ran.0.passed();
        last = Some((one, ran));
        if !passed {
            break;
        }
    }
    let Some((ended, (ran, progress))) = last else {
        return Ok(());
    };
    // The result is for the tree at HEAD only when HEAD stayed put while the tests ran.
    match adlc_evidence::subject(&repo.top, "HEAD", None) {
        Ok(now) if now.git_commit == head.git_commit => {}
        now => {
            let now = now.map_or_else(
                |_| "no commit".to_string(),
                |now| now.git_commit[..12].to_string(),
            );
            return writeln!(
                out,
                "base-tests: not recorded: HEAD moved from {} to {now} while the tests ran, so the result belongs to no one tree. Fix: leave HEAD in place until the tests end, then run adlc-next doctor {FLAG} again",
                &head.git_commit[..12]
            );
        }
    }
    let (outcome, exit) = match ran.exit {
        Exit::Code(0) => (Outcome::Passed, Some(0)),
        Exit::Code(code) => (Outcome::Failed, Some(code)),
        Exit::Signal | Exit::TimedOut => (Outcome::Stopped, None),
    };
    let failed = match outcome {
        Outcome::Passed => Some(Vec::new()),
        Outcome::Failed => adlc_packs::test_targets::cargo_failed_test_targets(ended, &ran.tail)
            .filter(|names| {
                names
                    .iter()
                    .all(|name| adlc_packs::test_failure::target_name(name))
            }),
        Outcome::Stopped => None,
    };
    // Only the packages of failed targets count, and only a failed run names a cause.
    let packages = adlc_packs::test_targets::cargo_target_packages(&ran.tail)
        .into_iter()
        .filter(|(target, _)| {
            failed
                .as_ref()
                .is_some_and(|failed| failed.contains(target))
        })
        .collect();
    // The message of a test that checks the Node version can stand far before the tail.
    let needs_node = (outcome == Outcome::Failed)
        .then(|| {
            std::fs::read(&log).map_or_else(
                |_| node_requirement(&ran.tail),
                |bytes| node_requirement(&String::from_utf8_lossy(&bytes)),
            )
        })
        .flatten();
    let run = BaseRun {
        commit: head.git_commit,
        tree: head.git_tree,
        command,
        outcome,
        exit,
        seconds: started.elapsed().as_secs(),
        failed,
        packages,
        needs_node,
        paths,
    };
    if let Err(error) = std::fs::create_dir_all(&dir)
        .and_then(|()| std::fs::write(&record, run.to_json().to_string()))
    {
        return writeln!(
            out,
            "base-tests: warning: cannot write {}: {error}. Fix: make the folder writable, then run adlc-next doctor {FLAG} again",
            record.display()
        );
    }
    writeln!(out, "{}", result_line(&run, &log, &progress))
}

/// At `start`: copies the shared record into the run folder when its tree is the tree of
/// the run base. Returns the start notice when that run did not pass. A missing or other
/// record leaves the run folder without one.
pub(crate) fn adopt(repo: &Repo, run_dir: &Path) -> Option<String> {
    let _ = std::fs::remove_file(run_dir.join(FILE));
    let run = read(&shared_dir(&repo.common_dir).join(FILE))?;
    let base = adlc_packs::changes::base(run_dir).ok()?;
    let tree = crate::git::git_read(
        &repo.top,
        &["rev-parse", "--verify", &format!("{base}^{{tree}}")],
    )
    .ok()?;
    if tree.trim() != run.tree {
        return None;
    }
    std::fs::write(run_dir.join(FILE), run.to_json().to_string()).ok()?;
    start_notice(&run)
}

fn start_notice(run: &BaseRun) -> Option<String> {
    let intro = format!(
        "A base test run on this machine (`adlc-next doctor {FLAG}`, {}) ran `{}` on this run's base",
        took(run.seconds),
        run.command
    );
    let what = match (run.outcome, run.named_failures()) {
        (Outcome::Passed, _) => return None,
        (Outcome::Failed, Some(failed)) => {
            format!(
                "and test targets {} already failed",
                run.targets_text(failed)
            )
        }
        (Outcome::Failed, None) => format!(
            "and it failed with exit code {}",
            run.exit.unwrap_or_default()
        ),
        (Outcome::Stopped, _) => {
            "and it stopped at its time limit or by a signal, so a build step can stop the same way"
                .into()
        }
    };
    let cause = run.needs_node.map_or_else(String::new, |major| {
        format!(
            " Its log says a test needs Node {major} or newer, so the cause can be the Node version on this machine and not the code: installing Node {major} or newer and putting it first on PATH fixes this machine."
        )
    });
    Some(format!(
        "{intro}, {what}.{cause} Tell the owner now, before build work: build passes only when the whole test command passes, and this run cannot fix tests outside its change. Fixing them on the base branch first, or fixing this machine, saves the run."
    ))
}

/// The handover's sentence for failed tests that the run did not freeze or change: whether
/// the base test run of this run's base failed in the same tests.
pub(crate) fn handover_text(run_dir: &Path, untouched: &[String]) -> String {
    let Some(run) = for_run(run_dir) else {
        return format!(
            "No base test run is recorded for this run's base, so the core cannot say whether these tests failed before the change. `adlc-next doctor {FLAG}` records one before the next run starts."
        );
    };
    let ran = format!(
        "The base test run before this run (`adlc-next doctor {FLAG}`, on {}, {})",
        run.short_commit(),
        took(run.seconds)
    );
    let failed: &[String] = match (run.outcome, &run.failed) {
        (Outcome::Stopped, _) => {
            return format!(
                "{ran} stopped before it ended, so the core cannot say whether these tests failed there."
            );
        }
        (Outcome::Failed, None) => {
            return format!(
                "{ran} failed but named no failed test target, so the core cannot say whether these tests failed there."
            );
        }
        (Outcome::Passed, _) => &[],
        (Outcome::Failed, Some(failed)) => failed,
    };
    // A run of one scope cannot say that a test did not fail: it may not have run it.
    let only_scope = run.paths.as_ref().map(|paths| {
        format!(
            "It ran only `{}`, the test command for a change to {}, so the core cannot say whether",
            run.command,
            backticked(paths)
        )
    });
    // A failed unit test has no integration test target that the record can name.
    if untouched.is_empty() {
        if let Some(only_scope) = &only_scope
            && run.outcome == Outcome::Passed
        {
            return format!("{ran} passed. {only_scope} these tests failed there.");
        }
        return if run.outcome == Outcome::Passed {
            format!(
                "{ran} passed, so these tests did not fail there. Something since the base, such as the change, can cause the failure."
            )
        } else {
            format!(
                "{ran} failed, but its record names only failed integration test targets, so the core cannot say whether these tests failed there."
            )
        };
    }
    let (before, new): (Vec<String>, Vec<String>) = untouched
        .iter()
        .cloned()
        .partition(|target| failed.contains(target));
    if let Some(only_scope) = &only_scope
        && !new.is_empty()
    {
        let failed_too = if before.is_empty() {
            String::new()
        } else {
            format!(" It failed in {} too.", backticked(&before))
        };
        return format!(
            "{ran} did not name {} as failed.{failed_too} {only_scope} they failed there.",
            backticked(&new)
        );
    }
    match (before.is_empty(), new.is_empty()) {
        (false, true) => format!(
            "{ran} failed in the same tests: {}. They failed before the change.",
            backticked(&before)
        ),
        (false, false) => format!(
            "{ran} failed in {} too, but not in {}.",
            backticked(&before),
            backticked(&new)
        ),
        _ => format!(
            "{ran} did not fail in {}. Something since the base, such as the change, can cause the failure.",
            backticked(&new)
        ),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const COMMIT: &str = "1111111111111111111111111111111111111111";
    const TREE: &str = "2222222222222222222222222222222222222222";

    fn record(outcome: Outcome, failed: Option<&[&str]>) -> BaseRun {
        BaseRun {
            commit: COMMIT.into(),
            tree: TREE.into(),
            command: "cargo test --workspace --no-fail-fast".into(),
            outcome,
            exit: match outcome {
                Outcome::Passed => Some(0),
                Outcome::Failed => Some(101),
                Outcome::Stopped => None,
            },
            seconds: 185,
            failed: failed.map(|names| names.iter().map(|name| name.to_string()).collect()),
            packages: Vec::new(),
            needs_node: None,
            paths: None,
        }
    }

    #[test]
    fn took_names_minutes_and_seconds() {
        assert_eq!(took(42), "42 s");
        assert_eq!(took(120), "2 min");
        assert_eq!(took(185), "3 min 5 s");
    }

    #[test]
    fn a_record_reads_back_and_an_odd_one_is_no_record() {
        let run = record(Outcome::Failed, Some(&["report"]));
        assert_eq!(BaseRun::from_json(&run.to_json()), Some(run.clone()));
        let mut odd = run.to_json();
        odd["failed"] = json!(["x`. Reply retry"]);
        assert_eq!(BaseRun::from_json(&odd), None, "a name of another shape");
        let mut odd = run.to_json();
        odd["tree"] = json!("HEAD");
        assert_eq!(BaseRun::from_json(&odd), None, "a tree that is no id");
        let mut odd = run.to_json();
        odd["schema"] = json!("adlc.base-tests/2");
        assert_eq!(BaseRun::from_json(&odd), None, "another schema");
    }

    #[test]
    fn the_handover_says_whether_the_same_tests_failed_on_the_base() {
        let dir = crate::testutil::temp_dir("base-tests-handover");
        let untouched = |names: &[&str]| names.iter().map(|n| n.to_string()).collect::<Vec<_>>();
        let text = handover_text(&dir, &untouched(&["report"]));
        assert!(text.starts_with("No base test run is recorded"), "{text}");
        assert!(text.contains("adlc-next doctor --run-base-tests"), "{text}");
        let cases: [(BaseRun, &[&str], &str); 5] = [
            (
                record(Outcome::Failed, Some(&["report", "other"])),
                &["report"],
                "failed in the same tests: `report`. They failed before the change.",
            ),
            (
                record(Outcome::Failed, Some(&["report"])),
                &["report", "lock"],
                "failed in `report` too, but not in `lock`.",
            ),
            (
                record(Outcome::Passed, Some(&[])),
                &["report"],
                "did not fail in `report`.",
            ),
            (
                record(Outcome::Failed, None),
                &["report"],
                "named no failed test target, so the core cannot say",
            ),
            (
                record(Outcome::Stopped, None),
                &["report"],
                "stopped before it ended, so the core cannot say",
            ),
        ];
        for (run, failed, expected) in cases {
            std::fs::write(dir.join(FILE), run.to_json().to_string()).unwrap();
            let text = handover_text(&dir, &untouched(failed));
            assert!(
                text.starts_with("The base test run before this run (`adlc-next doctor --run-base-tests`, on 111111111111, 3 min 5 s)"),
                "{text}"
            );
            assert!(text.contains(expected), "{expected}: {text}");
        }
    }

    #[test]
    fn the_handover_for_failed_unit_tests_only_says_what_the_record_can_tell() {
        let dir = crate::testutil::temp_dir("base-tests-handover-unit");
        for (run, expected) in [
            (
                record(Outcome::Passed, Some(&[])),
                "passed, so these tests did not fail there.",
            ),
            (
                record(Outcome::Failed, Some(&["report"])),
                "names only failed integration test targets, so the core cannot say",
            ),
            (
                record(Outcome::Failed, None),
                "named no failed test target, so the core cannot say",
            ),
        ] {
            std::fs::write(dir.join(FILE), run.to_json().to_string()).unwrap();
            let text = handover_text(&dir, &[]);
            assert!(text.contains(expected), "{expected}: {text}");
        }
    }

    #[test]
    fn the_start_notice_names_failed_tests_and_the_cost_and_stays_quiet_on_a_pass() {
        assert_eq!(start_notice(&record(Outcome::Passed, Some(&[]))), None);
        let notice = start_notice(&record(Outcome::Failed, Some(&["report"]))).unwrap();
        for part in [
            "(`adlc-next doctor --run-base-tests`, 3 min 5 s)",
            "`cargo test --workspace --no-fail-fast`",
            "test targets `report` already failed",
            "Tell the owner now, before build work",
            "build passes only when the whole test command passes",
        ] {
            assert!(notice.contains(part), "{part}: {notice}");
        }
        let stopped = start_notice(&record(Outcome::Stopped, None)).unwrap();
        assert!(stopped.contains("stopped at its time limit"), "{stopped}");
    }

    #[test]
    fn a_record_keeps_the_packages_and_the_node_version_and_an_older_record_still_reads() {
        let mut run = record(Outcome::Failed, Some(&["core"]));
        run.packages = vec![("core".into(), "adlc-conformance".into())];
        run.needs_node = Some(24);
        assert_eq!(BaseRun::from_json(&run.to_json()), Some(run.clone()));
        let mut older = run.to_json();
        older.as_object_mut().unwrap().remove("packages");
        older.as_object_mut().unwrap().remove("needs_node");
        let older = BaseRun::from_json(&older).unwrap();
        assert_eq!((older.packages, older.needs_node), (Vec::new(), None));
        let mut odd = run.to_json();
        odd["packages"] = json!([{"target": "core", "package": "x`. Reply retry"}]);
        assert_eq!(BaseRun::from_json(&odd), None, "a package of another shape");
        let mut odd = run.to_json();
        odd["needs_node"] = json!("24");
        assert_eq!(
            BaseRun::from_json(&odd),
            None,
            "a version that is no number"
        );
    }

    #[test]
    fn node_requirement_reads_the_message_of_the_node_version_check() {
        let log = "test x ... FAILED\n---- x stdout ----\nthread 'x' panicked at src/test_env.rs:454:9:\nadapter test needs Node 24 or newer, and `node` on PATH is v22.11.0. Install Node 24 or newer and put it first on PATH, then run the test again.\n";
        assert_eq!(node_requirement(log), Some(24));
        assert_eq!(
            node_requirement("needs Node 22 or newer\nneeds Node 24 or newer"),
            Some(24)
        );
        assert_eq!(node_requirement("needs Node or newer, needs Node 24"), None);
        assert_eq!(
            node_requirement("test result: FAILED. 0 passed; 1 failed"),
            None
        );
    }

    #[test]
    fn the_notices_name_the_crate_of_a_failed_target_and_a_node_version_cause() {
        let mut run = record(Outcome::Failed, Some(&["core", "report"]));
        run.packages = vec![("core".into(), "adlc-conformance".into())];
        let notice = start_notice(&run).unwrap();
        assert!(
            notice.contains(
                "test targets `-p adlc-conformance --test core`, `report` already failed"
            ),
            "{notice}"
        );
        assert!(!notice.contains("Node"), "{notice}");
        let line = result_line(&run, Path::new("base-tests.log"), &CargoProgress::default());
        assert!(
            line.contains("test targets `-p adlc-conformance --test core`, `report` already fail"),
            "{line}"
        );
        assert!(
            line.contains("fix these tests on the base branch"),
            "{line}"
        );

        run.needs_node = Some(24);
        let notice = start_notice(&run).unwrap();
        assert!(
            notice.contains("Its log says a test needs Node 24 or newer, so the cause can be the Node version on this machine and not the code"),
            "{notice}"
        );
        let line = result_line(&run, Path::new("base-tests.log"), &CargoProgress::default());
        assert!(
            line.contains("The log says a test needs Node 24 or newer, so the cause can be the Node version on this machine and not the code. Fix: install Node 24 or newer and put it first on PATH"),
            "{line}"
        );
        assert!(
            !line.contains("fix these tests on the base branch"),
            "{line}"
        );
        let mut unnamed = record(Outcome::Failed, None);
        unnamed.needs_node = Some(24);
        let line = result_line(
            &unnamed,
            Path::new("base-tests.log"),
            &CargoProgress::default(),
        );
        assert!(line.contains("needs Node 24 or newer"), "{line}");
        assert!(line.contains("Check: read the log"), "{line}");
    }

    fn commit_all(top: &Path, message: &str) {
        crate::testutil::git(top, &["add", "-A"]).unwrap();
        crate::testutil::git(top, &["commit", "-qm", message]).unwrap();
    }

    /// A repository whose committed test command is `command`, with `script` as the
    /// executable file `cargo` at its root.
    fn repo_with(label: &str, command: &str, script: &str) -> (crate::testutil::Scratch, Repo) {
        repo_with_test(label, json!({ "command": command }), script)
    }

    /// As [`repo_with`], with `test` as the whole `test` setting.
    fn repo_with_test(label: &str, test: Value, script: &str) -> (crate::testutil::Scratch, Repo) {
        let top = crate::testutil::temp_repo(label);
        std::fs::create_dir_all(top.join(".adlc")).unwrap();
        std::fs::write(
            top.join(".adlc/config.json"),
            json!({ "test": test }).to_string(),
        )
        .unwrap();
        std::fs::write(top.join("cargo"), script).unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(top.join("cargo"), std::fs::Permissions::from_mode(0o755))
                .unwrap();
        }
        commit_all(&top, "Add the project");
        let repo = crate::git::discover(&top).unwrap();
        (top, repo)
    }

    fn doctor_lines(repo: &Repo, limit: Duration) -> Vec<String> {
        let locks = repo.common_dir.join("machine-lock");
        std::fs::create_dir_all(&locks).unwrap();
        doctor_lines_with(repo, limit, Some(&locks))
    }

    fn doctor_lines_with(repo: &Repo, limit: Duration, locks: Option<&Path>) -> Vec<String> {
        doctor_scope_lines(repo, &[], limit, locks)
    }

    fn doctor_scope_lines(
        repo: &Repo,
        scope: &[&str],
        limit: Duration,
        locks: Option<&Path>,
    ) -> Vec<String> {
        let scope: Vec<String> = scope.iter().map(|path| path.to_string()).collect();
        let mut out = Vec::new();
        doctor_with_limit(repo, &scope, limit, locks, &mut out).unwrap();
        String::from_utf8(out)
            .unwrap()
            .lines()
            .map(str::to_string)
            .collect()
    }

    #[cfg(unix)]
    #[test]
    fn doctor_runs_the_test_command_once_on_head_and_records_the_failed_targets() {
        // The fake names one failed target, in the list that Cargo prints with `--no-fail-fast`.
        let (top, repo) = repo_with(
            "base-tests-doctor",
            "./cargo test --no-fail-fast",
            "#!/bin/sh\necho ran >> runs.txt\necho 'test result: FAILED. 0 passed; 1 failed'\necho 'error: 1 target failed:'\necho '    `--test report`'\nexit 101\n",
        );
        let lines = doctor_lines(&repo, Duration::from_secs(60));
        assert_eq!(lines.len(), 2, "{lines:?}");
        assert!(
            lines[0]
                .starts_with("base-tests: running `./cargo test --no-fail-fast` once on HEAD ("),
            "{lines:?}"
        );
        assert!(
            lines[0].contains("It stops at the build step limit of 1 min."),
            "{lines:?}"
        );
        assert!(!lines[0].contains("The last base test run"), "{lines:?}");
        assert!(lines[1].starts_with("base-tests: failed in "), "{lines:?}");
        assert!(
            lines[1].contains("test targets `report` already fail before any change"),
            "{lines:?}"
        );
        assert!(lines[1].contains("base-tests.log"), "{lines:?}");
        assert_eq!(
            std::fs::read_to_string(top.join("runs.txt")).unwrap(),
            "ran\n"
        );
        let run = read(&repo.common_dir.join("adlc-next").join(FILE)).unwrap();
        assert_eq!(run.outcome, Outcome::Failed);
        assert_eq!(run.exit, Some(101));
        assert_eq!(run.failed, Some(vec!["report".to_string()]));
        let head = adlc_evidence::subject(&repo.top, "HEAD", None).unwrap();
        assert_eq!((run.commit, run.tree), (head.git_commit, head.git_tree));

        // A second run names how long the last one took, before it starts.
        let again = doctor_lines(&repo, Duration::from_secs(60));
        assert!(
            again[0].contains("The last base test run here took "),
            "{again:?}"
        );

        // `start` copies the record of the run base's tree, and the notice names the tests.
        let run_dir = crate::testutil::temp_dir("base-tests-run");
        adlc_packs::changes::record_base(&repo.top, &run_dir).unwrap();
        let notice = adopt(&repo, &run_dir).unwrap();
        assert!(
            notice.contains("test targets `report` already failed"),
            "{notice}"
        );
        assert_eq!(
            for_run(&run_dir).unwrap().failed,
            Some(vec!["report".into()])
        );
        // A run from another tree gets no copy, and an old copy goes.
        std::fs::write(top.join("other.txt"), "x").unwrap();
        commit_all(&top, "Change the tree");
        adlc_packs::changes::record_base(&repo.top, &run_dir).unwrap();
        assert_eq!(adopt(&repo, &run_dir), None);
        assert_eq!(for_run(&run_dir), None);
    }

    #[cfg(unix)]
    #[test]
    fn doctor_names_the_crate_of_the_failed_target_and_the_node_version_it_needs() {
        // The fake fails a target of another crate because a test needs a newer Node, and
        // prints that message long before the end, as libtest does.
        let (_top, repo) = repo_with(
            "base-tests-node",
            "./cargo test --workspace --no-fail-fast",
            "#!/bin/sh\necho \"thread 'adapter' panicked at src/test_env.rs:454:9:\"\necho 'adapter needs Node 24 or newer, and `node` on PATH is v22.11.0. Install Node 24 or newer and put it first on PATH, then run the test again.'\ni=0; while [ $i -lt 3000 ]; do echo \"test filler_$i ... ok with a long line of output that fills the tail\"; i=$((i+1)); done\necho 'error: test failed, to rerun pass `-p adlc-conformance --test core`'\necho 'error: 1 target failed:'\necho '    `-p adlc-conformance --test core`'\nexit 101\n",
        );
        let lines = doctor_lines(&repo, Duration::from_secs(60));
        assert_eq!(lines.len(), 2, "{lines:?}");
        assert!(
            lines[1].contains("test targets `-p adlc-conformance --test core` already fail"),
            "{lines:?}"
        );
        assert!(
            lines[1].contains("The log says a test needs Node 24 or newer"),
            "{lines:?}"
        );
        let run = read(&repo.common_dir.join("adlc-next").join(FILE)).unwrap();
        assert_eq!(run.failed, Some(vec!["core".to_string()]));
        assert_eq!(
            run.packages,
            vec![("core".to_string(), "adlc-conformance".to_string())]
        );
        assert_eq!(run.needs_node, Some(24));

        let run_dir = crate::testutil::temp_dir("base-tests-node-run");
        adlc_packs::changes::record_base(&repo.top, &run_dir).unwrap();
        let notice = adopt(&repo, &run_dir).unwrap();
        assert!(
            notice.contains("test targets `-p adlc-conformance --test core` already failed"),
            "{notice}"
        );
        assert!(notice.contains("needs Node 24 or newer"), "{notice}");
    }

    #[cfg(unix)]
    #[test]
    fn doctor_records_a_pass_and_a_stop_at_the_limit() {
        let (top, repo) = repo_with("base-tests-pass", "./cargo test", "#!/bin/sh\nexit 0\n");
        let lines = doctor_lines(&repo, Duration::from_secs(60));
        assert!(
            lines[1].starts_with("base-tests: ok (passed in "),
            "{lines:?}"
        );
        let run_dir = crate::testutil::temp_dir("base-tests-pass-run");
        adlc_packs::changes::record_base(&repo.top, &run_dir).unwrap();
        assert_eq!(adopt(&repo, &run_dir), None, "a pass adds no notice");
        assert_eq!(for_run(&run_dir).unwrap().outcome, Outcome::Passed);

        std::fs::write(top.join("cargo"), "#!/bin/sh\nsleep 30\n").unwrap();
        commit_all(&top, "Make the tests slow");
        let lines = doctor_lines(&repo, Duration::from_secs(1));
        assert!(lines[1].starts_with("base-tests: stopped in "), "{lines:?}");
        assert!(
            lines[1].contains("A build step has the same limit"),
            "{lines:?}"
        );
        let run = read(&repo.common_dir.join("adlc-next").join(FILE)).unwrap();
        assert_eq!(
            (run.outcome, run.exit, run.failed),
            (Outcome::Stopped, None, None)
        );
    }

    #[test]
    fn doctor_runs_nothing_without_a_test_command_or_on_a_changed_checkout() {
        let (top, repo) = repo_with(
            "base-tests-dirty",
            "./cargo test",
            "#!/bin/sh\necho ran >> runs.txt\n",
        );
        std::fs::write(top.join("cargo"), "#!/bin/sh\necho changed >> runs.txt\n").unwrap();
        let lines = doctor_lines(&repo, Duration::from_secs(60));
        assert_eq!(lines.len(), 1, "{lines:?}");
        assert!(
            lines[0].starts_with("base-tests: not run: the checkout has uncommitted changes"),
            "{lines:?}"
        );
        assert!(
            lines[0].ends_with("run adlc-next doctor --run-base-tests again"),
            "{lines:?}"
        );
        std::fs::write(top.join(".adlc/config.json"), "{}").unwrap();
        commit_all(&top, "Drop the test command");
        let lines = doctor_lines(&repo, Duration::from_secs(60));
        assert!(
            lines[0].starts_with("base-tests: not run: the repository sets no test command"),
            "{lines:?}"
        );
        assert!(!top.join("runs.txt").exists());
        assert!(!repo.common_dir.join("adlc-next").join(FILE).exists());
    }

    #[cfg(unix)]
    #[test]
    fn doctor_records_nothing_when_head_moves_while_the_tests_run() {
        // The test command commits through the git of this process, which reads its environment.
        if adlc_conformance::test_env::in_git_isolated_child() {
            return;
        }
        let (_top, repo) = repo_with(
            "base-tests-moved",
            "./cargo test",
            "#!/bin/sh\ngit commit -q --allow-empty -m moved\nexit 0\n",
        );
        let before = adlc_evidence::subject(&repo.top, "HEAD", None).unwrap();
        let lines = doctor_lines(&repo, Duration::from_secs(60));
        assert_eq!(lines.len(), 2, "{lines:?}");
        assert!(
            lines[1].starts_with(&format!(
                "base-tests: not recorded: HEAD moved from {} to ",
                &before.git_commit[..12]
            )),
            "{lines:?}"
        );
        assert!(
            lines[1].ends_with("run adlc-next doctor --run-base-tests again"),
            "{lines:?}"
        );
        assert!(!repo.common_dir.join("adlc-next").join(FILE).exists());
    }

    #[cfg(unix)]
    #[test]
    fn doctor_waits_for_the_machine_lock_of_heavy_steps() {
        let (top, repo) = repo_with(
            "base-tests-lock",
            "./cargo test",
            "#!/bin/sh\necho ran >> runs.txt\nexit 0\n",
        );
        let locks = repo.common_dir.join("machine-lock");
        std::fs::create_dir_all(&locks).unwrap();
        let held =
            crate::machine_lock::acquire(&locks, "T-other at build", Duration::ZERO, &mut |_| {})
                .unwrap()
                .unwrap();
        let release = std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(300));
            drop(held);
        });
        let lines = doctor_lines_with(&repo, Duration::from_secs(60), Some(&locks));
        release.join().unwrap();
        assert!(
            lines[0].starts_with("base-tests: waiting for the machine-wide lock."),
            "{lines:?}"
        );
        assert!(lines[0].contains("T-other at build"), "{lines:?}");
        assert!(lines[2].starts_with("base-tests: ok"), "{lines:?}");
        assert_eq!(
            std::fs::read_to_string(top.join("runs.txt")).unwrap(),
            "ran\n"
        );
    }

    #[test]
    fn the_progress_text_names_the_last_target_the_finished_count_and_a_failure() {
        let mut progress = CargoProgress::of(
            "     Running unittests src/lib.rs (target/debug/deps/demo-1)\ntest result: ok. 1 passed; 0 failed\n     Running tests/slow.rs (target/debug/deps/slow-2)\n",
        );
        assert_eq!(
            progress_text(&progress),
            "The last test target that started was `tests/slow.rs (target/debug/deps/slow-2)`. 1 of 2 started test targets finished, and no failed test was seen before the stop."
        );
        progress.line("test slow::one ... FAILED");
        assert!(
            progress_text(&progress).ends_with("and a test failed before the stop."),
            "{}",
            progress_text(&progress)
        );
        assert_eq!(
            progress_text(&CargoProgress::default()),
            "The output named no Cargo test target that started, so the core cannot say how far the tests got."
        );
    }

    #[test]
    fn the_handover_of_a_scoped_base_run_never_says_that_a_test_did_not_fail() {
        let dir = crate::testutil::temp_dir("base-tests-handover-scoped");
        let mut run = record(Outcome::Passed, Some(&[]));
        run.command = "cargo test -p demo".into();
        run.paths = Some(vec!["crates/demo/src/lib.rs".into()]);
        assert_eq!(BaseRun::from_json(&run.to_json()), Some(run.clone()));
        let only = "It ran only `cargo test -p demo`, the test command for a change to `crates/demo/src/lib.rs`, so the core cannot say whether";
        std::fs::write(dir.join(FILE), run.to_json().to_string()).unwrap();
        let text = handover_text(&dir, &["report".into()]);
        assert!(text.contains("did not name `report` as failed."), "{text}");
        assert!(text.contains(only), "{text}");
        assert!(!text.contains("did not fail"), "{text}");
        let text = handover_text(&dir, &[]);
        assert!(text.contains(only), "{text}");
        assert!(!text.contains("did not fail"), "{text}");

        run.outcome = Outcome::Failed;
        run.exit = Some(101);
        run.failed = Some(vec!["report".into()]);
        std::fs::write(dir.join(FILE), run.to_json().to_string()).unwrap();
        let text = handover_text(&dir, &["report".into()]);
        assert!(
            text.contains("failed in the same tests: `report`"),
            "{text}"
        );
        let text = handover_text(&dir, &["report".into(), "lock".into()]);
        assert!(
            text.contains("did not name `lock` as failed. It failed in `report` too."),
            "{text}"
        );
        assert!(text.contains(only), "{text}");

        let mut odd = run.to_json();
        odd["paths"] = json!(["a`b"]);
        assert_eq!(BaseRun::from_json(&odd), None, "a path with a backtick");
        let mut older = run.to_json();
        older.as_object_mut().unwrap().remove("paths");
        assert_eq!(BaseRun::from_json(&older).unwrap().paths, None);
    }

    #[cfg(unix)]
    #[test]
    fn a_stopped_base_run_names_the_last_target_how_many_finished_and_any_failure() {
        // The fake prints Cargo's lines for one finished binary, starts a second and hangs.
        let (_top, repo) = repo_with(
            "base-tests-progress",
            "./cargo test --workspace",
            "#!/bin/sh\necho '     Running unittests src/lib.rs (target/debug/deps/demo-0a1b)' >&2\necho 'test result: ok. 3 passed; 0 failed'\necho '     Running tests/slow.rs (target/debug/deps/slow-2c3d)' >&2\necho 'test slow::first ... FAILED'\nexec sleep 30\n",
        );
        let lines = doctor_lines(&repo, Duration::from_secs(2));
        assert_eq!(lines.len(), 2, "{lines:?}");
        assert!(lines[1].starts_with("base-tests: stopped in "), "{lines:?}");
        for part in [
            "The last test target that started was `tests/slow.rs (target/debug/deps/slow-2c3d)`.",
            "1 of 2 started test targets finished, and a test failed before the stop.",
            "A build step has the same limit.",
            "To test only what build runs for a change, run adlc-next doctor --run-base-tests --scope <path>.",
            "Check: read the log ",
        ] {
            assert!(lines[1].contains(part), "{part}: {lines:?}");
        }
        let run = read(&repo.common_dir.join("adlc-next").join(FILE)).unwrap();
        assert_eq!((run.outcome, run.paths), (Outcome::Stopped, None));
    }

    #[cfg(unix)]
    #[test]
    fn a_scoped_base_run_runs_the_command_that_build_selects_for_the_paths() {
        // The fake writes its arguments, so the test sees which command ran.
        let (_top, repo) = repo_with_test(
            "base-tests-scoped",
            json!({
                "command": "./cargo test --workspace",
                "scopes": [
                    {"paths": ["crates/a/**"], "command": "./cargo test -p a"},
                    {"paths": ["crates/b/**"], "command": "./cargo test -p b"},
                ],
            }),
            "#!/bin/sh\necho \"$*\" >> runs.txt\nexit 0\n",
        );
        let locks = repo.common_dir.join("machine-lock");
        std::fs::create_dir_all(&locks).unwrap();
        let runs = || std::fs::read_to_string(repo.top.join("runs.txt")).unwrap_or_default();
        let shared = repo.common_dir.join("adlc-next").join(FILE);

        let lines = doctor_scope_lines(
            &repo,
            &["crates/a/src/lib.rs"],
            Duration::from_secs(60),
            Some(&locks),
        );
        assert_eq!(lines.len(), 2, "{lines:?}");
        assert!(
            lines[0].starts_with("base-tests: running `./cargo test -p a` once on HEAD ("),
            "{lines:?}"
        );
        assert!(
            lines[0].contains("as build runs it for a change to `crates/a/src/lib.rs`."),
            "{lines:?}"
        );
        assert!(
            lines[1].starts_with("base-tests: ok (passed in "),
            "{lines:?}"
        );
        assert_eq!(runs(), "test -p a\n");
        let run = read(&shared).unwrap();
        assert_eq!(run.command, "./cargo test -p a");
        assert_eq!(run.paths, Some(vec!["crates/a/src/lib.rs".to_string()]));

        // Fail closed: a run that adopts the scoped record never reads it as a whole-suite
        // result. A target outside the scope reads as not known, never as passed.
        let run_dir = crate::testutil::temp_dir("base-tests-scoped-run");
        adlc_packs::changes::record_base(&repo.top, &run_dir).unwrap();
        assert_eq!(adopt(&repo, &run_dir), None, "a pass adds no notice");
        let text = handover_text(&run_dir, &["outside".into()]);
        assert!(
            text.contains("did not name `outside` as failed.")
                && text.contains("so the core cannot say whether they failed there."),
            "{text}"
        );
        assert!(!text.contains("did not fail"), "{text}");
        let text = handover_text(&run_dir, &[]);
        assert!(
            text.contains("so the core cannot say whether these tests failed there."),
            "{text}"
        );
        assert!(!text.contains("did not fail"), "{text}");

        // Paths in two scopes run both commands in config order, as build does.
        let lines = doctor_scope_lines(
            &repo,
            &["crates/b/x.rs", "crates/a/y.rs"],
            Duration::from_secs(60),
            Some(&locks),
        );
        assert!(
            lines[0]
                .starts_with("base-tests: running `./cargo test -p a && ./cargo test -p b` once"),
            "{lines:?}"
        );
        assert_eq!(runs(), "test -p a\ntest -p a\ntest -p b\n");
        assert_eq!(
            read(&shared).unwrap().command,
            "./cargo test -p a && ./cargo test -p b"
        );

        // A path that no scope covers runs test.command, and the record is a whole run.
        let lines =
            doctor_scope_lines(&repo, &["README.md"], Duration::from_secs(60), Some(&locks));
        assert!(
            lines[0].starts_with("base-tests: running `./cargo test --workspace` once"),
            "{lines:?}"
        );
        assert_eq!(read(&shared).unwrap().paths, None);
    }

    #[cfg(unix)]
    #[test]
    fn a_scoped_base_run_stops_at_the_first_command_that_fails() {
        let (_top, repo) = repo_with_test(
            "base-tests-scoped-fail",
            json!({
                "command": "./cargo test --workspace",
                "scopes": [
                    {"paths": ["crates/a/**"], "command": "./cargo test -p a --no-fail-fast"},
                    {"paths": ["crates/b/**"], "command": "./cargo test -p b"},
                ],
            }),
            "#!/bin/sh\necho \"$*\" >> runs.txt\necho 'error: 1 target failed:'\necho '    `-p a --test report`'\nexit 101\n",
        );
        let locks = repo.common_dir.join("machine-lock");
        std::fs::create_dir_all(&locks).unwrap();
        let lines = doctor_scope_lines(
            &repo,
            &["crates/a/x.rs", "crates/b/y.rs"],
            Duration::from_secs(60),
            Some(&locks),
        );
        assert!(
            lines[1].contains("test targets `-p a --test report` already fail"),
            "{lines:?}"
        );
        assert_eq!(
            std::fs::read_to_string(repo.top.join("runs.txt")).unwrap(),
            "test -p a --no-fail-fast\n"
        );
        let lines = doctor_scope_lines(&repo, &["a`b"], Duration::from_secs(60), Some(&locks));
        assert!(
            lines[0].starts_with("base-tests: not run: a --scope path"),
            "{lines:?}"
        );
    }
}
