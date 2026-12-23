//! The packages that hold or may read a changed file that is not a source file of the test
//! command's pack (contract §11.1, "Related test selection", "Rust changes", "Data files").
//! The core then selects the tests of these packages itself, and asks an agent only when it
//! cannot tell.
use crate::manifest::{self, Pack};
use crate::mutation::related::{Why, nearest_package};
use std::{
    collections::{BTreeMap, BTreeSet},
    fs,
    path::Path,
};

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

/// The packages that hold or may read a changed file. `library` counts with the tested
/// dependents of each package, `tests` counts the package alone, and `every` is true when a
/// Rust file outside every package may read a changed file.
pub(crate) struct Reached {
    /// Package name and folder relative to the repository top, for packages that count with
    /// their tested dependents.
    pub library: BTreeMap<String, String>,
    /// Packages whose changed or reading files are test code only.
    pub tests: BTreeSet<String>,
    /// Whether a Rust file outside every package may read a changed file.
    pub every: bool,
}

/// The canonical repository top, so that path comparisons use one spelling.
pub(crate) fn top_folder(top: &Path) -> std::path::PathBuf {
    top.canonicalize().unwrap_or_else(|_| top.to_path_buf())
}

/// The package whose folder holds `file`: the nearest manifest above it that is not only a
/// workspace manifest, as its folder relative to `top` and its name. `None` when no package
/// holds the file. Any unclear case gives why.
fn holder(
    top: &Path,
    file: &str,
    key: &manifest::PackageKey,
) -> Result<Option<(String, String)>, Why> {
    // Do not rely on Windows canonical paths to verify the no-symlink rule.
    if cfg!(windows) {
        return Err(UNCLEAR_PACKAGE);
    }
    let canonical = top_folder(top);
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
                    return nearest_package(top, file, key)
                        .map(Some)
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

/// Whether `file` is in the `tests` folder of the package in `folder`.
fn in_tests_folder(folder: &str, file: &str) -> bool {
    let prefix = if folder.is_empty() {
        "tests/".to_owned()
    } else {
        format!("{folder}/tests/")
    };
    file.strip_prefix(&prefix)
        .is_some_and(|relative| !relative.is_empty())
}

/// Whether `file`, in the package in `folder`, is a test file of that package: it is under the
/// package's `tests` folder and the package manifest does not name it as a target or its build
/// script. A test-only change counts its package alone.
pub(crate) fn is_package_test(
    top: &Path,
    folder: &str,
    file: &str,
    key: &manifest::PackageKey,
) -> Result<bool, Why> {
    if !in_tests_folder(folder, file) {
        return Ok(false);
    }
    let canonical = top_folder(top);
    let package = canonical.join(folder);
    let manifest = fs::read_to_string(package.join(&key.manifest)).map_err(|_| UNCLEAR_PACKAGE)?;
    let file = crate::module_paths::normalize(&canonical.join(file));
    Ok(!crate::module_paths::manifest_targets_file(
        &package, &manifest, &file,
    ))
}

/// The package name of a changed file when the file is a package test file, for the split of
/// sources from other files. `None` for any other file.
pub(crate) fn test_package(
    top: &Path,
    file: &str,
    key: &manifest::PackageKey,
) -> Result<Option<String>, Why> {
    let Some((folder, name)) = holder(top, file, key)? else {
        return Ok(None);
    };
    is_package_test(top, &folder, file, key).map(|test| test.then_some(name))
}

/// Whether the reader `reader` of `changed` is test code: it is under its package's `tests`
/// folder, or its text reaches the changed file only inside test code. A file that cannot be
/// read counts as library code.
fn reader_is_test(top: &Path, folder: &str, reader: &str, changed: &str) -> Result<bool, Why> {
    if in_tests_folder(folder, reader) {
        return Ok(true);
    }
    let bytes = fs::read(top.join(reader)).map_err(|_| UNCLEAR_PACKAGE)?;
    let text = crate::test_imports::without_test_code(reader, &bytes);
    Ok(!crate::related_reach::reaches(
        reader, &text, changed, false,
    ))
}

/// The Rust files that include `target`, found with Git before the path rules read them, as
/// each includer's path and text.
fn includers(top: &Path, pack: &Pack, target: &str) -> Result<Vec<(String, String)>, Why> {
    let name = Path::new(target)
        .file_name()
        .and_then(std::ffi::OsStr::to_str)
        .ok_or(READERS_INCOMPLETE)?;
    let out = crate::changes::git(
        top,
        &["grep", "-l", "-z", "-I", "--untracked", "-F", "-e", name],
    )
    .map_err(|_| READERS_INCOMPLETE)?;
    if !out.status.success() && out.status.code() != Some(1) {
        return Err(READERS_INCOMPLETE);
    }
    let own = top.join(target);
    let module = Path::new(target)
        .file_stem()
        .and_then(std::ffi::OsStr::to_str)
        .unwrap_or("");
    let mut candidates: Vec<&str> = std::str::from_utf8(&out.stdout)
        .unwrap_or_default()
        .split_terminator('\0')
        .filter(|path| *path != target && pack.owns(path) && !path.starts_with(".adlc/"))
        .collect();
    candidates.sort_unstable();
    candidates.dedup();
    let mut found = Vec::new();
    for candidate in candidates {
        let bytes = fs::read(top.join(candidate)).map_err(|_| READERS_INCOMPLETE)?;
        let text = String::from_utf8_lossy(&bytes).into_owned();
        if crate::module_paths::rust_includes_exact(&top.join(candidate), &text, &own, module) {
            found.push((candidate.to_owned(), text));
        }
    }
    Ok(found)
}

/// The packages that hold or may read the changed files `data`, which are no source files of
/// `pack` (contract §11.1, "Rust changes"): the package whose folder holds a file, and the
/// package of each source file that may read one by its path, at build or run time. Test-only
/// files and test-only readers count their package alone; the crates that include a test-only
/// file with `#[path]` or `include!`, transitively, count too.
pub(crate) fn packages(
    top: &Path,
    pack: &Pack,
    key: &manifest::PackageKey,
    build_files: &[String],
    data: &[String],
) -> Result<Reached, Why> {
    let mut reached = Reached {
        library: BTreeMap::new(),
        tests: BTreeSet::new(),
        every: false,
    };
    if data.is_empty() {
        return Ok(reached);
    }
    if build_files.is_empty() {
        return Err(NO_BUILD_FILES);
    }
    let mut follow: Vec<String> = Vec::new();
    for file in data {
        if file.starts_with(".adlc/") {
            return Err(RUN_FILE);
        }
        if adlc_paths::glob::any_match(build_files, file) {
            return Err(BUILD_FILE);
        }
        let Some((folder, name)) = holder(top, file, key)? else {
            continue;
        };
        if is_package_test(top, &folder, file, key)? {
            reached.tests.insert(name);
            if file.ends_with(".rs") {
                follow.push(file.clone());
            }
        } else {
            reached.library.insert(name, folder);
        }
    }
    let found = crate::related_reach::readers(
        top,
        &|path: &str| pack.owns(path) && !path.starts_with(".adlc/"),
        data,
    );
    if found.cap_reached || found.scan_error {
        return Err(READERS_INCOMPLETE);
    }
    for reach in found.reaches {
        let Some((folder, name)) = holder(top, &reach.test, key)? else {
            reached.every = true;
            continue;
        };
        if reader_is_test(top, &folder, &reach.test, &reach.changed)? {
            reached.tests.insert(name);
            if reach.test.ends_with(".rs") {
                follow.push(reach.test);
            }
        } else {
            reached.library.insert(name, folder);
        }
    }
    // Follow compile-time includes of test-only files. A library includer is a library change.
    let mut seen = BTreeSet::new();
    for _ in 0..8 {
        let current: Vec<String> = follow
            .drain(..)
            .filter(|file| seen.insert(file.clone()))
            .collect();
        if current.is_empty() {
            return Ok(reached);
        }
        for target in current {
            for (candidate, text) in includers(top, pack, &target)? {
                let Some((folder, name)) = holder(top, &candidate, key)? else {
                    reached.every = true;
                    continue;
                };
                let is_test = if in_tests_folder(&folder, &candidate) {
                    true
                } else {
                    !crate::related_reach::reaches(
                        &candidate,
                        &crate::test_imports::without_test_code(&candidate, text.as_bytes()),
                        &target,
                        false,
                    )
                };
                if is_test {
                    reached.tests.insert(name);
                    if candidate.ends_with(".rs") {
                        follow.push(candidate);
                    }
                } else {
                    reached.library.insert(name, folder);
                }
            }
        }
    }
    if follow.iter().any(|file| !seen.contains(file)) {
        return Err(READERS_INCOMPLETE);
    }
    Ok(reached)
}
