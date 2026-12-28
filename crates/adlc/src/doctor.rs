//! Install the user-level adapter.
pub const OPENCODE_PLUGIN: &str = include_str!("../../../adapters/opencode/index.ts");
pub const OPENCODE_UNDO: &str = include_str!("../../../adapters/opencode/undo.mjs");
pub const OPENCODE_LIFECYCLE: &str = include_str!("../../../adapters/opencode/lifecycle.mjs");
pub const REPORT_SKILL: &str =
    include_str!("../../../adapters/opencode/skills/adlc-next-report-issue/SKILL.md");
/// The skill that carries the `/adlc-next` rules. OpenCode reads it from the shared agent
/// skills folder, and Claude Code reads it from its own skills folder.
pub const NEXT_SKILL: &str = include_str!("../../../adapters/opencode/skills/adlc-next/SKILL.md");
/// The skill file relative to the shared agent skills folder or the Claude Code folder.
pub const NEXT_SKILL_FILE: &str = "skills/adlc-next/SKILL.md";
/// The files of the pull request artifact skill, relative to a harness config folder.
pub const PR_ARTIFACT_SKILL: [(&str, &str); 2] = [
    (
        "skills/adlc-pr-artifact/SKILL.md",
        include_str!("../../../adapters/opencode/skills/adlc-pr-artifact/SKILL.md"),
    ),
    (
        "skills/adlc-pr-artifact/assets/starter.html",
        include_str!("../../../adapters/opencode/skills/adlc-pr-artifact/assets/starter.html"),
    ),
];
/// How a proxy answer is sent where the repository allows proxy answers (contract §12,
/// "Proxy answers").
pub const PROXY_ANSWERS_NOTE: &str = "human-gates proxyAnswers: note: only the Claude Code adlc_next tool can send a proxy answer, with action answer and the proxy's name as proxy, for an open planner question. The shell answer verb and the OpenCode tool cannot. A proxy answer never approves, stops, grants, waives or delegates.";
pub const SIGNING_KEY_NOTE: &str = "signing: note: a process started earlier (in a build step, in the background, or outside a run) can still drive adlc-next approve or answer the chat approval prompt. Use a signing key that needs a touch or a passphrase for each signature to close that.";
/// Where the signing note sends the reader for key setup.
pub const SIGNING_KEYS_DOC: &str = "docs/signing-keys.md";

/// The signing note: the signing-key limit, the key git signs with, and what doctor can tell about it.
///
/// `key` and `format` are git's `user.signingkey` and `gpg.format`. `read` reads a file. Doctor can only
/// recognise an SSH security key (`sk-` type). It cannot see a touch policy or a passphrase, so every other
/// key keeps the recommendation.
pub fn signing_key_note(
    key: Option<&str>,
    format: Option<&str>,
    home: Option<&Path>,
    read: impl Fn(&Path) -> Option<String>,
) -> String {
    let see = format!("See {SIGNING_KEYS_DOC}.");
    let Some(key) = key.map(str::trim).filter(|key| !key.is_empty()) else {
        return format!("{SIGNING_KEY_NOTE} Git has no signing key. {see}");
    };
    let unknown = "doctor cannot tell whether it needs a touch or a passphrase for each signature";
    match format.map(str::trim).unwrap_or("openpgp") {
        "ssh" => {
            let (name, public) = match key.strip_prefix("key::") {
                Some(literal) => ("a literal key".to_owned(), Some(literal.to_owned())),
                None => (key.to_owned(), ssh_public_key(key, home, &read)),
            };
            let kind = public
                .as_deref()
                .and_then(|text| text.split_whitespace().next())
                .map(str::to_owned);
            match kind {
                Some(kind) if kind.starts_with("sk-") => format!(
                    "{SIGNING_KEY_NOTE} Git signs with {name} ({kind}). It is a security key: it needs a touch for each signature, unless it was made with no-touch-required. {see}"
                ),
                Some(kind) => {
                    format!("{SIGNING_KEY_NOTE} Git signs with {name} ({kind}); {unknown}. {see}")
                }
                None => format!(
                    "{SIGNING_KEY_NOTE} Git signs with {name} (ssh; doctor cannot read the public key); {unknown}. {see}"
                ),
            }
        }
        other => format!("{SIGNING_KEY_NOTE} Git signs with {other} key {key}; {unknown}. {see}"),
    }
}

/// The public key text for an SSH `user.signingkey` path. A private key path falls back to `<path>.pub`.
fn ssh_public_key(
    key: &str,
    home: Option<&Path>,
    read: &impl Fn(&Path) -> Option<String>,
) -> Option<String> {
    let path = match (key.strip_prefix("~/"), home) {
        (Some(rest), Some(home)) => home.join(rest),
        _ => PathBuf::from(key),
    };
    let public = |text: String| {
        let first = text.lines().next().unwrap_or_default().trim().to_owned();
        (!first.is_empty() && !first.starts_with("-----")).then_some(first)
    };
    read(&path).and_then(public).or_else(|| {
        let mut with_pub = path.into_os_string();
        with_pub.push(".pub");
        read(Path::new(&with_pub)).and_then(public)
    })
}

use std::ffi::OsString;
use std::io::{self, Write};
use std::path::{Component, Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

/// How long doctor waits for the GitHub read of the current repository.
const GITHUB_READ_LIMIT: Duration = Duration::from_secs(10);

fn github_read_limit() -> Duration {
    #[cfg(all(feature = "fixture-tables", debug_assertions))]
    {
        crate::test_limits::duration("github-read", GITHUB_READ_LIMIT)
    }
    #[cfg(not(all(feature = "fixture-tables", debug_assertions)))]
    {
        GITHUB_READ_LIMIT
    }
}
#[cfg(test)]
#[path = "../tests/support/doctor_pack_tools.rs"]
mod pack_tool_tests;

#[cfg(test)]
fn pack_tools(
    top: &Path,
    is_file: impl Fn(&Path) -> bool,
    program_exists: impl Fn(&str) -> bool,
) -> Result<Vec<String>, adlc_packs::PackError> {
    pack_tools_with(top, is_file, program_exists, |_| Probe::NotRun)
}

/// How long doctor waits for one `--version` probe. The probes run at the same time.
const VERSION_LIMIT: Duration = Duration::from_secs(5);

fn version_limit() -> Duration {
    #[cfg(all(feature = "fixture-tables", debug_assertions))]
    {
        crate::test_limits::duration("version", VERSION_LIMIT)
    }
    #[cfg(not(all(feature = "fixture-tables", debug_assertions)))]
    {
        VERSION_LIMIT
    }
}
/// The oldest git that ADLC supports: `git patch-id --verbatim` needs git 2.39.
pub const GIT_MINIMUM: (u32, u32) = (2, 39);
/// What `<program> --version` gave.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Probe {
    /// Doctor did not run the program.
    NotRun,
    /// The program is not on PATH, failed, or did not answer within the limit.
    Failed,
    /// The first line of its output.
    Version(String),
}

/// The `missing` text and the fix of a pack's version check, or `None` when the probe passes or
/// doctor did not run the program.
fn version_check_problem(
    check: &adlc_packs::manifest::VersionCheck,
    probe: &Probe,
) -> Option<(String, String)> {
    match probe {
        Probe::NotRun => None,
        Probe::Failed => Some((check.missing.clone(), check.fix.clone())),
        Probe::Version(text) => {
            let minimum = check.minimum_major?;
            let mut numbers = text
                .trim_start_matches(|c: char| !c.is_ascii_digit())
                .split(|c: char| !c.is_ascii_digit());
            let major = numbers.next()?.parse::<u64>().ok()?;
            let minor = numbers.next().and_then(|minor| minor.parse::<u64>().ok());
            // The minor number counts only when the pack names one and the major number is equal.
            let too_old = major < minimum
                || (major == minimum
                    && check
                        .minimum_minor
                        .is_some_and(|minimum| minor.is_some_and(|minor| minor < minimum)));
            too_old.then(|| {
                (
                    format!(
                        "{} ({} on PATH is {})",
                        check.missing,
                        check.program,
                        text.trim()
                    ),
                    check.fix.clone(),
                )
            })
        }
    }
}

/// The first line of `command`'s output, or `None` when it cannot start, fails or takes longer than
/// `limit`. Doctor never waits longer than `limit` for it.
fn first_line_within(mut command: std::process::Command, limit: Duration) -> Option<String> {
    use std::io::Read;
    let mut child = command
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::null())
        .spawn()
        .ok()?;
    let stdout = child.stdout.take()?;
    let (send, receive) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        let mut bytes = Vec::new();
        let _ = stdout.take(4096).read_to_end(&mut bytes);
        let _ = send.send(bytes);
    });
    let start = adlc_base::clock::now();
    let deadline = start + limit;
    let status = loop {
        match child.try_wait() {
            Ok(Some(status)) => break status,
            Ok(None) if adlc_base::clock::since(start) < limit => {
                let remaining = deadline.saturating_duration_since(adlc_base::clock::now());
                std::thread::sleep(adlc_base::clock::poll_slice(
                    Duration::from_millis(10).min(remaining),
                ));
            }
            _ => {
                let _ = child.kill();
                let _ = child.wait();
                return None;
            }
        }
    };
    let bytes = loop {
        let remaining = deadline.saturating_duration_since(adlc_base::clock::now());
        if remaining.is_zero() {
            return None;
        }
        match receive.recv_timeout(adlc_base::clock::poll_slice(remaining)) {
            Ok(bytes) => break bytes,
            Err(std::sync::mpsc::RecvTimeoutError::Timeout) => {}
            Err(std::sync::mpsc::RecvTimeoutError::Disconnected) => return None,
        }
    };
    let text = String::from_utf8_lossy(&bytes);
    let line = text.lines().next()?.trim();
    (status.success() && !line.is_empty()).then(|| line.to_owned())
}

/// Runs `<program> <args>` (`--version` for most programs) for a program that doctor found on PATH.
/// Doctor runs only an absolute path outside the repository, from the program's own folder, so no
/// file of the clone selects what runs. Without a repository, only the absolute path rule applies.
fn version_probe(found: Option<PathBuf>, top: Option<&Path>, args: &[String]) -> Probe {
    let Some(found) = found else {
        return Probe::Failed;
    };
    let top = top.map(|top| top.canonicalize().unwrap_or_else(|_| top.to_path_buf()));
    // A relative PATH entry or a program inside the clone is not run, so doctor cannot tell.
    let Some(path) = Some(found)
        .filter(|path| path.is_absolute())
        .and_then(|path| path.canonicalize().ok().map(|real| (path, real)))
        .filter(|(_, real)| top.as_ref().is_none_or(|top| !real.starts_with(top)))
        .map(|(path, _)| path)
    else {
        return Probe::NotRun;
    };
    let mut command = std::process::Command::new(&path);
    command.args(args);
    if let Some(folder) = path.parent() {
        command.current_dir(folder);
    }
    match first_line_within(command, version_limit()) {
        Some(line) => Probe::Version(line),
        None => Probe::Failed,
    }
}

/// The `git` line from the first line of `git --version`, or `None` when git did not answer.
pub fn git_line(version: Option<&str>) -> String {
    const FIX: &str =
        "Fix: install git 2.39 or later and put it first on PATH, then run adlc-next doctor again";
    let Some(text) = version.map(str::trim).filter(|text| !text.is_empty()) else {
        return format!(
            "git: missing: doctor found no trusted git on PATH, or git --version did not answer within {} seconds. {FIX}",
            VERSION_LIMIT.as_secs()
        );
    };
    let shown = text.strip_prefix("git version ").unwrap_or(text);
    let mut parts = shown.split(['.', ' ']).map(str::parse::<u32>);
    let (major, minor) = (parts.next(), parts.next());
    match (major, minor) {
        (Some(Ok(major)), Some(Ok(minor))) if (major, minor) >= GIT_MINIMUM => {
            format!("git: {shown}")
        }
        (Some(Ok(_)), Some(Ok(_))) => format!(
            "git: missing: git {shown} is older than {}.{}, so start and the build steps fail at git patch-id --verbatim. {FIX}",
            GIT_MINIMUM.0, GIT_MINIMUM.1
        ),
        _ => format!("git: missing: doctor cannot read the git version from `{text}`. {FIX}"),
    }
}

/// Like [`pack_tools`], with `probe` giving `<program> --version` for each tool need.
pub fn pack_tools_with(
    top: &Path,
    is_file: impl Fn(&Path) -> bool,
    program_exists: impl Fn(&str) -> bool,
    probe: impl Fn(&str) -> Probe,
) -> Result<Vec<String>, adlc_packs::PackError> {
    let detected = crate::init::detected_pack_ids(top, &is_file);
    let mut lines = Vec::new();
    for pack in adlc_packs::manifest::builtin()?
        .iter()
        .filter(|pack| detected.contains(&pack.id))
    {
        let mut missing = Vec::new();
        let mut fixes = Vec::new();
        if let Some(setup) = &pack.setup {
            // With a package file, a tool in any package folder counts, as the
            // nearest-package rule finds it for a file in that package.
            let mut folders = vec![String::new()];
            if let Some(file) = &setup.package_file {
                folders.extend(adlc_packs::nested_package_folders(
                    top,
                    file,
                    setup.dependencies.as_deref(),
                ));
            }
            // A tool that `setup.bins` finds under another file name counts, as the checks
            // run it (contract §11, "Tool setup").
            let holds = |folder: &str, tool: &String| {
                is_file(&top.join(folder).join(tool))
                    || adlc_packs::tool_file(top, folder, setup, tool).is_ok()
            };
            missing.extend(
                setup
                    .tools
                    .iter()
                    .filter(|tool| !folders.iter().any(|folder| holds(folder, tool)))
                    .cloned(),
            );
            if !missing.is_empty() {
                let all = crate::init::dependency_homes(top, &pack.id);
                let homes: Vec<String> = all
                    .iter()
                    .filter(|folder| !folder.is_empty())
                    .map(|folder| format!("`{folder}`"))
                    .collect();
                if homes.is_empty() || all[0].is_empty() {
                    fixes.push(setup.fix.clone());
                } else {
                    fixes.push(format!(
                        "{} The package that declares the dependency is in {}; install there, not at the root.",
                        setup.fix,
                        homes.join(", ")
                    ));
                }
            }
        }
        let programs: std::collections::BTreeSet<_> = pack
            .syntax_check
            .iter()
            .chain(
                pack.static_checks
                    .iter()
                    .filter(|check| {
                        check.lint.is_none()
                            && adlc_packs::static_commands::configured(top, "HEAD", check)
                    })
                    .map(|check| &check.command),
            )
            .filter(|command| !program_exists(command))
            .filter_map(|command| adlc_packs::command::words(command).into_iter().next())
            .collect();
        if !programs.is_empty() {
            let names = programs.into_iter().collect::<Vec<_>>().join(", ");
            missing.push(format!("{names} on PATH"));
            fixes.push(format!(
                "Install {names} and make sure doctor can find it on PATH."
            ));
        }
        for check in &pack.version_checks {
            if let Some((what, fix)) = version_check_problem(check, &probe(&check.program)) {
                missing.push(what);
                fixes.push(fix);
            }
        }
        let id = &pack.id;
        if missing.is_empty() {
            lines.push(format!("pack-tools {id}: ok"));
        } else {
            lines.push(format!(
                "pack-tools {id}: missing: {}. Fix: {}",
                missing.join(", "),
                fixes.join(" ")
            ));
        }
    }
    Ok(lines)
}

/// One `mutation-coverage` line for each detected pack that can measure covering tests for
/// mutation. Without the pack's coverage tools, a mutant that the switched build cannot
/// decide runs every test of its command (§9, "doctor"). `tools` finds the pack's tools.
pub fn mutation_coverage_lines(
    top: &Path,
    is_file: impl Fn(&Path) -> bool,
    tools: impl Fn(&adlc_packs::manifest::Pack) -> adlc_packs::mutation::CoverageTools,
) -> Result<Vec<String>, adlc_packs::PackError> {
    use adlc_packs::mutation::CoverageTools;
    let detected = crate::init::detected_pack_ids(top, &is_file);
    let mut lines = Vec::new();
    for pack in adlc_packs::manifest::builtin()?
        .iter()
        .filter(|pack| detected.contains(&pack.id))
    {
        let id = &pack.id;
        match tools(pack) {
            CoverageTools::NoForm => {}
            CoverageTools::Found => lines.push(format!("mutation-coverage {id}: ok")),
            CoverageTools::Missing { programs, fix } => lines.push(format!(
                "mutation-coverage {id}: warning: {} not found, so mutation cannot measure which tests reach a mutant. A mutant that the switched build cannot decide then runs every test of its command, which can take hours. Fix: {fix}",
                programs.join(" and ")
            )),
        }
    }
    Ok(lines)
}

/// The `mutation-scopes` line (contract §7.1, "Mutation scopes"): whether each tracked code
/// file and each tracked test data file is in a `test.scopes` entry, so that a change runs
/// that entry's command. No line without scopes.
pub fn mutation_scope_line(top: &Path) -> Option<String> {
    use adlc_packs::mutation::{ScopeCover, scope_cover};
    let line = match scope_cover(top) {
        Ok(ScopeCover::NoScopes) => return None,
        Ok(ScopeCover::Covered { scopes }) => format!(
            "mutation-scopes: ok ({scopes} test.scopes {} cover every code file and data file)",
            entries(scopes)
        ),
        Ok(ScopeCover::Uncovered {
            files, data_files, ..
        }) => {
            let command = adlc_packs::config::test_command(top, adlc_packs::config::At::Worktree)
                .ok()
                .flatten()
                .unwrap_or_default();
            let named = files
                .iter()
                .chain(data_files.iter())
                .take(3)
                .map(|file| format!("`{file}`"))
                .collect::<Vec<_>>()
                .join(", ");
            let what = match (files.is_empty(), data_files.is_empty()) {
                (false, true) => format!(
                    "{} code {}",
                    files.len(),
                    if files.len() == 1 { "file" } else { "files" }
                ),
                (true, false) => format!(
                    "{} data {}",
                    data_files.len(),
                    if data_files.len() == 1 {
                        "file"
                    } else {
                        "files"
                    }
                ),
                (false, false) => format!(
                    "{} code {} and {} data {}",
                    files.len(),
                    if files.len() == 1 { "file" } else { "files" },
                    data_files.len(),
                    if data_files.len() == 1 {
                        "file"
                    } else {
                        "files"
                    }
                ),
                (true, true) => unreachable!("uncovered needs a code or data file"),
            };
            let effect = match (files.is_empty(), data_files.is_empty()) {
                (false, true) => format!(
                    "A change to them runs every mutant with test.command (`{command}`), the whole suite, which can take hours. The mutation result names this in testCommandFallback."
                ),
                (true, false) => {
                    format!("A change to them runs test.command (`{command}`), the whole suite.")
                }
                (false, false) => format!(
                    "A change to a code file runs every mutant with test.command (`{command}`), the whole suite, which can take hours. The mutation result names this in testCommandFallback. A change to a data file runs test.command (`{command}`), the whole suite."
                ),
                (true, true) => unreachable!("uncovered needs a code or data file"),
            };
            format!(
                "mutation-scopes: warning: no test.scopes entry covers {what}, such as {named}. {effect} Fix: add a test.scopes entry that covers them."
            )
        }
        Err(error) => format!("mutation-scopes: warning: {}", error.message),
    };
    Some(line)
}

/// The `non-code-scope` lines (contract §11.1, "Scoped test commands"): a
/// `test.scopes` entry whose paths hold no code file and whose command runs whole
/// packages or the whole suite. One line for each such entry, in config order.
pub fn non_code_scope_lines(top: &Path) -> Vec<String> {
    use adlc_packs::config::{At, test_scope_entries};
    let scopes = match test_scope_entries(top, At::Worktree) {
        Ok(scopes) => scopes,
        Err(error) => return vec![format!("non-code-scope: warning: {}", error.message)],
    };
    if scopes.is_empty() {
        return Vec::new();
    }
    let Ok(packs) = adlc_packs::manifest::builtin() else {
        return Vec::new();
    };
    let tracked = crate::format_probe::tracked_files(top);
    let matches_code = |glob: &str| {
        tracked
            .iter()
            .filter(|file| !adlc_signals::ignored(file))
            .any(|file| {
                adlc_paths::glob::matches(glob, file)
                    && packs.iter().any(|pack| {
                        pack.owns(file) || pack.is_test(file) || pack.has_test_modules(file)
                    })
            })
    };
    let mut lines = Vec::new();
    for scope in scopes {
        if !broad_test_command(&scope.command) {
            continue;
        }
        let non_code: Vec<&String> = scope
            .paths
            .iter()
            .filter(|path| !matches_code(path))
            .collect();
        if non_code.is_empty() {
            continue;
        }
        let all_non_code = non_code.len() == scope.paths.len();
        let whole_folder: Vec<&String> = non_code
            .iter()
            .copied()
            .filter(|path| is_whole_folder(path))
            .collect();
        if !all_non_code && whole_folder.is_empty() {
            continue;
        }
        let named = if all_non_code { non_code } else { whole_folder }
            .iter()
            .map(|path| format!("`{path}`"))
            .collect::<Vec<_>>()
            .join(", ");
        lines.push(format!(
            "non-code-scope: warning: test.scopes paths {named} map to the broad command `{}`. A change to them runs whole packages or the whole suite. Fix: give those paths their own scope with a command that names the tests that read them.",
            scope.command
        ));
    }
    lines
}

/// The most `overlapping-scopes` pairs that doctor names one by one.
const OVERLAP_LINES: usize = 5;

/// The `overlapping-scopes` lines (contract §11.1, "Scoped test commands", rule 5): two
/// `test.scopes` entries with different commands that both cover a tracked file. A change
/// to such a file runs both commands. One line for each pair, in config order, up to
/// [`OVERLAP_LINES`], then one line with the count of the others.
pub fn overlapping_scope_lines(top: &Path) -> Vec<String> {
    use adlc_packs::config::{At, test_scope_entries};
    let Ok(scopes) = test_scope_entries(top, At::Worktree) else {
        // `non_code_scope_lines` names the error.
        return Vec::new();
    };
    if scopes.len() < 2 {
        return Vec::new();
    }
    let tracked: Vec<String> = crate::format_probe::tracked_files(top)
        .into_iter()
        .filter(|file| !adlc_signals::ignored(file))
        .collect();
    let covered: Vec<Vec<&String>> = scopes
        .iter()
        .map(|scope| {
            tracked
                .iter()
                .filter(|file| adlc_paths::glob::any_match(&scope.paths, file))
                .collect()
        })
        .collect();
    let mut pairs = Vec::new();
    for first in 0..scopes.len() {
        for second in first + 1..scopes.len() {
            if scopes[first].command == scopes[second].command {
                continue;
            }
            let both: Vec<&&String> = covered[first]
                .iter()
                .filter(|file| covered[second].contains(file))
                .collect();
            if let Some(example) = both.first() {
                pairs.push((first, second, both.len(), (**example).clone()));
            }
        }
    }
    let mut lines: Vec<String> = pairs
        .iter()
        .take(OVERLAP_LINES)
        .map(|(first, second, count, example)| {
            format!(
                "overlapping-scopes: note: test.scopes[{first}] and test.scopes[{second}] both cover {count} tracked {}, such as `{example}`. A change to them runs both `{}` and `{}`. Fix: none when both commands should run; otherwise narrow the paths of one entry.",
                if *count == 1 { "file" } else { "files" },
                scopes[*first].command,
                scopes[*second].command,
            )
        })
        .collect();
    if pairs.len() > OVERLAP_LINES {
        lines.push(format!(
            "overlapping-scopes: note: {} more pairs of test.scopes entries cover the same tracked files.",
            pairs.len() - OVERLAP_LINES
        ));
    }
    lines
}

/// Whether a path glob names a whole top-level folder, such as `docs/**`.
fn is_whole_folder(glob: &str) -> bool {
    glob.strip_suffix("/**")
        .is_some_and(|folder| !folder.is_empty() && !folder.contains(['/', '*', '?']))
}

/// Whether a test command runs whole packages or the whole suite: it has no test
/// filter, no `--exact` and no file arguments.
fn broad_test_command(command: &str) -> bool {
    let words = adlc_packs::command::words(command);
    let Some(first) = words.first() else {
        return false;
    };
    let name = first.rsplit(['/', '\\']).next().unwrap_or(first);
    let program = name.strip_suffix(".exe").unwrap_or(name);
    let direct = matches!(
        program,
        "pytest"
            | "py.test"
            | "vitest"
            | "jest"
            | "mocha"
            | "ava"
            | "node"
            | "deno"
            | "rspec"
            | "phpunit"
            | "ctest"
    );
    let mut subcommand: Option<&str> = None;
    let mut after_separator = false;
    let mut index = 1;
    if program == "cargo" && index < words.len() && words[index].starts_with('+') {
        index += 1;
    }
    while index < words.len() {
        let word = words[index].as_str();
        if after_separator {
            if is_exact(word) {
                return false;
            }
            if word.starts_with('-') {
                if !word.contains('=') && option_takes_value(word, program) {
                    index += 2;
                } else {
                    index += 1;
                }
                continue;
            }
            return false;
        }
        if word == "--" {
            after_separator = true;
            index += 1;
            continue;
        }
        if is_exact(word) || is_test_filter_flag(word, program) {
            return false;
        }
        if word.starts_with('-') {
            if !word.contains('=') && option_takes_value(word, program) {
                index += 2;
            } else {
                index += 1;
            }
            continue;
        }
        if direct {
            if matches!(program, "vitest" | "jest")
                && subcommand.is_none()
                && matches!(word, "run" | "test")
            {
                subcommand = Some(word);
                index += 1;
                continue;
            }
            return false;
        }
        if subcommand.is_none() {
            subcommand = Some(word);
            index += 1;
            let next = words.get(index).map(String::as_str);
            let skip_next = match program {
                "cargo" => word == "nextest" && next.is_some_and(|next| !next.starts_with('-')),
                "npm" | "pnpm" | "yarn" | "bun" | "bundle" => {
                    matches!(word, "run" | "exec")
                        && next.is_some_and(|next| !next.starts_with('-'))
                }
                "npx" => next.is_some_and(|next| matches!(next, "run" | "test")),
                _ => false,
            };
            if skip_next {
                index += 1;
            }
            continue;
        }
        return false;
    }
    true
}

fn is_exact(word: &str) -> bool {
    word == "--exact" || word.starts_with("--exact=")
}

fn is_test_filter_flag(word: &str, program: &str) -> bool {
    let flag = word.split('=').next().unwrap_or(word);
    if matches!(
        flag,
        "-E" | "--filterset"
            | "-t"
            | "--testNamePattern"
            | "--test-name-pattern"
            | "-k"
            | "--grep"
            | "--skip"
    ) {
        return true;
    }
    flag == "--filter" && !matches!(program, "npm" | "pnpm" | "yarn" | "bun" | "bundle")
}

fn option_takes_value(word: &str, program: &str) -> bool {
    let flag = word.split('=').next().unwrap_or(word);
    if flag == "--test" && program != "cargo" {
        return false;
    }
    matches!(
        flag,
        "-p" | "--package"
            | "-F"
            | "--features"
            | "--exclude"
            | "--profile"
            | "-j"
            | "--jobs"
            | "--target"
            | "--target-dir"
            | "--manifest-path"
            | "--config"
            | "-Z"
            | "--toolchain"
            | "--color"
            | "--message-format"
            | "--format"
            | "--status-level"
            | "--final-status-level"
            | "--failure-output"
            | "--success-output"
            | "--retries"
            | "--test-threads"
            | "--partition"
            | "--run-ignored"
            | "--logfile"
            | "--output-format"
            | "--config-file"
            | "--project"
            | "--dir"
            | "--prefix"
            | "--cwd"
            | "--test"
            | "--bin"
            | "--example"
            | "--bench"
            | "--test-runner"
            | "--max-fail"
            | "--slow-timeout"
            | "--timeout"
            | "--step"
            | "--name"
            | "--suite"
            | "--reporter"
            | "--roots"
            | "--include"
            | "--exclude-files"
            | "-c"
    )
}

fn entries(count: usize) -> &'static str {
    if count == 1 { "entry" } else { "entries" }
}

/// One `external-pack` line for each external rule pack in the config of `HEAD` (§11.2,
/// "External rule packs"). A run reads its packs from its base, so doctor reads the
/// committed state and never the working tree.
pub fn external_pack_lines(top: &Path) -> Vec<String> {
    use adlc_packs::external::Loaded;
    let head = match crate::signals::head(top) {
        Ok(Some(head)) => head,
        Ok(None) => return vec![],
        Err(error) => return vec![format!("external-pack: warning: {}", error.message)],
    };
    let packs = match adlc_review::external::base_packs(top, &head) {
        Ok(packs) => packs,
        Err(error) => return vec![format!("external-pack: warning: {error}")],
    };
    packs
        .iter()
        .map(|pack| match &pack.state {
            Loaded::Active(read) => format!(
                "external-pack: {} {} ok ({}, {})",
                read.id, read.version, pack.config.path, read.digest
            ),
            _ => format!(
                "external-pack: {} refused{}: {} Fix: correct the pack at {} and commit it.",
                pack.config.id,
                if pack.config.required {
                    " (required, runs refuse)"
                } else {
                    " (the run does not use it)"
                },
                match &pack.state {
                    Loaded::Refused(reason) => reason.as_str(),
                    _ => "ADLC did not read the pack.",
                },
                pack.config.path
            ),
        })
        .collect()
}

/// Notes about repository inputs that are not yet covered by the working config.
fn setup_hint_lines(top: &Path) -> Vec<String> {
    let config = match adlc_paths::config::read_regular_to_string(&top.join(".adlc/config.json")) {
        Ok(text) => Some(text),
        Err(error) if error.kind() == io::ErrorKind::NotFound => None,
        Err(_) => return Vec::new(),
    };
    let mut lines = Vec::new();
    let routes: Vec<_> = [".adlc/critical-routes.json", ".adlc/critical-routes.md"]
        .into_iter()
        .filter(|path| top.join(path).is_file())
        .collect();
    if !routes.is_empty()
        && adlc_paths::config::patterns_at(
            config.as_deref(),
            &["signals", "sensitive-code", "paths"],
        )
        .is_ok_and(|paths| paths.is_empty())
    {
        lines.push(format!(
            "sensitive-code: note: doctor found {}, but signals.sensitive-code.paths is empty. Review the routes and add the sensitive path globs to .adlc/config.json.",
            routes.join(", ")
        ));
    }
    if adlc_packs::rule_packs::names_removed_storybook(config.as_deref()) {
        let notice = adlc_packs::rule_packs::storybook_moved();
        lines.push(format!(
            "storybook: warning: {} {}",
            notice.message, notice.next
        ));
    } else if top.join(".storybook").is_dir()
        && adlc_packs::rule_packs::parse(config.as_deref()).is_ok_and(|choice| {
            !choice
                .external
                .iter()
                .any(|pack| pack.config.id == "storybook")
        })
    {
        lines.push("storybook: note: .storybook/ exists, but no `storybook` practice is set up. To check stories, run adlc-next init --apply-proposals, which writes the practice to .adlc-packs/storybook and lists it in packs.external.".into());
    }
    lines
}

/// One note for each built-in pack that steps aside in the working tree, with the checks
/// that the repository must declare instead (contract §11.1, "Packs that step aside").
/// `checks` are the repository checks of the config that the caller reads, and `test_files`
/// says whether that config names the repository's own test file globs in `test.files`
/// (contract §6, "Repository test files").
pub(crate) fn set_aside_lines(
    top: &Path,
    checks: &[adlc_packs::config::RepositoryCheck],
    test_files: bool,
) -> Vec<String> {
    let Ok(packs) = adlc_packs::manifest::builtin() else {
        return Vec::new();
    };
    let mut missing = Vec::new();
    if !checks
        .iter()
        .any(adlc_packs::config::RepositoryCheck::is_format)
    {
        missing.push("a check with \"kind\": \"format\"");
    }
    if !checks
        .iter()
        .any(adlc_packs::config::RepositoryCheck::is_lint)
    {
        missing.push("a check with \"kind\": \"lint\"");
    }
    packs
        .iter()
        .filter_map(|pack| {
            let marker = adlc_packs::static_commands::set_aside_with(&pack.set_aside_by, |file| {
                let path = top.join(file);
                path.is_file().then(|| std::fs::read(path).unwrap_or_default())
            })?;
            let id = &pack.id;
            let head = format!(
                "{id}: note: {marker} at the repository root sets the {id} pack aside. Its command checks, tool setup and test runner forms do not run."
            );
            let checks = if missing.is_empty() {
                format!(
                    "{head} repositoryChecks in .adlc/config.json has a format check and a lint check. Add the repository's type check there too, if it has one."
                )
            } else {
                format!(
                    "{head} Declare the repository's own checks in repositoryChecks of .adlc/config.json: {}, and its type check. Then run adlc-next doctor again.",
                    missing.join(", ")
                )
            };
            Some(if test_files {
                checks
            } else {
                format!(
                    "{checks} If the repository names its test files in another way than the pack, list their globs in test.files of .adlc/config.json."
                )
            })
        })
        .collect()
}

/// A running check that doctor checks for covers relations and duplicate compilation.
struct DoctorCompileCheck {
    key: String,
    command: String,
    covers: Vec<String>,
    compiles_like: Vec<Vec<String>>,
    pack: Option<String>,
    repository: bool,
}

fn command_words(command: &str) -> Vec<String> {
    adlc_packs::command::words(command)
}

/// Whether the leading words of `command` are `words`.
fn starts_with_words(command: &[String], words: &[String]) -> bool {
    command.len() >= words.len() && command[..words.len()] == words[..]
}

/// Whether words after a matched compile prefix narrow the command to a package, a
/// manifest or paths, so it does not compile the whole project code.
fn narrowed_after_prefix(words: &[String]) -> bool {
    words.iter().any(|word| {
        word.starts_with("-p")
            || word == "--package"
            || word.starts_with("--package=")
            || word == "--manifest-path"
            || word.starts_with("--manifest-path=")
            || word.contains('/')
            || word.starts_with('.')
    })
}

/// Whether `check` covers `target` directly or through other running checks.
fn covers_transitively(checks: &[DoctorCompileCheck], check: &str, target: &str) -> bool {
    let mut seen = std::collections::BTreeSet::new();
    let mut pending = vec![check.to_owned()];
    while let Some(current) = pending.pop() {
        if !seen.insert(current.clone()) {
            continue;
        }
        let Some(node) = checks.iter().find(|node| node.key == current) else {
            continue;
        };
        for next in &node.covers {
            if next == target {
                return true;
            }
            if !seen.contains(next) {
                pending.push(next.clone());
            }
        }
    }
    false
}

/// The `covers:` lines of doctor: one line per covers relation, and one warning for each
/// unordered pair of running checks that compile the same code and neither covers the other.
fn covers_lines(checks: &[DoctorCompileCheck]) -> Vec<String> {
    let mut lines = Vec::new();
    for check in checks {
        for covered in &check.covers {
            lines.push(format!("covers: {} covers {covered}", check.key));
        }
    }
    let mut seen_pairs = std::collections::BTreeSet::new();
    for (first, a) in checks.iter().enumerate() {
        for b in &checks[first + 1..] {
            if a.key == b.key {
                continue;
            }
            // A pack's own different checks do not warn.
            if a.pack.is_some() && a.pack == b.pack {
                continue;
            }
            // Two repository checks do not warn for each other.
            if a.repository && b.repository {
                continue;
            }
            let matches_like = |provider: &DoctorCompileCheck, other: &DoctorCompileCheck| {
                if provider.pack.is_none() || provider.compiles_like.is_empty() {
                    return false;
                }
                let words = command_words(&other.command);
                provider.compiles_like.iter().any(|like| {
                    starts_with_words(&words, like) && !narrowed_after_prefix(&words[like.len()..])
                })
            };
            let provider = if matches_like(a, b) {
                a
            } else if matches_like(b, a) {
                b
            } else {
                continue;
            };
            if covers_transitively(checks, &a.key, &b.key)
                || covers_transitively(checks, &b.key, &a.key)
            {
                continue;
            }
            let pair = if a.key < b.key {
                (a.key.clone(), b.key.clone())
            } else {
                (b.key.clone(), a.key.clone())
            };
            if !seen_pairs.insert(pair) {
                continue;
            }
            let suggested = &provider.key;
            lines.push(format!(
                "covers: warning: {} and {} both compile the code; neither covers the other. Fix: add \"covers\": [\"{suggested}\"] to the one that checks at least as much in .adlc/config.json, or to the pack check.",
                a.key, b.key
            ));
        }
    }
    lines
}

fn static_check_lines(top: &Path, dry_run: bool) -> Result<Vec<String>, adlc_packs::PackError> {
    use adlc_packs::static_commands::{Fallback, Resolver, Source};
    let checks = adlc_packs::config::repository_checks(top, adlc_packs::config::At::Worktree)
        .unwrap_or_default();
    let text = std::fs::read_to_string(top.join(".adlc/config.json")).ok();
    let test_files = adlc_packs::test_data::TestData::from_config(text.as_deref())
        .is_ok_and(|data| !data.test_globs().is_empty());
    let aside = set_aside_lines(top, &checks, test_files);
    let detected = crate::init::detected_pack_ids(top, Path::is_file);
    let packs = adlc_packs::manifest::builtin()?;
    adlc_packs::config::validate_repository_covers(&checks, packs)?;
    let overrides = if detected.is_empty() {
        Default::default()
    } else {
        adlc_packs::config::static_checks(top, adlc_packs::config::At::Worktree, packs)?
    };
    let resolver = Resolver::new(top, "HEAD", &overrides);
    let mut lines = aside;
    let mut runs = Vec::new();
    let mut running = Vec::new();
    for pack in packs.iter().filter(|pack| detected.contains(&pack.id)) {
        for check in &pack.static_checks {
            let key = format!("{}/{}", pack.id, check.id);
            let resolved = resolver.resolve(&key, check);
            let origin = match resolved.source {
                Source::Config => ".adlc/config.json staticChecks".into(),
                Source::Script(name) => format!("package.json script {name}"),
                Source::Pack => match resolved.fallback {
                    Some(reason @ Fallback::ManagerSettings) => {
                        format!("pack default; {}", reason.reason())
                    }
                    _ => "pack default".into(),
                },
                Source::Unconfigured => {
                    lines.push(format!(
                        "static-check {key}: not run: HEAD {}. Fix: configure the tool there, or set staticChecks {key} in .adlc/config.json",
                        adlc_packs::static_commands::not_configured_reason_at(top, "HEAD", check)
                    ));
                    continue;
                }
            };
            let command = resolved.command.replace('\r', "\\r").replace('\n', "\\n");
            lines.push(format!("static-check {key}: {command} ({origin})"));
            running.push(DoctorCompileCheck {
                key: key.clone(),
                command: resolved.command.to_string(),
                covers: check.covers.clone(),
                compiles_like: check.compiles_like.clone(),
                pack: Some(pack.id.clone()),
                repository: false,
            });
            if dry_run && resolved.source != Source::Pack {
                let outcome =
                    adlc_packs::steps::dry_run_static_check(top, pack, check, &resolved.command);
                runs.push(dry_run_line(&key, &command, resolved.source, outcome));
            }
        }
    }
    for repository in &checks {
        running.push(DoctorCompileCheck {
            key: repository.key(),
            command: repository.command.clone(),
            covers: repository.covers.clone(),
            compiles_like: Vec::new(),
            pack: None,
            repository: true,
        });
    }
    lines.extend(covers_lines(&running));
    lines.extend(runs);
    Ok(lines)
}

/// The doctor line for one static check that `--run-static-checks` ran.
fn dry_run_line(
    key: &str,
    command: &str,
    source: adlc_packs::static_commands::Source<'_>,
    outcome: adlc_packs::steps::DryRun,
) -> String {
    use adlc_packs::steps::{DryRun, exit_text, static_command_fix};
    let fix = static_command_fix(key, source);
    match outcome {
        DryRun::Passed => format!("static-check-run {key}: ok"),
        DryRun::Located(exit) => format!(
            "static-check-run {key}: ok: failed with {} and named the file and location of each error",
            exit_text(exit)
        ),
        DryRun::Failed(exit) => format!(
            "static-check-run {key}: failed with {}. Check: run `{command}` and read its output",
            exit_text(exit)
        ),
        DryRun::Unlocated(exit, _) => format!(
            "static-check-run {key}: broken: failed with {} and named no file and location, so test-first refuses it. Fix: run `{command}` and read its output. {fix}, then run adlc-next doctor --run-static-checks again",
            exit_text(exit)
        ),
        DryRun::NotRun(why) => format!("static-check-run {key}: not run: {why}"),
    }
}

/// What doctor found when it checked GitHub access the way ADLC reads GitHub.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum GitHubAccess {
    /// A token read the repository.
    Reads(String),
    /// A token read the repository, and GitHub says the account cannot push to it.
    ReadsWithoutPush(String),
    /// A token exists, but there is no GitHub repository to read.
    TokenOnly(&'static str),
    /// The GitHub API URL or repository setting is wrong. The text names the fix.
    Invalid(String),
    /// No token variable is set, and ADLC finds no `gh`.
    NoGh,
    /// No token variable is set, and `gh auth token` gave no token for the host.
    NoToken { host: String, reason: String },
    /// `gh auth token` did not answer in time.
    TokenTimeout,
    /// GitHub refused the token itself.
    Rejected { status: u16 },
    /// The token cannot read the repository.
    CannotRead { repository: String, status: u16 },
    /// The request did not reach GitHub or got no usable answer.
    Unreachable { api: String, reason: String },
    /// GitHub did not answer in time.
    Timeout { repository: String },
}

fn github_line(env: &impl Fn(&str) -> Option<String>, access: &GitHubAccess) -> String {
    const TOKENS: &str = "no GH_TOKEN or GITHUB_TOKEN is set";
    match access {
        GitHubAccess::Reads(repository) => format!("gh-auth: ok (reads {repository})"),
        GitHubAccess::ReadsWithoutPush(repository) => format!(
            "gh-auth: warning: the token reads {repository}, but GitHub says it cannot push to it, so a run cannot push its branch or open its pull request. Fix: use a token with write access to {repository}, in GH_TOKEN or through gh auth login"
        ),
        GitHubAccess::TokenOnly(why) => format!("gh-auth: ok (token found; {why})"),
        GitHubAccess::Invalid(message) => format!("gh-auth: missing: {message}"),
        GitHubAccess::NoGh => format!(
            "gh-auth: missing: {TOKENS}, and gh is not on PATH. Fix: install gh and run gh auth login, or set GH_TOKEN to a token that can read the repository"
        ),
        GitHubAccess::NoToken { host, reason } => {
            let failure =
                format!("gh-auth: missing: {TOKENS}, and gh gave no token for {host} ({reason})");
            let gh = env("GH_CONFIG_DIR").filter(|value| !value.is_empty());
            let xdg = env("XDG_CONFIG_HOME").filter(|value| !value.is_empty());
            if let Some(gh) = gh {
                format!(
                    "{failure}; gh reads its login from GH_CONFIG_DIR ({gh}) and is not signed in there. Fix: point GH_CONFIG_DIR at the folder that holds your gh login, or run gh auth login"
                )
            } else if let Some(xdg) = xdg {
                format!(
                    "{failure}; gh reads its login from $XDG_CONFIG_HOME/gh ({}) and is not signed in there. Fix: gh auth login, or set GH_CONFIG_DIR to the folder that holds your gh login (often ~/.config/gh) in the shell or app that starts {}",
                    Path::new(&xdg).join("gh").display(),
                    harness_in_use(env).app()
                )
            } else {
                format!("{failure}. Fix: gh auth login, or set GH_TOKEN")
            }
        }
        GitHubAccess::TokenTimeout => format!(
            "gh-auth: missing: {TOKENS}, and gh auth token did not answer within {} seconds. Fix: check gh with gh auth status, or set GH_TOKEN",
            crate::github_token::TIMEOUT.as_secs()
        ),
        GitHubAccess::Rejected { status } => format!(
            "gh-auth: missing: GitHub refused the token (HTTP {status}). Fix: renew the token in GH_TOKEN or GITHUB_TOKEN, or run gh auth login"
        ),
        GitHubAccess::CannotRead { repository, status } => format!(
            "gh-auth: missing: the token cannot read {repository} (HTTP {status}). Fix: use a token with read access to {repository}, in GH_TOKEN or through gh auth login"
        ),
        GitHubAccess::Unreachable { api, reason } => format!(
            "gh-auth: missing: the read of {api} failed: {reason} Fix: check the network, the proxy and GITHUB_API_URL, then run doctor again"
        ),
        GitHubAccess::Timeout { repository } => format!(
            "gh-auth: missing: GitHub did not answer within {} seconds when doctor read {repository}. Fix: check the network and the proxy, then run doctor again",
            GITHUB_READ_LIMIT.as_secs()
        ),
    }
}

/// The agent harness whose shell runs doctor, from the variables that each harness sets.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum HarnessInUse {
    ClaudeCode,
    OpenChamber,
    OpenCode,
    None,
}

impl HarnessInUse {
    /// The app that a fix names: the app that starts the agent.
    pub fn app(self) -> &'static str {
        match self {
            Self::ClaudeCode => "Claude Code",
            Self::OpenChamber | Self::OpenCode | Self::None => "OpenCode",
        }
    }

    /// Doctor's `harness` line.
    pub fn line(self) -> String {
        match self {
            Self::ClaudeCode => "harness: claude-code (CLAUDECODE is set)".into(),
            Self::OpenChamber => "harness: openchamber (OPENCHAMBER_RUNTIME is set)".into(),
            Self::OpenCode => "harness: opencode (OPENCODE is set)".into(),
            Self::None => "harness: none detected (no CLAUDECODE, OPENCODE or OPENCHAMBER_RUNTIME in this shell)".into(),
        }
    }
}

pub fn harness_in_use(env: impl Fn(&str) -> Option<String>) -> HarnessInUse {
    let present = |name: &str| env(name).is_some_and(|value| !value.is_empty());
    if crate::claude_code::inside_claude_code(&|name| env(name)) {
        HarnessInUse::ClaudeCode
    } else if present("OPENCHAMBER_RUNTIME") {
        HarnessInUse::OpenChamber
    } else if present("OPENCODE") {
        HarnessInUse::OpenCode
    } else {
        HarnessInUse::None
    }
}

pub fn prerequisite_checks(
    env: impl Fn(&str) -> Option<String>,
    command: impl Fn(&str, &[&str]) -> Option<String>,
    github: &GitHubAccess,
) -> Vec<String> {
    let key = command("git", &["config", "--get", "user.signingkey"]);
    let format = command("git", &["config", "--get", "gpg.format"]);
    let signing = key.is_some_and(|key| !key.trim().is_empty())
        && matches!(
            format.as_deref().map(str::trim),
            None | Some("openpgp" | "ssh")
        );
    let mut lines = vec![if signing {
        "git-signing: ok".to_string()
    } else {
        // GitHub shows commits as verified only when it knows the public key as a signing key.
        // commit.gpgsign stays out: adlc-next asks for signatures itself.
        "git-signing: missing: no supported git signing key. Fix: 1. git config user.signingkey <key>; git config gpg.format openpgp (or ssh). 2. Add the public key on GitHub as a signing key (Settings, SSH and GPG keys). For a key that needs a touch, see docs/signing-keys.md.".to_string()
    }];
    lines.push(github_line(&env, github));
    if let Some(value) = command("git", &["config", "--get", "commit.gpgsign"]) {
        // The signing path signs explicitly, independently of commit.gpgsign.
        let enabled = value.trim().eq_ignore_ascii_case("true");
        lines.push(format!(
            "git-signing: note: commit.gpgsign is {}; adlc-next requests signatures explicitly.",
            if enabled { "enabled" } else { "not enabled" }
        ));
    }
    lines
}

/// Warns when the git email cannot sign owner approvals under `signing.emailDomain`.
///
/// `config` is the text of `.adlc/config.json`, `email` is `git config user.email`. Doctor
/// prints no line when signing is off, no domain is set or the config cannot be read.
/// In a Claude Code cloud session (`cloud`), the line is a note: prompt approvals there are
/// evidence-only whatever the email, so it names the remote approval as the certified route.
pub fn signing_email_line(
    config: Option<&str>,
    email: Option<&str>,
    cloud: bool,
) -> Option<String> {
    let settings = adlc_evidence::signing_settings(config?).ok()?;
    let domain = settings
        .domain
        .filter(|_| matches!(settings.signer, adlc_evidence::Signer::Git))?;
    let domain = domain.as_str();
    let delegated_off = settings.delegated_signers == Some(false);
    let email = email.map(str::trim).filter(|email| !email.is_empty());
    let (what, ok) = match email {
        None => ("git user.email is not set".to_owned(), false),
        Some(email) => (
            format!("git user.email {email} is not in signing.emailDomain {domain}"),
            adlc_evidence::Domain::parse(domain).ok()?.matches(email),
        ),
    };
    (!ok).then(|| {
        if cloud {
            let route = if delegated_off {
                "This repository sets signing.delegatedSigners to off, so the run's other statements stay evidence-only"
            } else {
                "That approval also delegates the run's signer key, which lets the key certify the run's statements. For an express or policy plan approval, delegate it right after the run starts: on the same page with action delegate, or with adlc-next delegate --remote --run <id>"
            };
            format!(
                "git-signing: note: {what}. In a cloud session, the gate records plan approvals through the prompt as evidence-only. For a certified approval, sign it from your own clone, with a key that humanGates.grantKeys lists: on ADLC's remote-decision page in an OpenCode chat there, or with adlc-next approve --remote <run branch> --run <id>. {route}"
            )
        } else {
            format!(
                "git-signing: warning: {what}, so the gate refuses your approvals of owner gates. Fix: git config user.email <name>@{domain}, with an email that is verified on your GitHub account"
            )
        }
    })
}

/// Check GitHub access with the destination, token lookup and REST transport ADLC uses.
fn github_access(top: Option<&Path>) -> GitHubAccess {
    use crate::pull_request_step::{GitHubDestination, github_destination};
    let Some(top) = top else {
        return token_outside_repository();
    };
    let (host, target, why) = match github_destination(top) {
        GitHubDestination::Repository {
            api,
            host,
            repository,
        } => (host, Some((api, repository)), ""),
        GitHubDestination::NoRepository { host, why } => (host, None, why),
        GitHubDestination::Invalid(message) => return GitHubAccess::Invalid(message.into()),
    };
    let token = match crate::github_token::lookup(&host, top) {
        Ok(token) => token,
        Err(crate::github_token::NO_GH) => return GitHubAccess::NoGh,
        Err(crate::github_token::GH_TIMED_OUT) => return GitHubAccess::TokenTimeout,
        Err(reason) => {
            return GitHubAccess::NoToken {
                host,
                reason: reason.into(),
            };
        }
    };
    let Some((api, repository)) = target else {
        return GitHubAccess::TokenOnly(why);
    };
    let client = match adlc_evidence::GitHub::new(api.clone(), repository.clone(), token) {
        Ok(client) => client,
        Err(error) => {
            return GitHubAccess::Invalid(format!("{} Fix: {}", error.message, error.next));
        }
    };
    let (send, receive) = std::sync::mpsc::channel();
    let path = format!("/repos/{repository}");
    // A stalled read keeps its own 30 s curl limit; doctor stops waiting sooner.
    std::thread::spawn(move || {
        let _ = send.send(client.api_call("GET", &path, None));
    });
    let deadline = adlc_base::clock::now() + github_read_limit();
    let answer = loop {
        let remaining = deadline.saturating_duration_since(adlc_base::clock::now());
        if remaining.is_zero() {
            return GitHubAccess::Timeout { repository };
        }
        match receive.recv_timeout(adlc_base::clock::poll_slice(remaining)) {
            Ok(answer) => break answer,
            Err(std::sync::mpsc::RecvTimeoutError::Timeout) => {}
            Err(std::sync::mpsc::RecvTimeoutError::Disconnected) => {
                return GitHubAccess::Timeout { repository };
            }
        }
    };
    match answer {
        Ok(answer) if push_denied(&answer) => GitHubAccess::ReadsWithoutPush(repository),
        Ok(_) => GitHubAccess::Reads(repository),
        Err(error) => {
            let status = error
                .message
                .split_once("HTTP ")
                .and_then(|(_, rest)| rest.split(';').next()?.parse::<u16>().ok());
            match status {
                Some(status @ 401) => GitHubAccess::Rejected { status },
                Some(status @ (403 | 404)) => GitHubAccess::CannotRead { repository, status },
                _ => GitHubAccess::Unreachable {
                    api,
                    reason: error.message,
                },
            }
        }
    }
}

/// Whether GitHub's answer to a repository read says that the account cannot push.
///
/// GitHub fills `permissions` for an authenticated read. Without the field, doctor cannot tell,
/// so it does not warn.
pub fn push_denied(answer: &serde_json::Value) -> bool {
    answer
        .get("permissions")
        .and_then(|permissions| permissions.get("push"))
        .and_then(serde_json::Value::as_bool)
        == Some(false)
}

/// Signing problems that `git-signing: ok` would hide. Each is a `git-signing: missing:` line.
///
/// `key` and `format` are git's `user.signingkey` and `gpg.format`. `exists` tells whether a file
/// exists. `clone_programs` is the signer's own check of the clone's git config
/// ([`adlc_evidence::signing_programs`]). Its refusal is the one that a signed write would give.
pub fn signing_problems(
    key: Option<&str>,
    format: Option<&str>,
    home: Option<&Path>,
    exists: impl Fn(&Path) -> bool,
    clone_programs: Option<&adlc_evidence::Error>,
) -> Vec<String> {
    let mut lines = Vec::new();
    let key = key.map(str::trim).filter(|key| !key.is_empty());
    let ssh = format.map(str::trim) == Some("ssh");
    // A literal key (`key::` or a bare `ssh-` key) names no file.
    if let Some(key) =
        key.filter(|key| ssh && !key.starts_with("key::") && !key.starts_with("ssh-"))
    {
        let path = match (key.strip_prefix("~/"), home) {
            (Some(rest), Some(home)) => home.join(rest),
            _ => PathBuf::from(key),
        };
        if !exists(&path) {
            lines.push(format!(
                "git-signing: missing: user.signingkey names the file {key}, which does not exist, so git cannot sign. Fix: git config user.signingkey <path of your SSH key file>, or create the key with ssh-keygen"
            ));
        }
    }
    if let Some(error) = clone_programs {
        lines.push(format!(
            "git-signing: missing: {} Fix: {}",
            error.message, error.next
        ));
    }
    lines
}

/// Put the signing problems in place of `git-signing: ok`, or after the `git-signing` line.
pub fn with_signing_problems(mut lines: Vec<String>, problems: Vec<String>) -> Vec<String> {
    if problems.is_empty() {
        return lines;
    }
    match lines.iter().position(|line| line == "git-signing: ok") {
        Some(at) => {
            lines.splice(at..=at, problems);
        }
        None => {
            let at = lines
                .iter()
                .position(|line| line.starts_with("git-signing:"))
                .map_or(0, |at| at + 1);
            lines.splice(at..at, problems);
        }
    }
    lines
}

/// Outside a repository there is nothing to read and no clone to resolve a trusted
/// `gh` against, so doctor only looks for a token: a variable, or `gh` on PATH.
fn token_outside_repository() -> GitHubAccess {
    const WHY: &str = "outside a repository, so doctor read no repository";
    if ["GH_TOKEN", "GITHUB_TOKEN"]
        .iter()
        .any(|name| std::env::var_os(name).is_some_and(|value| !value.is_empty()))
    {
        return GitHubAccess::TokenOnly(WHY);
    }
    let host = crate::pull_request_step::env_token_host();
    // stdout is discarded, so doctor never holds the token.
    match status_within(
        &["auth", "token", "--hostname", &host],
        crate::github_token::timeout(),
    ) {
        Status::Exited(true) => GitHubAccess::TokenOnly(WHY),
        Status::Exited(false) => GitHubAccess::NoToken {
            host,
            reason: "gh auth token failed".into(),
        },
        Status::Missing => GitHubAccess::NoGh,
        Status::Stalled => GitHubAccess::TokenTimeout,
    }
}

#[derive(Debug, PartialEq)]
enum Status {
    Exited(bool),
    Missing,
    Stalled,
}

fn status_within(args: &[&str], limit: Duration) -> Status {
    let start = adlc_base::clock::now();
    let deadline = start + limit;
    let Ok(mut child) = std::process::Command::new("gh")
        .args(args)
        .env("GH_PROMPT_DISABLED", "1")
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .spawn()
    else {
        return Status::Missing;
    };
    loop {
        match child.try_wait() {
            Ok(Some(status)) => return Status::Exited(status.success()),
            Ok(None) if adlc_base::clock::since(start) < limit => {
                let remaining = deadline.saturating_duration_since(adlc_base::clock::now());
                std::thread::sleep(adlc_base::clock::poll_slice(
                    Duration::from_millis(20).min(remaining),
                ));
            }
            _ => {
                let _ = child.kill();
                let _ = child.wait();
                return Status::Stalled;
            }
        }
    }
}

fn prerequisite_command(args: &[&str]) -> Option<String> {
    let mut command = std::process::Command::new("git");
    command
        .args(args)
        .stdin(std::process::Stdio::null())
        .stderr(std::process::Stdio::null());
    let output = command.output().ok()?;
    output
        .status
        .success()
        .then(|| String::from_utf8_lossy(&output.stdout).trim().to_owned())
}

#[derive(Debug, PartialEq)]
pub enum BinaryCheck {
    Found(PathBuf),
    Missing,
    Different(PathBuf),
}
pub fn opencode_config_dir(env: impl Fn(&str) -> Option<OsString>) -> Option<PathBuf> {
    env("XDG_CONFIG_HOME")
        .filter(|s| Path::new(s).is_absolute())
        .map(|s| PathBuf::from(s).join("opencode"))
        .or_else(|| {
            let home = env("HOME").filter(|s| !s.is_empty());
            #[cfg(windows)]
            let home = home.or_else(|| env("USERPROFILE").filter(|s| !s.is_empty()));
            home.map(|s| PathBuf::from(s).join(".config/opencode"))
        })
        .filter(|path| safe_config(path))
}

fn opencode_reads_variable(env: &impl Fn(&str) -> Option<OsString>) -> &'static str {
    [
        "OPENCODE_CONFIG_DIR",
        "XDG_CONFIG_HOME",
        #[cfg(windows)]
        "USERPROFILE",
        "HOME",
    ]
    .into_iter()
    .find(|key| env(key).is_some_and(|value| !value.is_empty()))
    .unwrap_or("HOME")
}

/// The config folder OpenCode 2.2.7 reads, not doctor's safe install folder.
/// The plugin binary records that doctor does not rewrite, each with the action that updates it:
/// the record of the OpenCode config folder that OpenCode reads instead of `config`, and the
/// record of the Claude Code adapter.
fn pin_records(
    config: &Path,
    env: &dyn Fn(&str) -> Option<OsString>,
) -> Vec<(PathBuf, &'static str)> {
    let mut records = Vec::new();
    if let Some(reads) = opencode_reads_dir(env)
        && reads != config
    {
        records.push((
            plugin_path(&reads).join("binary.json"),
            "align the OpenCode config folders as the opencode line says, then run adlc-next doctor again and restart OpenCode",
        ));
    }
    let text = |name: &str| env(name).and_then(|value| value.into_string().ok());
    if let Ok(target) = crate::claude_install::target(text) {
        records.push((
            target.dir.join(crate::claude_install::PIN_FILE),
            "run adlc-next setup claude-code with the binary on PATH, then start a new Claude Code session",
        ));
    }
    records
}

fn probe_top() -> Option<PathBuf> {
    std::env::current_dir()
        .ok()
        .and_then(|cwd| crate::git::discover(&cwd).ok())
        .map(|repo| repo.top)
}

/// One warning for each plugin binary record that names another binary than `pin`, the
/// binary that doctor pins. Two binaries can have different step tables, so one refuses the
/// runs of the other with `table-mismatch`. Each line names both paths and both versions.
fn pinned_binary_lines(
    records: &[(PathBuf, &str)],
    pin: &Path,
    running: &Path,
    top: Option<&Path>,
) -> Vec<String> {
    let real = |path: &Path| path.canonicalize().ok();
    let pin_version = if real(pin).is_some() && real(pin) == real(running) {
        crate::build_info::current_version_line(false)
    } else {
        pinned_version(pin, top)
    };
    records
        .iter()
        .filter_map(|(record, fix)| {
            let bytes = std::fs::read(record).ok()?;
            let pinned = PathBuf::from(serde_json::from_slice::<String>(&bytes).ok()?);
            if real(&pinned).is_some() && real(&pinned) == real(pin) {
                return None;
            }
            Some(format!(
                "plugin-binary: warning: {} pins {} ({}), not {} ({}), which doctor pins. Each binary has its own step table, so one can refuse the runs of the other with table-mismatch. Fix: {fix}",
                record.display(),
                pinned.display(),
                pinned_version(&pinned, top),
                pin.display(),
                pin_version,
            ))
        })
        .collect()
}

/// The first line of `<path> --version`, or why doctor has none.
fn pinned_version(path: &Path, top: Option<&Path>) -> String {
    if !path.is_file() {
        return "not found".into();
    }
    match version_probe(Some(path.to_path_buf()), top, &["--version".to_owned()]) {
        Probe::Version(line) => line,
        Probe::NotRun => "version not read: doctor does not run a binary inside the repository or by a relative path".into(),
        Probe::Failed => format!(
            "version unknown: --version did not answer within {} seconds",
            VERSION_LIMIT.as_secs()
        ),
    }
}

pub fn opencode_reads_dir(env: impl Fn(&str) -> Option<OsString>) -> Option<PathBuf> {
    let variable = opencode_reads_variable(&env);
    let path = PathBuf::from(env(variable).filter(|value| !value.is_empty())?);
    Some(match variable {
        "OPENCODE_CONFIG_DIR" => path,
        "XDG_CONFIG_HOME" => path.join("opencode"),
        _ => path.join(".config/opencode"),
    })
}

fn safe_config(path: &Path) -> bool {
    path.is_absolute() && !path.components().any(|c| c == Component::ParentDir)
}

fn config_alignment_advice(variable: &str) -> String {
    if variable == "USERPROFILE" {
        return "Unset HOME or set it to USERPROFILE, then run adlc-next doctor again".into();
    }
    format!("Unset {variable} or align the config folders, then run adlc-next doctor again")
}

const CONFIG_ACTION: &str = "Set HOME (or USERPROFILE on Windows) or XDG_CONFIG_HOME to an absolute folder without .. components, then run adlc-next doctor again";
pub fn check_binary(path: Option<OsString>, running: &Path) -> BinaryCheck {
    if let Some(path) = path {
        for dir in std::env::split_paths(&path) {
            let binary = dir.join(format!("adlc-next{}", std::env::consts::EXE_SUFFIX));
            if !executable(&binary) {
                continue;
            }
            return if binary.canonicalize().ok() == running.canonicalize().ok() {
                BinaryCheck::Found(binary)
            } else {
                BinaryCheck::Different(binary)
            };
        }
    }
    BinaryCheck::Missing
}

/// The doctor line for the optional Cargo test wrapper, from doctor's own
/// environment. `None` when the setting is absent or empty.
fn cargo_test_wrapper_line(value: Option<OsString>) -> Option<String> {
    let name = adlc_packs::command::CARGO_TEST_WRAPPER_ENV;
    let value = value.filter(|value| !value.is_empty())?;
    let fix = format!(
        "Fix: set {name} to an absolute path of an executable file, or unset it. Then restart OpenCode"
    );
    let path = Path::new(&value);
    let Some(text) = value.to_str().filter(|_| path.is_absolute()) else {
        return Some(format!(
            "cargo-test-wrapper: warning: {name} must be an absolute UTF-8 path. {fix}"
        ));
    };
    if !executable(path) {
        return Some(format!(
            "cargo-test-wrapper: warning: {text} is not an executable file. {fix}"
        ));
    }
    Some(format!("cargo-test-wrapper: {text} (doctor environment)"))
}

/// The doctor line for a Cargo target folder that the environment fixes. Checks in every
/// checkout then share one folder. `None` when neither variable is set.
fn cargo_target_line(env: impl Fn(&str) -> Option<OsString>) -> Option<String> {
    let (name, value) = ["CARGO_TARGET_DIR", "CARGO_BUILD_TARGET_DIR"]
        .into_iter()
        .find_map(|name| Some((name, env(name).filter(|value| !value.is_empty())?)))?;
    Some(format!(
        "cargo-target: warning: {name} is {}, so Cargo checks of every run and your own builds share one target folder. They wait for each other and rebuild each other's changes. Fix: unset {name}, then restart OpenCode",
        value.to_string_lossy()
    ))
}

/// The `kept-builds:` lines of doctor, one for each kept build folder of this user.
fn kept_builds_lines(folders: &[adlc_packs::kept_folder::KeptInfo]) -> Vec<String> {
    if folders.is_empty() {
        return vec!["kept-builds: none".into()];
    }
    folders
        .iter()
        .map(|folder| {
            format!(
                "kept-builds: {}: switched {}, base {}{}",
                folder.top.display(),
                crate::worktree::human_size(folder.switched),
                crate::worktree::human_size(folder.base),
                if folder.gone {
                    "; checkout gone, removed at next mutation call"
                } else {
                    ""
                }
            )
        })
        .collect()
}

fn executable(path: &Path) -> bool {
    let Ok(metadata) = path.metadata() else {
        return false;
    };
    if !metadata.is_file() {
        return false;
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        metadata.permissions().mode() & 0o111 != 0
    }
    #[cfg(not(unix))]
    {
        true
    }
}

const PACKAGE: &str = include_str!("../../../adapters/opencode/package.json");

#[derive(Debug, PartialEq)]
pub enum PluginState {
    Installed,
    Updated,
    /// Updated over an `index.ts` that cannot reload, so a running OpenCode keeps the old code until it restarts.
    UpdatedRestart,
    UpToDate,
}

impl PluginState {
    fn label(&self) -> &'static str {
        match self {
            Self::Installed => "installed",
            Self::Updated => "updated",
            Self::UpdatedRestart => "updated, restart OpenCode once",
            Self::UpToDate => "up to date",
        }
    }
}

/// Every `index.ts` that reloads `undo.mjs` imports this module. An older `index.ts` without it cannot reload.
const RELOADING_LOADER_MARK: &[u8] = b"./lifecycle.mjs";

pub fn plugin_path(config_dir: &Path) -> PathBuf {
    config_dir.join("plugins/adlc-next")
}

pub fn install_plugin(config_dir: &Path) -> io::Result<PluginState> {
    install_plugin_with_temp_names(config_dir, temp_name)
}

fn install_plugin_with_temp_names(
    config_dir: &Path,
    temp_name: impl Fn(&Path) -> PathBuf,
) -> io::Result<PluginState> {
    let pin = adapter_pin()?;
    install_plugin_files(config_dir, &encode_pin(&pin)?, temp_name)
}

pub(crate) fn running_binary() -> io::Result<PathBuf> {
    std::env::current_exe()
        .and_then(|path| path.canonicalize())
        .map_err(|e| {
            io::Error::other(format!(
                "Cannot locate the running binary: {e}. Run doctor from an installed adlc-next binary"
            ))
        })
}

pub(crate) fn encode_pin(pin: &Path) -> io::Result<String> {
    serde_json::to_string(pin).map_err(|e| {
        io::Error::other(format!(
            "Cannot encode the binary pin: {e}. Use a UTF-8 path for adlc-next"
        ))
    })
}

fn install_plugin_files(
    config_dir: &Path,
    pin: &str,
    temp_name: impl Fn(&Path) -> PathBuf,
) -> io::Result<PluginState> {
    install_plugin_files_ordered(config_dir, pin, temp_name, false)
}

fn install_plugin_files_ordered(
    config_dir: &Path,
    pin: &str,
    temp_name: impl Fn(&Path) -> PathBuf,
    index_last: bool,
) -> io::Result<PluginState> {
    if !safe_config(config_dir) {
        return Err(io::Error::new(io::ErrorKind::InvalidInput, CONFIG_ACTION));
    }
    let dir = plugin_path(config_dir);
    let had_index = dir.join("index.ts").is_file();
    let existed = dir.join("index.ts").exists() || dir.join("package.json").exists();
    // A running OpenCode keeps an index.ts that cannot reload until it restarts.
    let static_index = std::fs::read(dir.join("index.ts")).is_ok_and(|bytes| {
        !bytes
            .windows(RELOADING_LOADER_MARK.len())
            .any(|window| window == RELOADING_LOADER_MARK)
    });
    let mut replaced_static_index = false;
    std::fs::create_dir_all(&dir)?;
    let mut changed = false;
    // A loader must never be installed before the stable module it imports.
    let files = if index_last {
        [
            ("package.json", PACKAGE),
            ("binary.json", pin),
            ("lifecycle.mjs", OPENCODE_LIFECYCLE),
            ("undo.mjs", OPENCODE_UNDO),
            ("index.ts", OPENCODE_PLUGIN),
        ]
    } else {
        [
            ("lifecycle.mjs", OPENCODE_LIFECYCLE),
            ("undo.mjs", OPENCODE_UNDO),
            ("index.ts", OPENCODE_PLUGIN),
            ("package.json", PACKAGE),
            ("binary.json", pin),
        ]
    };
    let mut new_undo = false;
    let mut new_lifecycle = false;
    for (name, content) in files {
        let target = dir.join(name);
        if std::fs::read(&target).is_ok_and(|bytes| bytes == content.as_bytes()) {
            continue;
        }
        let was_missing = !target.exists();
        if let Err(error) = write_plugin_file(&target, content, &temp_name(&target)) {
            if name == "index.ts" && !had_index {
                if new_undo {
                    let _ = std::fs::remove_file(dir.join("undo.mjs"));
                }
                if new_lifecycle {
                    let _ = std::fs::remove_file(dir.join("lifecycle.mjs"));
                }
            }
            return Err(error);
        }
        if name == "undo.mjs" && was_missing {
            new_undo = true;
        }
        if name == "lifecycle.mjs" && was_missing {
            new_lifecycle = true;
        }
        if name == "index.ts" && static_index {
            replaced_static_index = true;
        }
        changed = true;
    }
    Ok(if !changed {
        PluginState::UpToDate
    } else if replaced_static_index {
        PluginState::UpdatedRestart
    } else if existed {
        PluginState::Updated
    } else {
        PluginState::Installed
    })
}

fn install_report_skill(target: &Path) -> io::Result<PluginState> {
    install_skill_file(target, REPORT_SKILL)
}

/// Writes the skill file `content` at `target` unless it already holds it.
fn install_skill_file(target: &Path, content: &str) -> io::Result<PluginState> {
    if !safe_config(target) {
        return Err(io::Error::new(io::ErrorKind::InvalidInput, CONFIG_ACTION));
    }
    if std::fs::read(target).is_ok_and(|bytes| bytes == content.as_bytes()) {
        return Ok(PluginState::UpToDate);
    }
    let existed = target.exists();
    std::fs::create_dir_all(target.parent().expect("skill folder"))?;
    write_plugin_file(target, content, &temp_name(target))?;
    Ok(if existed {
        PluginState::Updated
    } else {
        PluginState::Installed
    })
}

#[expect(
    clippy::disallowed_methods,
    reason = "a unique temporary file name reads the system clock"
)]
pub(crate) fn temp_name(target: &Path) -> PathBuf {
    static COUNTER: AtomicU64 = AtomicU64::new(0);
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_nanos();
    let nonce = COUNTER.fetch_add(1, Ordering::Relaxed);
    target.with_file_name(format!(
        ".{}.{}.{nanos:x}.{nonce:x}.tmp",
        target.file_name().unwrap().to_string_lossy(),
        std::process::id()
    ))
}

/// The text of the `adlc-next-user-config` skill, which runs ADLC at `pin`.
/// The caller has already encoded `pin`, so it is UTF-8.
pub(crate) fn settings_skill(pin: &Path) -> String {
    let core = crate::settings::single_quote(pin.to_str().expect("encoded pin"));
    format!(
        r#"---
name: adlc-next-user-config
description: Change your adlc-next personal settings and see which choices are active.
---

1. Run this pinned core command:

       {core} settings

2. If the JSON has no `questions.select`, organisation policy locks every setting.
   Say so in one line and stop. Otherwise use the harness question tool with
   `questions.select` from the JSON exactly as printed.
   For the picked settings, ask with their `questions.ask` entries in picked order.
3. For each answer, run the chosen option's printed `apply.command` word for word.
   For a text setting, use its own `apply.command`: replace the entire `'<text>'` argument
   with the person's answer as one shell-quoted word. Use single quotes, escape each
   apostrophe as `'\''`, and use `''` to clear it.
4. Relay any refusal's message and next action word for word. If it asks the person
   to run a terminal command, do not try to run it yourself.
5. Give one summary line per setting asked, saying what changed or why it did not.
"#
    )
}

fn install_settings_skill(target: &Path, pin: &Path) -> io::Result<PluginState> {
    if !safe_config(target) {
        return Err(io::Error::new(io::ErrorKind::InvalidInput, CONFIG_ACTION));
    }
    // The plugin install has already encoded the pinned path.
    let content = settings_skill(pin);
    let previous = std::fs::read(target);
    if previous
        .as_ref()
        .is_ok_and(|bytes| *bytes == content.as_bytes())
    {
        return Ok(PluginState::UpToDate);
    }
    let state = if target.exists() {
        PluginState::Updated
    } else {
        PluginState::Installed
    };
    std::fs::create_dir_all(target.parent().expect("skill folder"))?;
    write_plugin_file(target, &content, &temp_name(target))?;
    Ok(state)
}

pub(crate) fn write_plugin_file(target: &Path, content: &str, tmp: &Path) -> io::Result<()> {
    // Never follow or truncate a file planted at the temporary path.
    let mut file = std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(tmp)?;
    let written = file
        .write_all(content.as_bytes())
        .and_then(|()| file.sync_all());
    drop(file); // Windows requires the handle closed before rename or cleanup.
    let result = written.and_then(|()| std::fs::rename(tmp, target));
    if result.is_err() {
        let _ = std::fs::remove_file(tmp);
    }
    result
}

/// The repository commands that doctor runs only when asked.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Runs {
    /// `--run-static-checks`: run each static check command that the repository sets,
    /// once, and say whether test-first can read its output.
    pub static_checks: bool,
    /// `--run-base-tests`: run the test command once on HEAD and record the tests that
    /// already fail there (contract §6, "The base test run").
    pub base_tests: bool,
    /// `--scope <path>`: run only the test command that build selects for a change to
    /// these paths, by the scope rules of a run.
    pub base_test_scope: Vec<String>,
}

/// Run doctor, and the repository commands that `runs` asks for.
pub fn run(out: &mut impl Write, runs: Runs) -> i32 {
    match checks(out, runs) {
        Ok(()) => 0,
        Err(error) => {
            let _ = writeln!(
                out,
                "doctor: {error}. Fix this check, then run adlc-next doctor again."
            );
            1
        }
    }
}

fn install_integration(config: &Path, pin: &Path, out: &mut impl Write) -> io::Result<bool> {
    let pin_json = encode_pin(pin)?;
    let state = install_plugin_files(config, &pin_json, temp_name).map_err(|e| {
        io::Error::other(format!(
            "Cannot install the plugin in {}: {e}. Check that the folder is writable",
            config.display()
        ))
    })?;
    let mut current = state == PluginState::UpToDate;
    writeln!(
        out,
        "plugin: {} ({})",
        state.label(),
        plugin_path(config).display()
    )?;
    writeln!(out, "plugin-binary: {} (pinned)", pin.display())?;
    let skill = config.join("skills/adlc-next-report-issue/SKILL.md");
    let state = install_report_skill(&skill).map_err(|e| {
        io::Error::other(format!(
            "Cannot install the report skill at {}: {e}. Check that its folder is writable",
            skill.display()
        ))
    })?;
    current &= state == PluginState::UpToDate;
    writeln!(out, "skill: {} ({})", state.label(), skill.display())?;
    let skill = config.join("skills/adlc-next-user-config/SKILL.md");
    let state = install_settings_skill(&skill, pin).map_err(|e| {
        io::Error::other(format!(
            "Cannot install the settings skill at {}: {e}. Check that its folder is writable",
            skill.display()
        ))
    })?;
    current &= state == PluginState::UpToDate;
    writeln!(
        out,
        "settings-skill: {} ({})",
        state.label(),
        skill.display()
    )?;
    for (name, content) in PR_ARTIFACT_SKILL {
        let file = config.join(name);
        let state = install_skill_file(&file, content).map_err(|e| {
            io::Error::other(format!(
                "Cannot install the pull request artifact skill at {}: {e}. Check that its folder is writable",
                file.display()
            ))
        })?;
        current &= state == PluginState::UpToDate;
        writeln!(
            out,
            "pr-artifact-skill: {} ({})",
            state.label(),
            file.display()
        )?;
    }
    let file = agents_skill_file()?;
    let state = install_skill_file(&file, NEXT_SKILL).map_err(|e| {
        io::Error::other(format!(
            "Cannot install the adlc-next skill at {}: {e}. Check that its folder is writable",
            file.display()
        ))
    })?;
    current &= state == PluginState::UpToDate;
    writeln!(
        out,
        "adlc-next-skill: {} ({})",
        state.label(),
        file.display()
    )?;
    Ok(current)
}

const INTEGRATION_FILES: [&str; 9] = [
    "plugins/adlc-next/index.ts",
    "plugins/adlc-next/lifecycle.mjs",
    "plugins/adlc-next/undo.mjs",
    "plugins/adlc-next/package.json",
    "plugins/adlc-next/binary.json",
    "skills/adlc-next-report-issue/SKILL.md",
    "skills/adlc-next-user-config/SKILL.md",
    PR_ARTIFACT_SKILL[0].0,
    PR_ARTIFACT_SKILL[1].0,
];
/// A folder comes before its parent, so that removal empties the parent first.
const INTEGRATION_DIRS: [&str; 5] = [
    "plugins/adlc-next",
    "skills/adlc-next-report-issue",
    "skills/adlc-next-user-config",
    "skills/adlc-pr-artifact/assets",
    "skills/adlc-pr-artifact",
];

/// What a managed path must be.
#[derive(Clone, Copy)]
pub(crate) enum ManagedKind {
    Dir,
    File,
}

/// What a path check does with a symbolic link at a managed path.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum LinkAction {
    Refuse,
    Remove,
}

/// Check that `path` is absent or has the managed kind. With `LinkAction::Remove`, the check
/// removes a symbolic link at `path` and leaves its target untouched.
pub(crate) fn check_managed_path(
    path: &Path,
    kind: ManagedKind,
    links: LinkAction,
) -> io::Result<()> {
    let meta = match std::fs::symlink_metadata(path) {
        Ok(meta) => meta,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(()),
        Err(e) => return Err(e),
    };
    let file_type = meta.file_type();
    let matches = match kind {
        ManagedKind::Dir => file_type.is_dir(),
        ManagedKind::File => file_type.is_file(),
    };
    if matches {
        return Ok(());
    }
    if file_type.is_symlink() && links == LinkAction::Remove {
        return remove_link(path);
    }
    Err(io::Error::other(match kind {
        ManagedKind::Dir => format!(
            "{} is not a directory or is a symlink. Move it, then retry",
            path.display()
        ),
        ManagedKind::File => format!(
            "{} is not a regular file. Move it, then retry",
            path.display()
        ),
    }))
}

fn remove_link(path: &Path) -> io::Result<()> {
    // On Unix, remove_file removes a link to a folder too. On Windows, a folder link needs remove_dir.
    let result = match std::fs::remove_file(path) {
        Ok(()) => Ok(()),
        Err(error) => match std::fs::remove_dir(path) {
            Ok(()) => Ok(()),
            Err(_) => Err(error),
        },
    };
    result.map_err(|e| {
        io::Error::other(format!(
            "Cannot remove the link {}: {e}. Check its permissions, then retry",
            path.display()
        ))
    })
}

// Only touch the files doctor owns. Never traverse a symlink in an integration folder. Parent
// folders come first, so removing a link never checks paths below its target.
fn check_integration_paths_with(config: &Path, links: LinkAction) -> io::Result<()> {
    for name in [
        "plugins",
        "plugins/adlc-next",
        "skills",
        "skills/adlc-next-report-issue",
        "skills/adlc-next-user-config",
        "skills/adlc-pr-artifact",
        "skills/adlc-pr-artifact/assets",
    ] {
        check_managed_path(&config.join(name), ManagedKind::Dir, links)?;
    }
    for name in INTEGRATION_FILES {
        check_managed_path(&config.join(name), ManagedKind::File, links)?;
    }
    check_agents_skill_path(links)
}

pub(crate) fn check_integration_paths(config: &Path) -> io::Result<()> {
    check_integration_paths_with(config, LinkAction::Refuse)
}

fn clear_integration_links(config: &Path) -> io::Result<()> {
    check_integration_paths_with(config, LinkAction::Remove)
}

fn agents_skill_file() -> io::Result<PathBuf> {
    let home = std::env::var_os("HOME")
        .filter(|home| !home.is_empty())
        .or_else(|| std::env::var_os("USERPROFILE").filter(|home| !home.is_empty()))
        .ok_or_else(|| {
            io::Error::other(
                "Cannot find the home folder for the adlc-next skill: set HOME (or USERPROFILE on Windows), then retry",
            )
        })?;
    let path = PathBuf::from(home).join(".agents").join(NEXT_SKILL_FILE);
    if !safe_config(&path) {
        return Err(io::Error::new(io::ErrorKind::InvalidInput, CONFIG_ACTION));
    }
    Ok(path)
}

/// The `adlc-next` skill folder and file follow the same rules as the other managed files.
/// Its parent folders may be symlinks, for example when the person shares `skills` between
/// harnesses.
fn check_agents_skill_path(links: LinkAction) -> io::Result<()> {
    let file = agents_skill_file()?;
    let folder = file.parent().expect("skill folder");
    check_managed_path(folder, ManagedKind::Dir, links)?;
    check_managed_path(&file, ManagedKind::File, links)
}

fn remove_skill_file(path: &Path) -> io::Result<()> {
    remove_if_present(path)?;
    if let Some(folder) = path.parent() {
        match std::fs::remove_dir(folder) {
            Ok(()) => {}
            Err(e)
                if matches!(
                    e.kind(),
                    io::ErrorKind::NotFound | io::ErrorKind::DirectoryNotEmpty
                ) => {}
            Err(e) => {
                return Err(io::Error::other(format!(
                    "Cannot remove {}: {e}. Check its permissions, then retry",
                    folder.display()
                )));
            }
        }
    }
    Ok(())
}

fn remove_if_present(path: &Path) -> io::Result<()> {
    match std::fs::remove_file(path) {
        Ok(()) => Ok(()),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(()),
        Err(e) => Err(io::Error::other(format!(
            "Cannot remove {}: {e}. Check its permissions, then retry",
            path.display()
        ))),
    }
}

fn remove_integration(config: &Path) -> io::Result<()> {
    for name in INTEGRATION_FILES {
        remove_if_present(&config.join(name))?;
    }
    for name in INTEGRATION_DIRS {
        let path = config.join(name);
        match std::fs::remove_dir(&path) {
            Ok(()) => {}
            Err(e)
                if matches!(
                    e.kind(),
                    io::ErrorKind::NotFound | io::ErrorKind::DirectoryNotEmpty
                ) => {}
            Err(e) => {
                return Err(io::Error::other(format!(
                    "Cannot remove {}: {e}. Check its permissions, then retry",
                    path.display()
                )));
            }
        }
    }
    Ok(())
}

/// The adlc-next binary that adapter pins name: the `adlc-next` that `PATH` finds, when it is absolute,
/// else the running binary.
pub(crate) fn adapter_pin() -> io::Result<PathBuf> {
    let running = running_binary()?;
    let running_plain = crate::git::plain_path(running.clone());
    Ok(match check_binary(std::env::var_os("PATH"), &running) {
        BinaryCheck::Found(path) if path.is_absolute() => {
            // Keep a PATH spelling that names another file, such as a symlink. A plain and a
            // verbatim spelling of the same running binary get the same pin on every run.
            if crate::git::plain_path(path.clone()) == running_plain {
                running_plain
            } else {
                path
            }
        }
        _ => running_plain,
    })
}

/// The OpenCode config folder that doctor and `setup` install into. Refuses when OpenCode
/// reads another folder.
pub(crate) fn opencode_folder() -> io::Result<PathBuf> {
    let config = opencode_config_dir(|name| std::env::var_os(name))
        .ok_or_else(|| io::Error::other(CONFIG_ACTION))?;
    if let Some(reads) = opencode_reads_dir(|name| std::env::var_os(name))
        && reads != config
    {
        let variable = opencode_reads_variable(&|name| std::env::var_os(name));
        return Err(io::Error::other(format!(
            "OpenCode reads {} ({variable}), not {}. Unset {variable} or align the config folders before retrying",
            reads.display(),
            config.display()
        )));
    }
    Ok(config)
}

/// Whether the OpenCode plugin is in `config`.
pub(crate) fn opencode_installed(config: &Path) -> bool {
    plugin_path(config).join("index.ts").is_file()
}

/// Whether OpenCode looks installed: `opencode` on `PATH`, or its config folder exists.
pub(crate) fn opencode_detected(config: &Path) -> bool {
    opencode_on_path(std::env::var_os("PATH")) || config.is_dir()
}

/// `setup` for OpenCode: the skills first, then the plugin, so OpenCode never loads a plugin
/// whose skills are missing.
pub(crate) fn setup_opencode(config: &Path, pin: &Path, out: &mut impl Write) -> io::Result<()> {
    check_integration_paths(config)?;
    // A marker from an older core turned the plugin off. The harness record does that now.
    remove_if_present(&config.join("adlc-next.disabled"))?;
    install_report_skill(&config.join("skills/adlc-next-report-issue/SKILL.md"))?;
    install_settings_skill(&config.join("skills/adlc-next-user-config/SKILL.md"), pin)?;
    install_skill_file(&agents_skill_file()?, NEXT_SKILL)?;
    for (name, content) in PR_ARTIFACT_SKILL {
        install_skill_file(&config.join(name), content)?;
    }
    let state = install_plugin_files_ordered(config, &encode_pin(pin)?, temp_name, true)?;
    writeln!(
        out,
        "plugin: {} ({})",
        state.label(),
        plugin_path(config).display()
    )?;
    writeln!(out, "plugin-binary: {} (pinned)", pin.display())?;
    Ok(())
}

/// `disable` and `uninstall` for OpenCode: removes the plugin and the skills.
pub(crate) fn remove_opencode(config: &Path) -> io::Result<bool> {
    check_integration_paths(config)?;
    let agents = agents_skill_file()?;
    let present = INTEGRATION_FILES
        .iter()
        .any(|name| config.join(name).exists())
        || agents.exists();
    remove_integration(config)?;
    remove_skill_file(&agents)?;
    remove_if_present(&config.join("adlc-next.disabled"))?;
    Ok(present)
}

fn checks(out: &mut impl Write, runs: Runs) -> io::Result<()> {
    // The probe runs first: a remote that cannot hold a run is the first line.
    // A config that cannot be read keeps the run off the branch mirror, as `start` refuses it.
    let probe_repo = std::env::current_dir()
        .ok()
        .and_then(|cwd| crate::git::discover(&cwd).ok());
    let mirror = probe_repo
        .as_ref()
        .is_some_and(|repo| crate::publication::branch_mirror_allowed(&repo.top).unwrap_or(false));
    let publication = probe_repo.map(|repo| {
        adlc_evidence::probe_publication_with(&repo.top, true, mirror, None).map(|(probe, _)| probe)
    });
    if let Some(Ok(probe)) = &publication
        && let Some(line) = crate::publication::cannot_hold_run_line(probe, mirror)
    {
        writeln!(out, "{line}")?;
    }
    let config = opencode_config_dir(|name| std::env::var_os(name))
        .ok_or_else(|| io::Error::other(CONFIG_ACTION))?;
    let running = running_binary()?;
    let path_check = check_binary(std::env::var_os("PATH"), &running);
    let pin_path = adapter_pin()?;
    let pin = pin_path.as_path();
    // Doctor refreshes the harnesses that `setup` connected, and only those.
    let states = crate::harness_setup::states()?;
    let opencode_state = states.get(crate::harness_setup::Harness::OpenCode);
    let opencode_present = opencode_on_path(std::env::var_os("PATH"));
    let mut current = true;
    match opencode_state {
        crate::harness_setup::State::On => {
            clear_integration_links(&config)?;
            current &= install_integration(&config, pin, out)?;
        }
        crate::harness_setup::State::Off => writeln!(
            out,
            "plugin: disabled. Run adlc-next setup opencode to turn the OpenCode integration back on."
        )?,
        crate::harness_setup::State::None => writeln!(
            out,
            "plugin: not set up, so doctor wrote nothing under {}. Fix: run adlc-next setup opencode, if you use OpenCode",
            config.display()
        )?,
    }
    let claude_state = states.get(crate::harness_setup::Harness::ClaudeCode);
    if claude_state == crate::harness_setup::State::On
        && let Ok(target) = crate::claude_install::target(|name| std::env::var(name).ok())
    {
        // The adapter files follow this core: hook.mjs, the commands, the skills and the pin.
        let mut quiet = Vec::new();
        let changed = crate::claude_install::refresh(&target, pin, &mut quiet)?;
        current &= !changed;
        writeln!(
            out,
            "claude-code-adapter: {} ({})",
            if changed {
                "updated; start a new Claude Code session to load it"
            } else {
                "up to date"
            },
            target.dir.join("adlc-next").display()
        )?;
    }
    current &= [opencode_state, claude_state].contains(&crate::harness_setup::State::On);
    if let Some(reads) = opencode_reads_dir(|name| std::env::var_os(name))
        && reads != config
    {
        let variable = opencode_reads_variable(&|name| std::env::var_os(name));
        let advice = config_alignment_advice(variable);
        writeln!(
            out,
            "opencode: warning: OpenCode reads {} ({variable}), not {} where doctor installs the plugin. {advice}.",
            reads.display(),
            config.display()
        )?;
    }
    let records = pin_records(&config, &|name| std::env::var_os(name));
    let top = probe_top();
    for line in pinned_binary_lines(&records, pin, &running, top.as_deref()) {
        writeln!(out, "{line}")?;
    }
    #[cfg(target_os = "macos")]
    {
        const DESKTOP_PATH: &str = "/usr/bin:/bin:/usr/sbin:/sbin";
        if opencode_state == crate::harness_setup::State::On
            && !matches!(
                check_binary(Some(DESKTOP_PATH.into()), &running),
                BinaryCheck::Found(_)
            )
        {
            writeln!(
                out,
                "opencode-path: pinned; the default macOS desktop PATH ({DESKTOP_PATH}) would not find this adlc-next"
            )?;
        }
    }
    if !opencode_present && opencode_state == crate::harness_setup::State::On {
        writeln!(
            out,
            "opencode: note: opencode is not on PATH. The plugin works only after OpenCode is installed. Fix: install OpenCode, or ignore this line when you use ADLC through its CLI only."
        )?;
    }
    let project = std::env::current_dir()
        .ok()
        .and_then(|cwd| crate::git::discover(&cwd).ok())
        .map(|repo| repo.top);
    let claude_files: Vec<_> =
        crate::claude_code::settings_files(|name| std::env::var(name).ok(), project.as_deref())
            .into_iter()
            .map(|path| {
                let text = std::fs::read_to_string(&path).ok();
                (path, text)
            })
            .collect();
    // A hook command sees the variables of this shell, and CLAUDE_PROJECT_DIR as the project.
    let var = |name: &str| {
        match name {
            "CLAUDE_PROJECT_DIR" => project.as_ref().map(|top| top.display().to_string()),
            "HOME" => std::env::var("HOME")
                .or_else(|_| std::env::var("USERPROFILE"))
                .ok(),
            _ => std::env::var(name).ok(),
        }
        .filter(|value| !value.is_empty())
    };
    if let Some(line) = crate::claude_code::doctor_line(&claude_files, &var, &|path| path.is_file())
    {
        writeln!(out, "{line}")?;
    }
    let env = |name: &str| std::env::var(name).ok();
    writeln!(out, "{}", harness_in_use(env).line())?;
    let common_dir = std::env::current_dir()
        .ok()
        .and_then(|cwd| crate::git::discover(&cwd).ok())
        .map(|repo| repo.common_dir);
    if let Some(line) = crate::claude_code::session_line(&env, common_dir.as_deref()) {
        writeln!(out, "{line}")?;
    }
    if let Some(line) = crate::claude_code::model_line(&env, common_dir.as_deref()) {
        writeln!(out, "{line}")?;
    }
    if let Ok(target) = crate::claude_install::target(env) {
        let read = |path: &Path| std::fs::read_to_string(path).ok();
        let user = read(&target.config_file);
        let project_file = project
            .as_deref()
            .map(crate::claude_install::project_mcp_file);
        let project_text = project_file.as_deref().and_then(read);
        let project_mcp = project_file
            .as_deref()
            .map(|path| (path, project_text.as_deref()));
        if let Some(line) =
            crate::claude_code::mcp_line(&env, (&target.config_file, user.as_deref()), project_mcp)
        {
            writeln!(out, "{line}")?;
        }
    }
    if let Some(line) = crate::serve_orphans::doctor_line() {
        writeln!(out, "{line}")?;
    }
    // A PATH failure fails doctor, but only after the other checks ran.
    let path_failure = match path_check {
        BinaryCheck::Found(path) => {
            writeln!(out, "binary: {} (doctor PATH)", path.display())?;
            None
        }
        BinaryCheck::Missing => Some(io::Error::other(
            "adlc-next is not on PATH. Install it or add its folder to PATH",
        )),
        BinaryCheck::Different(path) => Some(io::Error::other(format!(
            "PATH selects {}, not {}. Put the running binary's folder first on PATH",
            path.display(),
            running.display()
        ))),
    };
    let repo = std::env::current_dir()
        .ok()
        .and_then(|cwd| crate::git::discover(&cwd).ok());
    let github = github_access(repo.as_ref().map(|repo| repo.top.as_path()));
    let (git_version, tool_probes) = version_probes(repo.as_ref().map(|repo| repo.top.as_path()));
    match crate::curl::check_curl(crate::curl::curl_program()) {
        Ok((major, minor, patch)) => writeln!(out, "curl: {major}.{minor}.{patch}")?,
        Err(message) => writeln!(out, "curl: warning: {message}")?,
    }
    writeln!(out, "{}", git_line(git_version.as_deref()))?;
    let lines = prerequisite_checks(
        |name| std::env::var(name).ok(),
        |_, args| prerequisite_command(args),
        &github,
    );
    let git_config = |name: &str| prerequisite_command(&["config", "--get", name]);
    // The signer refuses a signing program from the clone's own config, so doctor asks it too.
    let clone_programs = repo
        .as_ref()
        .and_then(|repo| adlc_evidence::signing_programs(&repo.top).err());
    let problems = signing_problems(
        git_config("user.signingkey").as_deref(),
        git_config("gpg.format").as_deref(),
        std::env::var_os("HOME").map(PathBuf::from).as_deref(),
        Path::exists,
        clone_programs.as_ref(),
    );
    for line in with_signing_problems(lines, problems) {
        writeln!(out, "{line}")?;
    }
    if let Some(repo) = &repo {
        let config =
            adlc_paths::config::read_regular_to_string(&repo.top.join(".adlc/config.json")).ok();
        let email = prerequisite_command(&["config", "--get", "user.email"]);
        if let Some(line) = signing_email_line(
            config.as_deref(),
            email.as_deref(),
            crate::claude_code::cloud_session(&|name| std::env::var(name).ok()),
        ) {
            writeln!(out, "{line}")?;
        }
    }
    if let Some(line) = cargo_test_wrapper_line(std::env::var_os(
        adlc_packs::command::CARGO_TEST_WRAPPER_ENV,
    )) {
        writeln!(out, "{line}")?;
    }
    if let Some(line) = cargo_target_line(|name| std::env::var_os(name)) {
        writeln!(out, "{line}")?;
    }
    // Completion never fails doctor and never edits a shell startup file.
    let env = |name: &str| std::env::var(name).ok();
    let completion = crate::completion::install(&crate::completion::Home {
        env: &env,
        zsh_fpath: &crate::completion::zsh_fpath,
    });
    writeln!(out, "{}", completion.line())?;
    if let Some(repo) = &repo {
        match crate::run_documents::check(&repo.top) {
            Ok(None) => writeln!(out, "run-documents: ok")?,
            Ok(Some(ignored)) => writeln!(
                out,
                "run-documents: missing: .adlc/changes/ is ignored by {}. Fix: {}",
                ignored.source,
                crate::run_documents::fix_text(&ignored)
            )?,
            Err(error) => writeln!(
                out,
                "run-documents: missing: {} Fix: {}",
                error.message, error.next
            )?,
        }
        for line in crate::formatter_ignore::doctor_lines(&repo.top) {
            writeln!(out, "{line}")?;
        }
        for line in crate::repository_check_proposals::doctor_lines(&repo.top) {
            writeln!(out, "{line}")?;
        }
        for line in setup_hint_lines(&repo.top) {
            writeln!(out, "{line}")?;
        }
        if let Some(probe) = &publication {
            writeln!(out, "{}", publication_line(probe))?;
            if let Some(line) = origin_line(probe) {
                writeln!(out, "{line}")?;
            }
        }
        if let Some(line) = shallow_line(&repo.top) {
            writeln!(out, "{line}")?;
        }
        if let Some(line) = base_line(&repo.top) {
            writeln!(out, "{line}")?;
        }
        let lookup = adlc_ticket::program::Lookup::from_env(&repo.top);
        match pack_tools_with(
            &repo.top,
            Path::is_file,
            |command| lookup.find(command).is_ok(),
            |program| {
                tool_probes
                    .iter()
                    .find(|(name, _)| *name == program)
                    .map_or(Probe::NotRun, |(_, probe)| probe.clone())
            },
        ) {
            Ok(lines) => {
                for line in lines {
                    writeln!(out, "{line}")?;
                }
            }
            Err(error) => writeln!(out, "pack-tools: warning: {error}")?,
        }
        match mutation_coverage_lines(&repo.top, Path::is_file, |pack| {
            adlc_packs::mutation::coverage_tools(&repo.top, pack, version_limit())
        }) {
            Ok(lines) => {
                for line in lines {
                    writeln!(out, "{line}")?;
                }
            }
            Err(error) => writeln!(out, "mutation-coverage: warning: {error}")?,
        }
        if let Some(line) = mutation_scope_line(&repo.top) {
            writeln!(out, "{line}")?;
        }
        for line in non_code_scope_lines(&repo.top) {
            writeln!(out, "{line}")?;
        }
        for line in overlapping_scope_lines(&repo.top) {
            writeln!(out, "{line}")?;
        }
        let node = node_minimum(&repo.top).map(|minimum| {
            let found = match tool_probes.iter().find(|(name, _)| name == "node") {
                Some((_, Probe::Version(version))) => {
                    crate::node_version::Found::Version(version.clone())
                }
                Some((_, Probe::NotRun)) => crate::node_version::Found::NotRun,
                _ if lookup.find("node").is_err() => crate::node_version::Found::Absent,
                _ => crate::node_version::Found::NoAnswer,
            };
            (minimum, found)
        });
        if let Some((minimum, found)) = &node {
            writeln!(out, "{}", crate::node_version::line(*minimum, found))?;
        } else if let Some(crate::node_version::Requirement::Unreadable(raw)) =
            node_requirement(&repo.top)
        {
            writeln!(out, "{}", crate::node_version::unreadable_line(&raw))?;
        }
        for line in external_pack_lines(&repo.top) {
            writeln!(out, "{line}")?;
        }
        match static_check_lines(&repo.top, runs.static_checks) {
            Ok(lines) => {
                for line in lines {
                    writeln!(out, "{line}")?;
                }
            }
            Err(error) => writeln!(out, "static-check: warning: {error}")?,
        }
        if runs.base_tests {
            if let Some((minimum, found)) = &node
                && let Some(line) = base_tests_node_line(*minimum, found, lookup.find("node").ok())
            {
                writeln!(out, "{line}")?;
            }
            crate::base_tests::doctor(repo, &runs.base_test_scope, out)?;
        }
        let claude_code =
            harness_in_use(|name| std::env::var(name).ok()) == HarnessInUse::ClaudeCode;
        match crate::settings::human_gate_table(&repo.top) {
            Ok(Some(table)) => {
                for line in table.lines() {
                    writeln!(out, "{line}")?;
                }
                if table.proxy_answers_allowed {
                    writeln!(out, "{PROXY_ANSWERS_NOTE}")?;
                }
            }
            Ok(None) => {}
            Err(error) => {
                // A key that this core does not know most often comes from a newer adlc-next.
                let error = crate::stale_adlc::explain(error, &repo.top, claude_code);
                writeln!(
                    out,
                    "human-gates: missing: {} Fix: {}",
                    error.message, error.next
                )?
            }
        }
        writeln!(
            out,
            "{}",
            crate::proxy_answer::doctor_line(&repo.top, claude_code)
        )?;
        let cloud_relay = crate::claude_code::cloud_session(&|name| std::env::var(name).ok())
            && crate::claude_code::native_question();
        writeln!(
            out,
            "{}",
            crate::chat_approval::doctor_line(&repo.top, cloud_relay, claude_code)
        )?;
        if let Some(line) = crate::stale_adlc::doctor_line(&repo.top, claude_code) {
            writeln!(out, "{line}")?;
        }
        if let Some(line) = crate::grant::standing_line(&repo.top) {
            writeln!(out, "{line}")?;
        }
        if let Some(line) = crate::remote_decision::doctor_line(&repo.top) {
            writeln!(out, "{line}")?;
        }
        if let Some(line) =
            crate::remote_decision::approval_route_line(&repo.top, &|name| std::env::var(name).ok())
        {
            writeln!(out, "{line}")?;
        }
        for line in crate::run_attention::lines(&repo.top, &repo.common_dir, repo.branch.as_deref())
        {
            writeln!(out, "{line}")?;
        }
        writeln!(
            out,
            "{}",
            crate::worktree::doctor_line(&repo.common_dir, crate::worktree::now_secs())
        )?;
        for line in kept_builds_lines(&adlc_packs::kept_folder::folders()) {
            writeln!(out, "{line}")?;
        }
        writeln!(out, "{}", crate::learn::ci::doctor_line(&repo.top))?;
        for line in crate::ci_tests::doctor_lines(&repo.top) {
            writeln!(out, "{line}")?;
        }
        writeln!(out, "{}", test_owner_after_line(&repo.top))?;
        writeln!(
            out,
            "{}",
            crate::verify_release::doctor_line(&repo.top, &crate::verify_release::GitHubReleases)
        )?;
    } else {
        writeln!(out, "{OUTSIDE_REPOSITORY_LINE}")?;
    }
    if let Some(value) = crate::eval::process_env() {
        writeln!(
            out,
            "{}",
            eval_line(repo.as_ref().map(|repo| repo.top.as_path()), &value)
        )?;
    }
    model_checks(out)?;
    writeln!(
        out,
        "{}",
        signing_key_note(
            git_config("user.signingkey").as_deref(),
            git_config("gpg.format").as_deref(),
            std::env::var_os("HOME").map(PathBuf::from).as_deref(),
            |path| std::fs::read_to_string(path).ok(),
        )
    )?;
    if let Some(failure) = path_failure {
        return Err(failure);
    }
    if current {
        writeln!(out, "OK")?;
    }
    Ok(())
}

/// Doctor's line when it runs outside a repository.
pub const OUTSIDE_REPOSITORY_LINE: &str = "repository: skipped: doctor runs outside a git repository, so it skipped the repository checks (run-documents, publication, pack-tools, static-check and the others). Fix: run adlc-next doctor again from inside the repository that runs will change";

/// The first line of `git --version` and the `--version` probes of the detected packs' tools.
/// The probes run at the same time, so together they take at most [`VERSION_LIMIT`].
fn version_probes(top: Option<&Path>) -> (Option<String>, Vec<(String, Probe)>) {
    // In a repository, doctor asks the trusted git that ADLC runs.
    let git = match top {
        Some(top) => adlc_evidence::git_read_command(top).ok(),
        None => Some(std::process::Command::new("git")),
    };
    let mut programs: Vec<(String, Vec<String>)> = Vec::new();
    if let (Some(top), Ok(packs)) = (top, adlc_packs::manifest::builtin()) {
        let detected = crate::init::detected_pack_ids(top, Path::is_file);
        for pack in packs.iter().filter(|pack| detected.contains(&pack.id)) {
            for check in &pack.version_checks {
                if !programs.iter().any(|(name, _)| *name == check.program) {
                    programs.push((check.program.clone(), check.version_args.clone()));
                }
            }
        }
    }
    // The `node` line needs the version of `node` too, when the tests ask for one.
    if top.and_then(node_minimum).is_some() && !programs.iter().any(|(name, _)| name == "node") {
        programs.push(("node".into(), vec!["--version".into()]));
    }
    std::thread::scope(|scope| {
        let git = scope.spawn(move || {
            git.and_then(|mut git| {
                git.arg("--version");
                first_line_within(git, version_limit())
            })
        });
        let tools: Vec<_> = programs
            .into_iter()
            .filter_map(|(program, args)| {
                let top = top?;
                Some(scope.spawn(move || {
                    let lookup = adlc_ticket::program::Lookup::from_env(top);
                    let probe = version_probe(lookup.find(&program).ok(), Some(top), &args);
                    (program, probe)
                }))
            })
            .collect();
        (
            git.join().ok().flatten(),
            tools
                .into_iter()
                .filter_map(|tool| tool.join().ok())
                .collect(),
        )
    })
}

/// What `engines.node` in the root `package.json` of the repository at `top` asks for. `None`
/// when the file is missing or asks for no Node version.
fn node_requirement(top: &Path) -> Option<crate::node_version::Requirement> {
    let text = adlc_paths::config::read_regular_to_string(&top.join("package.json")).ok()?;
    crate::node_version::requirement(&text)
}

/// The Node major version that the tests of the repository at `top` need, when doctor can read it.
fn node_minimum(top: &Path) -> Option<u64> {
    match node_requirement(top)? {
        crate::node_version::Requirement::Major(major) => Some(major),
        crate::node_version::Requirement::Unreadable(_) => None,
    }
}

/// The base test run's Node warning, with the newer Node installs that doctor finds in the usual
/// install folders. Doctor looks for them only when the `node` on PATH is too old.
fn base_tests_node_line(
    minimum: u64,
    found: &crate::node_version::Found,
    on_path: Option<PathBuf>,
) -> Option<String> {
    use crate::node_version as node;
    // Without a too-old version there is nothing to say, so doctor runs no probe.
    node::base_tests_line(minimum, found, &[])?;
    let home = std::env::var_os(if cfg!(windows) { "USERPROFILE" } else { "HOME" })
        .filter(|home| !home.is_empty())
        .map(PathBuf::from);
    let candidates = node::candidates(&node::install_patterns(home.as_deref()));
    let newer = node::newer_installs(candidates, on_path.as_deref(), minimum, |path| {
        let mut command = std::process::Command::new(path);
        command.arg("--version");
        if let Some(folder) = path.parent() {
            command.current_dir(folder);
        }
        first_line_within(command, node::PROBE_LIMIT)
    });
    node::base_tests_line(minimum, found, &newer)
}

/// Whether `opencode` is an executable file in a PATH folder.
fn opencode_on_path(path: Option<OsString>) -> bool {
    let names: &[&str] = if cfg!(windows) {
        &["opencode.exe", "opencode.cmd"]
    } else {
        &["opencode"]
    };
    path.is_some_and(|path| {
        std::env::split_paths(&path).any(|dir| names.iter().any(|name| executable(&dir.join(name))))
    })
}

/// The eval line. It loads the config with the same checks as an eval process.
fn eval_line(top: Option<&Path>, value: &std::ffi::OsStr) -> String {
    let Some(top) = top else {
        return "eval: missing: ADLC_NEXT_EVAL is set, but doctor runs outside a repository, so it cannot check the eval config. Fix: run adlc-next doctor in the repository of the eval run".into();
    };
    match crate::eval::EvalMode::load(top, Path::new(value)) {
        Ok(mode) => match mode.record().key {
            Some(key) => format!(
                "eval: ok ({}; signing key {}, read by ssh-keygen)",
                Path::new(value).display(),
                key.display()
            ),
            None => format!("eval: ok ({}; no signing key)", Path::new(value).display()),
        },
        Err(error) => format!("eval: missing: {} Fix: {}", error.message, error.next),
    }
}

/// The doctor line for a shallow clone, or `None` for a full clone or when git cannot say.
pub fn shallow_line(top: &Path) -> Option<String> {
    let out = adlc_evidence::git_output(
        adlc_evidence::git_read_command(top)
            .ok()?
            .args(["rev-parse", "--is-shallow-repository"]),
        &[],
    )
    .ok()?;
    (out.status.success() && String::from_utf8_lossy(&out.stdout).trim() == "true").then(|| {
        "git-history: warning: this clone is shallow, so start can fail to find the run base. Fix: git fetch --unshallow origin".into()
    })
}

/// Doctor's line for the active `test.ownerAfterSeconds` value in the working repository
/// config (contract §6, "Build failure: the owner after the time limit").
pub fn test_owner_after_line(top: &Path) -> String {
    let path = top.join(".adlc/config.json");
    let text = match std::fs::read_to_string(&path) {
        Ok(text) => Some(text),
        Err(error) if error.kind() == io::ErrorKind::NotFound => None,
        Err(error) => {
            return format!(
                "owner-after: warning: .adlc/config.json: Cannot read the file: {error}. Fix: make .adlc/config.json readable, then run adlc-next doctor again"
            );
        }
    };
    let Some(text) = text else {
        return format!(
            "owner-after: {} s (default)",
            adlc_packs::steps::STEP_BUDGET.as_secs()
        );
    };
    match adlc_packs::config::owner_after_seconds_from(&text) {
        Ok(value) => {
            let configured = serde_json::from_str::<serde_json::Value>(&text)
                .ok()
                .and_then(|config| config.get("test")?.get("ownerAfterSeconds").map(|_| ()))
                .is_some();
            if configured {
                format!(
                    "owner-after: {} s (test.ownerAfterSeconds)",
                    value.as_secs()
                )
            } else {
                format!(
                    "owner-after: {} s (default from test.budgetSeconds)",
                    value.as_secs()
                )
            }
        }
        Err(error) => format!(
            "owner-after: warning: {} Fix: {}",
            error.message, error.next
        ),
    }
}

/// The doctor line for a clone that has origin but no local ref of origin's default branch,
/// where `start` refuses. `None` otherwise, or when git cannot say.
pub fn base_line(top: &Path) -> Option<String> {
    if !matches!(
        adlc_evidence::default_base(top).ok()?,
        adlc_evidence::DefaultBase::Missing
    ) {
        return None;
    }
    let out = adlc_evidence::git_output(
        adlc_evidence::git_read_command(top).ok()?.arg("remote"),
        &[],
    )
    .ok()?;
    let origin = out.status.success()
        && String::from_utf8_lossy(&out.stdout)
            .lines()
            .any(|remote| remote.trim() == "origin");
    origin.then(|| {
        "run-base: warning: this clone has a remote named origin, but no local ref of origin's default branch, so start refuses. Fix: git fetch origin and git remote set-head origin --auto".into()
    })
}

/// The doctor line for a clone without origin: runs stay local, and the pull request step refuses.
/// `None` for any other probe result.
pub fn origin_line(
    probe: &Result<adlc_evidence::PublicationProbe, adlc_evidence::Error>,
) -> Option<String> {
    matches!(probe, Ok(adlc_evidence::PublicationProbe::NoOrigin)).then(|| {
        "origin: warning: this clone has no remote named origin, so a run cannot publish its evidence and the pull request step refuses. Fix: git remote add origin <url of the GitHub repository>, then git fetch origin and git remote set-head origin --auto".into()
    })
}

/// One line that says whether origin accepts pushes to `refs/adlc/*`.
fn publication_line(
    probe: &Result<adlc_evidence::PublicationProbe, adlc_evidence::Error>,
) -> String {
    use adlc_evidence::PublicationProbe;
    let one_line = |text: &str| text.split_whitespace().collect::<Vec<_>>().join(" ");
    match probe {
        Ok(PublicationProbe::Accepted) => "publication: ok".into(),
        Ok(PublicationProbe::Mirror(_, left)) => format!(
            "publication: ok (branch mirror refs/heads/adlc/*; origin refused refs/adlc/*). Keep adlc/** out of push-triggered workflows, and protect adlc/cert/**, adlc/evidence/** and adlc/reviewed/** with a ruleset that blocks deletion and force push.{}",
            left.as_deref()
                .map(|text| format!(" {}", one_line(text)))
                .unwrap_or_default()
        ),
        Ok(PublicationProbe::NoOrigin) => "publication: ok (no origin; runs stay local)".into(),
        Ok(PublicationProbe::NoCommit) => "publication: ok (no commit to probe yet)".into(),
        Ok(PublicationProbe::SkippedSsh) => "publication: ok (not probed)".into(),
        Ok(PublicationProbe::Left(text)) => format!("publication: ok ({})", one_line(text)),
        Ok(PublicationProbe::Unreachable(why)) => format!(
            "publication: missing: cannot read origin: {} Fix: check origin's URL, network and credentials, then run doctor again.",
            one_line(why)
        ),
        Ok(PublicationProbe::Refused(error)) | Err(error) => format!(
            "publication: missing: {} Fix: {}",
            one_line(&error.message),
            one_line(&error.next)
        ),
    }
}

/// The note for a `models` section that equals an earlier built-in set. A changed section gets
/// no note: ADLC does not guess the owner's intent.
fn earlier_defaults_note(top: &Path) -> Option<String> {
    let text = adlc_paths::config::read_regular_to_string(&top.join(".adlc/config.json")).ok()?;
    let root: serde_json::Value = serde_json::from_str(&text).ok()?;
    adlc_models::is_earlier_default(root.get("models")?).then(|| {
        "models: note: the models section equals an earlier built-in set, so it keeps the model ids of an older release. Fix: remove the models section to follow the built-in defaults of the installed release, or replace it with models.families to choose model families.".into()
    })
}

fn model_checks(out: &mut impl Write) -> io::Result<()> {
    use adlc_models::{
        ModelsConfig, Role, Strength, resolve, resolve_fix_reviewer, resolve_reviewer,
    };
    let mut earlier = None;
    let config = match std::env::current_dir()
        .ok()
        .and_then(|cwd| crate::git::discover(&cwd).ok())
    {
        Some(repo) => match crate::models::load(&repo.top) {
            Ok(config) => {
                earlier = earlier_defaults_note(&repo.top);
                config
            }
            Err(error) => {
                writeln!(out, "models: {} {}", error.message, error.next)?;
                return Ok(());
            }
        },
        None => ModelsConfig::builtin(),
    };
    if let Some(note) = earlier {
        writeln!(out, "{note}")?;
    }
    match config.allowed_families() {
        Some(families) => {
            let names: Vec<&str> = families.iter().map(String::as_str).collect();
            writeln!(out, "models: families: {}", names.join(", "))?;
            if let [family] = names.as_slice()
                && !config.is_virtual_prefix(family)
            {
                writeln!(
                    out,
                    "models: note: {}. Fix: add a second family to models.families to get reviews from another family and model approvals.",
                    crate::model_proposals::one_family_effects(family)
                )?;
            }
        }
        None => writeln!(out, "models: families: any (models.families is not set)")?,
    }
    let builder = resolve(&config, &Role::Builder);
    for prefix in config.unused_virtual_families() {
        writeln!(
            out,
            "models: note: models.virtualFamilies lists {prefix}, but no configured model uses a {prefix}/ model. Fix: remove it, or add a model under it."
        )?;
    }
    let mut roles = vec![
        ("planner".into(), Role::Planner),
        ("builder".into(), Role::Builder),
        ("verifier".into(), Role::Verifier),
        ("fixer".into(), Role::Fixer),
        ("second-opinion".into(), Role::SecondOpinion),
        ("premortem".into(), Role::Premortem),
        ("approver".into(), Role::Approver),
        ("judge".into(), Role::Judge),
        ("tour".into(), Role::Tour),
        ("reviewer".into(), Role::Reviewer(String::new())),
    ];
    roles.extend(
        config
            .reviewer_ids()
            .filter(|id| *id != "fix")
            .map(|id| (format!("reviewer.{id}"), Role::Reviewer(id.into()))),
    );
    for (name, role) in roles {
        let resolution = if matches!(role, Role::Reviewer(_)) {
            resolve_reviewer(&config, &role, &builder)
        } else if role == Role::Approver {
            let planner = resolve(&config, &Role::Planner);
            adlc_models::resolve_approver(&config, &planner).unwrap_or_else(|error| {
                let mut resolution = resolve(&config, &role);
                resolution.note = Some(error);
                resolution
            })
        } else {
            resolve(&config, &role)
        };
        let model = &resolution.model;
        let virtual_family = if config.is_virtual(model.as_str()) {
            "; virtual family: counts as its own family, independence assumed"
        } else {
            ""
        };
        writeln!(
            out,
            "model {name}: {} ({}, effort: {}){virtual_family}{}",
            model.as_str(),
            resolution.strength.map_or("pinned", |s| s.as_str()),
            resolution.effort.as_deref().unwrap_or("default"),
            resolution
                .note
                .map(|n| format!("; {n}"))
                .unwrap_or_default(),
        )?;
    }
    let pinned = config.sets_role("reviewer.fix") || config.sets_role("reviewer");
    for (tier, label, reason) in [
        (Strength::Cheap, "cheap", "light fix with no carried risk"),
        (Strength::Mid, "mid", "full or deep fix, or a carried risk"),
    ] {
        let resolution = resolve_fix_reviewer(&config, tier, &builder);
        let model = &resolution.model;
        let virtual_family = if config.is_virtual(model.as_str()) {
            "; virtual family: counts as its own family, independence assumed"
        } else {
            ""
        };
        let pinned_note = if pinned {
            "; models.roles sets every tier"
        } else {
            ""
        };
        writeln!(
            out,
            "model reviewer.fix {label}: {} ({}, effort: {}){virtual_family}; {reason}{pinned_note}{}",
            model.as_str(),
            resolution.strength.map_or("pinned", |s| s.as_str()),
            resolution.effort.as_deref().unwrap_or("default"),
            resolution
                .note
                .map(|n| format!("; {n}"))
                .unwrap_or_default(),
        )?;
    }
    Ok(())
}

/// Doctor's `proxy-answers` or `chat-approval` line when it cannot read the base (contract
/// §7.1, "Check the setup"): `reference` is `None` when no default branch ref is found, and
/// the ref when it is found but cannot be read. The line says that the base was not read and
/// that the setting counts as off. It never says that the setting is allowed.
pub(crate) fn unread_base_line(label: &str, reference: Option<&str>) -> String {
    match reference {
        None => {
            format!("{label}: cannot read the base (no default branch ref), so it counts as off")
        }
        Some(reference) => format!("{label}: cannot read {reference}, so it counts as off"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn shallow_line_reports_only_a_shallow_clone() {
        let scratch = crate::testutil::temp_dir("doctor-shallow");
        let top: &Path = &scratch;
        let git = |args: &[&str]| crate::testutil::git(top, args).unwrap();
        git(&["init", "-q"]);
        assert_eq!(shallow_line(top), None);
        std::fs::write(top.join(".git/shallow"), "0".repeat(40) + "\n").unwrap();
        let line = shallow_line(top).unwrap();
        assert!(line.contains("this clone is shallow"), "{line}");
        assert!(line.contains("git fetch --unshallow origin"), "{line}");
    }

    #[test]
    fn base_line_reports_origin_without_a_default_branch_ref() {
        let repo = crate::testutil::temp_repo("doctor-base-line");
        let top: &Path = &repo;
        let git = |args: &[&str]| crate::testutil::git(top, args).unwrap();
        git(&["commit", "-q", "--allow-empty", "-m", "Base"]);
        // Without origin, start keeps HEAD as the run base.
        assert_eq!(base_line(top), None);
        git(&["remote", "add", "origin", "https://example.invalid/r.git"]);
        let line = base_line(top).unwrap();
        assert!(line.contains("start refuses"), "{line}");
        assert!(
            line.contains("git fetch origin and git remote set-head origin --auto"),
            "{line}"
        );
        let head = git(&["rev-parse", "HEAD"]);
        git(&["update-ref", "refs/remotes/origin/main", head.trim()]);
        assert_eq!(base_line(top), None);
    }

    #[test]
    fn cargo_test_wrapper_line_reports_only_a_set_wrapper() {
        assert_eq!(cargo_test_wrapper_line(None), None);
        assert_eq!(cargo_test_wrapper_line(Some("".into())), None);

        let root = crate::testutil::temp_dir("doctor-cargo-wrapper");
        let wrapper = root.join(if cfg!(windows) { "wrap.cmd" } else { "wrap" });
        crate::testutil::write_executable(&wrapper, "#!/bin/sh\nexec \"$@\"\n", 0o700);
        assert_eq!(
            cargo_test_wrapper_line(Some(wrapper.clone().into_os_string())),
            Some(format!(
                "cargo-test-wrapper: {} (doctor environment)",
                wrapper.display()
            ))
        );

        let relative = cargo_test_wrapper_line(Some("tools/wrap".into())).unwrap();
        assert!(
            relative.starts_with(
                "cargo-test-wrapper: warning: ADLC_NEXT_CARGO_TEST_WRAPPER must be an absolute UTF-8 path."
            ),
            "{relative}"
        );
        let missing = root.join("missing");
        let line = cargo_test_wrapper_line(Some(missing.clone().into_os_string())).unwrap();
        assert!(
            line.starts_with(&format!(
                "cargo-test-wrapper: warning: {} is not an executable file.",
                missing.display()
            )),
            "{line}"
        );
        assert!(line.ends_with("Then restart OpenCode"), "{line}");
        #[cfg(unix)]
        {
            let plain = root.join("plain");
            std::fs::write(&plain, "x").unwrap();
            let line = cargo_test_wrapper_line(Some(plain.into_os_string())).unwrap();
            assert!(line.contains("is not an executable file"), "{line}");
        }
    }

    #[test]
    fn kept_builds_lines_name_sizes_and_gone_checkouts() {
        let folder = |top: &str, switched, base, gone| adlc_packs::kept_folder::KeptInfo {
            top: PathBuf::from(top),
            switched,
            base,
            gone,
        };
        assert_eq!(kept_builds_lines(&[]), ["kept-builds: none"]);
        let rows = [
            (
                folder("/work/repo", 0, 0, false),
                "kept-builds: /work/repo: switched 0 B, base 0 B",
            ),
            (
                folder("/work/repo", 2048, 512, false),
                "kept-builds: /work/repo: switched 2.0 KiB, base 512 B",
            ),
            (
                folder("/work/gone", 1536, 1048576, true),
                "kept-builds: /work/gone: switched 1.5 KiB, base 1.0 MiB; checkout gone, removed at next mutation call",
            ),
        ];
        for (info, expected) in rows {
            assert_eq!(kept_builds_lines(std::slice::from_ref(&info)), [expected]);
        }
        let scratch = crate::testutil::temp_dir("doctor-owner-after");
        let top: &Path = &scratch;
        assert_eq!(test_owner_after_line(top), "owner-after: 1500 s (default)");
        let rows = [
            (
                r#"{"test":{"command":"cargo test","budgetSeconds":600}}"#,
                "owner-after: 600 s (default from test.budgetSeconds)",
            ),
            (
                r#"{"test":{"command":"cargo test","ownerAfterSeconds":0}}"#,
                "owner-after: 0 s (test.ownerAfterSeconds)",
            ),
            (
                r#"{"test":{"command":"cargo test","ownerAfterSeconds":7200}}"#,
                "owner-after: 7200 s (test.ownerAfterSeconds)",
            ),
        ];
        std::fs::create_dir_all(top.join(".adlc")).unwrap();
        for (text, expected) in rows {
            std::fs::write(top.join(".adlc/config.json"), text).unwrap();
            assert_eq!(test_owner_after_line(top), expected, "{text}");
        }
        std::fs::write(
            top.join(".adlc/config.json"),
            r#"{"test":{"command":"cargo test","ownerAfterSeconds":7201}}"#,
        )
        .unwrap();
        let line = test_owner_after_line(top);
        assert!(line.contains("warning"), "{line}");
        assert!(line.contains("test.ownerAfterSeconds"), "{line}");
        assert!(line.contains("from 0 to 7200"), "{line}");
    }

    #[test]
    fn cargo_target_line_warns_only_for_a_shared_target_folder() {
        let env = |pairs: &'static [(&'static str, &'static str)]| {
            move |name: &str| {
                pairs
                    .iter()
                    .find(|(key, _)| *key == name)
                    .map(|(_, value)| OsString::from(value))
            }
        };
        assert_eq!(cargo_target_line(env(&[])), None);
        assert_eq!(cargo_target_line(env(&[("CARGO_TARGET_DIR", "")])), None);
        let line = cargo_target_line(env(&[("CARGO_TARGET_DIR", "/shared/target")])).unwrap();
        assert!(
            line.starts_with("cargo-target: warning: CARGO_TARGET_DIR is /shared/target,"),
            "{line}"
        );
        assert!(
            line.ends_with("Fix: unset CARGO_TARGET_DIR, then restart OpenCode"),
            "{line}"
        );
        let line = cargo_target_line(env(&[("CARGO_BUILD_TARGET_DIR", "/t")])).unwrap();
        assert!(line.contains("CARGO_BUILD_TARGET_DIR is /t,"), "{line}");
    }

    #[test]
    fn opencode_reads_dir_matches_config_environment_precedence() {
        let root = crate::testutil::temp_dir("opencode-reads");
        let home = root.join("home");
        let profile = root.join("profile");
        let xdg = root.join("xdg");
        let override_dir = root.join("override");
        let resolve = |override_value: Option<&Path>, xdg_value: Option<&Path>| {
            opencode_reads_dir(|key| match key {
                "OPENCODE_CONFIG_DIR" => override_value.map(|p| p.as_os_str().to_owned()),
                "XDG_CONFIG_HOME" => xdg_value.map(|p| p.as_os_str().to_owned()),
                "HOME" => Some(home.clone().into_os_string()),
                "USERPROFILE" => Some(profile.clone().into_os_string()),
                _ => None,
            })
        };
        assert_eq!(resolve(Some(&override_dir), Some(&xdg)), Some(override_dir));
        assert_eq!(
            resolve(Some(Path::new("")), Some(&xdg)),
            Some(xdg.join("opencode"))
        );
        assert_eq!(
            resolve(None, Some(Path::new("relative-config"))),
            Some(PathBuf::from("relative-config/opencode"))
        );
        let expected_home = if cfg!(windows) { &profile } else { &home };
        assert_eq!(
            resolve(None, Some(Path::new(""))),
            Some(expected_home.join(".config/opencode"))
        );
        assert_eq!(
            resolve(None, None),
            Some(expected_home.join(".config/opencode"))
        );
        assert_eq!(opencode_reads_dir(|_| None), None);
        assert_eq!(opencode_reads_dir(|_| Some(OsString::new())), None);
        assert_eq!(
            opencode_reads_dir(|key| (key == "HOME").then(|| home.clone().into_os_string())),
            Some(home.join(".config/opencode"))
        );
    }

    #[cfg(windows)]
    #[test]
    fn config_folder_uses_userprofile_without_home() {
        let home = crate::testutil::temp_dir("doctor-userprofile");
        for empty_home in [false, true] {
            assert_eq!(
                opencode_config_dir(|key| match key {
                    "HOME" if empty_home => Some(OsString::new()),
                    "USERPROFILE" => Some(home.to_path_buf().into_os_string()),
                    _ => None,
                }),
                Some(home.join(".config/opencode"))
            );
        }
    }
    #[test]
    fn skill_install_rejects_relative_and_parent_components_before_writing() {
        let root = crate::testutil::temp_dir("doctor-invalid-skill");
        for path in [
            PathBuf::from("relative-config/skills/adlc-next-report-issue/SKILL.md"),
            root.join("nested/../skills/adlc-next-report-issue/SKILL.md"),
        ] {
            let error = install_report_skill(&path).expect_err("unsafe skill path must be refused");
            assert_eq!(error.kind(), io::ErrorKind::InvalidInput);
        }
        assert!(!root.join("nested").exists());
        assert!(!root.join("skills").exists());
        assert!(!Path::new("relative-config").exists());
    }

    #[test]
    fn install_does_not_overwrite_an_existing_temp_file() {
        let root = crate::testutil::temp_dir("doctor-exclusive-temp");
        let dir = plugin_path(&root);
        std::fs::create_dir_all(&dir).unwrap();
        let tmp = dir.join(format!(".index.ts.{}.tmp", std::process::id()));
        std::fs::write(&tmp, "leave this file alone").unwrap();
        install_plugin(&root).unwrap();
        assert_eq!(
            std::fs::read_to_string(tmp).unwrap(),
            "leave this file alone"
        );
    }
    #[test]
    fn install_refuses_the_exact_planted_temp_name_without_truncating_it() {
        let root = crate::testutil::temp_dir("doctor-planted-temp");
        let dir = plugin_path(&root);
        std::fs::create_dir_all(&dir).unwrap();
        let target = dir.join("index.ts");
        let temp_name = |target: &Path| target.with_extension("collision.tmp");
        let tmp = temp_name(&target);
        std::fs::write(&tmp, "leave this file alone").unwrap();
        std::fs::write(&target, "old plugin").unwrap();
        let result = install_plugin_with_temp_names(&root, temp_name);
        assert_eq!(
            std::fs::read_to_string(&tmp).unwrap(),
            "leave this file alone"
        );
        assert_eq!(std::fs::read_to_string(&target).unwrap(), "old plugin");
        assert_eq!(result.unwrap_err().kind(), io::ErrorKind::AlreadyExists);
        assert!(!dir.join("package.json").exists());

        // Interrupt an upgrade at each plugin file, then retry it.
        for blocked in ["lifecycle.mjs", "undo.mjs", "index.ts"] {
            let root = crate::testutil::temp_dir("doctor-interrupted-upgrade");
            let dir = plugin_path(&root);
            std::fs::create_dir_all(&dir).unwrap();
            let old_index = format!("{OPENCODE_PLUGIN}\n// earlier loader\n");
            let old_undo = format!("{OPENCODE_UNDO}\n// earlier logic\n");
            std::fs::write(dir.join("index.ts"), &old_index).unwrap();
            std::fs::write(dir.join("undo.mjs"), &old_undo).unwrap();
            let collision = temp_name(&dir.join(blocked));
            std::fs::write(&collision, "blocked").unwrap();
            assert!(install_plugin_with_temp_names(&root, temp_name).is_err());
            assert_eq!(
                std::fs::read_to_string(dir.join("index.ts")).unwrap(),
                old_index
            );
            assert_eq!(
                std::fs::read_to_string(dir.join("undo.mjs")).unwrap(),
                if blocked == "index.ts" {
                    OPENCODE_UNDO
                } else {
                    &old_undo
                }
            );
            assert_eq!(
                dir.join("lifecycle.mjs").is_file(),
                blocked != "lifecycle.mjs"
            );
            std::fs::remove_file(collision).unwrap();
            install_plugin_with_temp_names(&root, temp_name).unwrap();
            assert_eq!(
                std::fs::read_to_string(dir.join("index.ts")).unwrap(),
                OPENCODE_PLUGIN
            );
            assert_eq!(
                std::fs::read_to_string(dir.join("lifecycle.mjs")).unwrap(),
                OPENCODE_LIFECYCLE
            );
        }
    }
    #[test]
    fn plugin_state_says_when_the_replaced_loader_cannot_reload() {
        let reloading = format!("{OPENCODE_PLUGIN}\n// earlier loader\n");
        let cases: [(&str, Option<&str>, PluginState); 4] = [
            ("first install", None, PluginState::Installed),
            (
                "static plugin",
                Some("import { plugin } from \"./undo.mjs\";\n"),
                PluginState::UpdatedRestart,
            ),
            ("earlier loader", Some(&reloading), PluginState::Updated),
            (
                "current loader",
                Some(OPENCODE_PLUGIN),
                PluginState::Updated,
            ),
        ];
        for (case, index, expected) in cases {
            let root = crate::testutil::temp_dir("doctor-plugin-state");
            let dir = plugin_path(&root);
            if let Some(index) = index {
                std::fs::create_dir_all(&dir).unwrap();
                std::fs::write(dir.join("index.ts"), index).unwrap();
                std::fs::write(dir.join("undo.mjs"), "// earlier logic\n").unwrap();
            }
            let state = install_plugin_files(&root, "\"/bin/adlc-next\"", temp_name).unwrap();
            assert_eq!(state, expected, "{case}");
        }
    }
    #[test]
    fn install_removes_temp_files_after_a_failed_rename() {
        let root = crate::testutil::temp_dir("doctor-temp-cleanup");
        let dir = plugin_path(&root);
        std::fs::create_dir_all(dir.join("index.ts")).unwrap();
        assert!(install_plugin(&root).is_err());
        let names: Vec<_> = std::fs::read_dir(dir)
            .unwrap()
            .map(|e| e.unwrap().file_name())
            .collect();
        assert_eq!(names, vec![OsString::from("index.ts")]);
    }
}
