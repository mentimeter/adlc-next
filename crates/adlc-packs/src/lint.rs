//! Embedded rule documents and trusted inputs for static checks and review.
use crate::{
    PackError,
    changes::ChangeSnapshot,
    manifest::{self, Pack},
};
use adlc_lint::{COMMON_RULES, Doc, ENGINE_IDS, Grammar, Input, Limits, Linter, PathIgnore};
pub use adlc_lint::{Report, Severity};
use sha2::{Digest, Sha256};
use std::{
    collections::BTreeSet, io::Read, path::Path, process::Stdio, sync::OnceLock, time::Instant,
};

#[cfg(test)]
thread_local! {
    static PREPARATION_COUNT: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
    static NEW_TEST_PREPARATION_COUNT: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
    static LINT_DEADLINE_AFTER_READ: std::cell::Cell<Option<std::time::Duration>> = const { std::cell::Cell::new(None) };
}

#[cfg(test)]
pub(crate) fn set_lint_deadline_after_read(offset: Option<std::time::Duration>) {
    LINT_DEADLINE_AFTER_READ.with(|clock| clock.set(offset));
}

#[cfg(test)]
pub(crate) fn reset_preparation_count() {
    PREPARATION_COUNT.with(|count| count.set(0));
    NEW_TEST_PREPARATION_COUNT.with(|count| count.set(0));
}

#[cfg(test)]
pub(crate) fn preparation_count() -> usize {
    PREPARATION_COUNT.with(std::cell::Cell::get)
}

#[cfg(test)]
pub(crate) fn new_test_preparation_count() -> usize {
    NEW_TEST_PREPARATION_COUNT.with(std::cell::Cell::get)
}

fn error(message: impl Into<String>) -> PackError {
    PackError::new(
        message,
        "Restore the built-in pack assets or reinstall the core, then repeat the request.",
    )
}

fn asset(pack: &Pack, file: &str) -> Result<&'static [u8], PackError> {
    manifest::builtin_file(&pack.id, file)
        .ok_or_else(|| error(format!("Pack `{}` has no embedded `{file}`.", pack.id)))
}

/// The lint document `file` of the built-in `pack`, as the run's pack `choice` runs it.
///
/// `None` when the choice leaves the `<pack>-lint` rule pack out. The rules that `packs.off`
/// turns off are not in the document.
pub(crate) fn document(
    pack: &Pack,
    file: &str,
    choice: &crate::rule_packs::Choice,
) -> Result<Option<Doc>, PackError> {
    let text = std::str::from_utf8(asset(pack, file)?).map_err(|e| error(e.to_string()))?;
    let Some(text) = choice.lint_text(&format!("{}-lint", pack.id), text)? else {
        return Ok(None);
    };
    Ok(Some(Doc {
        source: format!("{}/{file}", pack.id),
        text: text.into_owned(),
        files: pack.files.clone(),
        grammars: pack
            .grammars
            .iter()
            .map(|g| {
                Ok(Grammar {
                    name: g.wasm.clone(),
                    files: g.files.clone(),
                    bytes: asset(pack, &g.wasm)?.to_vec(),
                })
            })
            .collect::<Result<_, PackError>>()?,
    }))
}

fn load(
    mut docs: Vec<Doc>,
    inputs: &[Input],
    deadline: Option<Instant>,
) -> Result<Option<(Linter, BTreeSet<String>)>, PackError> {
    docs.push(Doc {
        source: "common".into(),
        text: COMMON_RULES.into(),
        files: vec!["**".into()],
        grammars: vec![],
    });
    let mut known = builtin_ids()?.clone();
    if deadline.is_some_and(|deadline| adlc_base::clock::now() >= deadline) {
        return Ok(None);
    }
    #[cfg(test)]
    PREPARATION_COUNT.with(|count| count.set(count.get() + 1));
    let linter = Linter::load_for(docs, inputs).map_err(|e| PackError::new(e.message, e.next))?;
    known.extend(linter.ids());
    Ok(Some((linter, known)))
}

/// The engine ids and the rule ids of every built-in pack, even an inactive or replaced
/// one. The built-in lint data is embedded in the binary, so the core parses it once.
pub(crate) fn builtin_ids() -> Result<&'static BTreeSet<String>, PackError> {
    static IDS: OnceLock<Result<BTreeSet<String>, String>> = OnceLock::new();
    IDS.get_or_init(|| {
        let mut known: BTreeSet<String> = ENGINE_IDS.iter().map(|id| (*id).into()).collect();
        for pack in manifest::builtin().map_err(|e| e.message)? {
            for check in &pack.static_checks {
                if let Some(file) = &check.lint {
                    let bytes = asset(pack, file).map_err(|e| e.message)?;
                    let data: serde_json::Value =
                        serde_json::from_slice(bytes).map_err(|e| e.to_string())?;
                    for rule in data["rules"].as_array().into_iter().flatten() {
                        let id = rule["id"]
                            .as_str()
                            .ok_or("A built-in lint rule needs an id.")?;
                        known.insert(id.into());
                    }
                }
            }
        }
        Ok(known)
    })
    .as_ref()
    .map_err(|message| error(message.clone()))
}

/// Check `lint.ignore` in config bytes against every known rule id.
fn config_ignores(
    config: Option<&[u8]>,
    known: &BTreeSet<String>,
) -> Result<Vec<PathIgnore>, PackError> {
    let text = config.map(std::str::from_utf8).transpose().map_err(|_| {
        PackError::new(
            ".adlc/config.json: The file is not UTF-8.",
            "Save .adlc/config.json as UTF-8 JSON, then repeat the request.",
        )
    })?;
    adlc_lint::path_ignores(text, known).map_err(|e| PackError::new(e.message, e.next))
}

fn working_config(top: &Path) -> Result<Option<Vec<u8>>, PackError> {
    match adlc_paths::config::read_regular(&top.join(".adlc/config.json")) {
        Ok(bytes) => Ok(Some(bytes)),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(PackError::new(
            format!(".adlc/config.json: Cannot read the file: {e}."),
            "Make .adlc/config.json readable, then repeat the request.",
        )),
    }
}

fn input(path: String, bytes: Vec<u8>, changed: Option<BTreeSet<usize>>, packs: &[Pack]) -> Input {
    let test = packs.iter().any(|p| p.is_test(&path));
    Input {
        renamed_from: None,
        path,
        bytes,
        changed,
        test,
    }
}

pub(crate) fn run(
    top: &Path,
    snapshot: &mut ChangeSnapshot<'_>,
    docs: Vec<Doc>,
) -> Result<Report, PackError> {
    run_files(top, snapshot, docs, &snapshot.paths.clone(), None)
}

pub(crate) fn run_files(
    top: &Path,
    snapshot: &mut ChangeSnapshot<'_>,
    docs: Vec<Doc>,
    paths: &[String],
    deadline: Option<Instant>,
) -> Result<Report, PackError> {
    run_files_inner(top, Some(snapshot), docs, paths, deadline, None, None)
}

pub(crate) struct PreparedNewTests {
    linter: Linter,
    known: BTreeSet<String>,
}

pub(crate) fn prepare_new_tests(
    docs: Vec<Doc>,
    paths: &[String],
    deadline: Instant,
) -> Result<Option<PreparedNewTests>, PackError> {
    let packs = manifest::builtin()?;
    let selectors = paths
        .iter()
        .map(|path| input(path.clone(), Vec::new(), None, packs))
        .collect::<Vec<_>>();
    let prepared = load(docs, &selectors, Some(deadline))?
        .map(|(linter, known)| PreparedNewTests { linter, known });
    #[cfg(test)]
    if prepared.is_some() {
        NEW_TEST_PREPARATION_COUNT.with(|count| count.set(count.get() + 1));
    }
    Ok(prepared)
}

// Mutation refuses oversized tests even when a particular text rule would not apply.
// Limit the actual read too, in case the file grows after the metadata check.
pub(crate) fn read_new_test(
    top: &Path,
    path: &str,
    deadline: Instant,
) -> Result<Option<Vec<u8>>, PackError> {
    let incomplete = || {
        PackError::new(
            format!("lint-incomplete: new test `{path}` exceeds the file-size limit."),
            "Please split or shrink the test file, then call done again.",
        )
        .with_cause("lint-failed")
    };
    let read_error = |e| {
        PackError::new(
            format!("Cannot read new test `{path}` for lint: {e}."),
            "Make the new test readable, then call done again.",
        )
    };
    if adlc_base::clock::now() >= deadline {
        return Ok(None);
    }
    let full = top.join(path);
    let cap = Limits::default().text_bytes as u64;
    if std::fs::metadata(&full).map_err(read_error)?.len() > cap {
        return Err(incomplete());
    }
    if adlc_base::clock::now() >= deadline {
        return Ok(None);
    }
    let mut file = std::fs::File::open(&full).map_err(read_error)?;
    if file.metadata().map_err(read_error)?.len() > cap {
        return Err(incomplete());
    }
    if adlc_base::clock::now() >= deadline {
        return Ok(None);
    }
    let mut bytes = Vec::new();
    (&mut file)
        .take(cap)
        .read_to_end(&mut bytes)
        .map_err(read_error)?;
    if file.metadata().map_err(read_error)?.len() > cap {
        return Err(incomplete());
    }
    Ok(Some(bytes))
}

pub(crate) fn run_new_test(
    top: &Path,
    prepared: &mut PreparedNewTests,
    path: &String,
    digest: &str,
    lines: Option<&BTreeSet<usize>>,
    deadline: Instant,
) -> Result<Report, PackError> {
    run_files_inner(
        top,
        None,
        Vec::new(),
        std::slice::from_ref(path),
        Some(deadline),
        Some((digest, lines)),
        Some(prepared),
    )
}

fn run_files_inner(
    top: &Path,
    mut snapshot: Option<&mut ChangeSnapshot<'_>>,
    docs: Vec<Doc>,
    paths: &[String],
    deadline: Option<Instant>,
    expected: Option<(&str, Option<&BTreeSet<usize>>)>,
    prepared: Option<&mut PreparedNewTests>,
) -> Result<Report, PackError> {
    let packs = manifest::builtin()?;
    let mut inputs = Vec::new();
    'files: for path in paths {
        if deadline.is_some_and(|deadline| adlc_base::clock::now() >= deadline) {
            return Ok(Report {
                cut: Some(path.clone()),
                ..Report::default()
            });
        }
        let mut full = top.to_path_buf();
        let mut components = Path::new(&path).components().peekable();
        while let Some(component) = components.next() {
            full.push(component);
            match std::fs::symlink_metadata(&full) {
                Ok(metadata)
                    if metadata.is_symlink()
                        || (components.peek().is_none() && !metadata.is_file()) =>
                {
                    continue 'files;
                }
                Ok(_) => {}
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => continue 'files,
                Err(e) => {
                    return Err(PackError::new(
                        format!("Cannot inspect `{path}` for lint: {e}."),
                        "Make the changed file readable, then call done.",
                    ));
                }
            }
        }
        // Mutation names the lines that it adds to a test of the run base. A new test has no
        // base file, so every line is changed. Avoid starting a separate, unbounded Git diff
        // inside its deadline.
        let changed = if let Some((_, lines)) = expected {
            lines.cloned()
        } else {
            snapshot
                .as_deref_mut()
                .expect("changed-file snapshot")
                .changed_lines(path)?
        };
        if deadline.is_some_and(|deadline| adlc_base::clock::now() >= deadline) {
            return Ok(Report {
                cut: Some(path.clone()),
                ..Report::default()
            });
        }
        let bytes = if expected.is_some() {
            let Some(bytes) =
                read_new_test(top, path, deadline.expect("new tests have a deadline"))?
            else {
                return Ok(Report {
                    cut: Some(path.clone()),
                    ..Report::default()
                });
            };
            bytes
        } else {
            std::fs::read(top.join(path)).map_err(|e| {
                PackError::new(
                    format!("Cannot read `{path}` for lint: {e}."),
                    "Make the changed file readable, then call done.",
                )
            })?
        };
        if expected
            .is_some_and(|(digest, _)| adlc_evidence::lower_hex(&Sha256::digest(&bytes)) != digest)
        {
            return Err(PackError::new(
                format!("New test `{path}` changed before lint read it."),
                "Keep the new tests unchanged while checks run, then call done again.",
            )
            .with_cause("code-changed"));
        }
        let renamed_from = if expected.is_some() {
            None
        } else {
            snapshot
                .as_deref_mut()
                .expect("changed-file snapshot")
                .renamed_from(path, &bytes)?
        };
        let mut input = input(path.clone(), bytes, changed, packs);
        input.renamed_from = renamed_from.map(|from| {
            let test = packs.iter().any(|pack| pack.is_test(&from));
            (from, test)
        });
        inputs.push(input);
    }
    if expected.is_some() && inputs.is_empty() {
        return Err(PackError::new(
            "A new test disappeared or became a link before lint read it.",
            "Restore the regular test file, then call done again.",
        )
        .with_cause("code-changed"));
    }
    if deadline.is_some_and(|deadline| adlc_base::clock::now() >= deadline)
        && let Some(input) = inputs.first()
    {
        return Ok(Report {
            cut: Some(input.path.clone()),
            ..Report::default()
        });
    }
    if let Some(prepared) = prepared {
        #[cfg(test)]
        let deadline = deadline.map(|deadline| {
            LINT_DEADLINE_AFTER_READ.with(|clock| {
                clock
                    .get()
                    .and_then(|offset| deadline.checked_sub(offset))
                    .unwrap_or(deadline)
            })
        });
        let path_ignores = config_ignores(working_config(top)?.as_deref(), &prepared.known)?;
        return Ok(prepared.linter.lint_with(
            &inputs,
            &prepared.known,
            &Limits {
                deadline,
                ..Limits::default()
            },
            &path_ignores,
        ));
    }
    let Some((mut linter, known)) = load(docs, &inputs, deadline)? else {
        return Ok(Report {
            cut: inputs
                .first()
                .map(|input| input.path.clone())
                .or_else(|| paths.first().cloned()),
            ..Report::default()
        });
    };
    let path_ignores = config_ignores(working_config(top)?.as_deref(), &known)?;
    Ok(linter.lint_with(
        &inputs,
        &known,
        &Limits {
            deadline,
            ..Limits::default()
        },
        &path_ignores,
    ))
}

/// Read the reviewed object tree, never a working file or a run-folder report. It uses the
/// recommended set of rule packs.
pub fn for_review(
    top: &Path,
    tree: &str,
    files: &[(String, BTreeSet<usize>)],
) -> Result<Report, PackError> {
    for_review_with(top, tree, files, vec![], &crate::rule_packs::choice(None)?)
}

/// [`for_review`] with more documents, such as the team lint rules of the run base, and the
/// run base's pack `choice`.
pub fn for_review_with(
    top: &Path,
    tree: &str,
    files: &[(String, BTreeSet<usize>)],
    extra: Vec<Doc>,
    choice: &crate::rule_packs::Choice,
) -> Result<Report, PackError> {
    if !adlc_evidence::object_id(tree) {
        return Err(PackError::new(
            "Invalid lint review tree.",
            "Restore the review tree and retry done.",
        ));
    }
    // Each read names the reviewed tree by full id, so the request's object batch answers it.
    let read = |args: &[&str]| -> Result<Vec<u8>, PackError> {
        adlc_evidence::reuse_object_output(top, args, || {
            let output = adlc_evidence::git_read_command(top)
                .map_err(|e| PackError::new(e.message, e.next))?
                .args(args)
                .stdin(Stdio::null())
                .output()
                .map_err(|e| {
                    PackError::new(
                        format!("Cannot read lint review input: {e}."),
                        "Check git and retry done.",
                    )
                })?;
            if !output.status.success() {
                return Err(PackError::new(
                    "Cannot read the reviewed tree for lint.",
                    "Fetch missing review objects and retry done.",
                ));
            }
            Ok(output.stdout)
        })
    };
    let packs = manifest::builtin()?;
    let mut inputs = Vec::new();
    for (path, changed) in files {
        let entry = read(&["--literal-pathspecs", "ls-tree", "-z", tree, "--", path])?;
        if !(entry.starts_with(b"100644 blob ") || entry.starts_with(b"100755 blob ")) {
            continue;
        }
        let bytes = read(&["show", &format!("{tree}:{path}")])?;
        inputs.push(input(path.clone(), bytes, Some(changed.clone()), packs));
    }
    let mut docs = pack_documents(&inputs, choice)?;
    docs.extend(extra);
    let (mut linter, known) = load(docs, &inputs, None)?.expect("no lint deadline");
    // The reviewed tree's config, never the working file.
    let config_entry = read(&[
        "--literal-pathspecs",
        "ls-tree",
        "-z",
        tree,
        "--",
        ".adlc/config.json",
    ])?;
    let config =
        if config_entry.starts_with(b"100644 blob ") || config_entry.starts_with(b"100755 blob ") {
            Some(read(&["show", &format!("{tree}:.adlc/config.json")])?)
        } else {
            None
        };
    let path_ignores = config_ignores(config.as_deref(), &known)?;
    Ok(linter.lint_with(&inputs, &known, &Limits::default(), &path_ignores))
}

/// The lint documents of the built-in packs that own one of `inputs`, as `choice` runs them.
/// The always-on core is not here: [`load`] adds it to every lint, whatever the choice.
fn pack_documents(
    inputs: &[Input],
    choice: &crate::rule_packs::Choice,
) -> Result<Vec<Doc>, PackError> {
    let mut docs = Vec::new();
    for pack in manifest::builtin()? {
        if inputs.iter().any(|i| pack.owns(&i.path)) {
            for check in &pack.static_checks {
                if let Some(file) = &check.lint {
                    docs.extend(document(pack, file, choice)?);
                }
            }
        }
    }
    Ok(docs)
}

/// One file for [`for_choice`]: its path, its bytes and its one-based changed lines. `None`
/// changes every line.
pub type MemoryFile = (String, Vec<u8>, Option<BTreeSet<usize>>);

/// Lint `files` in memory.
/// The built-in lint packs run as `choice` runs them, and the always-on core runs on every
/// file. It reads no repository and no config, so a vector can state the result of one pack
/// choice alone.
pub fn for_choice(
    files: &[MemoryFile],
    choice: &crate::rule_packs::Choice,
) -> Result<Report, PackError> {
    let packs = manifest::builtin()?;
    let inputs: Vec<Input> = files
        .iter()
        .map(|(path, bytes, changed)| input(path.clone(), bytes.clone(), changed.clone(), packs))
        .collect();
    let docs = pack_documents(&inputs, choice)?;
    let (mut linter, known) = load(docs, &inputs, None)?.expect("no lint deadline");
    Ok(linter.lint_with(&inputs, &known, &Limits::default(), &[]))
}

/// The rules that `choice` turns off in a built-in lint pack that owns one of `paths`. The
/// review packet names them, so reviewers see each check that did not run.
pub fn off_for_paths<'a>(
    choice: &'a crate::rule_packs::Choice,
    paths: &[&str],
) -> Result<Vec<&'a crate::rule_packs::RuleOff>, PackError> {
    let packs = manifest::builtin()?;
    Ok(choice
        .off
        .iter()
        .filter(|entry| {
            let pack = entry.rule.split_once('/').map_or("", |(pack, _)| pack);
            packs.iter().any(|owner| {
                format!("{}-lint", owner.id) == pack && paths.iter().any(|path| owner.owns(path))
            })
        })
        .collect())
}

/// How to accept a finding of `rule` in `path`: an `adlc-lint-ignore` comment in the file's
/// comment syntax, or a `lint.ignore` entry for a JSON file, which cannot hold a comment.
fn ignore_hint(path: &str, rule: &str) -> String {
    let review = "A reviewer reads each ignore, and it raises the `lint-ignore` signal.";
    let name = path.rsplit('/').next().unwrap_or(path);
    let extension = name
        .rsplit_once('.')
        .map_or(name, |(_, extension)| extension)
        .to_ascii_lowercase();
    let (open, close) = match extension.as_str() {
        "json" => {
            return format!(
                "To accept a safe finding in a JSON file, add a `lint.ignore` entry for `{rule}` \
                 with a reason to `.adlc/config.json`. {review}"
            );
        }
        "py" | "rb" | "sh" | "bash" | "zsh" | "yml" | "yaml" | "toml" | "r" | "pl" | "ps1"
        | "dockerfile" | "makefile" | "env" | "cfg" | "conf" | "gitignore" => ("#", ""),
        "sql" | "lua" | "hs" => ("--", ""),
        "md" | "html" | "htm" | "xml" | "svg" => ("<!--", " -->"),
        "clj" | "el" | "lisp" | "ini" => (";", ""),
        _ => ("//", ""),
    };
    format!(
        "To accept a safe finding, put `{open} adlc-lint-ignore {rule} -- <reason>{close}` on or \
         above its line. {review}"
    )
}

/// The `static-checks` refusal text of `report`, or `None` when it holds no error.
pub fn failure(report: &Report) -> Option<String> {
    if let Some(path) = &report.cut {
        return Some(format!("adlc-lint did not finish checking `{path}`."));
    }
    let findings: Vec<_> = report
        .findings
        .iter()
        .filter(|f| f.severity == Severity::Error)
        .collect();
    if findings.is_empty() {
        return None;
    }
    let mut lines = vec!["adlc-lint failed:".into()];
    lines.extend(findings.iter().take(50).map(|f| {
        format!(
            "{}:{}:{} [{}] {} Fix: {}",
            f.path, f.line, f.column, f.rule, f.message, f.fix
        )
    }));
    if findings.len() > 50 {
        lines.push(format!("and {} more", findings.len() - 50));
    }
    // An ignore cannot suppress these engine rules, so they get no hint. A secret finding comes
    // first, so the secret line below can point at the hint.
    let hint = findings
        .iter()
        .find(|f| f.rule.starts_with("secret-"))
        .or_else(|| {
            findings
                .iter()
                .find(|f| !matches!(f.rule.as_str(), "ignore-needs-reason" | "lint-incomplete"))
        });
    if let Some(f) = hint {
        lines.push(ignore_hint(&f.path, &f.rule));
    }
    if findings.iter().any(|f| f.rule.starts_with("secret-")) {
        lines.push(
            "Never rewrite a value only to avoid a scan. Do not split, join or encode it. \
             For a synthetic test value, use that ignore, or ask the owner."
                .into(),
        );
    }
    Some(lines.join("\n"))
}

#[cfg(test)]
mod tests {
    #[test]
    fn builtin_rule_ids_load_once_and_include_every_pack_and_engine_id() {
        let first = super::builtin_ids().unwrap();
        assert!(std::ptr::eq(first, super::builtin_ids().unwrap()));
        for id in adlc_lint::ENGINE_IDS {
            assert!(first.contains(*id), "{id}");
        }
        assert!(first.contains("code-from-string"));
    }
}
