//! Embedded rule documents and trusted inputs for static checks and review.
use crate::{
    PackError,
    changes::ChangeSnapshot,
    manifest::{self, Pack},
};
use adlc_lint::{COMMON_RULES, Doc, ENGINE_IDS, Grammar, Input, Limits, Linter};
pub use adlc_lint::{Report, Severity};
use std::{collections::BTreeSet, path::Path, process::Stdio};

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

pub(crate) fn document(pack: &Pack, file: &str) -> Result<Doc, PackError> {
    Ok(Doc {
        source: format!("{}/{file}", pack.id),
        text: std::str::from_utf8(asset(pack, file)?)
            .map_err(|e| error(e.to_string()))?
            .into(),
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
    })
}

fn load(mut docs: Vec<Doc>, inputs: &[Input]) -> Result<(Linter, BTreeSet<String>), PackError> {
    docs.push(Doc {
        source: "common".into(),
        text: COMMON_RULES.into(),
        files: vec!["**".into()],
        grammars: vec![],
    });
    // Include ids of inactive and replaced checks without loading their grammars.
    let mut known: BTreeSet<String> = ENGINE_IDS.iter().map(|id| (*id).into()).collect();
    for pack in manifest::builtin()? {
        for check in &pack.static_checks {
            if let Some(file) = &check.lint {
                let data: serde_json::Value =
                    serde_json::from_slice(asset(pack, file)?).map_err(|e| error(e.to_string()))?;
                for rule in data["rules"].as_array().into_iter().flatten() {
                    let id = rule["id"]
                        .as_str()
                        .ok_or_else(|| error("A built-in lint rule needs an id."))?;
                    known.insert(id.into());
                }
            }
        }
    }
    let linter = Linter::load_for(docs, inputs).map_err(|e| PackError::new(e.message, e.next))?;
    known.extend(linter.ids());
    Ok((linter, known))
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
    run_files(top, snapshot, docs, &snapshot.paths.clone())
}

pub(crate) fn run_files(
    top: &Path,
    snapshot: &mut ChangeSnapshot<'_>,
    docs: Vec<Doc>,
    paths: &[String],
) -> Result<Report, PackError> {
    let packs = manifest::builtin()?;
    let mut inputs = Vec::new();
    'files: for path in paths {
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
        let changed = snapshot.changed_lines(path)?;
        let bytes = std::fs::read(top.join(path)).map_err(|e| {
            PackError::new(
                format!("Cannot read `{path}` for lint: {e}."),
                "Make the changed file readable, then call done.",
            )
        })?;
        let renamed_from = snapshot.renamed_from(path, &bytes)?;
        let mut input = input(path.clone(), bytes, changed, packs);
        input.renamed_from = renamed_from.map(|from| {
            let test = packs.iter().any(|pack| pack.is_test(&from));
            (from, test)
        });
        inputs.push(input);
    }
    let (mut linter, known) = load(docs, &inputs)?;
    Ok(linter.lint(&inputs, &known, &Limits::default()))
}

/// Read the reviewed object tree, never a working file or a run-folder report.
pub fn for_review(
    top: &Path,
    tree: &str,
    files: &[(String, BTreeSet<usize>)],
) -> Result<Report, PackError> {
    if ![40, 64].contains(&tree.len()) || !tree.bytes().all(|b| b.is_ascii_hexdigit()) {
        return Err(PackError::new(
            "Invalid lint review tree.",
            "Restore the review tree and retry done.",
        ));
    }
    let read = |args: &[&str]| -> Result<Vec<u8>, PackError> {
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
    let mut docs = Vec::new();
    for pack in packs {
        if inputs.iter().any(|i| pack.owns(&i.path)) {
            for check in &pack.static_checks {
                if let Some(file) = &check.lint {
                    docs.push(document(pack, file)?);
                }
            }
        }
    }
    let (mut linter, known) = load(docs, &inputs)?;
    Ok(linter.lint(&inputs, &known, &Limits::default()))
}

pub(crate) fn failure(report: &Report) -> Option<String> {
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
    Some(lines.join("\n"))
}
