//! Build-step logic. The workflow engine calls these only for `done`.
use crate::{
    PackError, changes,
    command::{self, Exit, Kind, Limits},
    config,
    freeze::{self, Record},
    manifest,
};
use adlc_ticket::{program::Lookup, spec, ticket};
use std::{
    collections::BTreeSet,
    path::{Path, PathBuf},
    sync::OnceLock,
    time::{Duration, Instant},
};

// Hard limit shared by every command in a step check, including mutation.
// adapters/opencode/index.ts waits 600 s for `done`; leave room for output
// draining, state checks and the refusal.
pub const STEP_BUDGET: Duration = Duration::from_secs(540);
pub struct ExistingWork {
    pub head: String,
    pub intent_source: String,
}
pub struct Ctx<'a> {
    pub top: &'a Path,
    pub run: &'a str,
    pub run_dir: &'a Path,
    pub deadline: Instant,
    /// The run may require tests even when its saved planning ticket did not.
    /// False retains ticket-based requirements; it never waives them.
    pub tests_required: bool,
    /// Subject commit of the last passing test-first or base-proof statement.
    pub frozen_at: Option<String>,
    /// Run start checked against the core's saved signal baseline.
    pub frozen_base: Option<String>,
    /// Tree of the last passing build statement, or a checked minimal refresh.
    pub built_tree: Option<String>,
    /// Starting head and intent source from the core's sealed ticket.
    pub existing_work: Option<ExistingWork>,
}
#[derive(Debug, PartialEq, Eq)]
pub enum Verdict {
    Pass,
    NotReady {
        message: String,
        next: String,
    },
    Progressed {
        message: String,
        next: String,
    },
    Refused {
        code: &'static str,
        message: String,
        next: String,
    },
}

/// Read the diagnostic record. Statements must use `statement_replaced_checks` instead.
pub fn replaced_checks(run_dir: &Path) -> Result<Vec<serde_json::Value>, PackError> {
    let error = |message| {
        PackError::new(
            format!("Cannot read static-checks.json: {message}."),
            "Call done to rerun static checks.",
        )
    };
    let bytes =
        std::fs::read(run_dir.join("static-checks.json")).map_err(|e| error(e.to_string()))?;
    let entries: Vec<serde_json::Value> =
        serde_json::from_slice(&bytes).map_err(|e| error(e.to_string()))?;
    if entries.iter().any(|entry| {
        entry.as_object().is_none_or(|object| object.len() != 2)
            || ["check", "command"].iter().any(|key| {
                entry[key]
                    .as_str()
                    .is_none_or(|value| value.trim().is_empty())
            })
    }) {
        return Err(error("Expected nonempty check and command strings".into()));
    }
    Ok(entries)
}

/// Rebuild statement evidence from the frozen config, never the diagnostic record.
pub fn statement_replaced_checks(
    top: &Path,
    run_dir: &Path,
) -> Result<Vec<serde_json::Value>, PackError> {
    let frozen = Record::load(run_dir)?;
    frozen.verify(top, run_dir)?;
    verify_config_freeze(top, run_dir)?;
    let files = changes::changed_files(top, &changes::base(run_dir)?)?;
    let plan = static_check_plan(top, &files)?;
    frozen.verify(top, run_dir)?;
    Ok(plan.replaced)
}

/// Rebuild scope evidence from the checked tree and verified frozen config.
pub fn statement_test_scope(
    top: &Path,
    run_dir: &Path,
) -> Result<Option<serde_json::Value>, PackError> {
    let frozen = Record::load(run_dir)?;
    frozen.verify(top, run_dir)?;
    verify_config_freeze(top, run_dir)?;
    let files = changes::changed_files(top, &changes::base(run_dir)?)?;
    let selected = config::select_test_command(top, &files)?;
    frozen.verify(top, run_dir)?;
    Ok(selected.and_then(|test| {
        test.paths
            .map(|paths| serde_json::json!({"command":test.command,"paths":paths}))
    }))
}
impl From<PackError> for Verdict {
    fn from(e: PackError) -> Self {
        if let Some(cause) = e.cause {
            crate::trace::cause(cause);
        }
        match e.kind {
            crate::ErrorKind::Refusal(code) => Self::Refused {
                code,
                message: e.message,
                next: e.next,
            },
            crate::ErrorKind::Progressed => Self::Progressed {
                message: e.message,
                next: e.next,
            },
            _ => Self::NotReady {
                message: e.message,
                next: e.next,
            },
        }
    }
}
fn verdict(result: Result<(), PackError>) -> Verdict {
    result.map_or_else(Verdict::from, |()| Verdict::Pass)
}
fn change_dir(ctx: &Ctx) -> PathBuf {
    ctx.top.join(".adlc/changes").join(ctx.run)
}
fn changed(ctx: &Ctx) -> Result<Vec<String>, PackError> {
    changes::changed_files(ctx.top, &changes::base(ctx.run_dir)?)
}
pub(crate) fn problems(problems: Vec<adlc_ticket::Problem>) -> PackError {
    PackError::new(
        problems
            .iter()
            .map(|p| format!("{}: {}", p.file, p.message))
            .collect::<Vec<_>>()
            .join("\n"),
        problems
            .iter()
            .map(|p| p.next.as_str())
            .collect::<Vec<_>>()
            .join("\n"),
    )
}
pub(crate) fn config_freeze(ctx: &Ctx) -> Vec<String> {
    if ctx.top.join(".adlc/config.json").exists() {
        vec![".adlc/config.json".into()]
    } else {
        Vec::new()
    }
}
fn verify_config_freeze(top: &Path, run_dir: &Path) -> Result<(), PackError> {
    let path = ".adlc/config.json";
    if top.join(path).exists() && !freeze::frozen_paths(run_dir)?.iter().any(|p| p == path) {
        let step = freeze::boundary(run_dir);
        return Err(PackError::new(
            format!("Repository config `.adlc/config.json` exists but was not frozen at {step}."),
            format!(
                "Ask the owner to restart the run with this config in place so {step} can validate and freeze it."
            ),
        ));
    }
    Ok(())
}
pub(crate) fn limits(ctx: &Ctx, step: &str, id: &str) -> Result<Limits, PackError> {
    let mut limits = Limits {
        id: id.into(),
        kind: if step == "static-checks" {
            Kind::Static
        } else if matches!(id, "test" | "run-a" | "run-b") || step == "base-proof" {
            Kind::Test
        } else if step == "test-first" {
            Kind::Format
        } else if id.starts_with("check-") {
            Kind::Check
        } else {
            Kind::Other
        },
        log: Some(
            ctx.run_dir
                .join("output")
                .join(step)
                .join(format!("{id}.log")),
        ),
        ..Limits::default()
    };
    let remaining = ctx.deadline.saturating_duration_since(Instant::now());
    if remaining.is_zero() {
        crate::trace::command(&limits, Duration::ZERO, None);
        return Err(PackError::new(
            "The step time budget ran out; this command was not run.",
            "Reduce the check's runtime or split the change, then call done to retry the checks.",
        )
        .with_cause("budget-exhausted"));
    }
    limits.timeout = remaining.min(limits.timeout);
    Ok(limits)
}
pub(crate) fn selected_test(
    top: &Path,
    files: &[String],
) -> Result<config::SelectedTest, PackError> {
    config::select_test_command(top, files)?.ok_or_else(|| PackError::new("The repository has no test.command.",
        "Set test.command in .adlc/config.json, for example cargo test --offline, then call done."))
}

pub fn test_first(ctx: &Ctx) -> Verdict {
    verdict(test_first_check(ctx, None).map(|_| ()))
}
pub fn test_first_on_base(
    ctx: &Ctx,
    base: &str,
    boundary_advanced: bool,
) -> Result<Option<crate::base_proof::Proof>, PackError> {
    test_first_check(ctx, Some((base, boundary_advanced)))
}
fn test_first_check(
    ctx: &Ctx,
    base: Option<(&str, bool)>,
) -> Result<Option<crate::base_proof::Proof>, PackError> {
    freeze::verify_ticket(ctx.top, ctx.run, ctx.run_dir)?;
    if freeze::Frozen::load(ctx.run_dir)?.is_some() {
        Record::load(ctx.run_dir)?.verify_at(ctx)?;
    }
    let ticket = ticket::load(&change_dir(ctx).join("ticket.json"), ctx.run).map_err(problems)?;
    config::static_checks(ctx.top, manifest::builtin()?)?;
    if !ctx.tests_required && ticket["tests"]["required"] == false {
        freeze_without_tests(ctx, &ticket)?;
        return Ok(None);
    }
    let packs = manifest::builtin()?;
    let files = changed(ctx)?;
    let tests: Vec<_> = files
        .iter()
        .filter(|path| ctx.top.join(path).is_file() && packs.iter().any(|p| p.is_test(path)))
        .cloned()
        .collect();
    if tests.is_empty() {
        return Err(PackError::new(
            "No test file changed since the run started.",
            "Write a test under a built-in pack's testFiles globs, then call done.",
        )
        .with_cause("no-test-file"));
    }
    let selected = selected_test(ctx.top, &files)?;
    let mut frozen_paths = tests.clone();
    frozen_paths.extend(config_freeze(ctx));
    frozen_paths.push(format!(".adlc/changes/{}/ticket.json", ctx.run));
    let frozen = freeze::freeze(ctx.top, &frozen_paths)?;
    let proof = match base {
        Some((base, advanced)) => match crate::base_proof::test_first(ctx, base, &tests, &selected)
        {
            // A later escalation can still have work left for build. If the
            // base is red, the ordinary failure at HEAD can prove that work.
            Err(mut error) if advanced && error.cause == Some("base-proof-base-red") => {
                match test_first_at_head(ctx, &selected.command) {
                    Ok(()) => Ok(None),
                    Err(at_head) if at_head.cause == Some("test-passed") => {
                        error.next = "If work remains for build, commit a test for it that fails at HEAD, then call done. Otherwise, rebase onto a green base and start a new run, or stop this run.".into();
                        Err(error)
                    }
                    Err(at_head) => Err(at_head),
                }
            }
            result => result.map(Some),
        },
        None => test_first_at_head(ctx, &selected.command).map(|()| None),
    };
    if !freeze::drift(ctx.top, &frozen).is_empty() {
        return Err(PackError::new(
            "Test files changed while the test command ran (or its config changed).",
            "Restore the tests and config, remove the self-editing behaviour, then call done again.",
        ).with_cause("frozen-changed"));
    }
    let proof = proof?;
    test_file_format_checks(ctx, packs, &frozen_paths, &frozen)?;
    frozen.save(ctx.top, ctx.run_dir)?;
    Ok(proof)
}

fn test_first_at_head(ctx: &Ctx, command: &str) -> Result<(), PackError> {
    let ran = command::run(ctx.top, command, &limits(ctx, "test-first", "test")?)?;
    match ran.exit {
        Exit::Code(0) => {
            return Err(PackError::new(
                format!("The test command `{command}` passed; it must fail first."),
                "Change the test so it fails for the missing behaviour, then call done.",
            )
            .with_cause("test-passed"));
        }
        Exit::Code(_) => {}
        _ => {
            return Err(PackError::new(
                format!(
                    "The test command `{command}` did not exit with a failing code: {:?}.\n{}",
                    ran.exit, ran.tail
                ),
                "Fix the test command so it exits with a nonzero code for the missing behaviour, then call done.",
            ).with_cause("test-failed"));
        }
    }
    Ok(())
}

fn test_file_format_checks(
    ctx: &Ctx,
    packs: &[manifest::Pack],
    tests: &[String],
    frozen: &freeze::Frozen,
) -> Result<(), PackError> {
    let overrides = config::static_checks(ctx.top, packs)?;
    for pack in packs {
        let files: Vec<_> = tests
            .iter()
            .filter(|file| ctx.top.join(file).is_file() && pack.is_test(file))
            .cloned()
            .collect();
        if files.is_empty() {
            continue;
        }
        for check in pack.static_checks.iter().filter(|check| check.format) {
            let key = format!("{}/{}", pack.id, check.id);
            let command = overrides.get(&key).unwrap_or(&check.command);
            let id = format!("{}-{}", pack.id, check.id);
            let before = changes::snapshot(ctx.top, ctx.run_dir)?;
            let limit = limits(ctx, "test-first", &id)?;
            let ran = crate::trace::without_causes(|| {
                command::run_args(ctx.top, command, &files, &limit)
            });
            let paths = changes::differ(&before, &changes::snapshot(ctx.top, ctx.run_dir)?);
            if !paths.is_empty() {
                return Err(code_changed("A format check", &paths));
            }
            if !freeze::drift(ctx.top, frozen).is_empty() {
                return Err(PackError::new(
                    "Test files or config changed while a format check ran.",
                    "Restore the tests and config, remove the self-editing behaviour, then call done again.",
                ).with_cause("frozen-changed"));
            }
            let ran = match ran {
                Ok(ran) => Some(ran),
                Err(error) if error.kind == crate::ErrorKind::ProgramUnavailable => None,
                Err(error) => {
                    if let Some(cause) = error.cause {
                        crate::trace::cause(cause);
                    }
                    return Err(error);
                }
            };
            format_budget(ctx.deadline, &key, ran.as_ref())?;
            // Only an unavailable program passes through to static-checks.
            let Some(ran) = ran else { continue };
            if ran.passed() {
                continue;
            }
            let log = limit.log.as_ref().expect("step limits always set a log");
            let output = std::fs::read(log).map_err(|e| {
                PackError::new(
                    format!("Cannot read format check output `{}`: {e}.", log.display()),
                    "Make the command log readable, then call done again.",
                )
            })?;
            let output = String::from_utf8_lossy(&output);
            let unformatted: Vec<_> = files
                .iter()
                .filter(|file| {
                    format_output_names(&output, file, &ctx.top.join(file).to_string_lossy())
                })
                .map(|file| format!("`{file}`"))
                .collect();
            if unformatted.is_empty() {
                continue;
            }
            let exit = match ran.exit {
                Exit::Code(code) => format!("exit code {code}"),
                Exit::Signal => "a signal".into(),
                Exit::TimedOut => "a timeout".into(),
            };
            return Err(PackError::new(
                format!(
                    "Static check `{key}` (`{command}`) failed with {exit}.\nUnformatted test files: {}.\n{}",
                    unformatted.join(", "),
                    ran.tail
                ),
                format!(
                    "Format the test files named above so `{command}` passes (for cargo fmt --check, run cargo fmt and commit only the test-file changes), then call done."
                ),
            ).with_cause("format-failed"));
        }
    }
    Ok(())
}

fn format_budget(
    deadline: Instant,
    key: &str,
    ran: Option<&command::Ran>,
) -> Result<(), PackError> {
    if ran.is_some_and(|ran| ran.exit == Exit::TimedOut)
        || (Instant::now() >= deadline && !ran.is_some_and(command::Ran::passed))
    {
        return Err(PackError::new(
            format!("The step time budget ran out while `{key}` ran; nothing was frozen."),
            "Reduce the check's runtime or split the change, then call done to retry the checks.",
        )
        .with_cause("budget-exhausted"));
    }
    Ok(())
}

fn format_output_names(output: &str, file: &str, absolute: &str) -> bool {
    fn normalize(path: &str) -> String {
        path.replace('\\', "/")
            .replace("//?/UNC/", "//")
            .replace("//?/", "")
    }
    fn quote(c: char) -> bool {
        matches!(c, '\'' | '"' | '`')
    }
    fn token_start(before: &str) -> bool {
        before
            .chars()
            .next_back()
            .is_none_or(|c| c.is_whitespace() || quote(c))
    }

    let output = normalize(output);
    let file = normalize(file);
    let absolute = normalize(absolute);
    output.match_indices(&file).any(|(at, _)| {
        let after = &output[at + file.len()..];
        if !after
            .chars()
            .next()
            .is_none_or(|c| c == ':' || c.is_whitespace() || quote(c) || matches!(c, ')' | ','))
        {
            return false;
        }
        let before = &output[..at];
        token_start(before)
            || ["a/", "b/"]
                .iter()
                .any(|prefix| before.strip_suffix(prefix).is_some_and(token_start))
            || output[..at + file.len()]
                .strip_suffix(&absolute)
                .is_some_and(token_start)
    })
}

pub(crate) fn freeze_without_tests(ctx: &Ctx, ticket: &serde_json::Value) -> Result<(), PackError> {
    config::test_command(ctx.top)?;
    if freeze::Frozen::load(ctx.run_dir)?.is_some() {
        Record::load(ctx.run_dir)?.verify_at(ctx)?;
    }
    if ticket["tests"]["skipReason"]
        .as_str()
        .is_none_or(|s| s.trim().is_empty())
    {
        return Err(PackError::new(
            "No failing test is required, but tests.skipReason is blank.",
            "Dispatch the planner to say in tests.skipReason why no failing test is needed, or set tests.required to true, then call done.",
        ));
    }
    let mut frozen_metadata = config_freeze(ctx);
    frozen_metadata.push(format!(".adlc/changes/{}/ticket.json", ctx.run));
    freeze::freeze(ctx.top, &frozen_metadata)?.save(ctx.top, ctx.run_dir)
}

/// Prepare the config freeze when the run does not require a test-first step.
pub fn prepare_without_test_first(ctx: &Ctx) -> Verdict {
    verdict((|| {
        freeze::verify_ticket(ctx.top, ctx.run, ctx.run_dir)?;
        let ticket =
            ticket::load(&change_dir(ctx).join("ticket.json"), ctx.run).map_err(problems)?;
        if ctx.tests_required || ticket["tests"]["required"] != false {
            let step = freeze::boundary(ctx.run_dir);
            return Err(PackError::new(
                "This run requires a failing test before build.",
                format!("Finish {step}, then call done for build."),
            ));
        }
        freeze_without_tests(ctx, &ticket)
    })())
}

fn run_checks(
    ctx: &Ctx,
    step: &str,
    checks: Vec<(String, String, String, Option<Vec<String>>)>,
) -> Result<(), PackError> {
    let mut failures = Vec::new();
    for (id, label, command, files) in checks {
        match limits(ctx, step, &id).and_then(|limits| match files {
            Some(files) => command::run_args(ctx.top, &command, &files, &limits),
            None => command::run(ctx.top, &command, &limits),
        }) {
            Ok(ran) if ran.passed() => {}
            Ok(ran) => {
                crate::trace::cause(if step == "static-checks" {
                    "static-check-failed"
                } else if id == "test" {
                    "test-failed"
                } else {
                    "check-failed"
                });
                let exit = match ran.exit {
                    Exit::Code(code) => format!("exit code {code}"),
                    Exit::Signal => "a signal".into(),
                    Exit::TimedOut => "a timeout".into(),
                };
                failures.push(format!(
                    "{label} (`{command}`) failed with {exit}.\n{}",
                    ran.tail
                ));
            }
            Err(e) => {
                if let Some(cause) = e.cause {
                    crate::trace::cause(cause);
                }
                failures.push(format!("{label} (`{command}`): {e}"));
            }
        }
    }
    if failures.is_empty() {
        Ok(())
    } else {
        Err(PackError::new(
            failures.join("\n"),
            if step == "static-checks" {
                "Dispatch the builder to fix every failed check. For missing tools, install them as the pack's README (packs/<id>/README.md in the adlc repository) says, or replace the command under staticChecks in .adlc/config.json before restarting the run. Then call done."
            } else {
                "Dispatch the builder to fix every failed check, then call done. The core runs every check itself."
            },
        ))
    }
}
pub fn build(ctx: &Ctx) -> Verdict {
    verdict(build_check(ctx))
}

/// Capture the already-checked minimal change for the subsequent static checks.
pub fn record_minimal(ctx: &Ctx) -> Verdict {
    verdict((|| {
        freeze::freeze(ctx.top, &config_freeze(ctx))?.save(ctx.top, ctx.run_dir)?;
        let snapshot = changes::snapshot(ctx.top, ctx.run_dir)?;
        changes::save_built(ctx.run_dir, &snapshot)
    })())
}
fn build_check(ctx: &Ctx) -> Result<(), PackError> {
    let (built, _) = build_checked(ctx)?;
    changes::save_built(ctx.run_dir, &built)
}
fn build_checked<'a>(
    ctx: &Ctx<'a>,
) -> Result<(serde_json::Value, changes::ChangeSnapshot<'a>), PackError> {
    let frozen = Record::load(ctx.run_dir)?;
    frozen.verify_at(ctx)?;
    verify_config_freeze(ctx.top, ctx.run_dir)?;
    let changed = changes::ChangeSnapshot::read(ctx.top, &changes::base(ctx.run_dir)?)?;
    let selected = selected_test(ctx.top, &changed.paths)?;
    let label = selected.paths.as_ref().map_or_else(
        || "Test command".into(),
        |paths| format!("Test command (scope `{}`)", paths.join(", ")),
    );
    let text = std::fs::read_to_string(change_dir(ctx).join("spec.md")).map_err(|e| {
        PackError::new(
            format!("Cannot read spec.md: {e}."),
            "Restore spec.md and its Appendix checks, then call done.",
        )
    })?;
    let spec = spec::parse(&text).map_err(|issues| problems(issues).with_cause("spec-invalid"))?;
    let issues = spec.check(&Lookup::from_env(ctx.top));
    if !issues.is_empty() {
        crate::trace::cause("spec-invalid");
    }
    let mut checks = vec![("test".into(), label, selected.command, None)];
    checks.extend(spec.checks().into_iter().map(|c| {
        (
            format!("check-{}", c.number),
            format!("Check {}", c.number),
            c.command,
            None,
        )
    }));
    // Still run every command when one program is missing. Keep coverage errors
    // too, so removing a Check cannot turn a broken Appendix into a pass.
    let before = changed.snapshot()?;
    let result = run_checks(ctx, "build", checks);
    frozen.verify_at(ctx)?;
    if issues.is_empty() {
        result?;
        let after = changes::ChangeSnapshot::read(ctx.top, &changes::base(ctx.run_dir)?)?;
        let paths = changes::differ(&before, &after.snapshot()?);
        if !paths.is_empty() {
            return Err(code_changed(
                "The test command or a done-when check",
                &paths,
            ));
        }
        // Only the fresh post-command read may feed the following static checks.
        Ok((before, after))
    } else {
        let mut error = problems(issues);
        if let Err(failed) = result {
            error.message.push_str(&format!("\n{}", failed.message));
            error.next.push_str(&format!("\n{}", failed.next));
        }
        Err(error)
    }
}
fn code_changed(what: &str, paths: &[String]) -> PackError {
    PackError::new(
        format!(
            "{what} changed the code while it ran, so the result is not for the code on disk. Changed paths: {}.",
            paths
                .iter()
                .map(|p| format!("`{p}`"))
                .collect::<Vec<_>>()
                .join(", ")
        ),
        "If a check creates a file such as a lock file, keep it and call done again. Otherwise stop the check from editing files, then call done again.",
    ).with_cause("code-changed")
}
pub fn static_checks(ctx: &Ctx) -> Verdict {
    verdict(static_check(ctx))
}
/// Let the workflow refresh a minimal run without invoking build's plan checks.
pub fn built_snapshot_moved(ctx: &Ctx) -> Result<bool, PackError> {
    let Some(tree) = &ctx.built_tree else {
        return Ok(true);
    };
    let head = adlc_evidence::subject(ctx.top, "HEAD", None)
        .map_err(|e| PackError::new(e.message, e.next))?;
    Ok(head.git_tree != *tree)
}
pub fn mutation(ctx: &Ctx) -> Verdict {
    crate::mutation::check(ctx)
}
pub fn may_write_mutation() -> &'static [&'static str] {
    static GLOBS: OnceLock<Vec<&'static str>> = OnceLock::new();
    GLOBS.get_or_init(|| {
        let mut globs = may_write_test_first().to_vec();
        globs.push(".adlc/changes/{run}/mutation.json");
        globs
    })
}
struct StaticCheckPlan {
    checks: Vec<(String, String, String, Option<Vec<String>>)>,
    replaced: Vec<serde_json::Value>,
    lint: Vec<adlc_lint::Doc>,
    lint_checks: Vec<String>,
}

fn static_check_plan(top: &Path, files: &[String]) -> Result<StaticCheckPlan, PackError> {
    let mut checks = Vec::new();
    let mut replaced = Vec::new();
    let mut lint = Vec::new();
    let mut lint_checks = Vec::new();
    let packs = manifest::builtin()?;
    let overrides = config::static_checks(top, packs)?;
    for pack in packs {
        let owned: Vec<_> = files
            .iter()
            .filter(|file| top.join(file).is_file() && pack.owns(file))
            .cloned()
            .collect();
        if !owned.is_empty() {
            for check in &pack.static_checks {
                let key = format!("{}/{}", pack.id, check.id);
                if let Some(command) = overrides.get(&key) {
                    replaced.push(serde_json::json!({"check":key,"command":command}));
                } else if let Some(file) = &check.lint {
                    lint.push(crate::lint::document(pack, file)?);
                    lint_checks.push(key);
                    continue;
                }
                checks.push((
                    format!("{}-{}", pack.id, check.id),
                    format!("Static check `{key}`"),
                    overrides.get(&key).unwrap_or(&check.command).clone(),
                    Some(owned.clone()),
                ));
            }
        }
    }
    Ok(StaticCheckPlan {
        checks,
        replaced,
        lint,
        lint_checks,
    })
}

fn static_check(ctx: &Ctx) -> Result<(), PackError> {
    match std::fs::remove_file(ctx.run_dir.join("lint.json")) {
        Ok(()) => {}
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
        Err(e) => {
            return Err(PackError::new(
                format!("Cannot remove the old lint.json: {e}."),
                "Make the run folder writable, then call done to rerun static checks.",
            ));
        }
    }
    let record_path = ctx.run_dir.join("static-checks.json");
    match std::fs::remove_file(&record_path) {
        Ok(()) => {}
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
        Err(e) => {
            return Err(PackError::new(
                format!("Cannot remove the old static-checks.json: {e}."),
                "Make the run folder writable, then call done to rerun static checks.",
            ));
        }
    }
    let frozen = Record::load(ctx.run_dir)?;
    frozen.verify_at(ctx)?;
    verify_config_freeze(ctx.top, ctx.run_dir)?;
    // Keep validating the cache format, but never let its contents skip checks.
    changes::load_built(ctx.run_dir)?;
    let (built, mut changed) = if built_snapshot_moved(ctx)? {
        let (built, changed) = build_checked(ctx)?;
        changes::save_built(ctx.run_dir, &built)?;
        (built, changed)
    } else {
        let changed = changes::ChangeSnapshot::read(ctx.top, &changes::base(ctx.run_dir)?)?;
        (changed.snapshot()?, changed)
    };
    let plan = static_check_plan(ctx.top, &changed.paths)?;
    let report = crate::lint::run(ctx.top, &mut changed, plan.lint)?;
    let mut result = run_checks(ctx, "static-checks", plan.checks);
    std::fs::write(ctx.run_dir.join("lint.json"), report.to_json().to_string()).map_err(|e| {
        PackError::new(
            format!("Cannot write lint.json: {e}."),
            "Make the run folder writable, then call done to rerun static checks.",
        )
    })?;
    if let Some(message) = crate::lint::failure(&report) {
        crate::trace::cause("lint-failed");
        let message = if plan.lint_checks.is_empty() {
            message
        } else {
            format!("{message}\nStatic checks: {}", plan.lint_checks.join(", "))
        };
        match &mut result {
            Err(error) => error.message.push_str(&format!("\n{message}")),
            Ok(()) => {
                result = Err(PackError::new(
                    message,
                    "Dispatch the builder to fix every failed check, then call done. The core runs every check itself.",
                ))
            }
        }
    }
    frozen.verify_at(ctx)?;
    let paths = changes::differ(&built, &changes::snapshot(ctx.top, ctx.run_dir)?);
    if !paths.is_empty() {
        return Err(code_changed("A static check", &paths));
    }
    result?;
    let bytes = serde_json::to_vec(&plan.replaced).map_err(|e| {
        PackError::new(
            format!("Cannot encode static-checks.json: {e}."),
            "Call done to rerun static checks.",
        )
    })?;
    std::fs::write(record_path, bytes).map_err(|e| {
        PackError::new(
            format!("Cannot write static-checks.json: {e}."),
            "Make the run folder writable, then call done to rerun static checks.",
        )
    })
}

/// Runtime manifests become static step globs once, not once per request.
pub fn may_write_test_first() -> &'static [&'static str] {
    static GLOBS: OnceLock<Vec<&'static str>> = OnceLock::new();
    GLOBS.get_or_init(|| {
        let union: BTreeSet<_> = manifest::builtin()
            .expect("built-in packs are validated by tests")
            .iter()
            .flat_map(|p| p.test_files.iter().cloned())
            .collect();
        union
            .into_iter()
            .map(|s| &*Box::leak(s.into_boxed_str()))
            .collect()
    })
}

#[cfg(test)]
#[path = "../tests/support/format_step.rs"]
mod format_tests;
