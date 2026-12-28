//! Find the repository's own format and lint checks for `init` (contract §11.1, "Repository
//! check proposals"). The sources are the `run:` steps of pull-request jobs, the `package.json`
//! scripts and the targets of `Makefile`, `justfile` and `Rakefile`.
//!
//! The kind of a check comes from the names that the repository uses, never from the name of
//! a tool. `init` tests each proposed format check by running it. A CI step that the rules
//! cannot sort gives one instruction for the agent, whose answer ADLC checks the same way.
use crate::ci_tests::PullRequestStep;
use adlc_packs::config::RepositoryCheckKind as Kind;
use serde_json::{Value, json};
use std::path::Path;

/// The name parts that give a kind.
const FORMAT_NAMES: &[&str] = &["format", "fmt"];
const LINT_NAMES: &[&str] = &["lint"];
/// The other name parts that a check target can have, such as `format:check`.
const CHECK_PARTS: &[&str] = &["check", "ci", "all", "verify"];
/// The words of a CI step name that give a kind.
const FORMAT_WORDS: &[&str] = &["format", "formatting", "formatter", "fmt"];
const LINT_WORDS: &[&str] = &["lint", "linting", "linter", "lints"];
/// The most file types that the format check test tries for a check without `paths`.
const SAMPLE_TYPES: usize = 3;

/// The kind that a script or target name gives: one part `format`, `fmt` or `lint`, and
/// otherwise only parts such as `check` or `ci`, split at `:`, `-`, `_` or `.`. A name with a
/// part such as `fix` or `write`, which can rewrite files, gives none.
pub fn kind_of_name(name: &str) -> Option<Kind> {
    let mut kind = None;
    for part in name
        .to_ascii_lowercase()
        .split([':', '-', '_', '.'])
        .filter(|part| !part.is_empty())
    {
        let found = if FORMAT_NAMES.contains(&part) {
            Kind::Format
        } else if LINT_NAMES.contains(&part) {
            Kind::Lint
        } else if CHECK_PARTS.contains(&part) {
            continue;
        } else {
            return None;
        };
        if kind.replace(found).is_some() {
            return None;
        }
    }
    kind
}

/// The kind of a CI step: by a word of its script that is a check name, or else by the words
/// of its `name:`. A step whose name gives both kinds gives none.
fn step_kind(step: &PullRequestStep) -> Option<Kind> {
    if let Some(kind) = words(&step.script).iter().find_map(|word| {
        let word = word.trim_matches(|c: char| matches!(c, '"' | '\'' | '`'));
        (!word.starts_with('-'))
            .then(|| kind_of_name(word))
            .flatten()
    }) {
        return Some(kind);
    }
    let name = step.name.as_deref()?.to_ascii_lowercase();
    let name_words: Vec<&str> = name
        .split(|c: char| !c.is_ascii_alphanumeric())
        .filter(|word| !word.is_empty())
        .collect();
    let format = name_words.iter().any(|word| FORMAT_WORDS.contains(word));
    let lint = name_words.iter().any(|word| LINT_WORDS.contains(word));
    match (format, lint) {
        (true, false) => Some(Kind::Format),
        (false, true) => Some(Kind::Lint),
        _ => None,
    }
}

fn words(script: &str) -> Vec<String> {
    script
        .split(|c: char| c.is_whitespace() || ";|&()".contains(c))
        .filter(|word| !word.is_empty())
        .map(str::to_owned)
        .collect()
}

/// The leading words of a command, before its first option or placeholder.
fn head(command: &str) -> Vec<String> {
    words(command)
        .into_iter()
        .take_while(|word| !word.starts_with('-') && !word.starts_with('{'))
        .collect()
}

/// Words without `run`, so that `npm run lint` and `npm lint` compare equal.
fn normal(command: &str) -> Vec<String> {
    words(command)
        .into_iter()
        .filter(|word| word != "run")
        .collect()
}

/// Whether `command` holds the leading words of `check`.
fn covers(check: &str, command: &str) -> bool {
    let head: Vec<String> = head(check)
        .into_iter()
        .filter(|word| word != "run")
        .collect();
    let words = normal(command);
    !head.is_empty() && words.windows(head.len()).any(|window| window == head)
}

/// A check that `init` can propose.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Candidate {
    pub kind: Option<Kind>,
    pub command: String,
    /// Where `init` found it, for the proposal line.
    pub source: String,
    /// The name that the source gives.
    pub name: String,
}

/// What the rules find.
#[derive(Debug, Default)]
pub struct Found {
    pub candidates: Vec<Candidate>,
    /// The CI steps that the rules cannot sort, one per script.
    pub unsorted: Vec<PullRequestStep>,
}

/// The commands that the checks of the repository already run: the static checks of the
/// packs in use and the repository checks of the working tree's config.
fn covered_commands(top: &Path, config: &Value) -> Vec<String> {
    let mut commands: Vec<String> = adlc_packs::steps::packs_in_use(top)
        .iter()
        .flat_map(|pack| pack.static_checks.iter())
        .map(|check| check.command.clone())
        .collect();
    if let Some(overrides) = config.get("staticChecks").and_then(Value::as_object) {
        commands.extend(
            overrides
                .values()
                .filter_map(Value::as_str)
                .map(str::to_owned),
        );
    }
    if let Some(checks) = config.get("repositoryChecks").and_then(Value::as_array) {
        commands.extend(
            checks
                .iter()
                .filter_map(|check| check.get("command").and_then(Value::as_str))
                .map(str::to_owned),
        );
    }
    commands
}

/// Whether the runner accepts `command` as the command of a repository check.
fn runnable(command: &str) -> bool {
    let text = json!({"repositoryChecks": [{"name": "probe", "command": command}]}).to_string();
    adlc_packs::config::check_test_settings(&text).is_ok()
}

/// A CI step that only installs or echoes, which no check runs.
fn setup_step(script: &str) -> bool {
    let words = words(script);
    words.iter().any(|word| word == "install")
        || words.get(1).is_some_and(|word| word == "ci")
        || words.first().is_some_and(|word| word == "echo")
}

/// Finds the candidates and the CI steps that the rules cannot sort. `test` is the test
/// command of the repository, when it has one.
pub fn find(top: &Path, config: &Value, test: Option<&str>) -> Found {
    let covered = covered_commands(top, config);
    let is_covered = |command: &str| covered.iter().any(|check| covers(check, command));
    let mut found = Found::default();
    let add = |found: &mut Found, candidate: Candidate| {
        if is_covered(&candidate.command)
            || found
                .candidates
                .iter()
                .any(|other| normal(&other.command) == normal(&candidate.command))
        {
            return;
        }
        found.candidates.push(candidate);
    };
    for step in crate::ci_tests::pull_request_steps(top, test) {
        let script = step.script.trim();
        if step.runs_tests || is_covered(script) {
            continue;
        }
        let kind = step_kind(&step);
        if kind.is_some() && !script.contains('\n') && runnable(script) {
            let name = kind.map_or("check", Kind::as_str).to_owned();
            add(
                &mut found,
                Candidate {
                    kind,
                    command: script.to_owned(),
                    source: format!("{} job {} step {}", step.file, step.job, step.step),
                    name,
                },
            );
        } else if !setup_step(script)
            && !found
                .unsorted
                .iter()
                .any(|other| other.script == step.script)
        {
            found.unsorted.push(step);
        }
    }
    let manager = adlc_packs::static_commands::package_manager(top);
    let scripts = package_scripts(top);
    for (name, kind) in &scripts {
        add(
            &mut found,
            Candidate {
                kind: Some(*kind),
                command: format!("{manager} run {name}"),
                source: format!("package.json script {name}"),
                name: name.clone(),
            },
        );
    }
    for (file, program, targets) in [
        ("Makefile", "make", make_targets(top)),
        ("justfile", "just", just_recipes(top)),
        ("Rakefile", "rake", rake_tasks(top)),
    ] {
        for (name, kind) in prefer_check_names(targets) {
            add(
                &mut found,
                Candidate {
                    kind: Some(kind),
                    command: format!("{program} {name}"),
                    source: format!("{file} target {name}"),
                    name,
                },
            );
        }
    }
    found
}

/// Drops a name without a check part, such as `format`, when the same kind has a name with
/// one, such as `format:check`: the plain name often rewrites files.
fn prefer_check_names(names: Vec<String>) -> Vec<(String, Kind)> {
    let sorted: Vec<(String, Kind)> = names
        .into_iter()
        .filter_map(|name| kind_of_name(&name).map(|kind| (name, kind)))
        .collect();
    let has_check = |name: &str| {
        name.to_ascii_lowercase()
            .split([':', '-', '_', '.'])
            .any(|part| CHECK_PARTS.contains(&part))
    };
    sorted
        .iter()
        .filter(|(name, kind)| {
            has_check(name)
                || !sorted
                    .iter()
                    .any(|(other, other_kind)| other_kind == kind && has_check(other))
        })
        .cloned()
        .collect()
}

/// The root `package.json` scripts with a check name, without a script that names `--write`
/// or `--fix`.
fn package_scripts(top: &Path) -> Vec<(String, Kind)> {
    let Some(package) = std::fs::read_to_string(top.join("package.json"))
        .ok()
        .and_then(|text| serde_json::from_str::<Value>(&text).ok())
    else {
        return Vec::new();
    };
    let Some(scripts) = package.get("scripts").and_then(Value::as_object) else {
        return Vec::new();
    };
    let names = scripts
        .iter()
        .filter(|(_, text)| {
            text.as_str().is_some_and(|text| {
                !words(text)
                    .iter()
                    .any(|word| word == "--write" || word == "--fix")
            })
        })
        .map(|(name, _)| name.clone())
        .collect();
    prefer_check_names(names)
}

/// The targets of the root `Makefile`.
fn make_targets(top: &Path) -> Vec<String> {
    let Ok(text) = std::fs::read_to_string(top.join("Makefile")) else {
        return Vec::new();
    };
    let mut targets = Vec::new();
    for line in text.lines() {
        if line.starts_with(['\t', ' ', '#', '.']) {
            continue;
        }
        let Some((names, rest)) = line.split_once(':') else {
            continue;
        };
        if rest.starts_with('=') || names.contains(['=', '$', '%']) {
            continue;
        }
        targets.extend(names.split_whitespace().map(str::to_owned));
    }
    targets
}

/// The recipes of the root `justfile`.
fn just_recipes(top: &Path) -> Vec<String> {
    let Ok(text) = std::fs::read_to_string(top.join("justfile")) else {
        return Vec::new();
    };
    let mut recipes = Vec::new();
    for line in text.lines() {
        if line.starts_with(['\t', ' ', '#', '[']) {
            continue;
        }
        let Some((header, rest)) = line.split_once(':') else {
            continue;
        };
        if rest.starts_with('=') || header.contains(['=', '$']) {
            continue;
        }
        if let Some(name) = header.split_whitespace().next() {
            let name = name.trim_start_matches('@');
            if !name.is_empty() && !["set", "alias", "export", "import", "mod"].contains(&name) {
                recipes.push(name.to_owned());
            }
        }
    }
    recipes
}

/// The tasks of the root `Rakefile`: `task :name`, `task "name"` or `task name: [...]`.
fn rake_tasks(top: &Path) -> Vec<String> {
    let Ok(text) = std::fs::read_to_string(top.join("Rakefile")) else {
        return Vec::new();
    };
    let ident = |text: &str| -> String {
        text.chars()
            .take_while(|c| c.is_ascii_alphanumeric() || *c == '_')
            .collect()
    };
    let mut tasks = Vec::new();
    for line in text.lines() {
        let Some(rest) = line.trim_start().strip_prefix("task") else {
            continue;
        };
        let rest = rest.trim_start_matches(['(', ' ']);
        let name = if let Some(symbol) = rest.strip_prefix(':') {
            ident(symbol)
        } else if let Some(quoted) = rest.strip_prefix(['"', '\'']) {
            quoted
                .split(['"', '\''])
                .next()
                .unwrap_or_default()
                .to_owned()
        } else {
            let name = ident(rest);
            if !rest[name.len()..].starts_with(':') {
                continue;
            }
            name
        };
        if !name.is_empty() {
            tasks.push(name);
        }
    }
    tasks
}

/// The tracked files that the format check test copies: for each of the most common file
/// types among the files that `paths` match, the first such file.
fn samples(top: &Path, paths: Option<&[String]>, tracked: &[String]) -> Vec<String> {
    let mut by_type: Vec<(String, usize, String)> = Vec::new();
    for path in tracked {
        if path.split('/').any(|part| part.starts_with('.'))
            || adlc_signals::ignored(path)
            || !paths.is_none_or(|globs| adlc_paths::glob::any_match(globs, path))
        {
            continue;
        }
        let name = path.rsplit('/').next().unwrap_or(path);
        let Some((_, extension)) = name.rsplit_once('.') else {
            continue;
        };
        match by_type.iter_mut().find(|(other, ..)| other == extension) {
            Some((_, count, _)) => *count += 1,
            None => {
                if std::fs::symlink_metadata(top.join(path)).is_ok_and(|meta| meta.is_file()) {
                    by_type.push((extension.to_owned(), 1, path.clone()));
                }
            }
        }
    }
    by_type.sort_by_key(|(_, count, _)| std::cmp::Reverse(*count));
    by_type
        .into_iter()
        .take(SAMPLE_TYPES)
        .map(|(_, _, path)| path)
        .collect()
}

/// Whether `command` has an unquoted standalone `{files}` word.
fn uses_files(command: &str) -> bool {
    adlc_ticket::program::words(command).is_ok_and(|words| {
        words
            .iter()
            .any(|word| word.unquoted && word.text == "{files}")
    })
}

/// The command with each unquoted standalone `{files}` word removed, so it runs on the whole
/// tree as the repository's own script does.
fn without_files(command: &str) -> String {
    let mut words: Vec<String> = Vec::new();
    let mut current = String::new();
    let mut quote = None;
    for character in command.chars() {
        if let Some(delimiter) = quote {
            current.push(character);
            if character == delimiter {
                quote = None;
            }
            continue;
        }
        match character {
            '\'' | '"' => {
                quote = Some(character);
                current.push(character);
            }
            c if c.is_whitespace() => {
                if !current.is_empty() {
                    if current != "{files}" {
                        words.push(std::mem::take(&mut current));
                    } else {
                        current.clear();
                    }
                }
            }
            c => current.push(c),
        }
    }
    if !current.is_empty() && current != "{files}" {
        words.push(current);
    }
    words.join(" ")
}

/// The extension of `path`'s file name, or `None` when the name has no dot.
fn extension(path: &str) -> Option<&str> {
    let name = path.rsplit('/').next().unwrap_or(path);
    name.rsplit_once('.').map(|(_, extension)| extension)
}

/// The tracked files that the repository's ignore files match, though git still tracks them.
fn git_ignored_files(top: &Path) -> std::collections::HashSet<String> {
    std::process::Command::new("git")
        .args(["ls-files", "-ci", "--exclude-standard", "-z"])
        .current_dir(top)
        .output()
        .ok()
        .filter(|output| output.status.success())
        .map(|output| {
            output
                .stdout
                .split(|byte| *byte == 0)
                .filter(|path| !path.is_empty())
                .filter_map(|path| std::str::from_utf8(path).ok().map(str::to_owned))
                .collect()
        })
        .unwrap_or_default()
}

/// One tracked file for the `{files}` ignored sample. It is a file the tool often ignores
/// (one matched by a git ignore file, in a hidden folder or run data), or a file type that
/// the main format samples do not cover.
fn ignored_sample(
    top: &Path,
    paths: Option<&[String]>,
    tracked: &[String],
    main: &[String],
) -> Option<String> {
    let main_extensions: std::collections::HashSet<Option<&str>> =
        main.iter().map(|path| extension(path)).collect();
    let matches = |path: &str| paths.is_none_or(|globs| adlc_paths::glob::any_match(globs, path));
    let usable = |path: &str| {
        !main.iter().any(|sample| sample == path)
            && matches(path)
            && std::fs::symlink_metadata(top.join(path)).is_ok_and(|meta| meta.is_file())
    };
    let ignored_by_git = git_ignored_files(top);
    if let Some(path) = tracked
        .iter()
        .find(|path| usable(path) && ignored_by_git.contains(path.as_str()))
    {
        return Some(path.clone());
    }
    if let Some(path) = tracked.iter().find(|path| {
        usable(path)
            && (path.split('/').any(|part| part.starts_with('.')) || adlc_signals::ignored(path))
    }) {
        return Some(path.clone());
    }
    tracked
        .iter()
        .find(|path| usable(path) && !main_extensions.contains(&extension(path)))
        .cloned()
}

/// What the ignored sample test showed.
enum SampleVerdict {
    Passed,
    Failed { sample: String },
    Skipped,
}

/// Runs `command` with `{files}` set to one extra sample: a tracked file the tool may ignore
/// or a file type that its paths would not match. A check without `{files}` is not run.
fn test_ignored_sample(
    top: &Path,
    command: &str,
    paths: Option<&[String]>,
    tracked: &[String],
) -> SampleVerdict {
    if !uses_files(command) {
        return SampleVerdict::Passed;
    }
    let main = samples(top, paths, tracked);
    let Some(sample) = ignored_sample(top, paths, tracked, &main) else {
        return SampleVerdict::Skipped;
    };
    let Ok(bytes) = std::fs::read(top.join(&sample)) else {
        return SampleVerdict::Skipped;
    };
    let (folder, name) = match sample.rsplit_once('/') {
        Some((folder, name)) => (format!("{folder}/"), name),
        None => (String::new(), sample.as_str()),
    };
    let relative = format!("{folder}{}", crate::format_probe::unique_name(name));
    let Ok(_probe) = crate::format_probe::ProbeFile::create(top, &relative, &bytes) else {
        return SampleVerdict::Skipped;
    };
    match crate::format_probe::run(top, command, &relative) {
        crate::format_probe::Ran::Passed => SampleVerdict::Passed,
        crate::format_probe::Ran::NotRun(_) => SampleVerdict::Skipped,
        crate::format_probe::Ran::NamedFile | crate::format_probe::Ran::FailedElsewhere => {
            SampleVerdict::Failed { sample }
        }
    }
}

/// The result of the format check test over the samples: `Ok` when one sample shows a format
/// check, or else why the check gets no `kind`.
pub fn test_format(
    top: &Path,
    command: &str,
    paths: Option<&[String]>,
    tracked: &[String],
) -> Result<(), String> {
    let samples = samples(top, paths, tracked);
    if samples.is_empty() {
        return Err("no tracked file to test it on".into());
    }
    let mut why = Vec::new();
    for source in samples {
        match crate::format_probe::test_format_check(top, command, &source) {
            crate::format_probe::Verdict::Formats => return Ok(()),
            crate::format_probe::Verdict::NotFormat(reason) => why.push(reason),
            crate::format_probe::Verdict::Skipped(reason) => {
                why.push(format!("the format check test was skipped: {reason}"));
            }
        }
    }
    Err(why.join("; "))
}

/// One proposed `repositoryChecks` entry and its line.
#[derive(Debug, Clone)]
pub struct Proposal {
    pub entry: Value,
    pub line: String,
}

/// The `init` lines and proposals for repository checks.
#[derive(Debug, Default)]
pub struct Proposals {
    pub entries: Vec<Proposal>,
    /// Agent instructions, refusals and notes.
    pub lines: Vec<String>,
}

/// A name that no check of the config and no earlier proposal has.
fn unique_name(base: &str, taken: &[String]) -> String {
    let mut base: String = base
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || c == '-' || c == '_' {
                c
            } else {
                '-'
            }
        })
        .take(60)
        .collect();
    if base.is_empty() {
        base = "check".into();
    }
    if !taken.contains(&base) {
        return base;
    }
    (2..)
        .map(|n| format!("{base}-{n}"))
        .find(|name| !taken.contains(name))
        .expect("a free name")
}

fn taken_names(config: &Value) -> Vec<String> {
    config
        .get("repositoryChecks")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(|check| check.get("name").and_then(Value::as_str))
        .map(str::to_owned)
        .collect()
}

fn proposal_line(entry: &Value, from: &str, note: Option<&str>) -> String {
    let note = note.map(|note| format!("; {note}")).unwrap_or_default();
    format!(
        "proposal: repositoryChecks += {entry} (from {from}{note}; review and apply; not written)"
    )
}

/// The instruction for the agent about one CI step that the rules cannot sort.
pub fn agent_line(step: &PullRequestStep) -> String {
    format!(
        "agent: init cannot sort CI step {} of job {} in {}, which runs {}. If it runs a formatter or a linter, prefer the repository's own check script that runs on the whole tree in a few seconds, such as pnpm format:check or pnpm lint, because it matches CI; otherwise write {{\"repositoryChecks\": [...]}} with one entry {{name, command, kind \"format\" or \"lint\", optional paths}} to a file and run adlc-next init --agent-checks <file>; otherwise propose nothing",
        step.step,
        step.job,
        step.file,
        json!(step.script.trim())
    )
}

/// The proposals that `init` prints: the checks that the rules find, the agent instructions
/// and the checked agent answer in `agent_checks`, the text of an `--agent-checks` file.
pub fn proposals(
    top: &Path,
    config: &Value,
    test: Option<&str>,
    agent_checks: Option<&str>,
) -> Proposals {
    let found = find(top, config, test);
    let tracked = crate::format_probe::tracked_files(top);
    let mut taken = taken_names(config);
    let mut result = Proposals::default();
    for candidate in found.candidates {
        let name = unique_name(&candidate.name, &taken);
        let mut command = candidate.command.clone();
        let mut note = None;
        if let SampleVerdict::Failed { sample } = test_ignored_sample(top, &command, None, &tracked)
        {
            let stripped = without_files(&command);
            if !stripped.is_empty() && runnable(&stripped) {
                command = stripped;
                note = Some(format!(
                    "its {{files}} form failed on the tracked sample {sample}, so it runs on the whole tree without {{files}}"
                ));
            }
        }
        if result.entries.iter().any(|proposal| {
            proposal.entry["command"]
                .as_str()
                .is_some_and(|other| normal(other) == normal(&command))
        }) {
            continue;
        }
        taken.push(name.clone());
        let mut entry = json!({"name": name, "command": command});
        match candidate.kind {
            Some(Kind::Format) => match test_format(top, &command, None, &tracked) {
                Ok(()) => entry["kind"] = json!("format"),
                Err(why) => {
                    let format_note = format!("no kind \"format\": {why}");
                    note = Some(match note {
                        Some(note) => format!("{note}; {format_note}"),
                        None => format_note,
                    });
                }
            },
            Some(kind) => entry["kind"] = json!(kind.as_str()),
            None => {}
        }
        result.entries.push(Proposal {
            line: proposal_line(&entry, &candidate.source, note.as_deref()),
            entry,
        });
    }
    result.lines.extend(found.unsorted.iter().map(agent_line));
    if let Some(text) = agent_checks {
        agent_proposals(top, text, &tracked, &mut taken, &mut result);
    }
    result
}

fn refusal(index: usize, message: &str, next: &str) -> String {
    format!("agent proposal {index}: refused: {message} Fix: {next}")
}

/// Checks each entry of the agent's answer and adds the ones that pass.
fn agent_proposals(
    top: &Path,
    text: &str,
    tracked: &[String],
    taken: &mut Vec<String>,
    result: &mut Proposals,
) {
    let next = "write {\"repositoryChecks\": [...]} with valid entries, then run adlc-next init --agent-checks <file> again.";
    let entries = match serde_json::from_str::<Value>(text) {
        Ok(Value::Object(object)) => match object.get("repositoryChecks") {
            Some(Value::Array(entries)) if object.len() == 1 => entries.clone(),
            _ => {
                result.lines.push(format!(
                    "agent proposals: refused: the file must hold only a repositoryChecks list. Fix: {next}"
                ));
                return;
            }
        },
        Ok(_) => {
            result.lines.push(format!(
                "agent proposals: refused: the file must hold a JSON object. Fix: {next}"
            ));
            return;
        }
        Err(error) => {
            result.lines.push(format!(
                "agent proposals: refused: invalid JSON: {error}. Fix: {next}"
            ));
            return;
        }
    };
    for (index, entry) in entries.into_iter().enumerate() {
        let one = json!({"repositoryChecks": [entry.clone()]}).to_string();
        if let Err(error) = adlc_packs::config::check_test_settings(&one) {
            let message = error.message.replace("repositoryChecks[0]", "the entry");
            result.lines.push(refusal(index, &message, next));
            continue;
        }
        let check = adlc_packs::config::repository_checks_from(&one)
            .expect("checked above")
            .remove(0);
        if taken.contains(&check.name) {
            result.lines.push(refusal(
                index,
                &format!("the name `{}` is taken.", check.name),
                "choose another name, then run adlc-next init --agent-checks <file> again.",
            ));
            continue;
        }
        if check.is_format()
            && let Err(why) = test_format(top, &check.command, check.paths.as_deref(), tracked)
        {
            result.lines.push(refusal(
                index,
                &format!("`{}` failed the format check test: {why}.", check.command),
                "propose it without kind, or fix the command so it fails on a file with extra blank lines and names it, then run adlc-next init --agent-checks <file> again.",
            ));
            continue;
        }
        if let SampleVerdict::Failed { sample } =
            test_ignored_sample(top, &check.command, check.paths.as_deref(), tracked)
        {
            result.lines.push(refusal(
                index,
                &format!(
                    "`{}` failed the ignored sample test on the tracked file {sample}: its {{files}} form fails when a change touches only a file the tool ignores or does not support.",
                    check.command
                ),
                "run the repository's script on the whole tree without {files}, or add paths that leave out the files the tool ignores, then run adlc-next init --agent-checks <file> again.",
            ));
            continue;
        }
        taken.push(check.name.clone());
        result.entries.push(Proposal {
            line: proposal_line(&entry, "the agent", None),
            entry,
        });
    }
}

/// `doctor`'s lines: a note for each CI step of a pull-request job that the rules sort as a
/// format or lint check and that no pack check and no repository check covers, and a warning
/// for each configured check that uses `{files}` without `paths`.
pub fn doctor_lines(top: &Path) -> Vec<String> {
    let text = std::fs::read_to_string(top.join(".adlc/config.json")).ok();
    let config: Value = text
        .as_deref()
        .and_then(|text| serde_json::from_str(text).ok())
        .unwrap_or_else(|| json!({}));
    let test = config["test"]["command"].as_str();
    let covered = covered_commands(top, &config);
    let mut lines: Vec<String> = crate::ci_tests::pull_request_steps(top, test)
        .iter()
        .filter(|step| !step.runs_tests)
        .filter(|step| !covered.iter().any(|check| covers(check, step.script.trim())))
        .filter_map(|step| step_kind(step).map(|kind| (step, kind)))
        .map(|(step, kind)| {
            format!(
                "repository-checks: note: CI step {} of job {} in {} runs {}, a {} check that no pack check and no repository check covers. Fix: run adlc-next init and apply its proposal with --apply-proposals",
                step.step,
                step.job,
                step.file,
                json!(step.script.trim()),
                kind.as_str()
            )
        })
        .collect();
    if let Some(text) = text.as_deref()
        && let Ok(checks) = adlc_packs::config::repository_checks_from(text)
    {
        for check in checks {
            if check.paths.is_none() && uses_files(&check.command) {
                lines.push(format!(
                    "repository-checks: warning: repository check repository/{} runs {} with {{files}} and no paths, so a change that touches only files the tool ignores or does not support can fail it. Fix: add \"paths\" to repository/{} in .adlc/config.json to pass only the file types it supports, or run the repository's script on the whole tree without {{files}}",
                    check.name,
                    json!(check.command),
                    check.name
                ));
            }
        }
    }
    lines
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_name_gives_a_kind_only_from_check_parts() {
        let rows: &[(&str, Option<Kind>)] = &[
            ("format", Some(Kind::Format)),
            ("format:check", Some(Kind::Format)),
            ("fmt-check", Some(Kind::Format)),
            ("check_format", Some(Kind::Format)),
            ("lint", Some(Kind::Lint)),
            ("lint:ci", Some(Kind::Lint)),
            ("lint:fix", None),
            ("format:write", None),
            ("lint-staged", None),
            ("format-and-lint", None),
            ("typecheck", None),
            ("test", None),
        ];
        for (name, kind) in rows {
            assert_eq!(kind_of_name(name), *kind, "{name}");
        }
    }

    #[test]
    fn an_option_word_is_not_a_check_name() {
        let step = |name: Option<&str>, script: &str| PullRequestStep {
            file: "ci.yml".into(),
            job: "check".into(),
            step: "1".into(),
            name: name.map(str::to_owned),
            script: script.into(),
            runs_tests: false,
        };
        for (name, script, kind) in [
            (
                Some("Rubocop lint"),
                "sh scripts/lint.sh --format github",
                Some(Kind::Lint),
            ),
            (None, "sh scripts/lint.sh --format github", None),
            (
                Some("Format"),
                "sh scripts/lint.sh --lint github",
                Some(Kind::Format),
            ),
            (None, "make format:check", Some(Kind::Format)),
            (None, "make lint:ci", Some(Kind::Lint)),
        ] {
            assert_eq!(step_kind(&step(name, script)), kind, "{name:?} {script}");
        }
    }

    #[test]
    fn a_check_name_wins_over_the_plain_name_of_the_same_kind() {
        let rows: &[(&[&str], &[&str])] = &[
            (
                &["format", "format:check", "lint"],
                &["format:check", "lint"],
            ),
            (&["fmt", "lint", "lint:ci"], &["fmt", "lint:ci"]),
            (&["build", "test"], &[]),
        ];
        for (names, kept) in rows {
            let owned = names.iter().map(|name| name.to_string()).collect();
            let found: Vec<String> = prefer_check_names(owned)
                .into_iter()
                .map(|(name, _)| name)
                .collect();
            assert_eq!(found, *kept, "{names:?}");
        }
    }
}
