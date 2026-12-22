//! The packages that hold or may read a changed file that is not a source file of the test
//! command's pack (contract §11.1, "Related test selection", "Rust changes", "Data files").
//! The core then selects the tests of these packages itself, and asks an agent only when it
//! cannot tell.
use crate::manifest::{self, Pack};
use crate::mutation::related::Why;
use std::{collections::BTreeSet, fs, path::Path};

/// Why a changed file gives no package command because it can change how the packages build.
const BUILD_FILE: Why = "the file can change how the packages build";
/// Why a changed file in the folder of the core gives no package command.
const RUN_FILE: Why = "the file is in the .adlc folder";
/// Why a changed file that is not a source file gives no package command when the pack does not
/// name its build files.
const NO_BUILD_FILES: Why =
    "the file is no source file of the pack, and the pack names no build files";
/// Why the core cannot tell which package holds or reads a changed file.
const UNCLEAR_PACKAGE: Why = "the core cannot read the package that holds or reads the file";
/// Why a scan for the source files that read a changed file is incomplete.
const READERS_INCOMPLETE: Why = "the core cannot read every source file that may read the file";

/// The package whose folder holds `file`: the nearest manifest above it that is not only a
/// workspace manifest. `None` when no package holds the file. Any unclear case gives why.
fn holder(top: &Path, file: &str, key: &manifest::PackageKey) -> Result<Option<String>, Why> {
    // Do not rely on Windows canonical paths to verify the no-symlink rule.
    if cfg!(windows) {
        return Err(UNCLEAR_PACKAGE);
    }
    let canonical = top.canonicalize().map_err(|_| UNCLEAR_PACKAGE)?;
    let mut dir = Path::new(file).parent();
    while let Some(folder) = dir {
        let path = canonical.join(folder).join(&key.manifest);
        match fs::symlink_metadata(&path) {
            Ok(meta) if meta.is_file() => {
                let text = fs::read_to_string(&path).map_err(|_| UNCLEAR_PACKAGE)?;
                // Only a manifest with a workspace table and no line of the package table
                // holds no package. A line counts without its spaces.
                let table = &key.table;
                let starts = [
                    format!("[{table}]"),
                    format!("[{table}."),
                    format!("{table}."),
                    format!("{table}="),
                ];
                let lines: Vec<String> = text
                    .lines()
                    .map(|line| line.chars().filter(|c| !c.is_whitespace()).collect())
                    .collect();
                let workspace_only = lines.iter().any(|line| line.starts_with("[workspace]"))
                    && !lines
                        .iter()
                        .any(|line| starts.iter().any(|start| line.starts_with(start.as_str())));
                if !workspace_only {
                    return crate::mutation::related::nearest_package(top, file, key)
                        .map(|(_, name)| Some(name))
                        .ok_or(UNCLEAR_PACKAGE);
                }
            }
            Ok(_) => return Err(UNCLEAR_PACKAGE),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
            Err(_) => return Err(UNCLEAR_PACKAGE),
        }
        dir = folder.parent();
    }
    Ok(None)
}

/// The packages that hold or may read the changed files `data`, which are no source files of
/// `pack` (contract §11.1, "Rust changes"): the package whose folder holds a file, and the
/// package of each source file that may read one by its path, at build or run time. `true`
/// when a source file outside every package may read one: then every tested package counts.
pub(crate) fn packages(
    top: &Path,
    pack: &Pack,
    key: &manifest::PackageKey,
    build_files: &[String],
    data: &[String],
) -> Result<(BTreeSet<String>, bool), Why> {
    let mut packages = BTreeSet::new();
    if data.is_empty() {
        return Ok((packages, false));
    }
    if build_files.is_empty() {
        return Err(NO_BUILD_FILES);
    }
    for file in data {
        if file.starts_with(".adlc/") {
            return Err(RUN_FILE);
        }
        if adlc_paths::glob::any_match(build_files, file) {
            return Err(BUILD_FILE);
        }
        packages.extend(holder(top, file, key)?);
    }
    let found = crate::related_reach::readers(
        top,
        &|path: &str| pack.owns(path) && !path.starts_with(".adlc/"),
        data,
    );
    if found.cap_reached || found.scan_error {
        return Err(READERS_INCOMPLETE);
    }
    let mut every = false;
    for reach in found.reaches {
        // A source file outside every package builds only into a package that names it by a
        // path, and the core does not follow that path back.
        match holder(top, &reach.test, key)? {
            Some(name) => {
                packages.insert(name);
            }
            None => every = true,
        }
    }
    Ok((packages, every))
}
