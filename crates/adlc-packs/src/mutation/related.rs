use super::*;
use adlc_ticket::program::{Word, words};
use std::collections::BTreeSet;

pub(crate) fn literal(word: &str) -> Option<String> {
    if word.contains(['\r', '\n']) {
        return None;
    }
    if words(word).is_ok_and(|parsed| {
        parsed.len() == 1
            && parsed[0].unquoted
            && !parsed[0].assignment_ok
            && parsed[0].text == word
    }) {
        return Some(word.into());
    }
    Some(format!("'{}'", word.replace('\'', "'\"'\"'")))
}

fn render_prefix(words: &[Word], program: usize) -> Option<Vec<String>> {
    words
        .iter()
        .enumerate()
        .map(|(i, word)| {
            if i < program {
                let (name, value) = word.text.split_once('=')?;
                return Some(format!("{name}={}", literal(value)?));
            }
            literal(&word.text)
        })
        .collect()
}

fn program_name(word: &str) -> &str {
    let name = word.split(['/', '\\']).next_back().unwrap_or(word);
    name.strip_suffix(".cmd")
        .or_else(|| name.strip_suffix(".exe"))
        .unwrap_or(name)
}

pub(crate) fn matches_words(actual: &[Word], expected: &[String]) -> bool {
    let Some(((first, tail), (name, args))) = actual.split_first().zip(expected.split_first())
    else {
        return false;
    };
    program_name(&first.text) == name && tail.iter().map(|word| &word.text).eq(args.iter())
}

pub(crate) fn match_prefix<'a>(actual: &'a [Word], expected: &[String]) -> Option<Option<&'a str>> {
    let (first, tail) = actual.split_first()?;
    let (name, args) = expected.split_first()?;
    if program_name(&first.text) != name || tail.len() != args.len() {
        return None;
    }
    let mut dir = None;
    for (word, expected) in tail.iter().zip(args) {
        if expected == "{dir}" {
            dir = Some(word.text.as_str());
        } else if word.text != *expected {
            return None;
        }
    }
    Some(dir)
}

fn form<'a, 'b>(
    pack: &'a Pack,
    args: &'b [Word],
) -> Option<(usize, &'a manifest::RelatedForm, Option<&'b str>)> {
    pack.mutation.related.iter().find_map(|rule| {
        let start = args.len().checked_sub(rule.ends_with.len())?;
        let (prefix, suffix) = args.split_at(start);
        if !matches_words(suffix, &rule.ends_with) {
            return None;
        }
        let dir = if prefix.is_empty() {
            None
        } else {
            pack.mutation
                .related_prefixes
                .iter()
                .find_map(|allowed| match_prefix(prefix, allowed))?
        };
        Some((start, rule, dir))
    })
}

fn scoped_file<'a>(top: &Path, dir: &str, file: &'a str) -> Option<&'a str> {
    // Do not rely on Windows canonical paths to verify the no-symlink rule.
    if cfg!(windows)
        || dir.is_empty()
        || dir.starts_with('-')
        || dir.contains(['\\', '\0', '\r', '\n'])
        || Path::new(dir).is_absolute()
    {
        return None;
    }
    let dir = dir.strip_prefix("./").unwrap_or(dir).trim_end_matches('/');
    if dir.is_empty() || dir.split('/').any(|part| part == "." || part == "..") {
        return None;
    }
    let relative = file.strip_prefix(dir)?.strip_prefix('/')?;
    if relative.is_empty() {
        return None;
    }
    let top = top.canonicalize().ok()?;
    let folder = top.join(dir);
    if !folder.is_dir() || folder.canonicalize().ok()? != folder || !folder.starts_with(&top) {
        return None;
    }
    Some(relative)
}

/// Reads `key = "value"` from the `[table]` section of the nearest manifest above `file`.
/// Any form it does not know gives no name, so the mutant runs the selected command.
fn package_name(top: &Path, file: &str, package: &manifest::PackageKey) -> Option<String> {
    nearest_package(top, file, package).map(|(_, name)| name)
}

/// The folder of the nearest manifest above `file`, relative to `top`, and the package
/// name in it. The folder is empty at the top. Any unclear case gives `None`.
pub(crate) fn nearest_package(
    top: &Path,
    file: &str,
    package: &manifest::PackageKey,
) -> Option<(String, String)> {
    // Do not rely on Windows canonical paths to verify the no-symlink rule.
    if cfg!(windows) {
        return None;
    }
    let top = top.canonicalize().ok()?;
    let mut dir = Path::new(file).parent();
    while let Some(folder) = dir {
        let path = top.join(folder).join(&package.manifest);
        match fs::symlink_metadata(&path) {
            Ok(meta) if meta.is_file() => {
                if top.join(folder).canonicalize().ok()? != top.join(folder) {
                    return None;
                }
                let name = manifest_value(&fs::read_to_string(path).ok()?, package)?;
                return Some((folder.to_str()?.to_owned(), name));
            }
            Ok(_) => return None,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
            Err(_) => return None,
        }
        dir = folder.parent();
    }
    None
}

fn manifest_value(text: &str, package: &manifest::PackageKey) -> Option<String> {
    let header = format!("[{}]", package.table);
    let mut inside = false;
    let mut found = None;
    for line in text.lines().map(str::trim) {
        if line.starts_with('[') {
            inside = line == header;
            continue;
        }
        let Some(value) = line
            .strip_prefix(package.key.as_str())
            .and_then(|rest| rest.trim_start().strip_prefix('='))
        else {
            continue;
        };
        if !inside {
            continue;
        }
        if found.is_some() {
            return None;
        }
        let value = value.trim().strip_prefix('"')?.strip_suffix('"')?;
        if value.is_empty()
            || value.starts_with('-')
            || !value
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
        {
            return None;
        }
        found = Some(value.to_owned());
    }
    found
}

/// The related command for one file, and the pair of commands that must agree first.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Planned {
    pub command: String,
    pub require_test: bool,
    pub same_build: Vec<SameBuild>,
    /// The rendered words before the form's arguments, and the form's recheck, when it has one.
    pub recheck: Option<(Vec<String>, manifest::RecheckForm)>,
}

impl Planned {
    /// The command that runs `file` alone, after the same words as the related command.
    /// A name that could read as an option, or a project without a project form, gives none.
    pub(crate) fn recheck_command(&self, file: &adlc_mutator::TestFile) -> Option<String> {
        let (prefix, form) = self.recheck.as_ref()?;
        if file.file.starts_with('-') || file.project.as_deref().is_some_and(|p| p.starts_with('-'))
        {
            return None;
        }
        let mut command = prefix.clone();
        for word in &form.args {
            command.push(literal(if word == "{file}" { &file.file } else { word })?);
        }
        if let Some(project) = &file.project {
            for word in form.project.as_ref()? {
                command.push(literal(if word == "{project}" { project } else { word })?);
            }
        }
        Some(command.join(" "))
    }
}

/// One pair of commands whose outputs must agree, with the lines that both ignore.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct SameBuild {
    pub selected: String,
    pub related: String,
    pub ignore: Option<String>,
}

pub(crate) fn planned(
    top: &Path,
    packs: &[Pack],
    selected: &str,
    mutants: &[Mutant],
) -> BTreeMap<String, Planned> {
    let Ok(words) = words(selected) else {
        return BTreeMap::new();
    };
    let Some(program) = words.iter().position(|word| !word.assignment_ok) else {
        return BTreeMap::new();
    };
    mutants
        .iter()
        .filter(|m| m.outcome == "pending")
        .map(|m| m.file.as_str())
        .collect::<BTreeSet<_>>()
        .into_iter()
        .filter_map(|file| {
            let pack = packs.iter().find(|pack| pack.owns(file))?;
            let (start, rule, dir) = form(pack, &words[program..])?;
            let prefix = render_prefix(&words[..=program + start], program)?;
            let (placeholder, value) = if let Some(package) = &rule.package {
                ("{package}", package_name(top, file, package)?)
            } else {
                let relative = if let Some(dir) = dir {
                    scoped_file(top, dir, file)?
                } else {
                    file
                };
                let file_arg = if relative.starts_with('-') {
                    format!("./{relative}")
                } else {
                    relative.into()
                };
                ("{file}", file_arg)
            };
            // Keep the matched executable and replace only its trailing arguments.
            let render = |args: &[String]| -> Option<String> {
                let mut command = prefix.clone();
                for word in args {
                    command.push(literal(if word == placeholder { &value } else { word })?);
                }
                Some(command.join(" "))
            };
            let same_build = rule
                .same_build
                .iter()
                .map(|same| {
                    Some(SameBuild {
                        selected: render(&same.selected)?,
                        related: render(&same.related)?,
                        ignore: same.ignore_lines_ending_with.clone(),
                    })
                })
                .collect::<Option<Vec<_>>>()?;
            Some((
                file.into(),
                Planned {
                    command: render(&rule.args)?,
                    require_test: rule.require_test,
                    same_build,
                    recheck: rule.recheck.clone().map(|form| (prefix.clone(), form)),
                },
            ))
        })
        .collect()
}

pub(crate) struct Baselines<'a> {
    pub key: &'a str,
    pub records: &'a mut serde_json::Map<String, Value>,
}

pub(crate) fn passed(record: &Value, key: &str, command: &str) -> bool {
    record["passed"] == true
        && record["key"] == key
        && record["command"] == command
        && record["baselineMs"].is_u64()
}

pub(crate) fn verified_kill(result: &Value, mutant: &Value) -> bool {
    if mutant["tests"] == "recheck" && mutant["outcome"] == "killed" && mutant["carried"] != true {
        return super::incremental::verified_recheck(result, mutant);
    }
    // A carried kill was established under its source key, not this one.
    mutant["outcome"] != "killed"
        || mutant["tests"] != "related"
        || mutant["carried"] == true
        || result["key"]
            .as_str()
            .zip(mutant["command"].as_str())
            .is_some_and(|(key, command)| {
                passed(&result["relatedBaselines"][command], key, command)
            })
}

/// Output above this size may be cut, so it cannot show that two builds agree.
const SAME_BUILD_OUTPUT: usize = 8 * 1024 * 1024;

fn output_lines(
    top: &Path,
    command: &str,
    ignore: Option<&str>,
    deadline: Instant,
) -> Option<BTreeSet<String>> {
    let timeout = super::time_left(deadline);
    if timeout.is_zero() {
        return None;
    }
    let limits = Limits {
        kind: Kind::Baseline,
        id: "same-build".into(),
        timeout,
        tail_bytes: SAME_BUILD_OUTPUT,
        log: None,
    };
    let ran = crate::trace::without_causes(|| command::run_test(top, command, &limits)).ok()?;
    // Lossy decoding never shrinks text, so cut output stays within 3 bytes of the cap.
    (ran.passed() && ran.tail.len() + 3 < SAME_BUILD_OUTPUT).then(|| {
        ran.tail
            .lines()
            .filter(|line| !line.trim().is_empty() && ignore.is_none_or(|end| !line.ends_with(end)))
            .map(str::to_owned)
            .collect()
    })
}

type Outputs = BTreeMap<(String, Option<String>), Option<BTreeSet<String>>>;

/// True when every kept line of the related output is also a line of the selected output.
fn same_build(top: &Path, same: &SameBuild, deadline: Instant, outputs: &mut Outputs) -> bool {
    let ignore = same.ignore.as_deref();
    // Each selected output serves every package, so it runs once per call.
    let selected = outputs
        .entry((same.selected.clone(), same.ignore.clone()))
        .or_insert_with(|| output_lines(top, &same.selected, ignore, deadline))
        .clone();
    selected
        .zip(output_lines(top, &same.related, ignore, deadline))
        .is_some_and(|(selected, related)| !related.is_empty() && related.is_subset(&selected))
}

/// The related command for each file whose related baseline passed.
pub(crate) fn prepare(
    top: &Path,
    packs: &[Pack],
    selected: &str,
    mutants: &[Mutant],
    deadline: Instant,
    baselines: Baselines<'_>,
    verify: impl FnMut() -> Result<(), PackError>,
) -> Result<BTreeMap<String, String>, PackError> {
    prepare_plans(top, packs, selected, mutants, deadline, baselines, verify)
        .map(|prepared| prepared.related)
}

/// As `prepare`, and also the plan of every candidate file.
pub(crate) fn prepare_plans(
    top: &Path,
    packs: &[Pack],
    selected: &str,
    mutants: &[Mutant],
    deadline: Instant,
    baselines: Baselines<'_>,
    mut verify: impl FnMut() -> Result<(), PackError>,
) -> Result<Prepared, PackError> {
    let candidates = planned(top, packs, selected, mutants);
    // Commands that serve more than one file need the strongest requirement.
    let require_test: BTreeSet<_> = candidates
        .values()
        .filter_map(|plan| plan.require_test.then_some(plan.command.as_str()))
        .collect();
    let mut outputs = BTreeMap::new();
    let mut related = BTreeMap::new();
    for (file, plan) in &candidates {
        let command = &plan.command;
        // A previous call may have run out of time before trying this command.
        if !baselines.records.contains_key(command) {
            let left = super::time_left(deadline);
            if left.is_zero() {
                break;
            }
            let started = Instant::now();
            let same = plan
                .same_build
                .iter()
                .all(|same| same_build(top, same, deadline, &mut outputs));
            let ran = same
                .then(|| {
                    crate::trace::without_causes(|| {
                        run_tests(
                            top,
                            command,
                            super::time_left(deadline),
                            Kind::Baseline,
                            None,
                        )
                    })
                    .ok()
                })
                .flatten();
            let passed = ran.as_ref().is_some_and(|ran| {
                ran.passed()
                    && (!require_test.contains(command.as_str())
                        || test_report::reports_passing_test(&ran.tail))
            });
            let ms = started.elapsed().as_millis();
            verify()?;
            let mut record = json!({"baselineMs":ms,"passed":passed});
            if !plan.same_build.is_empty() {
                record["sameBuild"] = json!(same);
            }
            // Only a passing run vouches for this key and exact command.
            if passed {
                record["key"] = json!(baselines.key);
                record["command"] = json!(command);
                // The files the run itself reported, when its whole report can be read.
                // A recheck may run only a file listed here.
                if let Some(files) = ran
                    .as_ref()
                    .and_then(|ran| test_report::executed_files(&ran.tail))
                {
                    record["testFiles"] = json!(files);
                }
            }
            baselines.records.insert(command.clone(), record);
        }
        if baselines
            .records
            .get(command)
            .is_some_and(|record| passed(record, baselines.key, command))
        {
            related.insert(file.clone(), command.clone());
        }
    }
    Ok(Prepared {
        related,
        plans: candidates,
    })
}

/// The related command for each file whose baseline passed, and the plan of every candidate file.
pub(crate) struct Prepared {
    pub related: BTreeMap<String, String>,
    pub plans: BTreeMap<String, Planned>,
}
