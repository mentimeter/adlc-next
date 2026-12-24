//! Go test results at `build` (contract §11.1, "Runner results at `build`").
//!
//! `go test -json` reports each test by its package and its name, and never by its file. The
//! core finds the file of a test: the folder of the package comes from the modules that `go`
//! uses, through `go.work` or `go.mod`, and the file is the `*_test.go` file of that folder
//! that declares the test function. The core reads no other file and runs no Go tool.
use crate::test_results::{Case, FileResult, Status};
use serde_json::Value;
use std::{collections::BTreeMap, path::Path};

/// The format of `go test -json`. Only a runner form of a pack names it.
pub const GO_JSON: &str = "go-json";

/// The most bytes of one `go.mod` or test file that the core reads.
const FILE_BYTES: u64 = 4 * 1024 * 1024;

/// The prefixes of the functions that `go test` runs and reports as tests.
const TEST_PREFIXES: [&str; 3] = ["Test", "Example", "Fuzz"];

/// One module that `go` uses: its module path and its folder from the repository top, `""`
/// for the top itself.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Module {
    path: String,
    folder: String,
}

/// `folder` and then `name`, as a path from the repository top.
fn joined(folder: &str, name: &str) -> String {
    if folder.is_empty() {
        name.to_owned()
    } else {
        format!("{folder}/{name}")
    }
}

/// The module path of the `go.mod` in `folder`.
fn module_path(top: &Path, folder: &str) -> Result<String, String> {
    let file = joined(folder, "go.mod");
    let text = read_text(&top.join(&file)).map_err(|error| {
        format!(
            "The core cannot read `{file}` ({error}), so it cannot tell the folder of a Go package."
        )
    })?;
    text.lines()
        .find_map(|line| {
            let line = line.split("//").next().unwrap_or("").trim();
            let path = line.strip_prefix("module")?;
            // `module` must stand alone as a word.
            if !path.starts_with(char::is_whitespace) {
                return None;
            }
            let path = path.trim().trim_matches(['"', '`']);
            (!path.is_empty()).then(|| path.to_owned())
        })
        .ok_or_else(|| {
            format!(
                "`{file}` has no `module` line, so the core cannot tell the folder of a Go package."
            )
        })
}

/// The folder `path` names from `folder`, as a path from the repository top. `None` when it
/// is absolute or leaves the repository.
fn folder_from(folder: &str, path: &str) -> Option<String> {
    if path.starts_with('/') || path.contains('\\') || path.contains(':') {
        return None;
    }
    let mut parts: Vec<&str> = folder.split('/').filter(|part| !part.is_empty()).collect();
    for part in path.split('/') {
        match part {
            "" | "." => {}
            ".." => {
                parts.pop()?;
            }
            part => parts.push(part),
        }
    }
    Some(parts.join("/"))
}

/// The folders that the `use` directives of a `go.work` text name, as written.
fn work_uses(text: &str) -> Vec<String> {
    let mut uses = Vec::new();
    let mut block = false;
    for line in text.lines() {
        let line = line.split("//").next().unwrap_or("").trim();
        let word = |text: &str| text.trim().trim_matches(['"', '`']).to_owned();
        if block {
            if line.starts_with(')') {
                block = false;
            } else if !line.is_empty() {
                uses.push(word(line));
            }
        } else if let Some(rest) = line.strip_prefix("use") {
            let rest = rest.trim();
            if let Some(inner) = rest.strip_prefix('(') {
                block = true;
                let inner = inner.trim();
                if let Some(inner) = inner.strip_suffix(')') {
                    block = false;
                    if !inner.trim().is_empty() {
                        uses.push(word(inner));
                    }
                } else if !inner.is_empty() {
                    uses.push(word(inner));
                }
            } else if !rest.is_empty()
                && line.as_bytes().get(3).is_some_and(u8::is_ascii_whitespace)
            {
                uses.push(word(rest));
            }
        }
    }
    uses
}

/// The modules that `go` uses when it runs in the folder `dir`, `""` for the repository top.
/// As `go` does, the core looks for a `go.work` in `dir` and in each folder above it, up to the
/// top. Without one, it looks for a `go.mod` in the same way. A `go.work` names its modules
/// with its `use` directives.
fn modules(top: &Path, dir: &str) -> Result<Vec<Module>, String> {
    let mut folders = vec![dir.to_owned()];
    let mut parts: Vec<&str> = dir.split('/').filter(|part| !part.is_empty()).collect();
    while parts.pop().is_some() {
        folders.push(parts.join("/"));
    }
    let exists = |file: &str| {
        std::fs::symlink_metadata(top.join(file)).is_ok_and(|meta| meta.file_type().is_file())
    };
    if let Some(work) = folders
        .iter()
        .find(|folder| exists(&joined(folder, "go.work")))
    {
        let file = joined(work, "go.work");
        let text = read_text(&top.join(&file))
            .map_err(|error| format!("The core cannot read `{file}` ({error}), so it cannot tell the folder of a Go package."))?;
        return work_uses(&text)
            .iter()
            .map(|path| {
                let folder = folder_from(work, path).ok_or_else(|| {
                    format!("`{file}` uses the folder `{path}`, which is not inside the repository, so the core cannot tell the folder of a Go package.")
                })?;
                Ok(Module {
                    path: module_path(top, &folder)?,
                    folder,
                })
            })
            .collect();
    }
    let folder = folders
        .iter()
        .find(|folder| exists(&joined(folder, "go.mod")))
        .ok_or_else(|| {
            format!("The core finds no `go.mod` or `go.work` in `{}` or a folder above it, so it cannot tell the folder of a Go package.", if dir.is_empty() { "." } else { dir })
        })?;
    Ok(vec![Module {
        path: module_path(top, folder)?,
        folder: folder.clone(),
    }])
}

/// Whether `go` in the folder `dir` has a module that the core can read, so the core can name
/// the test file of each test that `go test -json` reports.
pub(crate) fn has_module(top: &Path, dir: &str) -> bool {
    modules(top, dir).is_ok_and(|modules| !modules.is_empty())
}

fn read_text(path: &Path) -> Result<String, String> {
    use std::io::Read;
    let meta = std::fs::symlink_metadata(path).map_err(|e| e.to_string())?;
    if !meta.file_type().is_file() {
        return Err("not a regular file".into());
    }
    let mut text = String::new();
    std::fs::File::open(path)
        .map_err(|e| e.to_string())?
        .take(FILE_BYTES)
        .read_to_string(&mut text)
        .map_err(|e| e.to_string())?;
    Ok(text)
}

/// The folder of the package `package` from the repository top, `""` for the top itself. The
/// module with the longest path that holds the package gives the folder.
fn folder(modules: &[Module], package: &str) -> Result<String, String> {
    let (module, rest) = modules
        .iter()
        .filter_map(|module| {
            let rest = if package == module.path {
                ""
            } else {
                package
                    .strip_prefix(module.path.as_str())?
                    .strip_prefix('/')?
            };
            Some((module, rest))
        })
        .max_by_key(|(module, _)| module.path.len())
        .ok_or_else(|| {
            let names: Vec<&str> = modules.iter().map(|module| module.path.as_str()).collect();
            format!(
                "The results name the package `{package}`, which is in no module that `go` uses here (`{}`).",
                names.join("`, `")
            )
        })?;
    if rest.contains('\\')
        || rest.split('/').any(|part| part == "." || part == "..")
        || rest.starts_with('/')
        || rest.ends_with('/')
    {
        return Err(format!(
            "The results name the package `{package}`, which is not a folder inside the repository."
        ));
    }
    Ok(joined(&module.folder, rest))
}

/// The names of the test functions that each `*_test.go` file of `folder` declares, as
/// `(file, names)` in file order.
fn declared(top: &Path, folder: &str) -> Result<Vec<(String, Vec<String>)>, String> {
    let dir = if folder.is_empty() {
        top.to_path_buf()
    } else {
        top.join(folder)
    };
    let mut names: Vec<String> = std::fs::read_dir(&dir)
        .map_err(|e| format!("The core cannot read the package folder `{folder}`: {e}."))?
        .filter_map(Result::ok)
        .filter_map(|entry| entry.file_name().into_string().ok())
        .filter(|name| name.ends_with("_test.go"))
        .collect();
    names.sort();
    names
        .into_iter()
        .map(|name| {
            let path = if folder.is_empty() {
                name
            } else {
                format!("{folder}/{name}")
            };
            let text = read_text(&top.join(&path))
                .map_err(|e| format!("The core cannot read the test file `{path}`: {e}."))?;
            Ok((path, test_functions(&text)))
        })
        .collect()
}

/// The top-level test functions that the text of a `*_test.go` file declares: `Test…`,
/// `Example…` and `Fuzz…`. `TestMain` sets up the package and is no test.
fn test_functions(text: &str) -> Vec<String> {
    text.lines()
        .filter_map(|line| {
            let name = line.strip_prefix("func ")?;
            let end = name.find(|c: char| !(c.is_alphanumeric() || c == '_'))?;
            let (name, rest) = name.split_at(end);
            (rest.starts_with('(')
                && name != "TestMain"
                && TEST_PREFIXES.iter().any(|prefix| name.starts_with(prefix)))
            .then(|| name.to_owned())
        })
        .collect()
}

/// Whether the test file at `path` declares a test, so `go test -json` reports it. A helper
/// file, such as one that holds only fixtures or `TestMain`, declares none. A file that the core
/// cannot read counts as one that declares a test.
pub(crate) fn declares_test(top: &Path, path: &str) -> bool {
    read_text(&top.join(path)).map_or(true, |text| !test_functions(&text).is_empty())
}

/// Read the lines of `go test -json`, and name the test file of each test.
///
/// - Only a test at the top of a package counts. A subtest (`Test/name`) is part of its parent,
///   which fails when a subtest fails.
/// - A test counts by its last `pass`, `fail` or `skip` event. A `fail` stays when the test
///   runs more than once.
/// - A `fail` event of a package with no test name fails every test file of the package: the
///   package did not build, or its `TestMain` failed.
/// - `dir` is the folder where `go` ran, `""` for the repository top. Its modules map each
///   package to a folder ([`modules`]).
/// - The core refuses a line that is not a JSON object, a package outside the modules and a
///   test that no `*_test.go` file of its package declares, or that two of them declare.
pub fn read(text: &str, top: &Path, dir: &str) -> Result<Vec<FileResult>, String> {
    let modules = modules(top, dir)?;
    // `(package, test)` to its status, and the packages that failed as a whole.
    let mut tests: BTreeMap<(String, String), Status> = BTreeMap::new();
    let mut failed: Vec<String> = Vec::new();
    for line in text.lines().filter(|line| !line.trim().is_empty()) {
        let event: Value = serde_json::from_str(line)
            .ok()
            .filter(Value::is_object)
            .ok_or_else(|| {
                let shown: String = line.chars().take(80).collect();
                format!("The results have a line that is not a JSON object from `go test -json`: `{shown}`.")
            })?;
        let (Some(action), Some(package)) = (event["Action"].as_str(), event["Package"].as_str())
        else {
            // A build message, or an event that belongs to no package.
            continue;
        };
        match (event["Test"].as_str(), action) {
            (None, "fail") if !failed.iter().any(|known| known == package) => {
                failed.push(package.to_owned());
            }
            (Some(name), "pass" | "fail" | "skip") if !name.contains('/') => {
                let status = match action {
                    "pass" => Status::Passed,
                    "fail" => Status::Failed,
                    _ => Status::Skipped,
                };
                let key = (package.to_owned(), name.to_owned());
                let rank = |status: Status| match status {
                    Status::Failed => 2,
                    Status::Passed => 1,
                    Status::Skipped => 0,
                };
                match tests.get(&key) {
                    Some(old) if rank(*old) >= rank(status) => {}
                    _ => {
                        tests.insert(key, status);
                    }
                }
            }
            _ => {}
        }
    }
    let mut files: BTreeMap<String, FileResult> = BTreeMap::new();
    let mut folders: BTreeMap<String, Vec<(String, Vec<String>)>> = BTreeMap::new();
    let mut declarations = |package: &str| -> Result<Vec<(String, Vec<String>)>, String> {
        let folder = folder(&modules, package)?;
        if !folders.contains_key(&folder) {
            folders.insert(folder.clone(), declared(top, &folder)?);
        }
        Ok(folders[&folder].clone())
    };
    for package in &failed {
        let declared = declarations(package)?;
        for (path, _) in declared {
            files
                .entry(path.clone())
                .or_insert_with(|| FileResult {
                    file: path,
                    failed: false,
                    cases: Vec::new(),
                    statuses: Vec::new(),
                })
                .failed = true;
        }
    }
    for ((package, name), status) in tests {
        let declared = declarations(&package)?;
        let owners: Vec<&String> = declared
            .iter()
            .filter(|(_, names)| names.contains(&name))
            .map(|(path, _)| path)
            .collect();
        let path = match owners.as_slice() {
            [path] => (*path).clone(),
            [] => {
                return Err(format!(
                    "The results have the test `{name}` of the package `{package}`, and no `*_test.go` file of its folder declares it. The core cannot tell which test file ran it."
                ));
            }
            _ => {
                return Err(format!(
                    "The results have the test `{name}` of the package `{package}`, and more than one `*_test.go` file of its folder declares it. The core cannot tell which test file ran it."
                ));
            }
        };
        let result = files.entry(path.clone()).or_insert_with(|| FileResult {
            file: path.clone(),
            failed: false,
            cases: Vec::new(),
            statuses: Vec::new(),
        });
        result.cases.push(Case {
            name,
            files: vec![path],
            status,
        });
        result.statuses.push(
            match status {
                Status::Passed => "passed",
                Status::Skipped => "skipped",
                Status::Failed => "failed",
            }
            .to_owned(),
        );
    }
    Ok(files.into_values().collect())
}
