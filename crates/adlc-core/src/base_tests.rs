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
    /// The failed tests by name, as the failed-test lines of the log name them. Empty for a
    /// passed run. `None` when the core read no name, or the record is older than this field.
    pub tests: Option<Vec<String>>,
}

/// The most failed test names that a record keeps.
const TESTS_LIMIT: usize = 200;

/// Whether `name` can stand in a record and inside backticks in a notice.
fn test_name(name: &str) -> bool {
    !name.is_empty() && name.len() <= 512 && !name.chars().any(|ch| ch == '`' || ch.is_control())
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
            "tests": self.tests,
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
        // Older records have no `tests`: the core cannot say which tests failed.
        let tests = match &value["tests"] {
            Value::Null => None,
            Value::Array(items) if items.len() <= TESTS_LIMIT => Some(
                items
                    .iter()
                    .map(|item| {
                        item.as_str()
                            .filter(|name| test_name(name))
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
            tests,
        })
    }

    /// The failed targets, when the run failed and named them.
    fn named_failures(&self) -> Option<&[String]> {
        match (self.outcome, &self.failed) {
            (Outcome::Failed, Some(failed)) if !failed.is_empty() => Some(failed),
            _ => None,
        }
    }

    /// `, in tests `a`, `b`` for the failed tests that the record names, at most ten of them,
    /// or nothing.
    fn tests_text(&self) -> String {
        const SHOWN: usize = 10;
        let Some(tests) = self.tests.as_ref().filter(|tests| !tests.is_empty()) else {
            return String::new();
        };
        let more = match tests.len().saturating_sub(SHOWN) {
            0 => String::new(),
            n => format!(" and {n} more"),
        };
        format!(
            ", in tests {}{more}",
            backticked(&tests[..tests.len().min(SHOWN)])
        )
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
                progress.text()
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
    doctor_with_limit(repo, scope, limit(repo), out)
}

/// The step limit of `build` for a run that starts from this checkout: `test.budgetSeconds`
/// of its config. Doctor runs only on a clean checkout, so the file is the one at HEAD. A
/// config that the reader refuses gives the default; the command selection reports it.
fn limit(repo: &Repo) -> Duration {
    adlc_packs::config::step_budget(&repo.top, None).unwrap_or(adlc_packs::steps::STEP_BUDGET)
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
        return match adlc_packs::config::test_command(&repo.top, adlc_packs::config::At::Worktree) {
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
    match adlc_packs::config::select_test_command(
        &repo.top,
        adlc_packs::config::At::Worktree,
        scope,
    ) {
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

fn doctor_with_limit(
    repo: &Repo,
    scope: &[String],
    limit: Duration,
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

            git_config: Default::default(),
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
        Outcome::Failed => adlc_packs::test_targets::cargo_failed_test_targets(
            ended,
            ran.stderr.as_deref(),
            &ran.tail,
        )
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
    // The message of a test that checks the Node version, and the failed-test lines, can
    // stand far before the tail.
    let full_log = (outcome == Outcome::Failed).then(|| {
        std::fs::read(&log).map_or_else(
            |_| ran.tail.clone(),
            |bytes| String::from_utf8_lossy(&bytes).into_owned(),
        )
    });
    let needs_node = full_log.as_deref().and_then(node_requirement);
    let tests = match outcome {
        Outcome::Passed => Some(Vec::new()),
        Outcome::Failed => {
            let names: Vec<String> =
                adlc_packs::failed_tests::names(full_log.as_deref().unwrap_or(""))
                    .into_iter()
                    .filter(|name| test_name(name))
                    .take(TESTS_LIMIT)
                    .collect();
            (!names.is_empty()).then_some(names)
        }
        Outcome::Stopped => None,
    };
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
        tests,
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

/// The start notice for a base test run of the run base's tree that did not pass. It names
/// the source of the evidence (doctor on this machine, and the commit it ran on) and its
/// scope (the whole test command, or only the command for a change to the `--scope` paths).
fn start_notice(run: &BaseRun) -> Option<String> {
    let intro = format!(
        "A base test run on this machine (`adlc-next doctor {FLAG}` on {}, {}) ran `{}` on the tree of this run's base",
        run.short_commit(),
        took(run.seconds),
        run.command
    );
    // A run of one scope says nothing about the tests outside it.
    let scope = run.paths.as_ref().map_or_else(
        || " It ran the whole test command, as build runs it when no scope applies.".to_string(),
        |paths| {
            format!(
                " It ran only the test command for a change to {}, so it does not show whether other tests fail on this base.",
                backticked(paths)
            )
        },
    );
    let what = match (run.outcome, run.named_failures()) {
        (Outcome::Passed, _) => return None,
        (Outcome::Failed, Some(failed)) => {
            format!(
                "and test targets {} already failed{}",
                run.targets_text(failed),
                run.tests_text()
            )
        }
        (Outcome::Failed, None) => format!(
            "and it failed with exit code {}{}",
            run.exit.unwrap_or_default(),
            run.tests_text()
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
        "{intro}, {what}.{scope}{cause} Tell the owner now, before build work: build passes only when the whole test command passes, and this run cannot fix tests outside its change. Fixing them on the base branch first, or fixing this machine, saves the run."
    ))
}

/// How the available base evidence (local `doctor --run-base-tests` and exact-base required CI)
/// relates to the failed tests of a `build` handover.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum BaseDiagnosisKind {
    /// Local base tests or exact-base CI matched every failed test by name (and target).
    SameNamedTests,
    /// Exact-base required CI failed at check level without naming these exact tests.
    RequiredCiFailed,
    /// Local base tests matched only the integration test target(s), without test names.
    TargetOnly,
    /// Recorded local or CI evidence ran on a different commit than this run's base.
    StaleOrDifferentBase,
    /// Whole local base test run or exact-base required CI passed (or did not fail in these tests).
    PassedOnBase,
    /// No usable exact-base evidence (missing, stopped, scoped-only, incomplete or unavailable).
    MissingOrUnavailable,
}

/// What the base test run and exact-base required CI say about the failed tests of a `build`
/// handover.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct BaseEvidence {
    /// The handover's sentences about the base evidence.
    pub(crate) text: String,
    /// Whether exact-base evidence matched each failed test by name (and target).
    pub(crate) same_tests: bool,
    /// Classification of the combined base evidence, to fit the recommended action.
    pub(crate) kind: BaseDiagnosisKind,
}

impl BaseEvidence {
    fn of(kind: BaseDiagnosisKind, text: String) -> Self {
        Self {
            text,
            same_tests: kind == BaseDiagnosisKind::SameNamedTests,
            kind,
        }
    }
}

/// The base test run of the run in `run_dir`: the run folder's copy (verified against the
/// current run base commit when one is recorded), else the shared record when it ran on the
/// run base's commit, such as one recorded after `start`. Otherwise the kind and sentence
/// that say why the core has none.
fn evidence_run(run_dir: &Path) -> Result<BaseRun, (BaseDiagnosisKind, String)> {
    if let Some(run) = for_run(run_dir) {
        return Ok(run);
    }
    let base = adlc_packs::changes::base(run_dir).ok();
    // The run folder is `<git common dir>/adlc-next/runs/<run>`.
    let shared = run_dir
        .parent()
        .and_then(Path::parent)
        .and_then(|dir| read(&dir.join(FILE)));
    match (shared, base) {
        (Some(run), Some(base)) if run.commit == base => Ok(run),
        (Some(run), base) => {
            let base = base.map_or_else(String::new, |base| {
                format!(" ({})", base.get(..12).unwrap_or(&base))
            });
            Err((
                BaseDiagnosisKind::StaleOrDifferentBase,
                format!(
                    "The recorded base test run ran on {}, not on this run's base{base}, so the core cannot say whether these tests failed before the change. `adlc-next doctor {FLAG}` on the base branch records one for the next run.",
                    run.short_commit()
                ),
            ))
        }
        (None, _) => Err((
            BaseDiagnosisKind::MissingOrUnavailable,
            format!(
                "No base test run is recorded for this run's base, so the core cannot say whether these tests failed before the change. `adlc-next doctor {FLAG}` records one before the next run starts."
            ),
        )),
    }
}

/// Evaluates local `doctor --run-base-tests` evidence alone.
fn local_handover_evidence(run_dir: &Path, targets: &[String], tests: &[String]) -> BaseEvidence {
    let run = match evidence_run(run_dir) {
        Ok(run) => run,
        Err((kind, text)) => return BaseEvidence::of(kind, text),
    };
    let ran = format!(
        "The base test run before this run (`adlc-next doctor {FLAG}`, on {}, {})",
        run.short_commit(),
        took(run.seconds)
    );
    // A run of one scope cannot say that a test did not fail: it may not have run it.
    let only_scope = run.paths.as_ref().map(|paths| {
        format!(
            "It ran only `{}`, the test command for a change to {}, so the core cannot say whether",
            run.command,
            backticked(paths)
        )
    });
    let not_there = "Something since the base, such as the change, can cause the failure.";
    match run.outcome {
        Outcome::Stopped => {
            return BaseEvidence::of(
                BaseDiagnosisKind::MissingOrUnavailable,
                format!(
                    "{ran} stopped before it ended, so the core cannot say whether these tests failed there."
                ),
            );
        }
        // A passed run names no failed test. With integration test targets, the text names
        // them; a failed unit test has none.
        Outcome::Passed => {
            return match (&only_scope, targets.is_empty()) {
                (Some(only_scope), true) => BaseEvidence::of(
                    BaseDiagnosisKind::MissingOrUnavailable,
                    format!("{ran} passed. {only_scope} these tests failed there."),
                ),
                (Some(only_scope), false) => BaseEvidence::of(
                    BaseDiagnosisKind::MissingOrUnavailable,
                    format!(
                        "{ran} did not name {} as failed. {only_scope} they failed there.",
                        backticked(targets)
                    ),
                ),
                (None, true) => BaseEvidence::of(
                    BaseDiagnosisKind::PassedOnBase,
                    format!("{ran} passed, so these tests did not fail there. {not_there}"),
                ),
                (None, false) => BaseEvidence::of(
                    BaseDiagnosisKind::PassedOnBase,
                    format!("{ran} did not fail in {}. {not_there}", backticked(targets)),
                ),
            };
        }
        Outcome::Failed => {}
    }
    // Compare by name when both sides name their failed tests.
    if let Some(base_tests) = run.tests.as_ref().filter(|_| !tests.is_empty()) {
        let (before, new): (Vec<String>, Vec<String>) = tests
            .iter()
            .cloned()
            .partition(|name| base_tests.contains(name));
        if let Some(only_scope) = &only_scope
            && !new.is_empty()
        {
            let failed_too = if before.is_empty() {
                String::new()
            } else {
                format!(" It failed in {} too.", backticked(&before))
            };
            return BaseEvidence::of(
                BaseDiagnosisKind::MissingOrUnavailable,
                format!(
                    "{ran} did not name {} as failed.{failed_too} {only_scope} they failed there.",
                    backticked(&new)
                ),
            );
        }
        // A test of the same name in another target is another test.
        let other_targets: Vec<String> = targets
            .iter()
            .filter(|target| {
                !run.failed
                    .as_ref()
                    .is_some_and(|failed| failed.contains(target))
            })
            .cloned()
            .collect();
        return match (before.is_empty(), new.is_empty()) {
            (false, true) if other_targets.is_empty() => BaseEvidence::of(
                BaseDiagnosisKind::SameNamedTests,
                format!(
                    "{ran} failed in the same tests: {}. They failed before the change.",
                    backticked(&before)
                ),
            ),
            (false, true) => BaseEvidence::of(
                BaseDiagnosisKind::MissingOrUnavailable,
                format!(
                    "{ran} failed in tests of the same names, {}, but not in the test targets {}, so the core cannot say whether the same tests failed there.",
                    backticked(&before),
                    backticked(&other_targets)
                ),
            ),
            (false, false) => BaseEvidence::of(
                BaseDiagnosisKind::PassedOnBase,
                format!(
                    "{ran} failed in {} too, but not in {}. {not_there}",
                    backticked(&before),
                    backticked(&new)
                ),
            ),
            _ => BaseEvidence::of(
                BaseDiagnosisKind::PassedOnBase,
                format!("{ran} did not fail in {}. {not_there}", backticked(&new)),
            ),
        };
    }
    // Without names on both sides, only the targets can match, and they say less.
    let Some(failed) = run.named_failures() else {
        return BaseEvidence::of(
            BaseDiagnosisKind::MissingOrUnavailable,
            format!(
                "{ran} failed but named no failed test target, so the core cannot say whether these tests failed there."
            ),
        );
    };
    // A failed unit test has no integration test target that the record can name.
    if targets.is_empty() {
        return BaseEvidence::of(
            BaseDiagnosisKind::MissingOrUnavailable,
            format!(
                "{ran} failed, but its record names only failed integration test targets, so the core cannot say whether these tests failed there."
            ),
        );
    }
    let (before, new): (Vec<String>, Vec<String>) = targets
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
        return BaseEvidence::of(
            BaseDiagnosisKind::MissingOrUnavailable,
            format!(
                "{ran} did not name {} as failed.{failed_too} {only_scope} they failed there.",
                backticked(&new)
            ),
        );
    }
    let unnamed = "Its record does not name the failed tests, so the core cannot say whether the same tests failed there.";
    match (before.is_empty(), new.is_empty()) {
        (false, true) => BaseEvidence::of(
            BaseDiagnosisKind::TargetOnly,
            format!(
                "{ran} failed in the same test targets: {}. {unnamed}",
                backticked(&before)
            ),
        ),
        (false, false) => BaseEvidence::of(
            BaseDiagnosisKind::TargetOnly,
            format!(
                "{ran} failed in the test targets {} too, but not in {}. {unnamed}",
                backticked(&before),
                backticked(&new)
            ),
        ),
        _ => BaseEvidence::of(
            BaseDiagnosisKind::PassedOnBase,
            format!("{ran} did not fail in {}. {not_there}", backticked(&new)),
        ),
    }
}

/// Evaluates exact-base required-CI evidence (`base-ci.json`), when recorded.
fn ci_handover_evidence(run_dir: &Path, tests: &[String]) -> Option<(BaseDiagnosisKind, String)> {
    let ci = crate::base_ci::for_run(run_dir)?;
    let base = adlc_packs::changes::base(run_dir).ok();
    if let Some(base) = base.as_deref()
        && ci.commit != base
    {
        let base_short = base.get(..12).unwrap_or(base);
        return Some((
            BaseDiagnosisKind::StaleOrDifferentBase,
            format!(
                "Recorded required CI ran on {}, not on this run's base ({base_short}), so it does not show whether this base fails.",
                ci.short_commit()
            ),
        ));
    }
    let scope = ci.scope.label();
    match ci.status {
        crate::base_ci::CiStatus::Failed => {
            let failed_checks: Vec<String> = ci
                .failed_checks()
                .into_iter()
                .map(|c| c.name.clone())
                .collect();
            let checks_text = backticked(&failed_checks);
            let ci_tests = ci.all_failed_tests();
            if !tests.is_empty()
                && !ci_tests.is_empty()
                && tests.iter().all(|name| ci_tests.contains(name))
            {
                return Some((
                    BaseDiagnosisKind::SameNamedTests,
                    format!(
                        "Required CI on this run's exact base (`{}`, {scope}) failed in {checks_text} and named the same failed tests: {}.",
                        ci.short_commit(),
                        backticked(tests)
                    ),
                ));
            }
            Some((
                BaseDiagnosisKind::RequiredCiFailed,
                format!(
                    "Required CI on this run's exact base (`{}`, {scope}) failed in {checks_text}. The CI check result does not confirm whether these exact tests failed there, so an untouched test can still fail because of the change.",
                    ci.short_commit()
                ),
            ))
        }
        crate::base_ci::CiStatus::Passed => Some((
            BaseDiagnosisKind::PassedOnBase,
            format!(
                "Required CI on this run's exact base (`{}`, {scope}: {}) passed. An untouched test can still fail because of the change.",
                ci.short_commit(),
                backticked(&ci.required)
            ),
        )),
        crate::base_ci::CiStatus::Incomplete => Some((
            BaseDiagnosisKind::MissingOrUnavailable,
            format!(
                "Required CI on this run's exact base (`{}`, {scope}) had not finished all required checks, so CI evidence is incomplete.",
                ci.short_commit()
            ),
        )),
        crate::base_ci::CiStatus::Unavailable => {
            let why = ci
                .reason
                .as_deref()
                .map_or_else(String::new, |r| format!(" ({r})"));
            Some((
                BaseDiagnosisKind::MissingOrUnavailable,
                format!(
                    "Remote CI evidence for this run's base (`{}`) was unavailable{why}, so the core cannot read CI results for this base.",
                    ci.short_commit()
                ),
            ))
        }
    }
}

/// The sentence for the required CI result on the run base (`base-ci.json`), when the core
/// has one (contract §6, "Required CI on the run base").
pub(crate) fn ci_result_text(run_dir: &Path, tests: &[String]) -> Option<String> {
    ci_handover_evidence(run_dir, tests).map(|(_, text)| text)
}

/// The handover's evidence for failed tests: combines local `doctor --run-base-tests`
/// (`base-tests.json`) with exact-base required CI (`base-ci.json`), when recorded.
/// `targets` are their integration test targets, and `tests` their names. A match of targets
/// alone or a check-level CI failure never counts as the same named tests.
pub(crate) fn handover_evidence(
    run_dir: &Path,
    targets: &[String],
    tests: &[String],
) -> BaseEvidence {
    let local = local_handover_evidence(run_dir, targets, tests);
    let Some((ci_kind, ci_text)) = ci_handover_evidence(run_dir, tests) else {
        return local;
    };
    let combined_kind = match (local.kind, ci_kind) {
        (BaseDiagnosisKind::SameNamedTests, _) | (_, BaseDiagnosisKind::SameNamedTests) => {
            BaseDiagnosisKind::SameNamedTests
        }
        (BaseDiagnosisKind::PassedOnBase, BaseDiagnosisKind::RequiredCiFailed) => {
            BaseDiagnosisKind::RequiredCiFailed
        }
        (BaseDiagnosisKind::MissingOrUnavailable, other) => other,
        (BaseDiagnosisKind::StaleOrDifferentBase, BaseDiagnosisKind::RequiredCiFailed) => {
            BaseDiagnosisKind::RequiredCiFailed
        }
        (BaseDiagnosisKind::StaleOrDifferentBase, BaseDiagnosisKind::PassedOnBase) => {
            BaseDiagnosisKind::PassedOnBase
        }
        (BaseDiagnosisKind::TargetOnly, BaseDiagnosisKind::RequiredCiFailed) => {
            BaseDiagnosisKind::RequiredCiFailed
        }
        (local_kind, _) => local_kind,
    };
    BaseEvidence::of(combined_kind, format!("{} {ci_text}", local.text))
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
            tests: None,
        }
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
        let mut named = run.clone();
        named.tests = Some(vec!["it::a::b".into()]);
        assert_eq!(BaseRun::from_json(&named.to_json()), Some(named.clone()));
        let mut odd = named.to_json();
        odd["tests"] = json!(["x`. Reply retry"]);
        assert_eq!(
            BaseRun::from_json(&odd),
            None,
            "a test name with a backtick"
        );
        let mut older = named.to_json();
        older.as_object_mut().unwrap().remove("tests");
        assert_eq!(
            BaseRun::from_json(&older).unwrap().tests,
            None,
            "an older record"
        );
    }

    #[test]
    fn the_handover_says_whether_the_same_tests_failed_on_the_base() {
        let names = |names: &[&str]| names.iter().map(|n| n.to_string()).collect::<Vec<_>>();
        let with_tests = |mut run: BaseRun, tests: &[&str]| {
            run.tests = Some(names(tests));
            run
        };
        // The run folder is `<git common dir>/adlc-next/runs/<run>`; the shared record is two
        // folders up. The run base is a commit other than the record's, unless a row says so.
        let root = crate::testutil::temp_dir("base-tests-handover");
        let dir = root.join("runs").join("run");
        std::fs::create_dir_all(&dir).unwrap();
        let other_base = "3".repeat(40);
        let ran = "The base test run before this run (on 111111111111, 3 min 5 s)";
        // Each row: where the record is (`run` folder, `shared` only, or `none`), the run base,
        // the record, the failed targets and test names at build, the expected words, and
        // whether that is the same tests on the base.
        type Row<'a> = (
            &'a str,
            &'a str,
            Option<BaseRun>,
            &'a [&'a str],
            &'a [&'a str],
            &'a str,
            bool,
        );
        let rows: Vec<Row> = vec![
            (
                "none",
                COMMIT,
                None,
                &["report"],
                &[],
                "No base test run is recorded for this run's base",
                false,
            ),
            (
                "shared",
                &other_base,
                Some(record(Outcome::Failed, Some(&["report"]))),
                &["report"],
                &["a::b"],
                "The recorded base test run ran on 111111111111, not on this run's base (333333333333), so the core cannot say",
                false,
            ),
            // A record that doctor wrote after start, on the run base's commit, still counts.
            (
                "shared",
                COMMIT,
                Some(with_tests(
                    record(Outcome::Failed, Some(&["report"])),
                    &["a::b"],
                )),
                &["report"],
                &["a::b"],
                "failed in the same tests: `a::b`. They failed before the change.",
                true,
            ),
            (
                "run",
                &other_base,
                Some(with_tests(
                    record(Outcome::Failed, Some(&["report", "other"])),
                    &["a::b", "c::d"],
                )),
                &["report"],
                &["a::b"],
                "failed in the same tests: `a::b`. They failed before the change.",
                true,
            ),
            // Unit tests have no target: the names alone decide.
            (
                "run",
                COMMIT,
                Some(with_tests(
                    record(Outcome::Failed, Some(&["report"])),
                    &["lock::tests::free"],
                )),
                &[],
                &["lock::tests::free"],
                "failed in the same tests: `lock::tests::free`.",
                true,
            ),
            (
                "run",
                COMMIT,
                Some(with_tests(
                    record(Outcome::Failed, Some(&["report"])),
                    &["a::b"],
                )),
                &["lock"],
                &["a::b"],
                "failed in tests of the same names, `a::b`, but not in the test targets `lock`, so the core cannot say",
                false,
            ),
            (
                "run",
                COMMIT,
                Some(with_tests(
                    record(Outcome::Failed, Some(&["report"])),
                    &["a::b"],
                )),
                &["report"],
                &["a::b", "a::c"],
                "failed in `a::b` too, but not in `a::c`. Something since the base, such as the change, can cause the failure.",
                false,
            ),
            // The same target failed, but another test in it: the change can cause this one.
            (
                "run",
                COMMIT,
                Some(with_tests(
                    record(Outcome::Failed, Some(&["report"])),
                    &["a::other"],
                )),
                &["report"],
                &["a::b"],
                "did not fail in `a::b`. Something since the base, such as the change, can cause the failure.",
                false,
            ),
            // An older record names only targets: a target match is not the same test.
            (
                "run",
                COMMIT,
                Some(record(Outcome::Failed, Some(&["report", "other"]))),
                &["report"],
                &["a::b"],
                "failed in the same test targets: `report`. Its record does not name the failed tests, so the core cannot say whether the same tests failed there.",
                false,
            ),
            (
                "run",
                COMMIT,
                Some(record(Outcome::Failed, Some(&["report"]))),
                &["report", "lock"],
                &[],
                "failed in the test targets `report` too, but not in `lock`.",
                false,
            ),
            (
                "run",
                COMMIT,
                Some(record(Outcome::Passed, Some(&[]))),
                &["report"],
                &["a::b"],
                "did not fail in `report`.",
                false,
            ),
            (
                "run",
                COMMIT,
                Some(record(Outcome::Failed, None)),
                &["report"],
                &[],
                "named no failed test target, so the core cannot say",
                false,
            ),
            (
                "run",
                COMMIT,
                Some(record(Outcome::Stopped, None)),
                &["report"],
                &["a::b"],
                "stopped before it ended, so the core cannot say",
                false,
            ),
        ];
        for (at, base, run, targets, tests, expected, same) in rows {
            let _ = std::fs::remove_file(dir.join(FILE));
            let _ = std::fs::remove_file(root.join(FILE));
            std::fs::write(dir.join("base"), base).unwrap();
            if let Some(run) = &run {
                let path = if at == "run" {
                    dir.join(FILE)
                } else {
                    root.join(FILE)
                };
                std::fs::write(path, run.to_json().to_string()).unwrap();
            }
            let evidence = handover_evidence(&dir, &names(targets), &names(tests));
            assert!(
                evidence.text.contains(expected),
                "{expected}: {}",
                evidence.text
            );
            assert_eq!(evidence.same_tests, same, "{expected}");
            assert!(!evidence.text.contains("machine"), "{}", evidence.text);
            assert!(
                !evidence.text.contains("adlc-next doctor"),
                "{}",
                evidence.text
            );
            if at == "run" || same {
                assert!(evidence.text.starts_with(ran), "{}", evidence.text);
            } else {
                let notice = if at == "none" {
                    "A base test run before the next run starts records one."
                } else {
                    "A base test run on the base branch records one for the next run."
                };
                assert!(
                    evidence.text.contains(notice),
                    "{notice}: {}",
                    evidence.text
                );
            }
        }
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
        assert!(!notice.contains("adlc-next doctor"), "{notice}");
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

    #[test]
    fn doctor_takes_the_build_step_limit_from_the_config() {
        for (test, seconds) in [
            (json!({ "command": "./cargo test" }), 1500),
            (
                json!({ "command": "./cargo test", "budgetSeconds": 300 }),
                300,
            ),
            (
                json!({ "command": "./cargo test", "budgetSeconds": 3600 }),
                3600,
            ),
        ] {
            let (_top, repo) = repo_with_test("base-tests-limit", test, "#!/bin/sh\n");
            assert_eq!(limit(&repo), Duration::from_secs(seconds));
        }
    }

    fn doctor_lines(repo: &Repo, limit: Duration) -> Vec<String> {
        doctor_scope_lines(repo, &[], limit)
    }

    fn doctor_scope_lines(repo: &Repo, scope: &[&str], limit: Duration) -> Vec<String> {
        let scope: Vec<String> = scope.iter().map(|path| path.to_string()).collect();
        let mut out = Vec::new();
        doctor_with_limit(repo, &scope, limit, &mut out).unwrap();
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
            "#!/bin/sh\necho ran >> runs.txt\necho 'test outside::fails ... FAILED'\necho 'test result: FAILED. 0 passed; 1 failed'\necho 'error: 1 target failed:'\necho '    `--test report`'\nexit 101\n",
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
        assert_eq!(run.tests, Some(vec!["outside::fails".to_string()]));
        let head = adlc_evidence::subject(&repo.top, "HEAD", None).unwrap();
        assert_eq!(
            (run.commit, run.tree),
            (head.git_commit.clone(), head.git_tree.clone())
        );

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
            notice.contains("test targets `report` already failed, in tests `outside::fails`"),
            "{notice}"
        );
        // The notice names its source, the commit it ran on, and that it was a whole run.
        let short = &head.git_commit[..12];
        assert!(
            notice.contains(&format!("A base test run on this machine (on {short}, ")),
            "{notice}"
        );
        assert!(!notice.contains("adlc-next doctor"), "{notice}");
        assert!(notice.contains("It ran the whole test command"), "{notice}");
        assert!(!notice.contains("It ran only"), "{notice}");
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

    #[test]
    fn the_progress_text_names_the_last_target_the_finished_count_and_a_failure() {
        let mut progress = CargoProgress::of(
            "     Running unittests src/lib.rs (target/debug/deps/demo-1)\ntest result: ok. 1 passed; 0 failed\n     Running tests/slow.rs (target/debug/deps/slow-2)\n",
        );
        assert_eq!(
            progress.text(),
            "The last test target that started was `tests/slow.rs (target/debug/deps/slow-2)`. 1 of 2 started test targets finished, and no failed test was seen before the stop."
        );
        progress.line("test slow::one ... FAILED");
        assert!(
            progress
                .text()
                .ends_with("and a test failed before the stop."),
            "{}",
            progress.text()
        );
        assert_eq!(
            CargoProgress::default().text(),
            "The output named no Cargo test target that started, so the core cannot say how far the tests got."
        );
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
        let runs = || std::fs::read_to_string(repo.top.join("runs.txt")).unwrap_or_default();
        let shared = repo.common_dir.join("adlc-next").join(FILE);

        let lines = doctor_scope_lines(&repo, &["crates/a/src/lib.rs"], Duration::from_secs(60));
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
        let text = handover_evidence(&run_dir, &["outside".into()], &[]).text;
        assert!(
            text.contains("did not name `outside` as failed.")
                && text.contains("so the core cannot say whether they failed there."),
            "{text}"
        );
        assert!(!text.contains("did not fail"), "{text}");
        let text = handover_evidence(&run_dir, &[], &[]).text;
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
        let lines = doctor_scope_lines(&repo, &["README.md"], Duration::from_secs(60));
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
        let lines = doctor_scope_lines(
            &repo,
            &["crates/a/x.rs", "crates/b/y.rs"],
            Duration::from_secs(60),
        );
        assert!(
            lines[1].contains("test targets `-p a --test report` already fail"),
            "{lines:?}"
        );
        assert_eq!(
            std::fs::read_to_string(repo.top.join("runs.txt")).unwrap(),
            "test -p a --no-fail-fast\n"
        );
        // A run from this base hears that the evidence covers only that scope.
        let run_dir = crate::testutil::temp_dir("base-tests-scoped-fail-run");
        adlc_packs::changes::record_base(&repo.top, &run_dir).unwrap();
        let notice = adopt(&repo, &run_dir).unwrap();
        assert!(
            notice.contains("test targets `-p a --test report` already failed"),
            "{notice}"
        );
        assert!(
            notice.contains("It ran only the test command for a change to `crates/a/x.rs`, `crates/b/y.rs`, so it does not show whether other tests fail on this base."),
            "{notice}"
        );
        assert!(
            !notice.contains("It ran the whole test command"),
            "{notice}"
        );
        let lines = doctor_scope_lines(&repo, &["a`b"], Duration::from_secs(60));
        assert!(
            lines[0].starts_with("base-tests: not run: a --scope path"),
            "{lines:?}"
        );
    }

    #[test]
    fn handover_evidence_combines_local_and_exact_base_ci_states() {
        use crate::base_ci::{BaseCi, BaseCiCheck, CiScope, CiStatus};

        let other_commit = "9".repeat(40);
        let ci_record = |commit: &str,
                         status: CiStatus,
                         checks: Vec<BaseCiCheck>,
                         reason: Option<&str>| BaseCi {
            schema: "adlc.base-ci/1".into(),
            commit: commit.into(),
            source: "github-ci".into(),
            repository: Some("acme/app".into()),
            scope: CiScope::Configured,
            status,
            required: vec!["rust (ubuntu-latest)".into()],
            checks,
            reason: reason.map(str::to_string),
        };
        let failed_check = |tests: &[&str]| BaseCiCheck {
            name: "rust (ubuntu-latest)".into(),
            status: "completed".into(),
            conclusion: Some("failure".into()),
            url: Some("https://github.com/acme/app/runs/1".into()),
            failed_tests: tests.iter().map(|t| (*t).to_string()).collect(),
        };
        let passed_check = BaseCiCheck {
            name: "rust (ubuntu-latest)".into(),
            status: "completed".into(),
            conclusion: Some("success".into()),
            url: None,
            failed_tests: Vec::new(),
        };

        type Row<'a> = (
            &'a str,
            Option<BaseRun>,
            Option<BaseCi>,
            BaseDiagnosisKind,
            &'a str,
        );
        let rows: [Row; 8] = [
            (
                "ci-named-same-test",
                None,
                Some(ci_record(
                    COMMIT,
                    CiStatus::Failed,
                    vec![failed_check(&["a::b"])],
                    None,
                )),
                BaseDiagnosisKind::SameNamedTests,
                "named the same failed tests: `a::b`",
            ),
            (
                "ci-check-only-failed",
                None,
                Some(ci_record(
                    COMMIT,
                    CiStatus::Failed,
                    vec![failed_check(&[])],
                    None,
                )),
                BaseDiagnosisKind::RequiredCiFailed,
                "does not confirm whether these exact tests failed there",
            ),
            (
                "ci-passed-on-base",
                None,
                Some(ci_record(
                    COMMIT,
                    CiStatus::Passed,
                    vec![passed_check],
                    None,
                )),
                BaseDiagnosisKind::PassedOnBase,
                "An untouched test can still fail because of the change.",
            ),
            (
                "ci-incomplete",
                None,
                Some(ci_record(COMMIT, CiStatus::Incomplete, vec![], None)),
                BaseDiagnosisKind::MissingOrUnavailable,
                "CI evidence is incomplete",
            ),
            (
                "ci-unavailable-offline",
                None,
                Some(ci_record(
                    COMMIT,
                    CiStatus::Unavailable,
                    vec![],
                    Some("offline"),
                )),
                BaseDiagnosisKind::MissingOrUnavailable,
                "was unavailable (offline)",
            ),
            (
                "ci-stale-commit",
                None,
                Some(ci_record(
                    &other_commit,
                    CiStatus::Failed,
                    vec![failed_check(&["a::b"])],
                    None,
                )),
                BaseDiagnosisKind::StaleOrDifferentBase,
                "not on this run's base (111111111111)",
            ),
            (
                "local-target-only",
                Some(record(Outcome::Failed, Some(&["report"]))),
                None,
                BaseDiagnosisKind::TargetOnly,
                "failed in the same test targets: `report`",
            ),
            (
                "missing-both",
                None,
                None,
                BaseDiagnosisKind::MissingOrUnavailable,
                "No base test run is recorded",
            ),
        ];
        for (label, local, ci, expected_kind, expected_part) in rows {
            let root = crate::testutil::temp_dir(&format!("base-ci-diag-{label}"));
            let run_dir = root.join("runs/T-1");
            std::fs::create_dir_all(&run_dir).unwrap();
            std::fs::write(run_dir.join("base"), format!("{COMMIT}\n")).unwrap();
            if let Some(local) = local {
                std::fs::write(run_dir.join(FILE), local.to_json().to_string()).unwrap();
            }
            if let Some(ci) = ci {
                std::fs::write(
                    run_dir.join(crate::base_ci::FILE),
                    serde_json::to_string(&ci).unwrap(),
                )
                .unwrap();
            }
            let evidence = handover_evidence(&run_dir, &["report".into()], &["a::b".into()]);
            assert_eq!(evidence.kind, expected_kind, "{label}: {}", evidence.text);
            assert_eq!(
                evidence.same_tests,
                expected_kind == BaseDiagnosisKind::SameNamedTests,
                "{label}"
            );
            assert!(
                evidence.text.contains(expected_part),
                "{label}: expected {expected_part:?} in {:?}",
                evidence.text
            );
            assert!(
                !evidence.text.contains("machine"),
                "{label}: must never fabricate a machine cause: {}",
                evidence.text
            );
        }
    }
}
