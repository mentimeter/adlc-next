//! Build-step logic. The workflow engine calls these only for `done`.
use crate::{
    PackError, changes,
    command::{self, Exit, Kind, Limits},
    config, manifest, setup,
    static_commands::{Resolver, Source},
    test_record::{self, Record},
};
use adlc_ticket::{program::Lookup, spec, ticket};
use std::{
    collections::BTreeSet,
    path::{Path, PathBuf},
    sync::OnceLock,
    time::{Duration, Instant},
};

// Hard limit shared by every command in a step check, including mutation, when the
// repository config sets no `test.budgetSeconds`. The core sends the adapter a reply
// limit of the run's budget plus a margin for output draining, state checks and the
// refusal (contract §7.3).
pub const STEP_BUDGET: Duration = Duration::from_secs(1500);
/// The step budget of the run in `run_dir`: `test.budgetSeconds` of the config at the run
/// base, so a change cannot raise its own limit. Without a readable run base, or with a
/// base config that the reader refuses, it is [`STEP_BUDGET`].
pub fn step_budget(top: &Path, run_dir: &Path) -> Duration {
    changes::base(run_dir)
        .and_then(|base| config::step_budget(top, Some(&base)))
        .unwrap_or(STEP_BUDGET)
}
pub struct Retroactive {
    pub head: String,
    pub intent_source: String,
    /// The approved spec marks extra work `Not built yet:`, so tests changed after `head` must
    /// fail at `head` (contract §6, "`base-proof`: Run C"). True when the core cannot tell.
    pub extra_work: bool,
}
pub struct Ctx<'a> {
    pub top: &'a Path,
    pub run: &'a str,
    /// The name of the run's folder under `.adlc/changes/` (contract §2, "Run folders").
    pub folder: &'a str,
    pub run_dir: &'a Path,
    pub deadline: Instant,
    /// The run may require tests even when its saved planning ticket did not.
    /// False retains ticket-based requirements; it never waives them.
    pub tests_required: bool,
    /// The core checked the person-approved config-only base-proof exception.
    /// This is recomputed from the chain and committed trees for each check.
    pub config_only_no_test: bool,
    /// Subject commit of the last passing test-first or base-proof statement.
    pub frozen_at: Option<String>,
    /// Run start checked against the core's saved signal baseline.
    pub frozen_base: Option<String>,
    /// Last passing build tree (or checked minimal refresh); for mutation, the
    /// last passing static-checks tree, falling back to the build tree.
    pub built_tree: Option<String>,
    /// Starting head and intent source from the core's sealed ticket.
    pub retroactive: Option<Retroactive>,
}
#[derive(Debug, PartialEq, Eq)]
pub enum Verdict {
    Pass,
    NotReady {
        message: String,
        next: String,
    },
    Setup {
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

/// Rebuild statement evidence from the run's config, base and tree, never the diagnostic record.
pub fn statement_replaced_checks(
    top: &Path,
    run_dir: &Path,
) -> Result<Vec<serde_json::Value>, PackError> {
    let base = changes::base(run_dir)?;
    let files = changes::changed_files_in(top, run_dir, &base)?;
    let plan = static_check_plan(top, run_dir, &base, &files, false)?;
    Ok(plan.replaced)
}

/// Check the sealed ticket.
pub fn verify_ticket(ctx: &Ctx) -> Result<(), PackError> {
    test_record::verify_ticket(ctx.top, ctx.folder, ctx.run_dir)
}

/// Rebuild scope evidence from the checked tree and the run's config.
pub fn statement_test_scope(
    top: &Path,
    run_dir: &Path,
) -> Result<Option<serde_json::Value>, PackError> {
    let files = changes::changed_files_in(top, run_dir, &changes::base(run_dir)?)?;
    let selected = config::select_test_command(top, config::At::Run(run_dir), &files)?;
    Ok(selected.and_then(|test| test.scope_evidence()))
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
            crate::ErrorKind::Setup => Self::Setup {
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
pub(crate) fn change_dir(ctx: &Ctx) -> PathBuf {
    ctx.top.join(".adlc/changes").join(ctx.folder)
}
fn changed(ctx: &Ctx) -> Result<Vec<String>, PackError> {
    changes::changed_files_in(ctx.top, ctx.run_dir, &changes::base(ctx.run_dir)?)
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
/// The full log of the command `id` at `step`.
fn log_path(ctx: &Ctx, step: &str, id: &str) -> PathBuf {
    ctx.run_dir
        .join("output")
        .join(step)
        .join(format!("{id}.log"))
}

pub(crate) fn limits(ctx: &Ctx, step: &str, id: &str) -> Result<Limits, PackError> {
    let mut limits = Limits {
        id: id.into(),
        kind: if matches!(step, "static-checks" | "mutation-static-checks") {
            Kind::Static
        } else if matches!(id, "test" | "run-a" | "run-b")
            || id.starts_with("test-")
            || id.starts_with("run-a-")
            || id.starts_with("run-b-")
            || step == "base-proof"
        {
            Kind::Test
        } else if step == "test-first" {
            Kind::Format
        } else if id.starts_with("check-") {
            Kind::Check
        } else {
            Kind::Other
        },
        log: Some(log_path(ctx, step, id)),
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
    // A test suite may use the whole step budget; other commands keep their own cap.
    limits.timeout = if limits.kind == Kind::Test {
        remaining
    } else {
        remaining.min(limits.timeout)
    };
    Ok(limits)
}
pub(crate) fn selected_test(
    top: &Path,
    run_dir: &Path,
    files: &[String],
) -> Result<config::SelectedTest, PackError> {
    config::select_test_command(top, config::At::Run(run_dir), files)?.ok_or_else(|| PackError::new(config::MISSING_TEST_COMMAND,
        "Set test.command in .adlc/config.json, for example cargo test --offline, then call done."))
}

pub fn test_first(ctx: &Ctx) -> Verdict {
    verdict(test_first_check(ctx, None).map(|_| ()))
}
/// `test-first` after a build that changed no production code (contract §6, "`test-first` after
/// `build`"). No failing test is needed, so no test command runs here. The ticket must still
/// match its seal, and the core locks it as any passed `test-first` does.
pub fn test_first_without_proof(ctx: &Ctx) -> Verdict {
    verdict((|| {
        test_record::verify_ticket(ctx.top, ctx.folder, ctx.run_dir)?;
        test_record::lock_ticket(ctx.top, ctx.folder, ctx.run_dir)
    })())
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
    test_record::verify_ticket(ctx.top, ctx.folder, ctx.run_dir)?;
    // Only the test command of this check names the tests that failed before the change.
    crate::test_failure::clear_before(ctx.run_dir)?;
    let ticket = ticket::load(&change_dir(ctx).join("ticket.json"), ctx.run).map_err(problems)?;
    config::static_checks(ctx.top, config::At::Run(ctx.run_dir), manifest::builtin()?)?;
    let files = changed(ctx)?;
    // Implementation files are writable here only for their inline test modules. After
    // `minimal`, the recorded commit is the base, so its code changes do not count.
    let module_tests = module_tests(ctx, base.map(|(base, _)| base), &files)?;
    let packs = manifest::builtin()?;
    let data = test_data_at_run_base(ctx)?;
    refuse_unsafe_test_data(packs, &data, &files, true)?;
    if !ctx.tests_required && ticket["tests"]["required"] == false {
        without_tests(ctx, &ticket)?;
        return Ok(None);
    }
    // Test data from the base config's `test.dataFiles` counts as a test.
    let mut tests: Vec<_> = files
        .iter()
        .filter(|path| {
            ctx.top.join(path).is_file() && crate::test_data::is_test_or_data(packs, &data, path)
        })
        .cloned()
        .collect();
    tests.extend(module_tests);
    tests.sort();
    if tests.is_empty() {
        return Err(PackError::new(
            "No test file changed since the run started.",
            "Write a test under a built-in pack's testFiles globs, then call done.",
        )
        .with_cause("no-test-file"));
    }
    let selected = selected_test(ctx.top, ctx.run_dir, &files)?;
    // A command that edits the tests it runs cannot prove them.
    let frozen = test_record::freeze(ctx.top, &tests)?;
    // Run test-file format and static checks before executing the test command so
    // formatting, lint, and type errors fail fast instead of after a slow test run.
    test_file_checks(ctx, packs, &tests, &frozen, true)?;
    // At HEAD only the new tests need to fail, so Cargo runs just their targets.
    // A changed test data file has no Cargo target of its own: try narrowing to the
    // changed pack/module tests first, and fall back to the configured command only if
    // the narrowed run passes.
    let code_tests: Vec<String> = tests
        .iter()
        .filter(|path| packs.iter().any(|pack| pack.is_test(path)) || !data.covers(path))
        .cloned()
        .collect();
    let has_data_only = code_tests.len() < tests.len();
    let at_head = crate::test_targets::for_changed_tests(ctx.top, &selected, &code_tests);
    let proof = match base {
        Some((base, advanced)) => match crate::base_proof::test_first(ctx, base, &tests, &selected)
        {
            // A later escalation can still have work left for build. If Run A
            // fails, the ordinary failure at HEAD can prove that work.
            Err(mut error)
                if advanced
                    && matches!(
                        error.cause,
                        Some("base-proof-base-red" | "base-proof-no-test-ran")
                    ) =>
            {
                match test_first_at_head_with_data_fallback(
                    ctx,
                    &at_head,
                    &selected,
                    &tests,
                    has_data_only,
                ) {
                    Ok(()) => Ok(None),
                    Err(at_head) if at_head.cause == Some("test-passed") => {
                        error.next = if error.cause == Some("base-proof-base-red") {
                            "If work remains for build, commit a test for it that fails at HEAD, then call done. Otherwise, rebase onto a green base and start a new run, or ask the owner to stop this run with the `confirm` action, kind `stop`.".into()
                        } else {
                            format!(
                                "If work remains for build, commit a test for it that fails at HEAD, then call done. Otherwise: {}",
                                error.next
                            )
                        };
                        Err(error)
                    }
                    Err(at_head) => Err(at_head),
                }
            }
            result => result.map(Some),
        },
        None => {
            test_first_at_head_with_data_fallback(ctx, &at_head, &selected, &tests, has_data_only)
                .map(|()| None)
        }
    };
    frozen.unchanged(ctx.top, "the test command")?;
    let proof = proof?;
    test_record::lock_ticket(ctx.top, ctx.folder, ctx.run_dir)?;
    Ok(proof)
}

fn test_first_at_head_with_data_fallback(
    ctx: &Ctx,
    at_head: &config::SelectedTest,
    selected: &config::SelectedTest,
    tests: &[String],
    has_data_only: bool,
) -> Result<(), PackError> {
    match test_first_at_head(ctx, at_head, selected, tests) {
        Err(error)
            if error.cause == Some("test-passed")
                && has_data_only
                && at_head.commands() != selected.commands() =>
        {
            test_first_at_head(ctx, selected, selected, tests)
        }
        other => other,
    }
}

/// The route for a file that a test needs and that `test-first` may not write (contract §4,
/// "New test files"). The `test-first` refusals for such a file end with it.
pub const WAITS_FOR_BUILD: &str = "A schema, a protected file or other code that a test needs changes at build. Let the test fail on it until then.";

/// The test data of the run base's config (contract §6, "Test data files").
pub(crate) fn test_data_at_run_base(ctx: &Ctx) -> Result<crate::test_data::TestData, PackError> {
    crate::test_data::TestData::at_base(ctx.top, &changes::base(ctx.run_dir)?)
}

/// Refuses a changed path that a `test.dataFiles` glob matches but that cannot be test
/// data, such as a trust root. A pack test file is a test, so it passes. At `test-first`
/// the next action also names the route for such a file: [`WAITS_FOR_BUILD`].
pub fn refuse_unsafe_test_data(
    packs: &[manifest::Pack],
    data: &crate::test_data::TestData,
    files: &[String],
    test_first: bool,
) -> Result<(), PackError> {
    let refused: Vec<String> = data
        .refused(
            files
                .iter()
                .map(String::as_str)
                .filter(|path| !packs.iter().any(|pack| pack.is_test(path))),
        )
        .into_iter()
        .map(|(path, reason)| format!("`{path}` ({reason})"))
        .collect();
    if refused.is_empty() {
        return Ok(());
    }
    Err(PackError::new(
        format!(
            "{} matched by test.dataFiles cannot be test data: {}.",
            if refused.len() == 1 { "A changed file" } else { "Changed files" },
            refused.join(", ")
        ),
        format!(
            "Restore those files (see git diff) and put the data in a plain data file under a test.dataFiles glob, then call done.{}",
            if test_first { format!(" {WAITS_FOR_BUILD}") } else { String::new() }
        ),
    )
    .with_cause("code-changed"))
}

/// The changed files whose inline test modules changed, and nothing else (contract 11.1).
///
/// The core compares each file that has a test module at `base` (the run base by default) or on
/// disk. It refuses a change outside the modules, and a file that it cannot parse, because then it
/// cannot find the module.
fn module_tests(ctx: &Ctx, base: Option<&str>, files: &[String]) -> Result<Vec<String>, PackError> {
    let candidates: Vec<&str> = files
        .iter()
        .map(String::as_str)
        .filter(|path| crate::test_modules::rule_for(path).is_some())
        .collect();
    if candidates.is_empty() {
        return Ok(Vec::new());
    }
    let base = match base {
        Some(base) => base.to_owned(),
        None => changes::base(ctx.run_dir)?,
    };
    let base = changes::BaseFiles::read(ctx.top, &base, &candidates)?;
    let mut tests = Vec::new();
    let mut code = Vec::new();
    let mut unparsed = Vec::new();
    for path in candidates {
        let before = base.bytes(path)?;
        let after = match std::fs::symlink_metadata(ctx.top.join(path)) {
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => None,
            _ => Some(std::fs::read(ctx.top.join(path)).map_err(|e| {
                PackError::new(
                    format!("Cannot read `{path}`: {e}."),
                    format!("Make `{path}` readable, then call done again."),
                )
            })?),
        };
        match crate::test_modules::change(path, before.as_deref(), after.as_deref()) {
            Some(crate::test_modules::Change::Tests) if after.is_some() => {
                tests.push(path.to_owned());
            }
            Some(crate::test_modules::Change::Code) => code.push(format!("`{path}`")),
            Some(crate::test_modules::Change::Unparsed(reason)) => {
                unparsed.push(format!("`{path}` ({reason})"));
            }
            _ => {}
        }
    }
    if !unparsed.is_empty() {
        return Err(PackError::new(
            format!(
                "The core cannot parse {}, so it cannot find the #[cfg(test)] module. It treats the whole file as code, and test-first may not change code.",
                unparsed.join(", ")
            ),
            "Fix the syntax error, or restore the file and put the test in a file that matches testFiles, then call done.",
        )
        .with_cause("code-changed"));
    }
    if !code.is_empty() {
        return Err(PackError::new(
            format!(
                "test-first changed code outside the #[cfg(test)] modules of {}.",
                code.join(", ")
            ),
            format!(
                "Restore the code outside the test modules (see git diff) and change only tests, then call done. {WAITS_FOR_BUILD}"
            ),
        )
        .with_cause("code-changed"));
    }
    Ok(tests)
}

/// The selected commands count as one: the first command that fails is the proof.
/// `configured` holds the commands before Cargo was limited to the changed tests: the
/// failed tests are read with them.
fn test_first_at_head(
    ctx: &Ctx,
    selected: &config::SelectedTest,
    configured: &config::SelectedTest,
    tests: &[String],
) -> Result<(), PackError> {
    let run = setup::RunTests::read(ctx.top, tests);
    removing_check_outputs(ctx, || {
        run_test_first_at_head(ctx, selected, configured, &run, tests)
    })
}

fn run_test_first_at_head(
    ctx: &Ctx,
    selected: &config::SelectedTest,
    configured: &config::SelectedTest,
    run: &setup::RunTests,
    tests: &[String],
) -> Result<(), PackError> {
    let configured = configured.commands();
    for (index, command) in selected.commands().into_iter().enumerate() {
        let id = command_id("test", index);
        let limits = limits(ctx, "test-first", &id)?;
        let ran = command::run_test(ctx.top, command, &limits)
            .map_err(|error| setup::program(error, None, "Test command", false))?;
        setup::failed_output(ctx.top, &ran, &limits, "Test command", false)?;
        setup::fixture_not_run(&ran, &limits, &format!("The test command `{command}`"))?;
        setup::tests_timed_out(
            &ran,
            &limits,
            &format!("The test command `{command}`"),
            Some(run),
        )?;
        match ran.exit {
            Exit::Code(0) => {}
            Exit::Code(_) => {
                let output = limits
                    .log
                    .as_deref()
                    .and_then(|log| std::fs::read(log).ok())
                    .filter(|bytes| bytes.len() < command::LOG_BYTES)
                    .map_or_else(
                        || ran.tail.clone(),
                        |bytes| String::from_utf8_lossy(&bytes).into_owned(),
                    );
                // The limit to the changed tests adds target and filter words that the
                // reader of failed tests does not take; the output has the same shape.
                let read_as = configured.get(index).copied().unwrap_or(command);
                crate::test_failure::save_before(
                    ctx.run_dir,
                    &failed_before_change(ctx.top, read_as, &output, tests),
                )?;
                return Ok(());
            }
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
    }
    Err(PackError::new(
        format!(
            "The test command `{}` passed; it must fail first.",
            selected.label()
        ),
        "Change the test so it fails for the missing behaviour, then call done.",
    )
    .with_cause("test-passed"))
}

/// The failed tests in the `test-first` output of `command` that are not tests of
/// `test-first` (contract §6, "Tests that failed before the change"). A test counts as one
/// of the run's tests as at `build`: an integration test by its target, a unit test by a
/// function of its name in a test of `test-first`. When such a test is a Rust file under a
/// `tests/` folder that is no target of its own, any target can use it, so none counts.
fn failed_before_change(
    top: &Path,
    command: &str,
    output: &str,
    tests: &[String],
) -> crate::test_failure::BeforeChange {
    let mut before = crate::test_failure::BeforeChange::default();
    let unsure = tests.iter().any(|path| {
        Path::new(path).extension().is_some_and(|ext| ext == "rs")
            && (path.starts_with("tests/") || path.contains("/tests/"))
            && crate::test_targets::cargo_target_of(path).is_none()
    });
    let Some(found) = crate::test_targets::cargo_failed_tests(command, output) else {
        return before;
    };
    if unsure {
        return before;
    }
    let targets: BTreeSet<String> = tests
        .iter()
        .filter_map(|path| crate::test_targets::cargo_target_of(path))
        .collect();
    for test in &found.tests {
        let own = match test.integration_target() {
            Some(target) => targets.contains(target),
            None => defines_function(
                top,
                tests,
                test.name.rsplit("::").next().unwrap_or(&test.name),
            ),
        };
        if !own {
            before.add(test);
        }
    }
    before
}

/// The log id of a selected command: `id` for the first, `{id}-{n}` after.
pub(crate) fn command_id(id: &str, index: usize) -> String {
    if index == 0 {
        id.into()
    } else {
        format!("{id}-{}", index + 1)
    }
}

pub(crate) fn test_file_checks(
    ctx: &Ctx,
    packs: &[manifest::Pack],
    tests: &[String],
    frozen: &test_record::Frozen,
    config_open: bool,
) -> Result<(), PackError> {
    let overrides = config::static_checks(ctx.top, config::At::Run(ctx.run_dir), packs)?;
    let base = changes::base(ctx.run_dir)?;
    let resolver = Resolver::new(ctx.top, &base, &overrides);
    let choice = crate::rule_packs::at_base(ctx.top, &base)?;
    let files_by_pack = packs
        .iter()
        .map(|pack| {
            let files = tests
                .iter()
                .filter(|file| {
                    ctx.top.join(file).is_file()
                        && (pack.is_test(file) || pack.has_test_modules(file))
                })
                .cloned()
                .collect::<Vec<_>>();
            (pack, files)
        })
        .filter(|(_, files)| !files.is_empty())
        .collect::<Vec<_>>();
    // Run format checks first, then in-process adlc-lint checks (milliseconds), then
    // external static checks (such as linters or type checkers).
    for (format, in_process_lint) in [(true, false), (false, true), (false, false)] {
        for (pack, files) in &files_by_pack {
            for check in pack
                .static_checks
                .iter()
                .filter(|check| check.format == format && (format || check.test_first.is_some()))
            {
                let key = format!("{}/{}", pack.id, check.id);
                let id = format!("{}-{}", pack.id, check.id);
                let resolved = resolver.resolve(&key, check);
                let is_in_process_lint =
                    !format && check.lint.is_some() && resolved.source == Source::Pack;
                if is_in_process_lint != in_process_lint {
                    continue;
                }
                let scoped = (resolved.source == Source::Pack)
                    .then(|| nearest_command(ctx.top, check, files))
                    .flatten();
                let command = scoped.as_deref().unwrap_or(resolved.command.as_ref());
                if check.lint.is_none() || resolved.source != Source::Pack {
                    let (ran, limit) = guard_test_file_check(ctx, frozen, format, || {
                        let mut limit = limits(ctx, "test-first", &id)?;
                        if !format {
                            limit.kind = Kind::Static;
                        }
                        let ran = crate::trace::without_causes(|| {
                            command::run_args(ctx.top, command, files, &limit)
                        });
                        Ok((ran, limit))
                    })?;
                    let checked = Checked {
                        check,
                        key: &key,
                        command,
                        source: resolved.source,
                        config_open,
                    };
                    check_test_file_output(ctx, &checked, files, &limit, ran)?;
                }
                if let Some(file) = &check.lint {
                    let report = guard_test_file_check(ctx, frozen, format, || {
                        limits(ctx, "test-first", &id)?;
                        let mut changed = changes::ChangeSnapshot::read_in(
                            ctx.top,
                            ctx.run_dir,
                            &changes::base(ctx.run_dir)?,
                        )?;
                        let docs = test_lint_docs(pack, file, resolved.source, &choice)?;
                        crate::lint::run_files(ctx.top, &mut changed, docs, files, None)
                    })?;
                    test_file_check_budget(ctx.deadline, &key, None)?;
                    if let Some(message) = crate::lint::failure(&report) {
                        return Err(static_test_error(&key, command, &message));
                    }
                }
            }
        }
    }
    Ok(())
}

pub(crate) fn test_lint_docs(
    pack: &manifest::Pack,
    file: &str,
    source: Source<'_>,
    choice: &crate::rule_packs::Choice,
) -> Result<Vec<adlc_lint::Doc>, PackError> {
    if source == Source::Pack {
        Ok(crate::lint::document(pack, file, choice)?
            .into_iter()
            .collect())
    } else {
        Ok(Vec::new())
    }
}

fn guard_test_file_check<T>(
    ctx: &Ctx,
    frozen: &test_record::Frozen,
    format: bool,
    run: impl FnOnce() -> Result<T, PackError>,
) -> Result<T, PackError> {
    let label = if format {
        "format check"
    } else {
        "static check"
    };
    let before = changes::snapshot(ctx.top, ctx.run_dir)?;
    let result = run();
    let paths = changes::differ(&before, &changes::snapshot(ctx.top, ctx.run_dir)?);
    let paths = without_check_outputs(ctx.top, ctx.run_dir, &before, paths)?;
    if !paths.is_empty() {
        return Err(code_changed(&format!("A {label}"), &paths));
    }
    if !test_record::drift(ctx.top, frozen).is_empty() {
        return Err(PackError::new(
            format!("Test files or config changed while a {label} ran."),
            "Restore the tests and config, remove the self-editing behaviour, then call done again.",
        ).with_cause("tests-changed"));
    }
    result
}

/// One test-first check and where its command comes from.
struct Checked<'a> {
    check: &'a manifest::StaticCheck,
    key: &'a str,
    command: &'a str,
    source: Source<'a>,
    /// Whether `.adlc/config.json` can still change, so a broken command can be fixed in this run.
    config_open: bool,
}

fn check_test_file_output(
    ctx: &Ctx,
    checked: &Checked<'_>,
    files: &[String],
    limit: &Limits,
    ran: Result<command::Ran, PackError>,
) -> Result<(), PackError> {
    let Checked {
        check,
        key,
        command,
        ..
    } = *checked;
    let ran = match ran {
        Ok(ran) => Some(ran),
        Err(error) if error.kind == crate::ErrorKind::ProgramUnavailable => None,
        Err(error) => return Err(error),
    };
    test_file_check_budget(ctx.deadline, key, ran.as_ref())?;
    let Some(ran) = ran.filter(|ran| !ran.passed()) else {
        return Ok(());
    };
    let log = limit.log.as_ref().expect("step limits always set a log");
    let label = if check.format {
        "format check"
    } else {
        "static check"
    };
    let output = std::fs::read(log).map_err(|e| {
        PackError::new(
            format!("Cannot read {label} output `{}`: {e}.", log.display()),
            "Make the command log readable, then call done again.",
        )
    })?;
    let output = String::from_utf8_lossy(&output);
    if !check.format {
        let policy = check
            .test_first
            .as_ref()
            .expect("check opted in to test-first");
        let lines = static_output_failures(&output, ctx.top, files, &policy.allow, &policy.refuse);
        if !lines.is_empty() {
            return Err(static_test_error(key, command, &lines.join("\n")));
        }
        // A pack default that fails this way lacks its tools; static-checks reads that as setup.
        if checked.config_open
            && checked.source != Source::Pack
            && check.lint.is_none()
            && !has_located_diagnostic(&output)
        {
            return Err(unlocated_static_error(checked, ran.exit, &ran.tail));
        }
        return Ok(());
    }
    let unformatted: Vec<_> = files
        .iter()
        .filter(|file| format_output_names(&output, file, &ctx.top.join(file).to_string_lossy()))
        .map(|file| format!("`{file}`"))
        .collect();
    if unformatted.is_empty() {
        return Ok(());
    }
    let exit = exit_text(ran.exit);
    Err(PackError::new(
        format!(
            "Static check `{key}` (`{command}`) failed with {exit}.\nUnformatted test files: {}.\n{}",
            unformatted.join(", "),
            ran.tail
        ),
        format!(
            "Format the test files named above so `{command}` passes (for cargo fmt --check, run cargo fmt and commit only the test-file changes), then call done."
        ),
    ).with_cause("format-failed"))
}

/// The text for an exit status, as refusals print it.
pub fn exit_text(exit: Exit) -> String {
    match exit {
        Exit::Code(code) => format!("exit code {code}"),
        Exit::Signal => "a signal".into(),
        Exit::TimedOut => "a timeout".into(),
    }
}

/// Where to fix the command of static check `key`, by the source of its command.
pub fn static_command_fix(key: &str, source: Source<'_>) -> String {
    let entry = format!("the `.adlc/config.json` `staticChecks` entry `{key}`");
    match source {
        Source::Config => format!("Fix {entry}"),
        Source::Script(name) => {
            format!("Fix the `package.json` script `{name}`, or set {entry}")
        }
        Source::Pack => format!("Install the pack's tools, or set {entry}"),
    }
}

fn unlocated_static_error(checked: &Checked<'_>, exit: Exit, tail: &str) -> PackError {
    let Checked {
        key,
        command,
        source,
        ..
    } = *checked;
    let tail = head_and_tail(tail);
    PackError::new(
        format!(
            "Static check `{key}` (`{command}`) failed with {} at test-first, but its output names no file and location, so it shows no error in the code. The command itself is probably broken, and it would fail again at static-checks after the config is frozen.\n{tail}",
            exit_text(exit)
        ),
        format!(
            "Run `{command}` in the repository and read its output. {} so the command checks the project and names the file and location of each error, commit the fix, then call done.",
            static_command_fix(key, source)
        ),
    )
    .with_cause("static-failed")
}

/// Keep the first and last lines of long output. A command run without its project flags prints
/// pages of usage text, and the reader needs only the edges to see that.
fn head_and_tail(output: &str) -> String {
    const EDGE_LINES: usize = 6;
    const LINE_BYTES: usize = 300;
    const TOTAL_BYTES: usize = 2000;
    let lines: Vec<&str> = output.lines().collect();
    if lines.len() <= 2 * EDGE_LINES && output.len() <= TOTAL_BYTES {
        return output.to_string();
    }
    let edge = |lines: &[&str]| {
        lines
            .iter()
            .map(|line| match line.len() > LINE_BYTES {
                true => format!("{}…", &line[..line.floor_char_boundary(LINE_BYTES)]),
                false => (*line).to_string(),
            })
            .collect::<Vec<_>>()
            .join("\n")
    };
    let split = EDGE_LINES.min(lines.len());
    let (head, rest) = lines.split_at(split);
    let (omitted, tail) = rest.split_at(rest.len().saturating_sub(EDGE_LINES));
    format!(
        "{}\n[{} lines omitted: the command printed usage text or other output with no file and location]\n{}",
        edge(head),
        omitted.len(),
        edge(tail)
    )
}

fn static_test_error(key: &str, command: &str, lines: &str) -> PackError {
    PackError::new(
        format!("Static check `{key}` (`{command}`) failed on changed test files.\n{lines}"),
        format!("Fix the test files so `{command}` reports no errors in them other than allowed errors for missing code under test, commit only the test files, then call done."),
    ).with_cause("static-failed")
}

fn test_file_check_budget(
    deadline: Instant,
    key: &str,
    ran: Option<&command::Ran>,
) -> Result<(), PackError> {
    if ran.is_some_and(|ran| ran.exit == Exit::TimedOut)
        || (Instant::now() >= deadline && !ran.is_some_and(command::Ran::passed))
    {
        return Err(PackError::new(
            format!("The step time budget ran out while `{key}` ran."),
            "Reduce the check's runtime or split the change, then call done to retry the checks.",
        )
        .with_cause("budget-exhausted"));
    }
    Ok(())
}

fn normalize_output_path(path: &str) -> String {
    path.replace('\\', "/")
        .replace("//?/UNC/", "//")
        .replace("//?/", "")
}

fn format_output_names(output: &str, file: &str, absolute: &str) -> bool {
    fn quote(c: char) -> bool {
        matches!(c, '\'' | '"' | '`')
    }
    fn token_start(before: &str) -> bool {
        before
            .chars()
            .next_back()
            .is_none_or(|c| c.is_whitespace() || quote(c))
    }

    let output = normalize_output_path(output);
    let file = normalize_output_path(file);
    let absolute = normalize_output_path(absolute);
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

/// Pretty compiler output can color the path, location and error separately.
pub(crate) fn strip_colors(output: &str) -> std::borrow::Cow<'_, str> {
    if !output.contains("\x1b[") {
        return std::borrow::Cow::Borrowed(output);
    }
    let mut parts = output.split("\x1b[");
    let mut clean = parts.next().unwrap_or_default().to_owned();
    for part in parts {
        if let Some(rest) = part
            .trim_start_matches(|c: char| c.is_ascii_digit() || c == ';')
            .strip_prefix('m')
        {
            clean.push_str(rest);
        } else {
            clean.push_str("\x1b[");
            clean.push_str(part);
        }
    }
    std::borrow::Cow::Owned(clean)
}

/// Whether the output has an error with a primary file location, in either form
/// that test-first reads.
pub fn has_located_diagnostic(output: &str) -> bool {
    let output = strip_colors(output);
    output.lines().any(|line| compiler_error(line).is_some())
        || grouped_output_failures(&output, |_| false, &[], &[]).is_some()
}

fn static_output_failures(
    output: &str,
    top: &Path,
    files: &[String],
    allow: &[String],
    refuse: &[String],
) -> Vec<String> {
    let output = strip_colors(output);
    let files: Vec<_> = files
        .iter()
        .map(|file| {
            (
                normalize_output_path(file),
                normalize_output_path(&top.join(file).to_string_lossy()),
            )
        })
        .collect();
    let matches_test = |path: &str| {
        let path = normalize_output_path(path);
        let path = path.strip_prefix("./").unwrap_or(&path);
        files
            .iter()
            .any(|(file, absolute)| path == file || path == absolute)
    };
    if let Some(failures) = grouped_output_failures(&output, matches_test, allow, refuse) {
        return cap_diagnostic_lines(failures);
    }

    // When the compiler gives primary locations, ignore summaries, excerpts and related locations.
    let located = output.lines().any(|line| compiler_error(line).is_some());
    let failures = output.lines().filter(|line| {
        if located {
            compiler_error(line).is_some_and(|(path, diagnostic)| {
                matches_test(path)
                    && (!allow.iter().any(|prefix| diagnostic.starts_with(prefix))
                        || refuse.iter().any(|text| diagnostic.contains(text)))
            })
        } else {
            files
                .iter()
                .any(|(file, absolute)| format_output_names(line, file, absolute))
        }
    });
    cap_diagnostic_lines(failures)
}

fn grouped_output_failures<'a>(
    output: &'a str,
    matches_test: impl Fn(&str) -> bool,
    allow: &[String],
    refuse: &[String],
) -> Option<Vec<&'a str>> {
    let lines: Vec<_> = output.lines().collect();
    let mut headers = lines
        .iter()
        .enumerate()
        .filter(|(_, line)| {
            is_grouped_error(line) || line.starts_with("warning:") || line.starts_with("warning[")
        })
        .peekable();
    let mut located = false;
    let mut failures = Vec::new();
    while let Some((start, header)) = headers.next() {
        let end = headers.peek().map_or(lines.len(), |(index, _)| *index);
        if !is_grouped_error(header) {
            continue;
        }
        let block = &lines[start..end];
        let Some(path) = block[1..]
            .iter()
            .find_map(|line| grouped_primary_path(line))
        else {
            continue;
        };
        located = true;
        if !matches_test(path) {
            continue;
        }
        if allow.iter().any(|prefix| header.starts_with(prefix)) {
            if refuse.is_empty() {
                continue;
            }
            let text = block.join("\n");
            if !refuse.iter().any(|marker| text.contains(marker)) {
                continue;
            }
        }
        failures.extend_from_slice(block);
    }
    located.then_some(failures)
}

fn is_grouped_error(line: &str) -> bool {
    line.starts_with("error:") || line.starts_with("error[")
}

fn grouped_primary_path(line: &str) -> Option<&str> {
    let location = line.trim_start().strip_prefix("--> ")?;
    let (path_and_row, col) = location.rsplit_once(':')?;
    let (path, row) = path_and_row.rsplit_once(':')?;
    let number = |part: &str| !part.is_empty() && part.bytes().all(|b| b.is_ascii_digit());
    (!path.is_empty() && number(row) && number(col)).then_some(path)
}

fn cap_diagnostic_lines<'a>(failures: impl IntoIterator<Item = &'a str>) -> Vec<String> {
    // Leave room for the omission count and its newline within the byte budget.
    const DIAGNOSTIC_BYTES: usize = 4096 - 32;
    const LINE_BYTES: usize = 1000;
    let mut lines = Vec::new();
    let mut bytes = 0;
    let mut omitted = 0;
    for line in failures {
        let line = if line.len() > LINE_BYTES {
            let at = line.floor_char_boundary(LINE_BYTES - '…'.len_utf8());
            std::borrow::Cow::Owned(format!("{}…", &line[..at]))
        } else {
            std::borrow::Cow::Borrowed(line)
        };
        let size = line.len() + 1;
        if omitted > 0 || lines.len() == 50 || bytes + size > DIAGNOSTIC_BYTES {
            omitted += 1;
        } else {
            bytes += size;
            lines.push(line.into_owned());
        }
    }
    if omitted > 0 {
        lines.push(format!("and {omitted} more"));
    }
    lines
}

fn compiler_error(line: &str) -> Option<(&str, &str)> {
    if line.starts_with(char::is_whitespace) {
        return None;
    }
    let number = |part: &str| !part.is_empty() && part.bytes().all(|b| b.is_ascii_digit());
    line.match_indices("error ").find_map(|(at, _)| {
        let (location, diagnostic) = line.split_at(at);
        let (path, row, col) = if let Some(location) = location.strip_suffix("): ") {
            let (path, coordinates) = location.rsplit_once('(')?;
            let (row, col) = coordinates.split_once(',')?;
            (path, row, col)
        } else {
            let mut parts = location.strip_suffix(" - ")?.rsplitn(3, ':');
            let col = parts.next()?;
            let row = parts.next()?;
            (parts.next()?, row, col)
        };
        (number(row) && number(col)).then_some((path, diagnostic))
    })
}

/// The check of a run that needs no failing test: its ticket says why.
pub(crate) fn without_tests(ctx: &Ctx, ticket: &serde_json::Value) -> Result<(), PackError> {
    config::test_command(ctx.top, config::At::Run(ctx.run_dir))?;
    if ticket["tests"]["skipReason"]
        .as_str()
        .is_none_or(|s| s.trim().is_empty())
    {
        return Err(PackError::new(
            "No failing test is required, but tests.skipReason is blank.",
            "Dispatch the planner to say in tests.skipReason why no failing test is needed, or set tests.required to true, then call done.",
        ));
    }
    test_record::lock_ticket(ctx.top, ctx.folder, ctx.run_dir)
}

/// The check of the core-verified config-only exception, without a test claim.
pub(crate) fn config_only(ctx: &Ctx, head: &str) -> Result<(), PackError> {
    config::test_command(ctx.top, config::At::Run(ctx.run_dir))?;
    let ticket = format!(".adlc/changes/{}/ticket.json", ctx.folder);
    test_record::verify_committed_metadata(ctx.top, head, ".adlc/config.json", false)?;
    test_record::verify_committed_metadata(ctx.top, head, &ticket, true)?;
    test_record::lock_ticket(ctx.top, ctx.folder, ctx.run_dir)
}

/// The check before build when the run does not require a test-first step.
pub fn prepare_without_test_first(ctx: &Ctx) -> Verdict {
    verdict((|| {
        test_record::verify_ticket(ctx.top, ctx.folder, ctx.run_dir)?;
        let ticket =
            ticket::load(&change_dir(ctx).join("ticket.json"), ctx.run).map_err(problems)?;
        if ctx.tests_required || ticket["tests"]["required"] != false {
            let step = test_record::boundary(ctx.run_dir);
            return Err(PackError::new(
                "This run requires a failing test before build.",
                format!("Finish {step}, then call done for build."),
            ));
        }
        without_tests(ctx, &ticket)
    })())
}

enum CheckSource {
    /// A test command. `results` is the fresh file it may write per-test results to.
    /// `ask` is how the core asks a known runner to write its results there.
    Test {
        results: Option<PathBuf>,
        ask: Option<crate::test_runner::Ask>,
    },
    Appendix,
    Static {
        pack: &'static manifest::Pack,
        shipped: bool,
        files: Vec<String>,
    },
    /// A command that a rule pack runs, as the run base's config sets it.
    RulePack,
    /// A check of the repository's own (contract §11.1, "Repository checks"). `files` are
    /// the changed paths that made it run and that still exist, for `{files}`.
    Repository {
        files: Vec<String>,
    },
}

struct CheckCommand {
    id: String,
    label: String,
    command: String,
    source: CheckSource,
}

impl CheckCommand {
    /// Runs a plain test command as [`Self::run`] does, and reads the names of its passed
    /// tests with the failed-test line that the mutation baseline uses.
    fn run_watched(
        &self,
        ctx: &Ctx,
        step: &str,
    ) -> (Result<command::Ran, PackError>, Option<WatchedRun>) {
        let stop = manifest::builtin()
            .ok()
            .and_then(|packs| crate::mutation::stop_at(packs, &self.command))
            .cloned();
        let ran = limits(ctx, step, &self.id).and_then(|limits| {
            let (ran, watched) = command::run_test_watched(
                ctx.top,
                &self.command,
                &limits,
                stop.clone().map(command::Watch::Collect),
            )
            .map_err(|error| setup::program(error, None, &self.label, false))?;
            setup::failed_output(ctx.top, &ran, &limits, &self.label, false)?;
            Ok((ran, watched))
        });
        match ran {
            Ok((ran, watched)) => (Ok(ran), Some((watched, stop))),
            Err(error) => (Err(error), None),
        }
    }

    fn run(&self, ctx: &Ctx, step: &str) -> Result<command::Ran, PackError> {
        let Self {
            id,
            label,
            command,
            source,
        } = self;
        let limits = limits(ctx, step, id)?;
        let ran = match source {
            CheckSource::Test { results, ask } => {
                run_test(ctx, command, &limits, results.as_deref(), ask.as_ref())
                    .map_err(|error| setup::program(error, None, label, false))
            }
            CheckSource::Appendix => command::run(ctx.top, command, &limits),
            CheckSource::Static {
                pack,
                shipped,
                files,
            } => {
                if *shipped {
                    setup::run_planned(ctx.top, pack, label, command, files, true, &limits)
                } else {
                    command::run_args(ctx.top, command, files, &limits)
                        .map_err(|error| setup::program(error, Some(pack), label, true))
                }
            }
            CheckSource::RulePack => command::run(ctx.top, command, &limits)
                .map_err(|error| setup::program(error, None, label, true)),
            CheckSource::Repository { files } => {
                command::run_args(ctx.top, command, files, &limits)
                    .map_err(|error| setup::program(error, None, label, true))
            }
        }?;
        setup::failed_output(
            ctx.top,
            &ran,
            &limits,
            label,
            matches!(
                source,
                CheckSource::Static { .. } | CheckSource::RulePack | CheckSource::Repository { .. }
            ),
        )?;
        Ok(ran)
    }

    /// Runs a static or repository check once more in `tree`, an export of the run base,
    /// with the files that exist there (contract §6, "Static checks that failed on the
    /// base"). `None` for any other check.
    fn run_on_base(
        &self,
        ctx: &Ctx,
        step: &str,
        tree: &Path,
    ) -> Option<(String, Result<command::Ran, PackError>)> {
        let (planned, files) = match &self.source {
            CheckSource::Static {
                pack,
                shipped: true,
                files,
            } => (Some(*pack), files),
            CheckSource::Static { files, .. } | CheckSource::Repository { files } => (None, files),
            _ => return None,
        };
        let files: Vec<String> = files
            .iter()
            .filter(|file| tree.join(file).is_file())
            .cloned()
            .collect();
        let id = format!("{}-base", self.id);
        let ran = limits(ctx, step, &id).and_then(|limits| match planned {
            Some(pack) => setup::run_planned(
                tree,
                pack,
                &self.label,
                &self.command,
                &files,
                true,
                &limits,
            ),
            None => command::run_args(tree, &self.command, &files, &limits),
        });
        Some((id, ran))
    }
}

/// What a watched test command saw, and the failed-test line that it read with.
type WatchedRun = (command::Watched, Option<manifest::StopAt>);

fn run_checks(ctx: &Ctx, step: &str, checks: Vec<CheckCommand>) -> Result<(), PackError> {
    run_checks_with(ctx, step, checks, None)
}

/// The test files of this run that a rerun must never hide, and the flaky passes
/// that the build check found (contract §6, "`build`: a failed test command").
struct Reruns {
    /// Cargo test targets of the frozen tests and of every test file the change touches.
    protected: BTreeSet<String>,
    /// Cargo test targets of the frozen tests.
    frozen: BTreeSet<String>,
    /// Cargo test targets of the test files that the change touches.
    changed: BTreeSet<String>,
    /// The frozen paths and the paths that the change touches, to find where a failed unit
    /// test is defined.
    frozen_files: Vec<String>,
    changed_files: Vec<String>,
    flaky: Vec<adlc_evidence::FlakyRerun>,
    /// The test commands that passed at their first try, which mutation may use as its
    /// classic baseline on the same tree.
    baselines: Vec<crate::mutation::build_baseline::Run>,
    /// The frozen or changed Rust files under a `tests/` folder that are no target of their
    /// own, such as a shared helper module. Any target can use one, so while this is not
    /// empty no failed target is known to be outside the change.
    unsure: Vec<String>,
    /// The failed test targets of test commands that did not pass, by kind.
    failed: crate::test_failure::TestFailure,
    /// The tests that failed at `test-first` outside the run's own tests.
    before: Option<crate::test_failure::BeforeChange>,
}

enum Rerun {
    /// The pack cannot select the failed test files, or one of them is protected.
    None,
    Passed(adlc_evidence::FlakyRerun),
    Failed(String),
}

impl Reruns {
    fn new(ctx: &Ctx, changed: &[String]) -> Result<Self, PackError> {
        let targets = |paths: &[String]| -> BTreeSet<String> {
            paths
                .iter()
                .filter_map(|path| crate::test_targets::cargo_target_of(path))
                .collect()
        };
        let frozen_paths: Vec<String> = Record::at_with(ctx, Some(changed))?
            .files()
            .iter()
            .map(|file| file.path.clone())
            .collect();
        let mut unsure: Vec<String> = Vec::new();
        for path in frozen_paths.iter().chain(changed) {
            if Path::new(path).extension().is_some_and(|ext| ext == "rs")
                && (path.starts_with("tests/") || path.contains("/tests/"))
                && crate::test_targets::cargo_target_of(path).is_none()
                && !unsure.contains(path)
            {
                unsure.push(path.clone());
            }
        }
        let frozen = targets(&frozen_paths);
        let changed_files = changed.to_vec();
        let changed = targets(changed);
        Ok(Self {
            protected: frozen.union(&changed).cloned().collect(),
            frozen,
            changed,
            frozen_files: frozen_paths,
            changed_files,
            flaky: Vec::new(),
            baselines: Vec::new(),
            unsure,
            failed: crate::test_failure::TestFailure::default(),
            before: crate::test_failure::before_change(ctx.run_dir),
        })
    }

    /// The failed tests of `check` when every one of them failed at `test-first` and none
    /// is a test that the run wrote or changed (contract §6, "Tests that failed before the
    /// change"). `None` when the pack cannot name every failed test, or any other test
    /// failed.
    fn failed_before(
        &self,
        ctx: &Ctx,
        step: &str,
        check: &CheckCommand,
        ran: &command::Ran,
    ) -> Option<Vec<String>> {
        let before = self.before.as_ref()?;
        if !self.unsure.is_empty()
            || !matches!(check.source, CheckSource::Test { .. })
            || !matches!(ran.exit, Exit::Code(_))
        {
            return None;
        }
        let output = full_output(ctx, step, check, ran);
        let found = crate::test_targets::cargo_failed_tests(&check.command, &output)?;
        let mut names = Vec::new();
        for test in &found.tests {
            if self.kind_of(ctx, test) != (false, false) || !before.has(test) {
                return None;
            }
            if !names.contains(&test.name) {
                names.push(test.name.clone());
            }
        }
        Some(names)
    }

    /// Records the failed test targets and test names of a test command that did not pass.
    /// Returns the targets, and the names of failed tests in other targets, that the run did
    /// not freeze or change, for the refusal. When a frozen or changed file under `tests/`
    /// is no target of its own, it records only that the command failed and those files:
    /// no failed test is then known to be outside the change.
    fn note_failure(
        &mut self,
        ctx: &Ctx,
        step: &str,
        check: &CheckCommand,
        ran: &command::Ran,
    ) -> (Vec<String>, Vec<String>) {
        if !matches!(check.source, CheckSource::Test { .. }) || !matches!(ran.exit, Exit::Code(_)) {
            return (Vec::new(), Vec::new());
        }
        if !self.unsure.is_empty() {
            for path in &self.unsure {
                if !self.failed.unclassified.contains(path) {
                    self.failed.unclassified.push(path.clone());
                }
            }
            return (Vec::new(), Vec::new());
        }
        let mut untouched = Vec::new();
        if let Some(failed) =
            crate::test_targets::cargo_failed_test_targets(&check.command, &ran.tail)
        {
            for target in failed {
                let frozen = self.frozen.contains(&target);
                let changed = self.changed.contains(&target);
                if !frozen && !changed {
                    untouched.push(target.clone());
                }
                self.failed.add(target, frozen, changed);
            }
        }
        let mut named = Vec::new();
        let output = full_output(ctx, step, check, ran);
        if let Some(found) = crate::test_targets::cargo_failed_tests(&check.command, &output) {
            for test in found.tests {
                let (frozen, changed) = self.kind_of(ctx, &test);
                let listed = test
                    .integration_target()
                    .is_some_and(|target| untouched.iter().any(|t| t == target));
                if !frozen && !changed && !listed && !named.contains(&test.name) {
                    named.push(test.name.clone());
                }
                self.failed.add_test(test.name, frozen, changed);
            }
        }
        (untouched, named)
    }

    /// Whether `test` is a test that the run froze, and whether the change touches it. An
    /// integration test counts by its target. A unit test counts by the frozen or changed
    /// Rust files that define a function of its name, so a name it shares with a frozen or
    /// changed test makes it one of the run's own tests.
    fn kind_of(&self, ctx: &Ctx, test: &crate::test_targets::FailedTest) -> (bool, bool) {
        if let Some(target) = test.integration_target() {
            return (self.frozen.contains(target), self.changed.contains(target));
        }
        let function = test.name.rsplit("::").next().unwrap_or(&test.name);
        (
            defines_function(ctx.top, &self.frozen_files, function),
            defines_function(ctx.top, &self.changed_files, function),
        )
    }

    /// Rerun only the failed test files of `check` once.
    fn attempt(&self, ctx: &Ctx, step: &str, check: &CheckCommand, ran: &command::Ran) -> Rerun {
        // A run that the core stopped at its time limit or by a signal named no failed
        // test files, and the tests after the stop never ran.
        let Exit::Code(exit) = ran.exit else {
            return Rerun::None;
        };
        if !matches!(check.source, CheckSource::Test { .. }) {
            return Rerun::None;
        }
        // A helper module under `tests/` has no target of its own, so any failed target
        // can be one of the run's own tests.
        if !self.unsure.is_empty() {
            return Rerun::None;
        }
        // Cargo prints its list on standard error. The mixed output can end with a line of
        // standard output that a reader thread delivered late.
        let Some(failed) = ran
            .stderr
            .as_deref()
            .and_then(|stderr| crate::test_targets::cargo_failed_targets(&check.command, stderr))
            .or_else(|| crate::test_targets::cargo_failed_targets(&check.command, &ran.tail))
        else {
            return self.attempt_by_name(ctx, step, check, ran, exit);
        };
        if failed.iter().any(|target| self.protected.contains(target)) {
            return Rerun::None;
        }
        // The end of the output chose the targets. Every other line must agree with it.
        if !self.output_names_only(ctx, step, check, ran, &failed, 1) {
            return Rerun::None;
        }
        let command = crate::test_targets::cargo_rerun(&check.command, &failed);
        let rerun = CheckCommand {
            id: format!("{}-rerun", check.id),
            label: format!("{} (rerun of the failed test files)", check.label),
            command: command.clone(),
            // The rerun covers no frozen test, so the first run's results still prove them.
            source: CheckSource::Test {
                results: None,
                ask: None,
            },
        };
        let log = |id: &str| flaky_log(ctx, step, id, ran);
        let first_log = log(&check.id);
        match rerun.run(ctx, step) {
            Ok(second) if second.passed() => Rerun::Passed(adlc_evidence::FlakyRerun {
                command: check.command.clone(),
                exit,
                failed,
                rerun: command,
                first_log,
                rerun_log: log(&rerun.id),
            }),
            Ok(second) => Rerun::Failed(format!(
                "The rerun of only the failed test files (`{command}`) failed too, so this is a real failure.\n{}",
                shown_output(ctx, step, &rerun, &second)
            )),
            Err(error) => Rerun::Failed(format!(
                "The rerun of only the failed test files (`{command}`) did not run, so this counts as a real failure: {error}"
            )),
        }
    }

    /// Whether the whole output of a failed test command names only `allowed` as failed
    /// integration test targets, in at most `lists` failed-target lists (contract §11.1,
    /// "Rerun of failed test files"). The run's tests print into this output, so text at
    /// its end alone proves nothing: a rerun needs every line to agree.
    ///
    /// The core reads the standard error from its own memory, because the log file is in
    /// the run folder. It reads the log too, for a list that a program printed elsewhere.
    fn output_names_only(
        &self,
        ctx: &Ctx,
        step: &str,
        check: &CheckCommand,
        ran: &command::Ran,
        allowed: &[String],
        lists: usize,
    ) -> bool {
        // A process that outlived the command can write below Cargo's last line.
        if ran.late_output {
            return false;
        }
        // Cut output can hide a line that names one of the run's own tests.
        let Some(stderr) = &ran.stderr else {
            return false;
        };
        let log = full_output(ctx, step, check, ran);
        [stderr.as_str(), log.as_str()].into_iter().all(|output| {
            let named = crate::test_targets::cargo_named_failures(output);
            named.lists <= lists
                && named
                    .targets
                    .iter()
                    .all(|target| allowed.contains(target) && !self.protected.contains(target))
        })
    }

    /// Rerun the failed tests of `check` once, alone, by name, when every one of them is
    /// outside the change and outside the frozen set (contract §6, "`build`: a failed test
    /// command"). A fail-fast command never ran the targets after the failed one, so after
    /// the failed tests pass alone, the whole command runs once more and must pass too.
    fn attempt_by_name(
        &self,
        ctx: &Ctx,
        step: &str,
        check: &CheckCommand,
        ran: &command::Ran,
        exit: i32,
    ) -> Rerun {
        if !self.unsure.is_empty() {
            return Rerun::None;
        }
        let output = full_output(ctx, step, check, ran);
        let Some(found) = crate::test_targets::cargo_failed_tests(&check.command, &output) else {
            return Rerun::None;
        };
        if found.tests.iter().any(|test| {
            let (frozen, changed) = self.kind_of(ctx, test);
            frozen || changed
        }) {
            return Rerun::None;
        }
        // Every line that names a failed test file must name a target read above.
        let targets: Vec<String> = found
            .tests
            .iter()
            .filter_map(|test| test.integration_target().map(str::to_owned))
            .collect();
        let lists = usize::from(!found.fail_fast);
        if !self.output_names_only(ctx, step, check, ran, &targets, lists) {
            return Rerun::None;
        }
        let alone = crate::test_targets::cargo_rerun_tests(&check.command, &found.tests);
        let rerun = CheckCommand {
            id: format!("{}-rerun", check.id),
            label: format!("{} (rerun of the failed tests alone)", check.label),
            command: alone.clone(),
            // The rerun covers no frozen test, so the first run's results still prove them.
            source: CheckSource::Test {
                results: None,
                ask: None,
            },
        };
        let first_log = flaky_log(ctx, step, &check.id, ran);
        match rerun.run(ctx, step) {
            Ok(second) if second.passed() => {}
            Ok(second) => {
                return Rerun::Failed(format!(
                    "The rerun of only the failed tests, alone (`{alone}`), failed too, so this is a real failure.\n{}",
                    shown_output(ctx, step, &rerun, &second)
                ));
            }
            Err(error) => {
                return Rerun::Failed(format!(
                    "The rerun of only the failed tests, alone (`{alone}`), did not run, so this counts as a real failure: {error}"
                ));
            }
        }
        let (command, rerun_log) = if found.fail_fast {
            let (results, ask) = match &check.source {
                CheckSource::Test { results, ask } => (results.clone(), ask.clone()),
                _ => (None, None),
            };
            // The whole run writes the results that prove the frozen tests afresh.
            if let Some(path) = &results
                && let Err(error) = std::fs::remove_file(path)
                && error.kind() != std::io::ErrorKind::NotFound
            {
                return Rerun::Failed(format!(
                    "The failed tests passed alone (`{alone}`), but the core cannot remove the first run's test results file: {error}. This counts as a real failure."
                ));
            }
            let whole = CheckCommand {
                id: format!("{}-full", check.id),
                label: format!(
                    "{} (whole command after the failed tests passed alone)",
                    check.label
                ),
                command: check.command.clone(),
                source: CheckSource::Test { results, ask },
            };
            match whole.run(ctx, step) {
                Ok(third) if third.passed() => (
                    format!("{alone} && {}", check.command),
                    flaky_log(ctx, step, &whole.id, &third),
                ),
                Ok(third) => {
                    return Rerun::Failed(format!(
                        "The failed tests passed alone (`{alone}`), but the whole test command failed when it ran once more, so this is a real failure.\n{}",
                        shown_output(ctx, step, &whole, &third)
                    ));
                }
                Err(error) => {
                    return Rerun::Failed(format!(
                        "The failed tests passed alone (`{alone}`), but the whole test command did not run once more, so this counts as a real failure: {error}"
                    ));
                }
            }
        } else {
            (alone, flaky_log(ctx, step, &rerun.id, ran))
        };
        let mut failed: Vec<String> = found.tests.into_iter().map(|test| test.name).collect();
        failed.sort();
        failed.dedup();
        Rerun::Passed(adlc_evidence::FlakyRerun {
            command: check.command.clone(),
            exit,
            failed,
            rerun: command,
            first_log,
            rerun_log,
        })
    }
}

/// The end of the log of command `id`, or of `ran`'s tail when the log cannot be read, for
/// a flaky-pass record.
fn flaky_log(ctx: &Ctx, step: &str, id: &str, ran: &command::Ran) -> String {
    std::fs::read(log_path(ctx, step, id)).map_or_else(
        |_| adlc_evidence::flaky_log(ran.tail.as_bytes()),
        |bytes| adlc_evidence::flaky_log(&bytes),
    )
}

/// The whole output of a check from its log, or its tail when the log is missing or cut at
/// its size limit.
fn full_output(ctx: &Ctx, step: &str, check: &CheckCommand, ran: &command::Ran) -> String {
    output_of(ctx, step, &check.id, ran)
}

/// The whole output of command `id` from its log, or its tail when the log is missing or
/// cut at its size limit.
fn output_of(ctx: &Ctx, step: &str, id: &str, ran: &command::Ran) -> String {
    std::fs::read(log_path(ctx, step, id))
        .ok()
        .filter(|bytes| bytes.len() < command::LOG_BYTES)
        .map_or_else(
            || ran.tail.clone(),
            |bytes| String::from_utf8_lossy(&bytes).into_owned(),
        )
}

/// Whether one of the Rust `files` defines a function named `function`. A file that exists
/// but cannot be read counts as defining it.
fn defines_function(top: &Path, files: &[String], function: &str) -> bool {
    let word = |b: u8| b.is_ascii_alphanumeric() || b == b'_';
    let needle = format!("fn {function}");
    files
        .iter()
        .filter(|file| file.ends_with(".rs"))
        .any(|file| match std::fs::read(top.join(file)) {
            Ok(bytes) => {
                let text = String::from_utf8_lossy(&bytes);
                text.match_indices(&needle).any(|(at, _)| {
                    let before = at.checked_sub(1).map(|i| text.as_bytes()[i]);
                    let after = text.as_bytes().get(at + needle.len()).copied();
                    !before.is_some_and(word) && !after.is_some_and(word)
                })
            }
            Err(error) => error.kind() != std::io::ErrorKind::NotFound,
        })
}

fn run_checks_with(
    ctx: &Ctx,
    step: &str,
    checks: Vec<CheckCommand>,
    mut reruns: Option<&mut Reruns>,
) -> Result<(), PackError> {
    let mut failures = Vec::new();
    let mut setup_error: Option<PackError> = None;
    // Whether a test outside the run's change failed.
    let mut outside = false;
    // The files under `tests/` that kept the pack from sorting a failed test command's tests.
    let mut unclassified: Vec<String> = Vec::new();
    // The failed test targets and the command that reruns only them, per test command.
    let mut targeted = Vec::new();
    // Whether a done-when check failed. The test commands after it then do not start.
    let mut check_failed = false;
    let mut skipped = Vec::new();
    // Test commands that the core stopped at their time limit before any test failed.
    let mut timed_out = Vec::new();
    // Whether a command failed in a way that the change can cause and the builder can fix.
    let mut real_failure = false;
    // The result of each done-when check, for a refusal at the time limit.
    let mut check_results = Vec::new();
    // The failed tests that failed at `test-first` too, and whether every failed command
    // failed only in such tests (contract §6, "Tests that failed before the change").
    let mut before_change: Vec<String> = Vec::new();
    let mut only_before = true;
    // The static checks that failed the same way on the run base, and whether every failed
    // command did (contract §6, "Static checks that failed on the base").
    let mut on_base: Vec<String> = Vec::new();
    let mut only_on_base = step == "static-checks";
    let mut base_tree = None;
    for check in checks {
        let CheckCommand { label, command, .. } = &check;
        let appendix = matches!(check.source, CheckSource::Appendix);
        if check_failed && matches!(check.source, CheckSource::Test { .. }) {
            // The trace shows the command as not run.
            if let Ok(limits) = limits(ctx, step, &check.id) {
                crate::trace::command(&limits, Duration::ZERO, None);
            }
            skipped.push(format!("`{command}`"));
            continue;
        }
        // Build keeps the time and the passed tests of each plain test command, which
        // mutation may use as its classic baseline.
        let keep = reruns.is_some()
            && matches!(
                check.source,
                CheckSource::Test {
                    results: None,
                    ask: None
                }
            );
        let started = Instant::now();
        let (result, watched) = if keep {
            check.run_watched(ctx, step)
        } else {
            (check.run(ctx, step), None)
        };
        let took = started.elapsed();
        // A missing program is a setup error: every command still runs.
        if appendix
            && match &result {
                Ok(ran) => !ran.passed(),
                Err(e) => {
                    e.kind != crate::ErrorKind::Setup && e.cause != Some("program-unavailable")
                }
            }
        {
            check_failed = true;
        }
        match result {
            Ok(ran) if ran.passed() => {
                if appendix {
                    check_results.push(format!("{label} (`{command}`) passed."));
                }
                if let (Some(reruns), Some((watched, stop))) = (reruns.as_deref_mut(), watched) {
                    // As the mutation baseline keeps them: a run that named a failed test or
                    // no passed test gives no names.
                    let passed = (stop.is_some() && !watched.failed && !watched.passed.is_empty())
                        .then(|| watched.passed.into_iter().collect());
                    reruns.baselines.push(crate::mutation::build_baseline::Run {
                        command: command.clone(),
                        took: Duration::from_millis(
                            u64::try_from(took.as_millis()).unwrap_or(u64::MAX),
                        ),
                        passed,
                        stop,
                    });
                }
            }
            Ok(ran) => {
                let rerun = reruns.as_deref().map_or(Rerun::None, |reruns| {
                    reruns.attempt(ctx, step, &check, &ran)
                });
                let rerun = match rerun {
                    Rerun::Passed(flaky) => {
                        if let Some(reruns) = reruns.as_deref_mut() {
                            reruns.flaky.push(flaky);
                        }
                        continue;
                    }
                    Rerun::Failed(message) => Some(message),
                    Rerun::None => None,
                };
                let (untouched, named) = reruns
                    .as_deref_mut()
                    .map(|reruns| reruns.note_failure(ctx, step, &check, &ran))
                    .unwrap_or_default();
                if let Some(reruns) = reruns.as_deref() {
                    for path in &reruns.failed.unclassified {
                        if !unclassified.contains(path) {
                            unclassified.push(path.clone());
                        }
                    }
                }
                match reruns
                    .as_deref()
                    .filter(|_| step == "build")
                    .and_then(|reruns| reruns.failed_before(ctx, step, &check, &ran))
                {
                    Some(names) => {
                        for name in names {
                            if !before_change.contains(&name) {
                                before_change.push(name);
                            }
                        }
                    }
                    None => only_before = false,
                }
                // A test command stopped at its time limit is no fault of the change
                // unless a test failed before the stop (contract §6, "`build`: a test
                // command stopped at its time limit").
                let stopped = (step == "build"
                    && matches!(check.source, CheckSource::Test { .. })
                    && ran.exit == Exit::TimedOut)
                    .then(|| {
                        crate::test_targets::CargoProgress::of(&full_output(
                            ctx, step, &check, &ran,
                        ))
                    })
                    .filter(|progress| !progress.failed);
                if let Some(progress) = stopped {
                    let cargo = command.split_whitespace().next().is_some_and(|program| {
                        Path::new(program)
                            .file_stem()
                            .and_then(|stem| stem.to_str())
                            == Some("cargo")
                    });
                    timed_out.push((
                        label.clone(),
                        command.clone(),
                        ran.took,
                        cargo.then_some(progress),
                    ));
                } else {
                    real_failure = true;
                    crate::trace::cause(
                        if matches!(step, "static-checks" | "mutation-static-checks") {
                            "static-check-failed"
                        } else if matches!(&check.source, CheckSource::Test { .. }) {
                            "test-failed"
                        } else {
                            "check-failed"
                        },
                    );
                }
                let exit = match ran.exit {
                    Exit::Code(code) => format!("exit code {code}"),
                    Exit::Signal => "a signal".into(),
                    Exit::TimedOut => "a timeout".into(),
                };
                if appendix {
                    check_results.push(format!("{label} (`{command}`) failed with {exit}."));
                }
                if matches!(check.source, CheckSource::Test { .. })
                    && matches!(ran.exit, Exit::Code(_))
                    && let Some(rerun) =
                        crate::test_targets::cargo_failed_rerun(&check.command, &ran.tail)
                {
                    targeted.push(rerun);
                }
                let mut failure = format!(
                    "{label} (`{command}`) failed with {exit}.\n{}",
                    shown_output(ctx, step, &check, &ran)
                );
                if let Some(rerun) = rerun {
                    failure.push('\n');
                    failure.push_str(&rerun);
                }
                if !untouched.is_empty() {
                    failure.push_str(&format!(
                        "\nThe failed test targets {} are tests that this run did not write or change.",
                        backticked(&untouched)
                    ));
                    outside = true;
                }
                if !named.is_empty() {
                    failure.push_str(&format!(
                        "\nThe failed tests {} are tests that this run did not write or change.",
                        backticked(&named)
                    ));
                    outside = true;
                }
                if !unclassified.is_empty() && matches!(check.source, CheckSource::Test { .. }) {
                    failure.push('\n');
                    failure.push_str(&unclassified_text(&unclassified));
                }
                failures.push(failure);
                if only_on_base && failed_on_base(ctx, step, &check, &ran, &mut base_tree) {
                    on_base.push(label.clone());
                } else {
                    only_on_base = false;
                }
            }
            Err(mut e) if e.kind == crate::ErrorKind::Setup => {
                if matches!(step, "review" | "second-opinion") {
                    e.message = format!("`{command}`: {}", e.message);
                }
                if let Some(first) = setup_error.as_mut() {
                    first.message.push_str(&format!("\n{}", e.message));
                    if !first.next.contains(&e.next) {
                        first.next.push_str(&format!("\n{}", e.next));
                    }
                } else {
                    setup_error = Some(e);
                }
            }
            Err(e) => {
                only_before = false;
                only_on_base = false;
                if let Some(cause) = e.cause {
                    crate::trace::cause(cause);
                }
                if e.cause == Some("budget-exhausted") {
                    if appendix {
                        check_results.push(format!(
                            "{label} (`{command}`) did not run, because no time was left."
                        ));
                    }
                } else {
                    real_failure = true;
                    if appendix {
                        check_results.push(format!("{label} (`{command}`) could not run."));
                    }
                }
                failures.push(format!("{label} (`{command}`): {e}"));
            }
        }
    }
    if !skipped.is_empty() {
        failures.push(format!(
            "The core did not run the test {} {}, because a done-when check failed. The test commands run once every check passes.",
            if skipped.len() == 1 { "command" } else { "commands" },
            skipped.join(", ")
        ));
    }
    if !timed_out.is_empty() && !failures.is_empty() {
        if real_failure {
            crate::trace::cause("test-failed");
        } else {
            crate::trace::cause(TIMED_OUT_CAUSE);
            let mut facts = Vec::new();
            for (label, command, took, progress) in timed_out {
                facts.push(format!(
                    "{label} (`{command}`) ran for {} s, and the core stopped it at the step time limit.",
                    took.as_secs()
                ));
                if let Some(progress) = progress {
                    facts.push(progress.text());
                }
            }
            facts.extend(check_results);
            facts.push(TIMED_OUT_CAUSE_TEXT.into());
            failures.push(facts.join("\n"));
            let mut message = failures.join("\n");
            let mut next = TIMED_OUT_NEXT.to_owned();
            if let Some(setup) = setup_error {
                message.push('\n');
                message.push_str(&setup.message);
                next.push('\n');
                next.push_str(&setup.next);
            }
            return Err(PackError::new(message, next).with_cause(TIMED_OUT_CAUSE));
        }
    }
    if failures.is_empty() {
        setup_error.map_or(Ok(()), Err)
    } else if only_before
        && !before_change.is_empty()
        && timed_out.is_empty()
        && skipped.is_empty()
        && setup_error.is_none()
    {
        // The builder cannot fix a test that failed before the change, so the core asks
        // the owner at once and spends no try. The check still fails.
        crate::trace::cause(BEFORE_CHANGE_CAUSE);
        failures.push(format!(
            "The failed tests {} also failed at test-first, before the change. They are not tests of test-first, and the run did not change them.",
            backticked(&before_change)
        ));
        Err(PackError::new(failures.join("\n"), BEFORE_CHANGE_NEXT).with_cause(BEFORE_CHANGE_CAUSE))
    } else if only_on_base
        && on_base.len() == failures.len()
        && timed_out.is_empty()
        && skipped.is_empty()
        && setup_error.is_none()
    {
        // The builder cannot fix a check that fails the same way without the change, so
        // the owner decides at once and no try is spent. The check still fails.
        failures.push(format!(
            "{} also {} on the run base, before the change, with the same failure lines. The change did not cause {}.",
            on_base.join(", "),
            if on_base.len() == 1 { "fails" } else { "fail" },
            if on_base.len() == 1 { "this failure" } else { "these failures" },
        ));
        Err(PackError::new(failures.join("\n"), STATIC_BASE_NEXT).with_cause(STATIC_BASE_CAUSE))
    } else {
        let mut next = if step == "static-checks" {
            STATIC_CHECKS_NEXT
        } else {
            "Dispatch the builder to fix every failed check, then call done. The core runs every check itself."
        }.to_owned();
        for (targets, rerun) in targeted {
            next.push_str(&format!(
                " To reproduce the failure quickly, rerun only the failed test targets {} with `{rerun}`. `done` still runs the whole test command.",
                backticked(&targets)
            ));
        }
        if outside {
            next.push_str(UNTOUCHED_NEXT);
        }
        if !unclassified.is_empty() {
            next.push_str(UNCLASSIFIED_NEXT);
        }
        if let Some(setup) = setup_error {
            failures.push(setup.message);
            next.push('\n');
            next.push_str(&setup.next);
        }
        Err(PackError::new(failures.join("\n"), next))
    }
}
/// The trace cause of a `build` refusal whose only failure is a test command that the core
/// stopped at its time limit (contract §6, "`build`: a test command stopped at its time
/// limit"). The core then asks the owner at once and adds no try.
pub const TIMED_OUT_CAUSE: &str = "test-command-timed-out";
const TIMED_OUT_CAUSE_TEXT: &str = "No test failed. The likely cause is load on the machine, or a test suite that needs more time than the step time limit. The change has nothing to fix for this.";
const TIMED_OUT_NEXT: &str = "Do not change code for this: no test failed. Lower the load on the machine, or narrow the test command with test.scopes in .adlc/config.json on the base branch, then run the build checks again.";

/// The next action of a `static-checks` refusal that the builder can fix.
const STATIC_CHECKS_NEXT: &str = "Dispatch the builder to fix every failed check. For missing tools, install them as the pack's README (packs/<id>/README.md in the adlc repository) says, or replace the command under staticChecks in .adlc/config.json before restarting the run. Then call done.";

/// A failure that the builder can fix joined a refusal of checks that fail on the run base,
/// so the builder fixes it first and no owner is asked.
fn not_only_on_base(error: &mut PackError) {
    if error.cause == Some(STATIC_BASE_CAUSE) {
        error.cause = None;
        error.next = STATIC_CHECKS_NEXT.into();
    }
}

/// The trace cause of a `static-checks` refusal whose only failures are static checks that
/// fail the same way on the run base (contract §6, "Static checks that failed on the
/// base"). The core then asks the owner at once and adds no try.
pub const STATIC_BASE_CAUSE: &str = "static-check-failed-on-base";
const STATIC_BASE_NEXT: &str = "Do not change code for this: the change did not cause these failures. Fix them on the base branch in a separate pull request, or fix this machine or its setup when that is the cause. No answer skips a check: static-checks passes only when every static check passes.";

/// Whether a static check that failed at `static-checks` fails the same way on the run
/// base (contract §6, "Static checks that failed on the base"). `tree` holds the export of
/// the run base, made at the first call, or `None` when the export failed.
fn failed_on_base(
    ctx: &Ctx,
    step: &str,
    check: &CheckCommand,
    ran: &command::Ran,
    tree: &mut Option<Option<crate::base_proof::BaseExport>>,
) -> bool {
    let failed = |exit: Exit| matches!(exit, Exit::Code(code) if code != 0);
    if step != "static-checks"
        || !failed(ran.exit)
        || !matches!(
            check.source,
            CheckSource::Static { .. } | CheckSource::Repository { .. }
        )
    {
        return false;
    }
    let tree = tree.get_or_insert_with(|| {
        let base = changes::base(ctx.run_dir).ok()?;
        let base = crate::base_proof::resolve_commit(ctx.top, &base).ok()?;
        let head = crate::base_proof::resolve_commit(ctx.top, "HEAD").ok()?;
        crate::base_proof::BaseExport::new(ctx.top, &base, &head, &[]).ok()
    });
    let Some(tree) = tree else {
        return false;
    };
    let path = tree.path();
    let Some((id, Ok(base_ran))) = check.run_on_base(ctx, step, &path) else {
        return false;
    };
    if !failed(base_ran.exit) {
        return false;
    }
    let roots = |dir: &Path| -> Vec<String> {
        let mut roots = vec![dir.to_string_lossy().into_owned()];
        if let Ok(real) = dir.canonicalize() {
            roots.push(real.to_string_lossy().into_owned());
        }
        roots
    };
    let (top_roots, base_roots) = (roots(ctx.top), roots(&path));
    let branch = crate::static_base::failure_lines(&full_output(ctx, step, check, ran), &top_roots);
    let base =
        crate::static_base::failure_lines(&output_of(ctx, step, &id, &base_ran), &base_roots);
    crate::static_base::same_on_base(&branch, &base)
}

/// The trace cause of a `build` refusal whose only failures are tests that failed at
/// `test-first` too and that are not the run's own (contract §6, "Tests that failed before
/// the change"). The core then asks the owner at once and adds no try.
pub const BEFORE_CHANGE_CAUSE: &str = "test-failed-before-change";
const BEFORE_CHANGE_NEXT: &str = "Do not change code or those tests for this. Fix the tests on the base branch in a separate pull request, or fix this machine or its setup when that is the cause. No answer skips a check: build passes only when its test command and every done-when check pass.";

/// The next action for a failure in a test that the run did not write or change
/// (contract §6, "A test outside the change fails").
const UNTOUCHED_NEXT: &str = " A failed test outside the run's change can still fail because of the change, so check that first. If the change cannot cause it, do not change or skip that test: call done with a report as `text` (`--test-report <report>` on the command line) that names the test and why. The core then asks the owner.";

/// The sentence of a failed test command when the run froze or changed `files`, files under
/// `tests/` that are no test target of their own (contract §6, "A test outside the change
/// fails").
pub fn unclassified_text(files: &[String]) -> String {
    format!(
        "The core cannot tell which failed tests are outside the change. This run wrote or changed {}, under a `tests/` folder but no test target of its own, so any test can use {}. The core reruns no failed test and calls none of them outside the change.",
        backticked(files),
        if files.len() == 1 { "it" } else { "them" }
    )
}

/// The next action for a failed test command whose tests the core cannot sort (contract §6,
/// "A test outside the change fails").
pub const UNCLASSIFIED_NEXT: &str = " A report with `--test-report` cannot reach the owner while the core cannot tell which failed tests are the run's own. Read each failure in the log. When a failed test reads state of this machine instead of a fixture of its own, such as personal settings, the home folder or an environment variable, give the test its own fixture. Do not ask the owner to change their settings or machine so that tests pass.";

/// The output of a failed check for its refusal (contract §6, "`build`: the failure text").
/// A test command's output leaves out passing `test … ok` lines and says so, with the
/// path of the full log. It reads that log, so the freed room holds earlier failure
/// lines. Any other output is the tail as it is.
fn shown_output(ctx: &Ctx, step: &str, check: &CheckCommand, ran: &command::Ran) -> String {
    if !matches!(check.source, CheckSource::Test { .. }) {
        return ran.tail.clone();
    }
    let path = log_path(ctx, step, &check.id);
    let limit = Limits::default().tail_bytes;
    // A log cut at its size limit lacks the end of the output; the tail has it.
    let log = std::fs::read(&path)
        .ok()
        .filter(|bytes| bytes.len() < command::LOG_BYTES)
        .map(|bytes| String::from_utf8_lossy(&bytes).into_owned());
    let trimmed = crate::test_targets::without_passing_tests(&ran.tail, limit);
    if trimmed.passing == 0 {
        return ran.tail.clone();
    }
    let trimmed = log
        .map(|log| crate::test_targets::without_passing_tests(&log, limit))
        .unwrap_or(trimmed);
    let shown = path
        .strip_prefix(ctx.top)
        .unwrap_or(&path)
        .display()
        .to_string()
        .replace('\\', "/");
    let cut = if trimmed.cut > 0 {
        format!(
            " and {} earlier lines over the {limit}-byte limit",
            trimmed.cut
        )
    } else {
        String::new()
    };
    format!(
        "[Left out {} passing `test … ok` lines{cut}. The full log is `{shown}`.]\n{}",
        trimmed.passing, trimmed.text
    )
}

/// `names` in backticks, joined with commas.
fn backticked(names: &[String]) -> String {
    names
        .iter()
        .map(|name| format!("`{name}`"))
        .collect::<Vec<_>>()
        .join(", ")
}

/// Run a test command. With a results file, refuse one that already exists,
/// then name the file to the command. With `ask`, the command is a runner that the core
/// asks for its results: the arguments of `ask` follow the configured command.
fn run_test(
    ctx: &Ctx,
    command: &str,
    limits: &Limits,
    results: Option<&Path>,
    ask: Option<&crate::test_runner::Ask>,
) -> Result<command::Ran, PackError> {
    let Some(results) = results else {
        return command::run_test(ctx.top, command, limits);
    };
    crate::test_results::prepare(results)?;
    // The command runs from its own folder, so name the file by its full path.
    let results = std::path::absolute(results).unwrap_or_else(|_| results.to_path_buf());
    let asked = match ask {
        Some(ask) => Some(ask.command(command, &results).ok_or_else(|| {
            PackError::new(
                format!(
                    "The core cannot name the results file `{}` to `{command}` as one word.",
                    results.display()
                ),
                "Set the system temporary folder to a path without line breaks, then call done.",
            )
        })?),
        None => None,
    };
    let command = asked.as_deref().unwrap_or(command);
    command::run_test_with_env(
        ctx.top,
        command,
        limits,
        &[(crate::test_results::RESULTS_ENV, results.as_os_str())],
        &[],
    )
    .map(|(ran, _)| ran)
}

pub fn build(ctx: &Ctx) -> Verdict {
    verdict(build_check(ctx, false))
}

pub fn build_full(ctx: &Ctx) -> Verdict {
    verdict(build_check(ctx, false))
}

pub fn review_tests(ctx: &Ctx, step: &str, commands: &[String]) -> Result<(), PackError> {
    let checks = commands
        .iter()
        .enumerate()
        .map(|(i, command)| CheckCommand {
            id: format!("test-{}", i + 1),
            label: "Review test command".into(),
            command: command.clone(),
            source: CheckSource::Test {
                results: None,
                ask: None,
            },
        })
        .collect();
    run_checks(ctx, step, checks)
}

/// Capture the already-checked minimal change for the subsequent static checks.
pub fn record_minimal(ctx: &Ctx) -> Verdict {
    verdict((|| {
        let snapshot = changes::snapshot(ctx.top, ctx.run_dir)?;
        changes::save_built(ctx.run_dir, &snapshot)
    })())
}
/// The Appendix checks that changed after the last plan approval, and the files that the
/// approved checks run that changed since, one line each (contract §6, "Appendix checks at
/// build"). Build runs the current checks; the review packet and the gate comment show these.
pub fn checks_changed_after_approval(ctx: &Ctx) -> Result<Vec<String>, PackError> {
    let Some((commit, approved)) = approved_spec(ctx)? else {
        return Ok(Vec::new());
    };
    let text = std::fs::read_to_string(change_dir(ctx).join("spec.md")).map_err(|e| {
        PackError::new(
            format!("Cannot read spec.md: {e}."),
            "Restore spec.md and its Appendix checks, then call done.",
        )
    })?;
    let spec = spec::parse(&text).map_err(problems)?;
    let mut lines: Vec<String> = adlc_ticket::approval::changed_checks(&approved, &spec)
        .into_iter()
        .map(|problem| problem.message)
        .collect();
    let tests: Vec<String> = Record::at(ctx)?
        .files()
        .iter()
        .map(|file| file.path.clone())
        .collect();
    lines.extend(
        crate::check_files::changed_run_files(ctx.top, &commit, &spec.checks(), &tests)?
            .into_iter()
            .map(|problem| problem.message),
    );
    Ok(lines)
}

/// The last approval's plan commit, `planCommit` in the run log, and the spec
/// at it. A run log without one gives none.
fn approved_spec(ctx: &Ctx) -> Result<Option<(String, spec::Spec)>, PackError> {
    let restart = "The run's saved state is missing or changed. Ask the owner to restart the run with /adlc-next.";
    let log = match std::fs::read_to_string(ctx.run_dir.join("log.jsonl")) {
        Ok(log) => log,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(error) => {
            return Err(PackError::new(
                format!("Cannot read the run log: {error}."),
                restart,
            ));
        }
    };
    let Some(commit) = log.lines().rev().find_map(|line| {
        let entry: serde_json::Value = serde_json::from_str(line).ok()?;
        entry["planCommit"].as_str().map(str::to_string)
    }) else {
        return Ok(None);
    };
    let unreadable = |reason: &str| {
        PackError::new(
            format!("Cannot read spec.md at the approved plan commit {commit}: {reason}."),
            restart,
        )
    };
    if !adlc_evidence::object_id(&commit) {
        return Err(unreadable("the run log names no commit"));
    }
    let object = format!("{commit}:.adlc/changes/{}/spec.md", ctx.folder);
    let output = changes::git(ctx.top, &["cat-file", "blob", &object])?;
    if !output.status.success() {
        return Err(unreadable("git cannot find it"));
    }
    let text = String::from_utf8(output.stdout).map_err(|_| unreadable("it is not UTF-8"))?;
    let spec = spec::parse(&text).map_err(|_| unreadable("it does not parse"))?;
    Ok(Some((commit, spec)))
}
fn build_check(ctx: &Ctx, full: bool) -> Result<(), PackError> {
    clear_flaky(ctx.run_dir)?;
    clear_unproven(ctx.run_dir)?;
    crate::test_failure::clear(ctx.run_dir)?;
    let (built, _) = build_checked(ctx, "build", full)?;
    changes::save_built(ctx.run_dir, &built)
}

/// The run file that names the flaky passes of the last passing test run. The core
/// records it as `flaky-test` evidence on the statement of `step` (contract §6).
pub const FLAKY_FILE: &str = "flaky-tests.json";

fn clear_flaky(run_dir: &Path) -> Result<(), PackError> {
    match std::fs::remove_file(run_dir.join(FLAKY_FILE)) {
        Ok(()) => Ok(()),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(e) => Err(PackError::new(
            format!("Cannot remove the old {FLAKY_FILE}: {e}."),
            "Make the run folder writable, then call done.",
        )),
    }
}

fn save_flaky(
    ctx: &Ctx,
    step: &str,
    flaky: Vec<adlc_evidence::FlakyRerun>,
) -> Result<(), PackError> {
    if flaky.is_empty() {
        return Ok(());
    }
    let tree = adlc_evidence::subject(ctx.top, "HEAD", None)
        .map_err(|e| PackError::new(e.message, e.next))?
        .git_tree;
    let record = adlc_evidence::FlakyEvidence {
        schema: adlc_evidence::FLAKY_SCHEMA.into(),
        step: step.into(),
        tree,
        reruns: flaky,
    };
    let bytes = serde_json::to_vec(&record).map_err(|e| {
        PackError::new(
            format!("Cannot encode {FLAKY_FILE}: {e}."),
            "Call done to rerun the tests.",
        )
    })?;
    std::fs::write(ctx.run_dir.join(FLAKY_FILE), bytes).map_err(|e| {
        PackError::new(
            format!("Cannot write {FLAKY_FILE}: {e}."),
            "Make the run folder writable, then call done.",
        )
    })
}

/// The flaky passes that the last check of `step` saved, for its statement. The record
/// must name `step` and `tree`, the tree that the statement certifies.
pub fn statement_flaky(
    run_dir: &Path,
    step: &str,
    tree: &str,
) -> Result<Option<Vec<u8>>, PackError> {
    let bytes = match std::fs::read(run_dir.join(FLAKY_FILE)) {
        Ok(bytes) => bytes,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(e) => {
            return Err(PackError::new(
                format!("Cannot read {FLAKY_FILE}: {e}."),
                format!("Make the run folder readable, then call done to rerun {step}."),
            ));
        }
    };
    let record: adlc_evidence::FlakyEvidence = serde_json::from_slice(&bytes).map_err(|e| {
        PackError::new(
            format!("Cannot read {FLAKY_FILE}: {e}."),
            format!("Call done to rerun {step}."),
        )
    })?;
    if record.step != step {
        // Another step's check saved it; this statement ran no tests that flaked.
        return Ok(None);
    }
    if let Some(problem) = record.shape_problem() {
        return Err(PackError::new(
            format!("{FLAKY_FILE} is not a valid flaky-pass record: {problem}."),
            format!("Call done to rerun {step}."),
        ));
    }
    if record.tree != tree {
        return Err(PackError::new(
            format!("{FLAKY_FILE} names another tree than the one {step} checked."),
            format!("Call done to rerun {step}."),
        ));
    }
    Ok(Some(bytes))
}

/// The run file that names the frozen test files that the last passing test run did not
/// prove to run. The core records it as `unproven-tests` evidence on the statement of
/// `step` (contract §11.1, "Frozen tests that the core did not prove").
pub const UNPROVEN_FILE: &str = "unproven-tests.json";

/// The unproven-tests record of the last check in this process, by run folder: the step and
/// the record bytes, or no bytes when that check proved every frozen test. The statement
/// recorder reads it first, so a process that the tests leave behind cannot hide the record by
/// removing or rewriting the run file.
static CHECKED_UNPROVEN: std::sync::Mutex<Vec<CheckedUnproven>> = std::sync::Mutex::new(Vec::new());

/// A run folder, the step whose check ran, and the record bytes of that check, if any.
type CheckedUnproven = (PathBuf, String, Option<Vec<u8>>);

/// Keep the result of a check of `step` for `run_dir` in memory.
fn remember_unproven(run_dir: &Path, step: &str, bytes: Option<Vec<u8>>) {
    let mut checked = CHECKED_UNPROVEN
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    checked.retain(|(dir, _, _)| dir != run_dir);
    checked.push((run_dir.to_path_buf(), step.to_string(), bytes));
}

/// The record that a check in this process kept for `run_dir`. `None` when no check of this
/// process ran for it.
fn remembered_unproven(run_dir: &Path) -> Option<(String, Option<Vec<u8>>)> {
    CHECKED_UNPROVEN
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .iter()
        .find(|(dir, _, _)| dir == run_dir)
        .map(|(_, step, bytes)| (step.clone(), bytes.clone()))
}

fn clear_unproven(run_dir: &Path) -> Result<(), PackError> {
    CHECKED_UNPROVEN
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .retain(|(dir, _, _)| dir != run_dir);
    match std::fs::remove_file(run_dir.join(UNPROVEN_FILE)) {
        Ok(()) => Ok(()),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(e) => Err(PackError::new(
            format!("Cannot remove the old {UNPROVEN_FILE}: {e}."),
            "Make the run folder writable, then call done.",
        )),
    }
}

fn save_unproven(
    ctx: &Ctx,
    step: &str,
    unproven: crate::test_runner::Unproven,
) -> Result<(), PackError> {
    if unproven.files.is_empty() {
        remember_unproven(ctx.run_dir, step, None);
        return Ok(());
    }
    let tree = adlc_evidence::subject(ctx.top, "HEAD", None)
        .map_err(|e| PackError::new(e.message, e.next))?
        .git_tree;
    let record = adlc_evidence::UnprovenTests {
        schema: adlc_evidence::UNPROVEN_SCHEMA.into(),
        step: step.into(),
        tree,
        files: unproven.files,
        commands: unproven.commands,
    };
    let bytes = serde_json::to_vec(&record).map_err(|e| {
        PackError::new(
            format!("Cannot encode {UNPROVEN_FILE}: {e}."),
            "Call done to rerun the tests.",
        )
    })?;
    remember_unproven(ctx.run_dir, step, Some(bytes.clone()));
    std::fs::write(ctx.run_dir.join(UNPROVEN_FILE), bytes).map_err(|e| {
        PackError::new(
            format!("Cannot write {UNPROVEN_FILE}: {e}."),
            "Make the run folder writable, then call done.",
        )
    })
}

/// The frozen tests that the last check of `step` did not prove to run, for its statement.
/// The record must name `step` and `tree`, the tree that the statement certifies.
///
/// When a check of this process ran for `run_dir`, the record comes from memory, and the run
/// file does not count. Only a statement without such a check reads the run file.
pub fn statement_unproven(
    run_dir: &Path,
    step: &str,
    tree: &str,
) -> Result<Option<Vec<u8>>, PackError> {
    let remembered = remembered_unproven(run_dir);
    let read = match remembered {
        Some((checked, bytes)) if checked == step => Ok(bytes),
        // Another step's check ran last; this statement ran no tests.
        Some(_) => return Ok(None),
        None => std::fs::read(run_dir.join(UNPROVEN_FILE)).map(Some),
    };
    let bytes = match read {
        Ok(Some(bytes)) => bytes,
        Ok(None) => return Ok(None),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(e) => {
            return Err(PackError::new(
                format!("Cannot read {UNPROVEN_FILE}: {e}."),
                format!("Make the run folder readable, then call done to rerun {step}."),
            ));
        }
    };
    let record: adlc_evidence::UnprovenTests = serde_json::from_slice(&bytes).map_err(|e| {
        PackError::new(
            format!("Cannot read {UNPROVEN_FILE}: {e}."),
            format!("Call done to rerun {step}."),
        )
    })?;
    if record.step != step {
        // Another step's check saved it; this statement ran no tests.
        return Ok(None);
    }
    if let Some(problem) = record.shape_problem() {
        return Err(PackError::new(
            format!("{UNPROVEN_FILE} is not a valid record: {problem}."),
            format!("Call done to rerun {step}."),
        ));
    }
    if record.tree != tree {
        return Err(PackError::new(
            format!("{UNPROVEN_FILE} names another tree than the one {step} checked."),
            format!("Call done to rerun {step}."),
        ));
    }
    Ok(Some(bytes))
}

/// With `test.broadTests` set to `ci`, `build` runs only the test targets of the changed
/// tests and of the tests of test-first. CI runs the broad tests (contract §11, "Broad
/// tests in CI"). A command that the pack cannot limit runs as configured.
fn narrow_for_ci(
    ctx: &Ctx,
    selected: config::SelectedTest,
    changed: &[String],
    frozen: &Record,
) -> Result<config::SelectedTest, PackError> {
    if config::ci_checks(ctx.top, config::At::Run(ctx.run_dir))?.is_none() {
        return Ok(selected);
    }
    let packs = manifest::builtin()?;
    let data = test_data_at_run_base(ctx)?;
    let mut tests: Vec<String> = changed
        .iter()
        .filter(|path| {
            ctx.top.join(path).is_file() && crate::test_data::is_test_or_data(packs, &data, path)
        })
        .cloned()
        .collect();
    for path in frozen.existing_paths(ctx.top) {
        if !tests.contains(&path) {
            tests.push(path);
        }
    }
    tests.sort();
    Ok(crate::test_targets::for_changed_tests(
        ctx.top, &selected, &tests,
    ))
}

/// The statement evidence of a run whose broad tests CI runs: the CI checks of the run's
/// config (contract §9, "Broad tests evidence"). `None` when the broad tests run locally.
pub fn statement_broad_tests(
    top: &Path,
    run_dir: &Path,
) -> Result<Option<serde_json::Value>, PackError> {
    Ok(
        config::ci_checks(top, config::At::Run(run_dir))?.map(|checks| {
            serde_json::json!({
                "schema": adlc_evidence::BROAD_TESTS_SCHEMA,
                "broadTests": "ci",
                "ciChecks": checks,
            })
        }),
    )
}

fn build_checked<'a>(
    ctx: &Ctx<'a>,
    step: &str,
    _full: bool,
) -> Result<(serde_json::Value, changes::ChangeSnapshot<'a>), PackError> {
    let before_base = changes::base(ctx.run_dir)?;
    let changed = changes::ChangeSnapshot::read_in(ctx.top, ctx.run_dir, &before_base)?;
    let frozen = Record::at_with(ctx, Some(&changed.paths))?;
    // A command that edits the tests it runs cannot prove them.
    let watched = test_record::freeze(ctx.top, &frozen.existing_paths(ctx.top))?;
    let selected = selected_test(ctx.top, ctx.run_dir, &changed.paths)?;
    let selected = narrow_for_ci(ctx, selected, &changed.paths, &frozen)?;
    // The script behind a test command must be the script at the run base.
    crate::test_proof::scripts_unchanged(
        ctx.top,
        &changes::base(ctx.run_dir)?,
        &selected.commands(),
    )?;
    crate::static_overlap::clear(ctx.run_dir);
    crate::mutation::build_baseline::clear(ctx.run_dir);
    // Frozen tests whose pack names a result format need per-test proof.
    let packs = manifest::builtin()?;
    let chosen = crate::config::test_results(ctx.top, crate::config::At::Run(ctx.run_dir), packs)?;
    let needed = crate::test_results::needed(packs, &chosen, frozen.files());
    // A frozen test of a pack with runner forms needs the results of the runner itself.
    let mut runner = crate::test_runner::plan(
        ctx.top,
        &changes::base(ctx.run_dir)?,
        packs,
        &chosen,
        frozen.files(),
        &selected.runs(),
    );
    // The results folder lives until the results are read.
    let folder = if needed.is_empty() && runner.asks.iter().all(Option::is_none) {
        None
    } else {
        Some(crate::test_results::Folder::create()?)
    };
    let checks: Vec<_> = selected
        .runs()
        .into_iter()
        .enumerate()
        .map(|(index, (command, paths))| {
            let id = command_id("test", index);
            CheckCommand {
                label: paths.map_or_else(
                    || "Test command".into(),
                    |paths| format!("Test command (scope `{}`)", paths.join(", ")),
                ),
                command: command.into(),
                source: CheckSource::Test {
                    results: folder.as_ref().map(|folder| folder.file(&id)),
                    ask: runner.asks[index].clone(),
                },
                id,
            }
        })
        .collect();
    // The results file of a runner that the core asked holds the format of the runner.
    let results: Vec<PathBuf> = checks
        .iter()
        .filter_map(|check| match &check.source {
            CheckSource::Test { results, ask: None } => results.clone(),
            _ => None,
        })
        .collect();
    // For each test command: the command, its results file and how the core asked it.
    let asked: Vec<Option<(String, PathBuf, crate::test_runner::Ask)>> = checks
        .iter()
        .map(|check| match &check.source {
            CheckSource::Test {
                results: Some(results),
                ask: Some(ask),
            } => Some((check.command.clone(), results.clone(), ask.clone())),
            _ => None,
        })
        .collect();
    let text = std::fs::read_to_string(change_dir(ctx).join("spec.md")).map_err(|e| {
        PackError::new(
            format!("Cannot read spec.md: {e}."),
            "Restore spec.md and its Appendix checks, then call done.",
        )
    })?;
    let spec = spec::parse(&text).map_err(|issues| problems(issues).with_cause("spec-invalid"))?;
    // Build runs the current checks. A check or a file that it runs that changed after the
    // approval shows in the review packet and the gate comment (contract §6).
    let issues = spec.check(&Lookup::from_env(ctx.top));
    if !issues.is_empty() {
        crate::trace::cause("spec-invalid");
    }
    // The done-when checks run first: they are narrow and fast, and a slow test command
    // must not leave them without a result (contract §6, "`build`: the order of the
    // checks"). A failed check stops the test commands from starting.
    let tests = checks;
    let mut checks: Vec<CheckCommand> = spec
        .checks()
        .into_iter()
        .map(|c| CheckCommand {
            id: format!("check-{}", c.number),
            label: format!("Check {}", c.number),
            command: c.command,
            source: CheckSource::Appendix,
        })
        .collect();
    checks.extend(tests);
    // Still run every command when one program is missing. Keep coverage errors
    // too, so removing a Check cannot turn a broken Appendix into a pass.
    let before = changed.snapshot()?;
    let mut reruns = Reruns::new(ctx, &changed.paths)?;
    // Only build overlaps. A static-checks rerun of build runs its own checks next.
    let overlap = if step == "build" {
        overlap_checks(ctx, &changed.paths)
    } else {
        Vec::new()
    };
    let (result, passed) = std::thread::scope(|scope| {
        let side = (!overlap.is_empty())
            .then(|| scope.spawn(move || crate::trace::recording(|| run_overlap(ctx, overlap))));
        let result = run_checks_with(ctx, "build", checks, Some(&mut reruns));
        // Wait for the static commands too, so none outlives this check.
        let passed = side.map_or_else(Vec::new, |side| match side.join() {
            Ok((passed, trace)) => {
                crate::trace::absorb_commands(trace);
                passed
            }
            Err(_) => Vec::new(),
        });
        (result, passed)
    });
    let result = result.map_err(|mut error| {
        if error.cause == Some(TIMED_OUT_CAUSE) && !selected.uncovered.is_empty() {
            error.message.push_str(&format!(
                "\nThe whole test command `{}` ran because no test.scopes entry covers {} {}.",
                selected.command,
                if selected.uncovered.len() == 1 {
                    "the changed file"
                } else {
                    "the changed files"
                },
                backticked(&selected.uncovered)
            ));
        }
        error
    });
    if step == "build" {
        crate::test_failure::save(ctx.top, ctx.run_dir, std::mem::take(&mut reruns.failed))?;
    }
    watched.unchanged(ctx.top, "the build checks")?;
    // The test commands run after the done-when checks, so a check that edited the code can
    // make a test fail. A failed run reads the tree once more and says so. A passing run reads
    // it below, as every run did before.
    let result = result.map_err(|mut error| {
        if error.kind != crate::ErrorKind::Setup
            && let Ok(now) = changes::ChangeSnapshot::read_in(ctx.top, ctx.run_dir, &before_base)
                .and_then(|snapshot| snapshot.snapshot())
            && let Ok(paths) = without_check_outputs(
                ctx.top,
                ctx.run_dir,
                &before,
                changes::differ(&before, &now),
            )
            && !paths.is_empty()
        {
            error.message.push('\n');
            error
                .message
                .push_str(&code_changed("A build check command", &paths).message);
        }
        error
    });
    if issues.is_empty() {
        let result = match result {
            Err(error) if error.kind != crate::ErrorKind::Setup => return Err(error),
            result => result,
        };
        if result.is_ok() {
            crate::test_results::prove(ctx.top, &needed, &results)?;
            prove_runner(ctx.top, frozen.frozen(), &runner.required, &asked)?;
            let runs = test_runs(ctx, &selected, &reruns.flaky);
            let base = changes::base(ctx.run_dir)?;
            crate::test_proof::cargo_lines(ctx.top, &base, frozen.files(), &runs)?;
        }
        // The first read after the commands also decides whether the static
        // commands' passes stay: only when the work tree, untracked files
        // included, is the tree that they started on. Tests can write files,
        // such as snapshots. Nothing between the commands and this read
        // writes the work tree, so it is the tree that the commands left.
        let mut after =
            changes::ChangeSnapshot::read_in(ctx.top, ctx.run_dir, &changes::base(ctx.run_dir)?)?;
        let now = after.snapshot()?;
        let passed = if now == before { passed } else { Vec::new() };
        let moved = changes::differ(&before, &now);
        let count = moved.len();
        let paths = without_check_outputs(ctx.top, ctx.run_dir, &before, moved)?;
        if paths.len() != count {
            // The core removed a declared output, so read the tree again.
            after = changes::ChangeSnapshot::read_in(
                ctx.top,
                ctx.run_dir,
                &changes::base(ctx.run_dir)?,
            )?;
        }
        if !paths.is_empty() {
            return Err(code_changed(
                "The test command or a done-when check",
                &paths,
            ));
        }
        result?;
        // The test commands left the tree as they found it, so their first passes are
        // baselines of this tree.
        crate::mutation::build_baseline::save(
            ctx.top,
            ctx.run_dir,
            &changes::base(ctx.run_dir)?,
            &before,
            &reruns.baselines,
        );
        save_flaky(ctx, step, reruns.flaky)?;
        save_unproven(ctx, step, std::mem::take(&mut runner.unproven))?;
        crate::static_overlap::save(ctx.top, ctx.run_dir, &before, &passed);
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
/// Prove the `required` frozen test files from the results of the runners that the core
/// asked (contract §11.1, "Runner results at `build`"). `asked` holds one entry for each
/// test command, in run order.
fn prove_runner(
    top: &Path,
    record: &crate::test_record::Frozen,
    required: &[crate::test_runner::Required],
    asked: &[Option<(String, PathBuf, crate::test_runner::Ask)>],
) -> Result<(), PackError> {
    // The place of each asked command among the asked commands.
    let mut places = Vec::new();
    let mut shown = Vec::new();
    for entry in asked {
        places.push(entry.as_ref().map(|_| shown.len()));
        if let Some((_, _, ask)) = entry {
            shown.push(ask.shown());
        }
    }
    let runs: Vec<crate::test_results::RunnerResults<'_>> = asked
        .iter()
        .flatten()
        .zip(&shown)
        .map(
            |((command, file, ask), args)| crate::test_results::RunnerResults {
                command,
                file,
                format: &ask.format,
                args,
            },
        )
        .collect();
    let frozen: Vec<crate::test_results::FrozenTest> = required
        .iter()
        .map(|file| {
            // Only the frozen bytes count. The change cannot add a marker to them.
            let marker =
                crate::test_runner::frozen_marker(record, top, &file.path, &file.skip_markers);
            crate::test_results::FrozenTest {
                path: file.path.clone(),
                runs: file
                    .runs
                    .iter()
                    .filter_map(|index| places.get(*index).copied().flatten())
                    .collect(),
                skip_marker: marker.is_some(),
                skips_each_test: marker
                    .unwrap_or_else(|| Err("the file holds no skip marker".into())),
            }
        })
        .collect();
    crate::test_results::prove_runner(top, &frozen, &runs)
}

/// The test commands that the build check ran, each with the full logs of its runs, for
/// the result-line proof.
fn test_runs(
    ctx: &Ctx,
    selected: &config::SelectedTest,
    flaky: &[adlc_evidence::FlakyRerun],
) -> Vec<crate::test_proof::Run> {
    selected
        .runs()
        .into_iter()
        .enumerate()
        .map(|(index, (command, paths))| {
            let id = command_id("test", index);
            let first = log_path(ctx, "build", &id);
            let whole = log_path(ctx, "build", &format!("{id}-full"));
            let written = |path: &Path| path.metadata().and_then(|meta| meta.modified()).ok();
            // A flaky pass of a command that stops at its first failed target ran the whole
            // command once more. An older log of such a run is from an earlier check.
            let again = flaky.iter().any(|rerun| rerun.command == command)
                && written(&whole).is_some_and(|whole| Some(whole) >= written(&first));
            let mut logs = vec![first];
            if again {
                logs.push(whole);
            }
            crate::test_proof::Run {
                command: command.to_string(),
                scope: paths.map(|paths| paths.into_iter().map(str::to_string).collect()),
                logs,
            }
        })
        .collect()
}

/// The shipped static commands for `paths` that their pack marks `besideTests`, with their
/// check keys. Build runs them beside its tests (contract §11.1, "Static checks beside
/// build's tests"). Such a command runs no project code and writes nothing. Any other
/// command, such as one that compiles the project or one from config or a package script,
/// waits for `static-checks`. A plan that cannot be read gives none; `static-checks`
/// reports it.
fn overlap_checks(ctx: &Ctx, paths: &[String]) -> Vec<(CheckCommand, String)> {
    let Ok(base) = changes::base(ctx.run_dir) else {
        return Vec::new();
    };
    let Ok(plan) = static_check_plan(ctx.top, ctx.run_dir, &base, paths, false) else {
        return Vec::new();
    };
    plan.checks
        .into_iter()
        .filter_map(|check| {
            let CheckSource::Static {
                pack,
                shipped: true,
                ..
            } = &check.source
            else {
                return None;
            };
            let name = check.id.strip_prefix(&format!("{}-", pack.id))?;
            let beside = pack
                .static_checks
                .iter()
                .any(|shipped| shipped.id == name && shipped.beside_tests);
            let key = format!("{}/{name}", pack.id);
            beside.then_some((check, key))
        })
        .collect()
}

/// Run each overlapping static command once, as `static-checks` would, and keep the passes.
/// A failure is not kept: `static-checks` runs that command again and reports it.
fn run_overlap(
    ctx: &Ctx,
    checks: Vec<(CheckCommand, String)>,
) -> Vec<crate::static_overlap::Passed> {
    let mut passed = Vec::new();
    for (check, key) in checks {
        let Ok(ran) = check.run(ctx, "static-checks") else {
            continue;
        };
        if !ran.passed() {
            continue;
        }
        let CheckSource::Static { files, .. } = check.source else {
            continue;
        };
        passed.push(crate::static_overlap::Passed {
            check: key,
            id: check.id,
            command: check.command,
            files,
            ms: u64::try_from(ran.took.as_millis()).unwrap_or(u64::MAX),
        });
    }
    passed
}

/// Remove the files that a check created at a pack's declared `checkOutputs` paths, and
/// return the other changed paths. A declared path counts only when it was absent from
/// `before` and from the base, and is now a regular file. Every other path still counts.
pub(crate) fn without_check_outputs(
    top: &Path,
    run_dir: &Path,
    before: &serde_json::Value,
    paths: Vec<String>,
) -> Result<Vec<String>, PackError> {
    let declared: BTreeSet<&str> = manifest::builtin()?
        .iter()
        .flat_map(|pack| pack.check_outputs.iter().map(String::as_str))
        .collect();
    if !paths.iter().any(|path| declared.contains(path.as_str())) {
        return Ok(paths);
    }
    let base = changes::base(run_dir)?;
    let mut kept = Vec::new();
    for path in paths {
        let in_before = before["files"]
            .as_array()
            .into_iter()
            .flatten()
            .any(|file| file["path"] == *path);
        let created = declared.contains(path.as_str())
            && !in_before
            && std::fs::symlink_metadata(top.join(&path)).is_ok_and(|meta| meta.is_file())
            && !changes::existed_at_base(top, &base, &path)?;
        if !created {
            kept.push(path);
            continue;
        }
        record_check_output(top, run_dir, &path)?;
        std::fs::remove_file(top.join(&path)).map_err(|e| {
            PackError::new(
                format!("A check created `{path}`, and the core cannot remove it: {e}."),
                format!(
                    "Remove `{path}` or add it to a committed .gitignore, then call done again."
                ),
            )
            .with_cause("code-changed")
        })?;
    }
    Ok(kept)
}

/// The run state file that lists each check output the core removed.
pub const CHECK_OUTPUTS_FILE: &str = "check-outputs.jsonl";

/// Append one removed check output, with the SHA-256 of its bytes, before the removal.
fn record_check_output(top: &Path, run_dir: &Path, path: &str) -> Result<(), PackError> {
    use sha2::{Digest, Sha256};
    use std::io::Write;
    let fail = |e: std::io::Error| {
        PackError::new(
            format!("Cannot record the check output `{path}` before the core removes it: {e}."),
            format!("Make the run folder writable, or remove `{path}`, then call done again."),
        )
    };
    let bytes = std::fs::read(top.join(path)).map_err(fail)?;
    let line = serde_json::json!({
        "path": path,
        "sha256": adlc_evidence::lower_hex(&Sha256::digest(bytes)),
    });
    std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(run_dir.join(CHECK_OUTPUTS_FILE))
        .and_then(|mut file| writeln!(file, "{line}"))
        .map_err(fail)
}

/// Run `f`, then remove the declared check outputs that it created in the checkout.
/// Other changes stay for the caller's own checks. Without a readable list of changed
/// paths, nothing is removed, and the clean-tree check still sees every file.
///
/// A created output is a path that only the later list holds. So this reads the lists of
/// changed paths and no file contents: `f` may stop at its deadline, and this work follows.
pub(crate) fn removing_check_outputs<T>(
    ctx: &Ctx,
    f: impl FnOnce() -> Result<T, PackError>,
) -> Result<T, PackError> {
    let changed_paths = || {
        changes::base(ctx.run_dir)
            .and_then(|base| changes::changed_files_in(ctx.top, ctx.run_dir, &base))
    };
    let before = changed_paths().ok();
    let result = f();
    if let Some(before) = before
        && let Ok(after) = changed_paths()
    {
        let listed = before.iter().collect::<BTreeSet<_>>();
        let created = after
            .iter()
            .filter(|path| !listed.contains(path))
            .cloned()
            .collect();
        let before = serde_json::json!({
            "files": before.iter().map(|path| serde_json::json!({"path": path})).collect::<Vec<_>>()
        });
        without_check_outputs(ctx.top, ctx.run_dir, &before, created)?;
    }
    result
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
    verdict(static_check(ctx, false))
}

pub fn static_checks_after_review(ctx: &Ctx) -> Verdict {
    verdict(static_check(ctx, true))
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
        globs.push(".adlc/changes/{folder}/mutation.json");
        globs
    })
}
/// The mutation globs of the packs that own a file this run changed.
///
/// Without such a pack, or when the changed files cannot be read, this is
/// [`may_write_mutation`].
pub fn may_write_mutation_in_use(top: &Path, run_dir: &Path) -> Vec<String> {
    let all = || may_write_mutation().iter().map(|g| g.to_string()).collect();
    let Ok(packs) = manifest::builtin() else {
        return all();
    };
    let Ok(files) =
        changes::base(run_dir).and_then(|base| changes::changed_files_in(top, run_dir, &base))
    else {
        return all();
    };
    let mut globs = sorted_test_files(
        packs
            .iter()
            .filter(|pack| files.iter().any(|file| pack.owns(file))),
    );
    if globs.is_empty() {
        return all();
    }
    globs.push(".adlc/changes/{folder}/mutation.json".into());
    globs
}
fn sorted_test_files<'a>(packs: impl IntoIterator<Item = &'a manifest::Pack>) -> Vec<String> {
    packs
        .into_iter()
        .flat_map(|pack| pack.test_files.iter().cloned())
        .collect::<BTreeSet<_>>()
        .into_iter()
        .collect()
}
/// The built-in packs that own a tracked or untracked file in the repository, in
/// built-in order.
///
/// Without such a pack, or when the files cannot be listed, this is every built-in
/// pack, as in [`may_write_mutation_in_use`].
pub fn packs_in_use(top: &Path) -> Vec<&'static manifest::Pack> {
    let Ok(packs) = manifest::builtin() else {
        return Vec::new();
    };
    let all = || packs.iter().collect();
    let Ok(paths) = changes::visible_paths(top) else {
        return all();
    };
    let mut used = vec![false; packs.len()];
    for path in paths.split(|byte| *byte == 0) {
        let Ok(path) = std::str::from_utf8(path) else {
            continue;
        };
        for (pack, used) in packs.iter().zip(used.iter_mut()) {
            *used = *used || pack.owns(path);
        }
        if used.iter().all(|used| *used) {
            break;
        }
    }
    let in_use: Vec<_> = packs
        .iter()
        .zip(used)
        .filter_map(|(pack, used)| used.then_some(pack))
        .collect();
    if in_use.is_empty() { all() } else { in_use }
}
/// The test-first globs of [`packs_in_use`]. The guard still allows
/// [`may_write_test_first`] and [`test_module_files`].
pub fn may_write_test_first_in_use(top: &Path) -> Vec<String> {
    sorted_test_files(packs_in_use(top))
}
/// The `test.dataFiles` globs of the run base's config, which `test-first` and `mutation`
/// may also write (contract §6, "Test data files"). Without a readable base config, or with
/// one that the checks refuse, the list is empty.
pub fn test_data_globs(top: &Path, run_dir: &Path) -> Vec<String> {
    crate::test_data::TestData::of_run(top, run_dir)
        .globs()
        .to_vec()
}
/// The files that `test-first` may write besides `testFiles`: each file that a `testModules`
/// rule covers and that holds a test module on disk now (contract 11.1). A file without a module
/// stays closed to `test-first`. When the files cannot be listed, the list is empty.
pub fn test_module_files(top: &Path) -> Vec<String> {
    let globs = crate::test_modules::globs();
    if globs.is_empty() {
        return Vec::new();
    }
    // A fixed-string prefilter only narrows the files to parse; the grammar decides.
    // Trusted git reads pathspecs literally, so the globs filter the listed paths here.
    let Ok(out) = changes::git(top, &["grep", "-l", "-z", "--untracked", "-F", "cfg"]) else {
        return Vec::new();
    };
    out.stdout
        .split(|byte| *byte == 0)
        .filter_map(|path| std::str::from_utf8(path).ok())
        .filter(|path| !path.is_empty() && crate::test_modules::rule_for(path).is_some())
        .filter(|path| {
            std::fs::read(top.join(path)).is_ok_and(|bytes| {
                matches!(
                    crate::test_modules::find(path, &bytes),
                    Some(crate::test_modules::Modules::Parsed { spans, .. }) if !spans.is_empty()
                )
            })
        })
        .map(str::to_owned)
        .collect()
}
/// Whether a pack in [`packs_in_use`] has a format check.
pub fn formatter_in_use(top: &Path) -> bool {
    packs_in_use(top)
        .iter()
        .any(|pack| pack.static_checks.iter().any(|check| check.format))
}
struct StaticCheckPlan {
    checks: Vec<CheckCommand>,
    replaced: Vec<serde_json::Value>,
    /// Team lint blocks that stay prose, one line each.
    team_notices: Vec<String>,
    lint: Vec<adlc_lint::Doc>,
    lint_checks: Vec<String>,
}

fn owned_files<'a>(
    top: &'a Path,
    pack: &'a manifest::Pack,
    files: &'a [String],
) -> impl Iterator<Item = &'a String> {
    files
        .iter()
        .filter(move |file| pack.owns(file) && top.join(file).is_file())
}

pub fn static_check_instruction(top: &Path, run_dir: &Path) -> Result<Option<String>, PackError> {
    let base = changes::base(run_dir)?;
    let files = changes::changed_files_in(top, run_dir, &base)?;
    let packs = manifest::builtin()?;
    let overrides = config::static_checks(top, config::At::Run(run_dir), packs)?;
    let resolver = Resolver::new(top, &base, &overrides);
    let mut entries = Vec::new();
    for pack in packs {
        if owned_files(top, pack, &files).next().is_none() {
            continue;
        }
        for check in &pack.static_checks {
            let key = format!("{}/{}", pack.id, check.id);
            let resolved = resolver.resolve(&key, check);
            let (action, reason) = match resolved.source {
                Source::Config => ("runs", ".adlc/config.json staticChecks".into()),
                Source::Script(name) => ("runs", format!("package.json script {name}").into()),
                Source::Pack => match resolved.fallback {
                    Some(fallback) => ("falls back to", fallback.reason()),
                    None => continue,
                },
            };
            let command = resolved.command.replace(['\r', '\n'], " ");
            entries.push(format!("{key} {action} `{command}` ({reason})"));
        }
    }
    Ok((!entries.is_empty()).then(|| format!("Static checks: {}.", entries.join("; "))))
}

/// The nearest-package form of a pack check for `files`, or `None` to run the check at
/// the repository root. All files must share one package folder below the root.
pub(crate) fn nearest_command(
    top: &Path,
    check: &manifest::StaticCheck,
    files: &[String],
) -> Option<String> {
    let nearest = check.nearest.as_ref()?;
    let mut folders = files.iter().map(|file| {
        crate::mutation::related::nearest_package(top, file, &nearest.package)
            .map(|(folder, _)| folder)
    });
    let folder = folders.next()??;
    if folders.any(|other| other.as_deref() != Some(folder.as_str())) || folder.is_empty() {
        return None;
    }
    let manifest = format!("{folder}/{}", nearest.package.manifest);
    manifest::plain_output(&manifest).then(|| nearest.command.replacen("{manifest}", &manifest, 1))
}

/// `nearest` runs pack checks for the nearest package of the files when the pack allows it.
fn static_check_plan(
    top: &Path,
    run_dir: &Path,
    base: &str,
    files: &[String],
    nearest: bool,
) -> Result<StaticCheckPlan, PackError> {
    let mut checks = Vec::new();
    let mut replaced = Vec::new();
    let mut lint = Vec::new();
    let mut lint_checks = Vec::new();
    let packs = manifest::builtin()?;
    let overrides = config::static_checks(top, config::At::Run(run_dir), packs)?;
    let resolver = Resolver::new(top, base, &overrides);
    let choice = crate::rule_packs::at_base(top, base)?;
    for pack in packs {
        let owned: Vec<_> = owned_files(top, pack, files).cloned().collect();
        if !owned.is_empty() {
            for check in &pack.static_checks {
                let key = format!("{}/{}", pack.id, check.id);
                let resolved = resolver.resolve(&key, check);
                let shipped = resolved.source == Source::Pack;
                if !shipped {
                    replaced.push(serde_json::json!({"check":key,"command":resolved.command}));
                } else if let Some(file) = &check.lint {
                    // A lint pack that the run base's choice leaves out does not run.
                    if let Some(doc) = crate::lint::document(pack, file, &choice)? {
                        lint.push(doc);
                        lint_checks.push(key);
                    }
                    continue;
                }
                let scoped = (shipped && nearest)
                    .then(|| nearest_command(top, check, &owned))
                    .flatten();
                checks.push(CheckCommand {
                    id: format!("{}-{}", pack.id, check.id),
                    label: format!("Static check `{key}`"),
                    command: scoped.unwrap_or_else(|| resolved.command.into_owned()),
                    source: CheckSource::Static {
                        pack,
                        shipped,
                        files: owned.clone(),
                    },
                });
            }
        }
    }
    // Team rules from the run base only add findings, on top of the pack rules.
    let team = if files.is_empty() {
        crate::team_lint::TeamLint::default()
    } else {
        crate::team_lint::for_paths(top, base, files)?
    };
    if !team.docs.is_empty() {
        lint_checks.push(crate::team_lint::PACK.into());
    }
    lint.extend(team.docs);
    Ok(StaticCheckPlan {
        checks,
        replaced,
        lint,
        lint_checks,
        team_notices: team.notices,
    })
}

/// Check only files changed since build without replacing static-checks evidence.
/// `watched` is mutation's snapshot of the tests, which the checks may not change.
pub(crate) fn mutation_static_checks(
    ctx: &Ctx,
    watched: &test_record::Frozen,
    base: &str,
    changed: &mut changes::ChangeSnapshot<'_>,
    paths: &[String],
) -> Result<(), PackError> {
    if paths.is_empty() {
        return Ok(());
    }
    let plan = static_check_plan(ctx.top, ctx.run_dir, base, paths, true)?;
    let report = crate::lint::run_files(ctx.top, changed, plan.lint, paths, Some(ctx.deadline))?;
    let mut result = run_checks(ctx, "mutation-static-checks", plan.checks);
    if let Some(message) = crate::lint::failure(&report) {
        crate::trace::cause("lint-failed");
        let message = if plan.lint_checks.is_empty() {
            message
        } else {
            format!("{message}\nStatic checks: {}", plan.lint_checks.join(", "))
        };
        match &mut result {
            Err(error) => {
                error.message.push_str(&format!("\n{message}"));
                if error.kind == crate::ErrorKind::Setup {
                    error.kind = crate::ErrorKind::Other;
                    error.cause = None;
                    error
                        .next
                        .push_str("\nFix the lint findings as well, then call done.");
                }
            }
            Ok(()) => {
                result = Err(PackError::new(
                    message,
                    "Dispatch the mutation builder to fix the new tests, then call done.",
                ));
            }
        }
    }
    watched.unchanged(ctx.top, "the static checks")?;
    result
}

fn static_check(ctx: &Ctx, after_review: bool) -> Result<(), PackError> {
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
    clear_flaky(ctx.run_dir)?;
    clear_unproven(ctx.run_dir)?;
    crate::static_overlap::clear_reused(ctx.run_dir)?;
    crate::mutation::syntax_covered::clear(ctx.run_dir);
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
    // Keep validating the cache format, but never let its contents skip checks.
    changes::load_built(ctx.run_dir)?;
    let base = changes::base(ctx.run_dir)?;
    // After review, a changed tree must get an explicit build statement.
    let (built, mut changed) = if !after_review && built_snapshot_moved(ctx)? {
        let (built, changed) = build_checked(ctx, "static-checks", false)?;
        changes::save_built(ctx.run_dir, &built)?;
        (built, changed)
    } else {
        let changed = changes::ChangeSnapshot::read_in(ctx.top, ctx.run_dir, &base)?;
        (changed.snapshot()?, changed)
    };
    // A command that edits the tests it runs cannot prove them.
    let watched = test_record::freeze(
        ctx.top,
        &Record::at_with(ctx, Some(&changed.paths))?.existing_paths(ctx.top),
    )?;
    let mut plan = static_check_plan(ctx.top, ctx.run_dir, &base, &changed.paths, false)?;
    // The packs whose command that covers their syntaxCheck runs here in its root form, or
    // is reused from build on the same files.
    let covering: Vec<&'static manifest::Pack> = plan
        .checks
        .iter()
        .filter_map(|check| match &check.source {
            CheckSource::Static {
                pack,
                shipped: true,
                ..
            } if crate::mutation::syntax_covered::covering(pack)
                == Some(check.command.as_str()) =>
            {
                Some(*pack)
            }
            _ => None,
        })
        .collect();
    // A shipped command that passed beside build's tests on these files runs no second time.
    let kept = crate::static_overlap::reusable(ctx.top, ctx.run_dir, &built);
    let mut reused = Vec::new();
    plan.checks.retain(|check| {
        let CheckSource::Static {
            shipped: true,
            files,
            ..
        } = &check.source
        else {
            return true;
        };
        let Some(pass) = kept
            .iter()
            .find(|p| p.id == check.id && p.command == check.command && &p.files == files)
        else {
            return true;
        };
        reused.push(pass.clone());
        false
    });
    // The repository's own checks run only here, from the run's config (§11.1).
    for repository in config::repository_checks(ctx.top, config::At::Run(ctx.run_dir))? {
        let matching = repository.matching(&changed.paths);
        if matching.is_empty() {
            continue;
        }
        let key = repository.key();
        plan.checks.push(CheckCommand {
            id: key.replace('/', "-"),
            label: format!("Static check `{key}`"),
            command: repository.command,
            source: CheckSource::Repository {
                files: matching
                    .into_iter()
                    .filter(|path| ctx.top.join(path).is_file())
                    .cloned()
                    .collect(),
            },
        });
    }
    // The opt-in storybook pack runs only here, with the settings of the run base (§11.2).
    let stories = crate::storybook::at_base(ctx.top, &base)?.and_then(|settings| {
        let stories = crate::storybook::plan(ctx.top, &settings, &changed.paths);
        for check in &stories.checks {
            plan.checks.push(CheckCommand {
                id: check.key.replace('/', "-"),
                label: format!("Static check `{}`", check.key),
                command: check.command.clone(),
                source: CheckSource::RulePack,
            });
        }
        stories.missing_message(&settings)
    });
    let report = crate::lint::run(ctx.top, &mut changed, plan.lint)?;
    let mut result = run_checks(ctx, "static-checks", plan.checks);
    if let Some(message) = stories {
        crate::trace::cause("static-check-failed");
        match &mut result {
            Err(error) => {
                not_only_on_base(error);
                error.message.push_str(&format!("\n{message}"));
                if error.kind == crate::ErrorKind::Setup {
                    error.kind = crate::ErrorKind::Other;
                    error.cause = None;
                    error
                        .next
                        .push_str("\nAdd the missing stories as well, then call done.");
                }
            }
            Ok(()) => {
                result = Err(PackError::new(
                    message,
                    "Dispatch the builder to add a story for each listed component, then call done. The core runs every check itself.",
                ))
            }
        }
    }
    let mut lint_record = report.to_json();
    if !plan.team_notices.is_empty() {
        lint_record["teamNotices"] = serde_json::json!(plan.team_notices);
    }
    std::fs::write(ctx.run_dir.join("lint.json"), lint_record.to_string()).map_err(|e| {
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
            Err(error) => {
                not_only_on_base(error);
                error.message.push_str(&format!("\n{message}"));
                if error.kind == crate::ErrorKind::Setup {
                    error.kind = crate::ErrorKind::Other;
                    error.cause = None;
                    error
                        .next
                        .push_str("\nFix the lint findings as well, then call done.");
                }
            }
            Ok(()) => {
                result = Err(PackError::new(
                    message,
                    "Dispatch the builder to fix every failed check, then call done. The core runs every check itself.",
                ))
            }
        }
    }
    watched.unchanged(ctx.top, "the static checks")?;
    let paths = changes::differ(&built, &changes::snapshot(ctx.top, ctx.run_dir)?);
    let paths = without_check_outputs(ctx.top, ctx.run_dir, &built, paths)?;
    if !paths.is_empty() {
        return Err(code_changed("A static check", &paths));
    }
    result?;
    // Every check passed and the tree is as it was, so mutation may skip the baseline syntax
    // check of each covered pack on this tree.
    crate::mutation::syntax_covered::save(ctx.top, ctx.run_dir, &base, &built, &covering);
    if !reused.is_empty() {
        let tree = adlc_evidence::subject(ctx.top, "HEAD", None)
            .map_err(|e| PackError::new(e.message, e.next))?
            .git_tree;
        crate::static_overlap::save_reused(ctx.top, ctx.run_dir, &tree, &reused)?;
    }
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

#[cfg(test)]
#[path = "../tests/support/nearest_step.rs"]
mod nearest_tests;

/// What one static check did when doctor ran it outside a run.
#[derive(Debug, PartialEq, Eq)]
pub enum DryRun {
    Passed,
    /// It failed and named a file and location: the command works and found errors.
    Located(Exit),
    /// It failed and named no file and location: test-first refuses this.
    Unlocated(Exit, String),
    /// It failed: a format or lint check, which test-first reads by file name.
    Failed(Exit),
    /// It cannot run: the error says why.
    NotRun(String),
}

/// How many files doctor's dry run passes to a command that uses `{files}`.
const DRY_RUN_FILES: usize = 3;

/// The first tracked files of `pack` that exist, sorted, for a dry run of a `{files}` command.
fn dry_run_files(top: &Path, pack: &manifest::Pack) -> Vec<String> {
    let Ok(output) = std::process::Command::new("git")
        .args(["ls-files", "-z"])
        .current_dir(top)
        .output()
    else {
        return Vec::new();
    };
    let mut files: Vec<String> = String::from_utf8_lossy(&output.stdout)
        .split('\0')
        .filter(|file| !file.is_empty() && pack.owns(file) && top.join(file).is_file())
        .map(String::from)
        .collect();
    files.sort();
    files.truncate(DRY_RUN_FILES);
    files
}

/// Run one static check command once in `top`, as doctor's dry run, and say how test-first
/// would read its output. A command with `{files}` gets the first tracked files of the pack,
/// so the dry run shows whether the command starts. Any other command gets no file arguments.
pub fn dry_run_static_check(
    top: &Path,
    pack: &manifest::Pack,
    check: &manifest::StaticCheck,
    command: &str,
) -> DryRun {
    let uses_files = command::words(command).iter().any(|word| word == "{files}");
    let files = if uses_files {
        let files = dry_run_files(top, pack);
        if files.is_empty() {
            return DryRun::NotRun(format!(
                "it uses {{files}}, and git tracks no file of the `{}` pack to pass",
                pack.id
            ));
        }
        files
    } else {
        Vec::new()
    };
    let limits = Limits {
        id: "doctor-static-check".into(),
        kind: Kind::Static,
        tail_bytes: command::LOG_BYTES,
        ..Limits::default()
    };
    let ran = match if uses_files {
        command::run_args(top, command, &files, &limits)
    } else {
        command::run(top, command, &limits)
    } {
        Ok(ran) => ran,
        Err(error) => return DryRun::NotRun(error.message),
    };
    if ran.passed() {
        DryRun::Passed
    } else if check.format || check.lint.is_some() {
        DryRun::Failed(ran.exit)
    } else if has_located_diagnostic(&ran.tail) {
        DryRun::Located(ran.exit)
    } else {
        let tail = cap_diagnostic_lines(ran.tail.lines()).join("\n");
        DryRun::Unlocated(ran.exit, tail)
    }
}

#[cfg(test)]
mod unproven_tests {
    use super::*;

    fn record(step: &str, tree: &str, file: &str) -> Vec<u8> {
        serde_json::to_vec(&adlc_evidence::UnprovenTests {
            schema: adlc_evidence::UNPROVEN_SCHEMA.into(),
            step: step.into(),
            tree: tree.into(),
            files: vec![file.into()],
            commands: vec!["npm test".into()],
        })
        .unwrap()
    }

    #[test]
    fn a_removed_or_rewritten_run_file_does_not_hide_the_checked_record() {
        let dir = adlc_conformance::fixture::Scratch::temp("unproven-in-memory");
        let run_dir: &Path = &dir;
        let tree = "a".repeat(40);
        let bytes = record("build", &tree, "tests/a.test.js");
        // The check of this process kept the record, and a leftover process removed the file.
        remember_unproven(run_dir, "build", Some(bytes.clone()));
        assert!(!run_dir.join(UNPROVEN_FILE).exists());
        assert_eq!(
            statement_unproven(run_dir, "build", &tree).unwrap(),
            Some(bytes.clone())
        );
        // A rewritten file does not count either.
        std::fs::write(
            run_dir.join(UNPROVEN_FILE),
            record("build", &tree, "tests/other.test.js"),
        )
        .unwrap();
        assert_eq!(
            statement_unproven(run_dir, "build", &tree).unwrap(),
            Some(bytes)
        );
        // A check that proved every test keeps no record, whatever file appears.
        remember_unproven(run_dir, "build", None);
        assert_eq!(statement_unproven(run_dir, "build", &tree).unwrap(), None);
        // Another step's check ran last, so this statement ran no tests.
        remember_unproven(run_dir, "static-checks", None);
        assert_eq!(statement_unproven(run_dir, "build", &tree).unwrap(), None);
        // Without a check in this process, the run file counts.
        clear_unproven(run_dir).unwrap();
        let bytes = record("build", &tree, "tests/a.test.js");
        std::fs::write(run_dir.join(UNPROVEN_FILE), &bytes).unwrap();
        assert_eq!(
            statement_unproven(run_dir, "build", &tree).unwrap(),
            Some(bytes)
        );
    }
}
