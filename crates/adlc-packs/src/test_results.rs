//! Per-test results: proof that each frozen test ran and passed.
//!
//! A pack names its result format in `test.results`. At `build`, the core gives
//! each test command a fresh file path in [`RESULTS_ENV`]. The command writes its
//! results there, and the core reads them with this module. The core reads JUnit
//! XML, TAP and libtest JSON. It refuses any other format. A repository turns
//! a format on for a shipped pack with `test.results` in `.adlc/config.json`.
use crate::{PackError, manifest::Pack, test_record::FrozenFile};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

/// The process setting that names the results file of one test command.
pub const RESULTS_ENV: &str = "ADLC_NEXT_TEST_RESULTS";
/// The tree-ish that a test script narrows its selection from: the round baseline in a
/// feedback round, else the run base (contract §11.1, "Broad tests in CI").
pub const BASE_ENV: &str = "ADLC_TEST_BASE";
/// A run-folder file that names one repository-relative path per line: the frozen and
/// test-first test files that a test script must always run.
pub const FILES_ENV: &str = "ADLC_TEST_FILES";

/// What the results say about one test case.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Status {
    Passed,
    Skipped,
    Failed,
}

/// One test case from a results file.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Case {
    pub name: String,
    /// The paths that the results give for this case, nearest first.
    pub files: Vec<String>,
    pub status: Status,
}

/// Read results in the named format.
pub fn read(format: &str, text: &str) -> Result<Vec<Case>, String> {
    match format {
        "junit" => read_junit(text),
        "tap" => read_tap(text),
        "libtest-json" => read_libtest_json(text),
        JEST_JSON => Ok(read_jest_json(text)?
            .into_iter()
            .flat_map(|file| file.cases)
            .collect()),
        JUNIT_FILE => Ok(read_junit_file(text)?
            .into_iter()
            .flat_map(|file| file.cases)
            .collect()),
        other => Err(format!("The core cannot read `{other}` test results.")),
    }
}

/// Whether the core can read this result format.
pub fn readable(format: &str) -> bool {
    FORMATS.contains(&format)
}

/// The result formats that a pack or a repository can name in `test.results`.
pub const FORMATS: [&str; 3] = ["junit", "tap", "libtest-json"];

/// The format of the JSON reporters of vitest and jest. Only a runner form of a pack names
/// it (contract §11.1, "Runner results at `build`").
pub const JEST_JSON: &str = "jest-json";

/// JUnit XML in which each test case names its test file in a `file` attribute, as pytest
/// writes it with `junit_family=xunit1`. A relative path counts from the folder where the
/// command runs, the repository top. Only a runner form of a pack names it (contract §11.1,
/// "Runner results at `build`").
pub const JUNIT_FILE: &str = "junit-file";

pub use crate::go_results::GO_JSON;

/// Check that every frozen test file has at least one case, and that each of its
/// cases passed. Returns one line for each problem, in frozen path order.
pub fn check(top: &Path, frozen: &[String], cases: &[Case]) -> Vec<String> {
    let top = slashes(&top.to_string_lossy());
    let mut problems = Vec::new();
    for path in frozen {
        let own: Vec<&Case> = cases
            .iter()
            .filter(|case| case.files.iter().any(|file| same(&top, path, file)))
            .collect();
        if own.is_empty() {
            problems.push(format!(
                "`{path}`: no test case in the results names this file, so its tests did not run."
            ));
        }
        for case in own {
            match case.status {
                Status::Passed => {}
                Status::Skipped => problems.push(format!(
                    "`{path}`: test `{}` was skipped or filtered out.",
                    case.name
                )),
                Status::Failed => {
                    problems.push(format!("`{path}`: test `{}` did not pass.", case.name));
                }
            }
        }
    }
    problems
}

/// The frozen test files whose pack names a result format, each with that
/// format. A repository turns a format on for a pack with `chosen`, a map from
/// pack id to format. It replaces the format that the pack names. A deleted
/// frozen test has nothing to run, so it needs no result.
pub fn needed(
    packs: &[Pack],
    chosen: &std::collections::BTreeMap<String, String>,
    frozen: &[FrozenFile],
) -> Vec<(String, String)> {
    frozen
        .iter()
        .filter(|file| file.sha256 != "deleted")
        .filter_map(|file| {
            packs
                .iter()
                .filter(|pack| pack.is_test(&file.path))
                .find_map(|pack| {
                    chosen
                        .get(&pack.id)
                        .cloned()
                        .or_else(|| pack.test.results.clone())
                })
                .map(|format| (file.path.clone(), format))
        })
        .collect()
}

/// Prove from the results files of the test commands that each needed frozen
/// test ran and passed. A missing results file adds no cases.
pub fn prove(top: &Path, needed: &[(String, String)], files: &[PathBuf]) -> Result<(), PackError> {
    let Some((_, format)) = needed.first() else {
        return Ok(());
    };
    let next = format!(
        "Make the test command run every test of test-first, with no filter or skip, and write {format} results to the file that {RESULTS_ENV} names. Then call done."
    );
    let refuse = |problems: Vec<String>| {
        PackError::new(
            format!(
                "The test results do not prove that every test of test-first ran and passed:\n- {}",
                problems.join("\n- ")
            ),
            next.clone(),
        )
        .with_cause("test-failed")
    };
    let mut problems: Vec<String> = needed
        .iter()
        .filter(|(_, own)| !readable(own) || own != format)
        .map(|(path, own)| {
            if readable(own) {
                format!("`{path}`: its pack names `{own}` results, but another test of test-first names `{format}`. Each results file holds one format.")
            } else {
                format!("`{path}`: its pack names `{own}` results, which the core cannot read.")
            }
        })
        .collect();
    if !problems.is_empty() {
        return Err(refuse(problems));
    }
    let mut cases = Vec::new();
    for file in files {
        let text = match read_file(file) {
            Ok(Some(bytes)) => bytes,
            Ok(None) => continue,
            Err(error) => {
                problems.push(error);
                continue;
            }
        };
        let Ok(text) = String::from_utf8(text) else {
            problems.push(format!("`{}` is not UTF-8.", file.display()));
            continue;
        };
        match read(format, &text) {
            Ok(found) => cases.extend(found),
            Err(error) => problems.push(format!("`{}`: {error}", file.display())),
        }
    }
    let frozen: Vec<String> = needed.iter().map(|(path, _)| path.clone()).collect();
    problems.extend(check(top, &frozen, &cases));
    if problems.is_empty() {
        Ok(())
    } else {
        Err(refuse(problems))
    }
}

/// One test command that the core asked for runner results.
pub struct RunnerResults<'a> {
    /// The test command as the repository configures it.
    pub command: &'a str,
    /// The results file that the core named to the runner.
    pub file: &'a Path,
    /// The format that the pack names for the runner.
    pub format: &'a str,
    /// The arguments that the core added, for the next action.
    pub args: &'a str,
    /// The folder where the runner ran, `""` for the repository root.
    pub dir: &'a str,
}

/// One frozen test file that runner results must prove.
pub struct FrozenTest {
    /// The path of the file from the repository top.
    pub path: String,
    /// The indexes of the runs that cover the file.
    pub runs: Vec<usize>,
    /// Whether the file itself, as frozen, holds a focus or skip marker. Only then can one
    /// of its tests have the status `skipped`, `pending` or `todo`.
    pub skip_marker: bool,
    /// For a file with a marker: `Ok` when its frozen bytes skip each of its tests
    /// ([`crate::whole_skip::skips_each_test`]), or else the reason why they do not. Only
    /// then can the file pass with no test that passed.
    pub skips_each_test: Result<(), String>,
}

/// The statuses of a test that did not run and did not fail. A frozen test file that holds
/// a skip marker itself can have such tests.
const NOT_RUN: [&str; 3] = ["skipped", "pending", "todo"];

/// The path of `name` from the repository top, when `name` is an absolute path inside one
/// of `tops`. `\` counts as `/`. A path with a `.` or `..` part is not inside.
fn inside(tops: &[String], name: &str) -> Option<String> {
    let name = slashes(name);
    tops.iter().find_map(|top| {
        let top = top.trim_end_matches('/');
        // Windows tools differ in the case of the drive letter.
        let head = name.get(..top.len())?;
        let same = if cfg!(windows) {
            head.eq_ignore_ascii_case(top)
        } else {
            head == top
        };
        let rest = name[top.len()..].strip_prefix('/')?;
        (same && !rest.is_empty() && rest.split('/').all(|part| !matches!(part, "" | "." | "..")))
            .then(|| rest.to_string())
    })
}

/// The files of one results file by their path from the repository top, or the reason why
/// the core does not accept the file.
fn runner_files(
    top: &Path,
    tops: &[String],
    run: &RunnerResults<'_>,
) -> Result<Vec<(String, FileResult)>, String> {
    let Some((bytes, meta)) = read_file_meta(run.file)? else {
        return Err(
            "the command passed, but the runner wrote no results file, so the core cannot tell which test files ran."
                .into(),
        );
    };
    let started = std::fs::metadata(start_marker(run.file)).and_then(|marker| marker.modified());
    match (started, meta.modified()) {
        (Ok(started), Ok(written)) if written >= started => {}
        (Ok(_), Ok(_)) => {
            return Err(
                "the results file is older than the start of the command, so the results are not the results of this run."
                    .into(),
            );
        }
        _ => {
            return Err(
                "the core cannot read the time of the results file, so it cannot tell that the results are the results of this run."
                    .into(),
            );
        }
    }
    let files = String::from_utf8(bytes)
        .map_err(|_| "The results are not UTF-8.".to_string())
        .and_then(|text| read_runner(run.format, &text, top, run.dir))
        .map_err(|error| format!("the core cannot read the results file of the runner. {error}"))?;
    files
        .into_iter()
        .map(|file| match inside(tops, &file.file).or_else(|| {
            // A `junit-file` path can count from the repository top, where the command runs.
            // A `go-json` path always does: the core made it from the folder of the package.
            (run.format == JUNIT_FILE || run.format == GO_JSON)
                .then(|| relative(&file.file))
                .flatten()
        }) {
            Some(path) => Ok((path, file)),
            None => Err(format!(
                "the results name the test file `{}`, which is not a path inside the repository. So the results are not the results of this run.",
                file.file
            )),
        })
        .collect()
}

/// Prove from runner results that each frozen test file ran and passed (contract §11.1,
/// "Runner results at `build`"). `frozen` names each file with the indexes of the `runs`
/// that cover it.
///
/// Each run needs its results file: a regular file, written after the command started,
/// that holds only test files inside the repository. Each frozen file needs an entry with
/// at least one test in the results of a covering run, and each of its tests passed. One
/// case differs: in a file that holds a skip marker itself, a test can also be `skipped`,
/// `pending` or `todo`. Such a file still needs a test that passed, unless each of its tests
/// did not run and its frozen bytes skip each of its tests.
pub fn prove_runner(
    top: &Path,
    frozen: &[FrozenTest],
    runs: &[RunnerResults<'_>],
) -> Result<(), PackError> {
    if runs.is_empty() {
        return Ok(());
    }
    let mut tops = vec![slashes(&top.to_string_lossy())];
    if let Ok(real) = top.canonicalize() {
        let real = slashes(&real.to_string_lossy());
        // Windows gives a verbatim path. The runners do not.
        let real = real.strip_prefix("//?/").unwrap_or(&real).to_string();
        if !tops.contains(&real) {
            tops.push(real);
        }
    }
    let mut problems = Vec::new();
    // For each run: its files, or `None` when the core does not accept its results file.
    let mut read: Vec<Option<Vec<(String, FileResult)>>> = Vec::new();
    for run in runs {
        match runner_files(top, &tops, run) {
            Ok(files) => read.push(Some(files)),
            Err(error) => {
                problems.push(format!("`{}`: {error}", run.command));
                read.push(None);
            }
        }
    }
    for FrozenTest {
        path,
        runs: covering,
        skip_marker,
        skips_each_test,
    } in frozen
    {
        let results: Vec<&Vec<(String, FileResult)>> = covering
            .iter()
            .filter_map(|index| read.get(*index)?.as_ref())
            .collect();
        if results.is_empty() {
            // The problem of each covering run is in the list already.
            continue;
        }
        let own: Vec<&FileResult> = results
            .iter()
            .flat_map(|files| files.iter())
            .filter(|(file, _)| file == path)
            .map(|(_, result)| result)
            .collect();
        if own.is_empty() {
            problems.push(format!(
                "`{path}`: the runner results hold no entry for this file, so the runner did not run it."
            ));
            continue;
        }
        if own.iter().all(|file| file.cases.is_empty()) {
            problems.push(format!(
                "`{path}`: the runner results hold no test of this file, so none of its tests ran."
            ));
        }
        // A filter from outside can leave every test of a marked file out. So a marked file
        // with no test that passed must skip each of its tests itself. Another status, or
        // no test at all, refuses below or above.
        let statuses: Vec<&str> = own
            .iter()
            .flat_map(|file| file.statuses.iter().map(String::as_str))
            .collect();
        if *skip_marker
            && !statuses.is_empty()
            && statuses.iter().all(|status| NOT_RUN.contains(status))
            && let Err(why) = skips_each_test
        {
            problems.push(format!(
                "`{path}`: no test of this file passed, and the file at test-first does not skip each of its tests: {why}. A skip or focus marker allows tests that did not run only beside a test that passed."
            ));
        }
        for file in own {
            if file.failed {
                problems.push(format!("`{path}`: the runner reports the file as failed."));
            }
            for (case, status) in file.cases.iter().zip(&file.statuses) {
                match case.status {
                    Status::Passed => {}
                    // The frozen file leaves some of its own tests out.
                    Status::Skipped if *skip_marker && NOT_RUN.contains(&status.as_str()) => {}
                    Status::Skipped => problems.push(format!(
                        "`{path}`: test `{}` was skipped or filtered out.",
                        case.name
                    )),
                    Status::Failed => {
                        problems.push(format!("`{path}`: test `{}` did not pass.", case.name));
                    }
                }
            }
        }
    }
    if problems.is_empty() {
        return Ok(());
    }
    let mut args: Vec<&str> = runs.iter().map(|run| run.args).collect();
    args.sort_unstable();
    args.dedup();
    Err(PackError::new(
        format!(
            "The runner results do not prove that every test of test-first ran and passed:\n- {}",
            problems.join("\n- ")
        ),
        format!(
            "Make the test command run every test of test-first again, then call done. Look at what the change does to the runner config (the patterns that include or exclude test files, a test name filter, the projects), to the setup files and to the files that load the tests. Do not change or skip a frozen test. The core adds `{}` to the test command itself and reads the file that the runner writes there, so the change must not send that output to another file. A test can be skipped, pending or todo only when the frozen test file itself holds a skip or focus marker, such as `.skip` or `.todo`. Such a file still needs a test that passed, unless the frozen file skips each of its tests. When the runner of the test command never runs a frozen file, tell the owner: the builder cannot change a frozen test or the test command.",
            args.join("` or `")
        ),
    )
    .with_cause("test-failed"))
}

/// The path from the repository top of the relative path `name`, after `\` becomes `/` and
/// leading `./` parts are removed. A path that starts at a root or a drive, or that has an
/// empty, `.` or `..` part, is not a path from the top.
fn relative(name: &str) -> Option<String> {
    let mut name = slashes(name);
    while let Some(rest) = name.strip_prefix("./") {
        name = rest.to_string();
    }
    let rooted = name.starts_with('/') || name.as_bytes().get(1) == Some(&b':');
    (!rooted && !name.is_empty() && name.split('/').all(|part| !matches!(part, "" | "." | "..")))
        .then_some(name)
}

/// Read runner results in the named format, one entry for each test file.
fn read_runner(format: &str, text: &str, top: &Path, dir: &str) -> Result<Vec<FileResult>, String> {
    match format {
        JEST_JSON => read_jest_json(text),
        JUNIT_FILE => read_junit_file(text),
        GO_JSON => crate::go_results::read(text, top, dir),
        other => Err(format!("The core cannot read `{other}` runner results.")),
    }
}

/// The file whose time marks the start of the command that writes the results file `path`.
/// The core writes it in [`prepare`], in the same folder, so both times come from one clock.
fn start_marker(path: &Path) -> PathBuf {
    path.with_extension("start")
}

/// A fresh folder for the results files of one `build`. The core creates it
/// outside the working tree and removes it when the folder is dropped.
pub struct Folder {
    dir: PathBuf,
}

impl Folder {
    pub fn create() -> Result<Self, PackError> {
        static COUNT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
        let nanos = adlc_base::clock::system_now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |time| time.as_nanos());
        let count = COUNT.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        // scratch: allow, production code; Drop removes this folder.
        let dir = std::env::temp_dir().join(format!(
            "adlc-next-test-results-{}-{nanos}-{count}",
            std::process::id()
        ));
        #[cfg_attr(not(unix), allow(unused_mut))]
        let mut builder = std::fs::DirBuilder::new();
        #[cfg(unix)]
        std::os::unix::fs::DirBuilderExt::mode(&mut builder, 0o700);
        // `create`, not `create_all`: an existing folder is not fresh.
        builder.create(&dir).map_err(|e| {
            PackError::new(
                format!(
                    "Cannot create a fresh test results folder `{}`: {e}.",
                    dir.display()
                ),
                "Make the system temporary folder writable, then call done.",
            )
        })?;
        Ok(Self { dir })
    }

    /// The results file of one test command.
    pub fn file(&self, id: &str) -> PathBuf {
        self.dir.join(format!("{id}.results"))
    }
}

impl Drop for Folder {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

/// Refuse a results path that already exists, also as a symlink, before the
/// command runs. Only the command may create the file.
pub fn prepare(path: &Path) -> Result<(), PackError> {
    match std::fs::symlink_metadata(path) {
        // The time of this file is the start of the command.
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            std::fs::write(start_marker(path), b"").map_err(|e| {
                PackError::new(
                    format!(
                        "Cannot mark the start of the test command beside `{}`: {e}.",
                        path.display()
                    ),
                    "Make the system temporary folder writable, then call done.",
                )
            })
        }
        Err(e) => Err(PackError::new(
            format!("Cannot check the test results path `{}`: {e}.", path.display()),
            "Make the system temporary folder readable, then call done.",
        )),
        Ok(_) => Err(PackError::new(
            format!(
                "The test results file `{}` exists before the test command runs, so its results may not be from this run.",
                path.display()
            ),
            "Stop any other process that writes to the system temporary folder, then call done.",
        )
        .with_cause("test-failed")),
    }
}

/// Read a results file without following a symlink. `None` when it is absent.
fn read_file(path: &Path) -> Result<Option<Vec<u8>>, String> {
    Ok(read_file_meta(path)?.map(|(bytes, _)| bytes))
}

/// Read a results file as [`read_file`] does, with the metadata of the open file.
fn read_file_meta(path: &Path) -> Result<Option<(Vec<u8>, std::fs::Metadata)>, String> {
    let shown = path.display();
    let before = match std::fs::symlink_metadata(path) {
        Ok(meta) => meta,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(format!("Cannot read `{shown}`: {e}.")),
    };
    if !before.file_type().is_file() {
        return Err(format!(
            "`{shown}` is a symlink or not a regular file, so the core does not read it."
        ));
    }
    let mut file = std::fs::File::open(path).map_err(|e| format!("Cannot read `{shown}`: {e}."))?;
    let after = file
        .metadata()
        .map_err(|e| format!("Cannot read `{shown}`: {e}."))?;
    // The path must still be the same regular file that was checked.
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        if (before.dev(), before.ino()) != (after.dev(), after.ino()) {
            return Err(format!("`{shown}` changed while the core opened it."));
        }
    }
    if !after.is_file() {
        return Err(format!("`{shown}` is not a regular file."));
    }
    let mut bytes = Vec::new();
    std::io::Read::read_to_end(&mut file, &mut bytes)
        .map_err(|e| format!("Cannot read `{shown}`: {e}."))?;
    Ok(Some((bytes, after)))
}

fn slashes(path: &str) -> String {
    path.replace('\\', "/")
}

/// A result path names a frozen path only when it is the same path from the
/// repository top. Test commands run from the top. An absolute path inside the
/// repository counts from the top.
fn same(top: &str, frozen: &str, file: &str) -> bool {
    let file = slashes(file);
    let mut file = file.as_str();
    if let Some(rest) = file.strip_prefix(top).and_then(|r| r.strip_prefix('/')) {
        file = rest;
    }
    while let Some(rest) = file.strip_prefix("./") {
        file = rest;
    }
    !file.is_empty() && frozen == file
}

/// Read JUnit XML: `testsuite` and `testcase` elements, with `skipped`,
/// `failure` and `error` children.
pub fn read_junit(text: &str) -> Result<Vec<Case>, String> {
    read_junit_with(text, &["file", "filepath", "classname"], true)
}

/// Read JUnit XML. The paths of a case are its attributes `keys`, in that order, and, with
/// `suites`, the paths of each enclosing `testsuite`, inner suite first.
fn read_junit_with(text: &str, keys: &[&str], suites_count: bool) -> Result<Vec<Case>, String> {
    let mut cases = Vec::new();
    let mut open: Vec<String> = Vec::new();
    let mut suites: Vec<Vec<String>> = Vec::new();
    let mut case: Option<(Case, usize)> = None;
    let mut root = false;
    let mut rest = text.strip_prefix('\u{feff}').unwrap_or(text);
    loop {
        let Some(at) = rest.find('<') else {
            if !rest.trim().is_empty() && open.is_empty() {
                return Err("The results have text after the XML document.".into());
            }
            break;
        };
        if open.is_empty() && !rest[..at].trim().is_empty() {
            return Err("The results have text outside the XML document.".into());
        }
        rest = &rest[at..];
        if let Some(body) = rest.strip_prefix("<!--") {
            rest = after(body, "-->")?;
        } else if let Some(body) = rest.strip_prefix("<![CDATA[") {
            rest = after(body, "]]>")?;
        } else if let Some(body) = rest.strip_prefix("<?") {
            rest = after(body, "?>")?;
        } else if rest.starts_with("<!") {
            return Err(
                "The results have a document type declaration, which the core does not read."
                    .into(),
            );
        } else if let Some(body) = rest.strip_prefix("</") {
            let end = body.find('>').ok_or("The results end inside a tag.")?;
            let name = body[..end].trim();
            if open.pop().as_deref() != Some(name) {
                return Err(format!("The results close `{name}` where it is not open."));
            }
            match name {
                "testsuite" => {
                    suites.pop();
                }
                "testcase" => {
                    if let Some((done, _)) = case.take() {
                        cases.push(done);
                    }
                }
                _ => {}
            }
            rest = &body[end + 1..];
        } else {
            let (name, attributes, closed, tail) = tag(&rest[1..])?;
            rest = tail;
            if open.is_empty() {
                if root {
                    return Err("The results have more than one root element.".into());
                }
                if !matches!(name.as_str(), "testsuites" | "testsuite") {
                    return Err(format!(
                        "The results start with `{name}`, not `testsuites` or `testsuite`, so they are not JUnit XML."
                    ));
                }
                root = true;
            }
            let get = |key: &str| {
                attributes
                    .iter()
                    .find(|(k, _)| k == key)
                    .map(|(_, v)| v.clone())
            };
            match name.as_str() {
                "testsuite" => {
                    let files = [get("file"), get("filepath"), get("name")]
                        .into_iter()
                        .flatten()
                        .collect();
                    if !closed {
                        suites.push(files);
                    }
                }
                "testcase" => {
                    if case.is_some() {
                        return Err("The results put a `testcase` inside another.".into());
                    }
                    let mut files: Vec<String> = keys.iter().filter_map(|key| get(key)).collect();
                    if suites_count {
                        for suite in suites.iter().rev() {
                            files.extend(suite.iter().cloned());
                        }
                    }
                    let found = Case {
                        name: get("name").unwrap_or_default(),
                        files,
                        status: Status::Passed,
                    };
                    if closed {
                        cases.push(found);
                    } else {
                        case = Some((found, open.len()));
                    }
                }
                "skipped" | "failure" | "error" => {
                    // Only a direct child of a test case sets its status.
                    if let Some((found, _)) = case.as_mut().filter(|(_, d)| *d + 1 == open.len()) {
                        found.status = match (found.status, name.as_str()) {
                            (Status::Failed, _) | (_, "failure" | "error") => Status::Failed,
                            _ => Status::Skipped,
                        };
                    }
                }
                _ => {}
            }
            if !closed {
                open.push(name);
            }
        }
    }
    if let Some(name) = open.last() {
        return Err(format!("The results end before `{name}` closes."));
    }
    if !root {
        return Err("The results hold no XML element.".into());
    }
    Ok(cases)
}

/// Read TAP (version 13 or 14): test points `ok` and `not ok`, with the `SKIP`
/// and `TODO` directives, `# Subtest:` names and YAML blocks. TAP has no file
/// field, so the paths of a case come from a `file` or `location` key in its YAML
/// block, then its description, then the enclosing `# Subtest:` names. The core
/// refuses a missing version line, `Bail out!`, and a plan that does not match the
/// test points of its level.
pub fn read_tap(text: &str) -> Result<Vec<Case>, String> {
    let text = text.strip_prefix('\u{feff}').unwrap_or(text);
    let mut lines = text.lines().filter(|line| !line.trim().is_empty());
    let version = lines.next().unwrap_or_default().trim();
    if !matches!(version, "TAP version 13" | "TAP version 14") {
        return Err("The results do not start with `TAP version 13` or `TAP version 14`, so they are not TAP.".into());
    }
    let mut cases: Vec<Case> = Vec::new();
    // Per indent: the `# Subtest:` name, the count of points and the plan.
    let mut subtests: BTreeMap<usize, String> = BTreeMap::new();
    let mut levels: BTreeMap<usize, (usize, Option<usize>)> = BTreeMap::new();
    let mut yaml_of: Option<usize> = None;
    let mut in_yaml = false;
    for line in lines {
        let indent = line.len() - line.trim_start().len();
        let body = line.trim();
        if in_yaml {
            if body == "..." {
                in_yaml = false;
            } else if let Some(case) = yaml_of.and_then(|at| cases.get_mut(at))
                && let Some((_, value)) = body
                    .split_once(':')
                    .filter(|(key, _)| matches!(*key, "file" | "location"))
            {
                case.files.insert(0, tap_location(value));
            }
            continue;
        }
        if body == "---" {
            in_yaml = yaml_of.is_some();
            continue;
        }
        if body.starts_with("Bail out!") {
            return Err("The results hold `Bail out!`, so the test run stopped early.".into());
        }
        if let Some(name) = body.strip_prefix("# Subtest:") {
            subtests.retain(|at, _| *at < indent);
            subtests.insert(indent, name.trim().to_owned());
            continue;
        }
        if let Some(plan) = body.strip_prefix("1..") {
            let count = plan
                .split(|c: char| c.is_whitespace() || c == '#')
                .next()
                .and_then(|n| n.parse::<usize>().ok())
                .ok_or("The results have a plan line that is not `1..N`.")?;
            levels.entry(indent).or_default().1 = Some(count);
            continue;
        }
        let Some((ok, rest)) = body
            .strip_prefix("not ok")
            .map(|r| (false, r))
            .or_else(|| body.strip_prefix("ok").map(|r| (true, r)))
            .filter(|(_, r)| r.is_empty() || r.starts_with(char::is_whitespace))
        else {
            continue;
        };
        // A point at this indent closes every deeper group.
        close_levels(&mut levels, indent + 1)?;
        levels.entry(indent).or_default().0 += 1;
        let rest = rest.trim_start();
        let rest = rest
            .trim_start_matches(|c: char| c.is_ascii_digit())
            .trim_start();
        let rest = rest.strip_prefix('-').unwrap_or(rest).trim_start();
        let (description, directive) = split_directive(rest);
        let directive = directive.to_ascii_lowercase();
        // `SKIP`, `SKIPPED` and `TODO` all mean the test did not prove its code.
        let skipped = directive.starts_with("skip") || directive.starts_with("todo");
        let mut files = vec![description.to_owned()];
        files.extend(subtests.range(..indent).rev().map(|(_, name)| name.clone()));
        cases.push(Case {
            name: description.to_owned(),
            files,
            status: match (ok, skipped) {
                (false, false) => Status::Failed,
                (_, true) => Status::Skipped,
                (true, false) => Status::Passed,
            },
        });
        yaml_of = Some(cases.len() - 1);
    }
    if in_yaml {
        return Err("The results end inside a YAML block.".into());
    }
    close_levels(&mut levels, 0)?;
    Ok(cases)
}

/// Check and drop the groups at this indent or deeper. Each needs a plan that
/// matches its count of test points.
fn close_levels(
    levels: &mut BTreeMap<usize, (usize, Option<usize>)>,
    from: usize,
) -> Result<(), String> {
    let closing: Vec<usize> = levels.range(from..).map(|(at, _)| *at).collect();
    for at in closing {
        let (count, plan) = levels.remove(&at).unwrap_or_default();
        match plan {
            Some(plan) if plan == count => {}
            Some(plan) => {
                return Err(format!(
                    "The results plan {plan} test points but hold {count}, so they are cut short or changed."
                ));
            }
            None => return Err("The results have test points with no plan line `1..N`.".into()),
        }
    }
    Ok(())
}

/// Split a description from its directive at the first `#` with no `\` before it.
fn split_directive(text: &str) -> (&str, &str) {
    let mut previous = ' ';
    for (at, c) in text.char_indices() {
        if c == '#' && previous != '\\' {
            return (text[..at].trim_end(), text[at + 1..].trim());
        }
        previous = c;
    }
    (text.trim_end(), "")
}

/// A path from a YAML `file` or `location` value: no quotes, no `file://`, and no
/// trailing `:line:column`.
fn tap_location(value: &str) -> String {
    let value = value.trim().trim_matches(|c| c == '\'' || c == '"');
    let mut value = value.strip_prefix("file://").unwrap_or(value);
    for _ in 0..2 {
        match value.rsplit_once(':') {
            Some((head, tail)) if !tail.is_empty() && tail.bytes().all(|b| b.is_ascii_digit()) => {
                value = head;
            }
            _ => break,
        }
    }
    value.to_owned()
}

/// Read libtest JSON, one JSON object on each line. Stable Rust needs
/// `-Z unstable-options` for it. A `test` event with `ok`, `ignored`, `failed`
/// or `timeout` ends a case. The core reads the path of a case from its `file`
/// or `source_path` field, which libtest does not write. The core refuses a line
/// that is not JSON, a test that starts and does not end, and a suite that does
/// not end or has another count of tests than it announced.
pub fn read_libtest_json(text: &str) -> Result<Vec<Case>, String> {
    let text = text.strip_prefix('\u{feff}').unwrap_or(text);
    let mut cases = Vec::new();
    // The open suite: its announced count and the names that started and did not end.
    let mut suite: Option<(usize, usize, Vec<String>)> = None;
    let mut any = false;
    for line in text.lines().filter(|line| !line.trim().is_empty()) {
        let value: serde_json::Value = serde_json::from_str(line)
            .map_err(|_| "The results have a line that is not a JSON object.".to_owned())?;
        let (Some(kind), Some(event)) = (
            value.get("type").and_then(|v| v.as_str()),
            value.get("event").and_then(|v| v.as_str()),
        ) else {
            return Err("The results have a JSON line with no `type` and `event`.".into());
        };
        any = true;
        match (kind, event) {
            ("suite", "started") => {
                if suite.is_some() {
                    return Err("The results start a suite inside another.".into());
                }
                let count = value
                    .get("test_count")
                    .and_then(|v| v.as_u64())
                    .and_then(|n| usize::try_from(n).ok())
                    .ok_or("The results start a suite with no `test_count`.")?;
                suite = Some((count, 0, Vec::new()));
            }
            ("suite", _) => {
                let (count, ended, open) = suite
                    .take()
                    .ok_or("The results end a suite that did not start.")?;
                if let Some(name) = open.first() {
                    return Err(format!(
                        "The results start test `{name}` and do not end it."
                    ));
                }
                if count != ended {
                    return Err(format!(
                        "The results announce {count} tests in a suite but end {ended}."
                    ));
                }
            }
            ("test", _) => {
                let (_, ended, open) = suite
                    .as_mut()
                    .ok_or("The results have a test event outside a suite.")?;
                let name = value
                    .get("name")
                    .and_then(|v| v.as_str())
                    .ok_or("The results have a test event with no `name`.")?;
                if event == "started" {
                    open.push(name.to_owned());
                    continue;
                }
                let at = open
                    .iter()
                    .position(|started| started == name)
                    .ok_or_else(|| format!("The results end test `{name}` that did not start."))?;
                open.remove(at);
                *ended += 1;
                let files = ["file", "source_path"]
                    .iter()
                    .filter_map(|key| value.get(*key).and_then(|v| v.as_str()))
                    .map(String::from)
                    .collect();
                cases.push(Case {
                    name: name.to_owned(),
                    files,
                    status: match event {
                        "ok" => Status::Passed,
                        "ignored" => Status::Skipped,
                        _ => Status::Failed,
                    },
                });
            }
            _ => {}
        }
    }
    if !any {
        return Err("The results hold no libtest JSON.".into());
    }
    if suite.is_some() {
        return Err("The results end before the last suite ends.".into());
    }
    Ok(cases)
}

/// The failed test files of a runner results file, by path from the repository top, sorted
/// and unique. The core refuses a failed file that names no failed test, such as a file that
/// did not load, because it cannot tell which test of it the rerun must include.
pub(crate) fn failed_files(top: &Path, text: &str, format: &str) -> Result<Vec<String>, String> {
    let files = read_runner(format, text, top, "")?;
    let mut tops = vec![slashes(&top.to_string_lossy())];
    if let Ok(real) = top.canonicalize() {
        let real = slashes(&real.to_string_lossy());
        let real = real.strip_prefix("//?/").unwrap_or(&real).to_string();
        if !tops.contains(&real) {
            tops.push(real);
        }
    }
    let mut failed = Vec::new();
    for file in files {
        let has_failed = file.failed || file.cases.iter().any(|case| case.status == Status::Failed);
        if !has_failed {
            continue;
        }
        if !file.cases.iter().any(|case| case.status == Status::Failed) {
            return Err(format!(
                "the runner reports the file `{}` as failed without naming a failed test in it.",
                file.file
            ));
        }
        let path = inside(&tops, &file.file).ok_or_else(|| {
            format!(
                "the results name the test file `{}`, which is not a path inside the repository.",
                file.file
            )
        })?;
        failed.push(path);
    }
    failed.sort();
    failed.dedup();
    Ok(failed)
}

/// One test file from runner results.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FileResult {
    /// The path that the runner gives for the file.
    pub file: String,
    /// Whether the runner reports the file itself as failed.
    pub failed: bool,
    pub cases: Vec<Case>,
    /// The status of each case as the runner writes it, in the order of `cases`.
    pub statuses: Vec<String>,
}

/// Read the JSON that the vitest `json` reporter and `jest --json` write: one object with
/// `testResults`, a list of test files. Each file has its path in `name` and its tests in
/// `assertionResults`. A test passed only when its `status` is `passed`. `failed` did not
/// pass. Any other status, such as `skipped`, `pending`, `todo` or `disabled`, was skipped.
/// The core refuses text that is not this JSON.
pub fn read_jest_json(text: &str) -> Result<Vec<FileResult>, String> {
    let text = text.strip_prefix('\u{feff}').unwrap_or(text);
    let value: serde_json::Value =
        serde_json::from_str(text).map_err(|_| "The results are not JSON.".to_owned())?;
    let files = value
        .get("testResults")
        .and_then(|files| files.as_array())
        .ok_or("The results have no `testResults` list.")?;
    files
        .iter()
        .map(|file| {
            let name = file
                .get("name")
                .and_then(|name| name.as_str())
                .filter(|name| !name.is_empty())
                .ok_or("The results have a test file with no `name`.")?;
            let tests = file
                .get("assertionResults")
                .and_then(|tests| tests.as_array())
                .ok_or_else(|| {
                    format!("The results have no `assertionResults` list for `{name}`.")
                })?;
            let mut statuses = Vec::new();
            let cases = tests
                .iter()
                .map(|test| {
                    let status = test
                        .get("status")
                        .and_then(|status| status.as_str())
                        .ok_or_else(|| {
                            format!("The results have a test of `{name}` with no `status`.")
                        })?;
                    let title = ["fullName", "title"]
                        .iter()
                        .filter_map(|key| test.get(*key).and_then(|title| title.as_str()))
                        .find(|title| !title.is_empty())
                        .unwrap_or_default();
                    statuses.push(status.to_owned());
                    Ok(Case {
                        name: title.to_owned(),
                        files: vec![name.to_owned()],
                        status: match status {
                            "passed" => Status::Passed,
                            "failed" => Status::Failed,
                            _ => Status::Skipped,
                        },
                    })
                })
                .collect::<Result<Vec<Case>, String>>()?;
            Ok(FileResult {
                file: name.to_owned(),
                failed: file.get("status").and_then(|status| status.as_str()) == Some("failed"),
                cases,
                statuses,
            })
        })
        .collect()
}

/// Read JUnit XML in which each test case names its file in a `file` attribute, one entry
/// for each file, in the order of their first case. pytest writes it with
/// `junit_family=xunit1`. A case with a `failure` or `error` child did not pass, and a case
/// with a `skipped` child was skipped: pytest reports an expected failure (`xfail`) so. A
/// collection or import error of a test file is a case of that file with an `error`. The core
/// refuses a case with no `file` attribute, because it cannot tell which file ran it.
pub fn read_junit_file(text: &str) -> Result<Vec<FileResult>, String> {
    let mut files: Vec<FileResult> = Vec::new();
    for case in read_junit_with(text, &["file"], false)? {
        let Some(file) = case.files.first().cloned() else {
            return Err(format!(
                "The results have the test case `{}` with no `file` attribute, so the core cannot tell which test file ran it.",
                case.name
            ));
        };
        let status = match case.status {
            Status::Passed => "passed",
            Status::Skipped => "skipped",
            Status::Failed => "failed",
        };
        let at = match files.iter().position(|entry| entry.file == file) {
            Some(at) => at,
            None => {
                files.push(FileResult {
                    file,
                    failed: false,
                    cases: Vec::new(),
                    statuses: Vec::new(),
                });
                files.len() - 1
            }
        };
        files[at].cases.push(case);
        files[at].statuses.push(status.to_owned());
    }
    Ok(files)
}

fn after<'a>(text: &'a str, end: &str) -> Result<&'a str, String> {
    text.find(end)
        .map(|at| &text[at + end.len()..])
        .ok_or_else(|| format!("The results end before `{end}`."))
}

type Tag<'a> = (String, Vec<(String, String)>, bool, &'a str);

/// Read a start tag after its `<`: the name, attributes, whether it closes
/// itself, and the text after it.
fn tag(text: &str) -> Result<Tag<'_>, String> {
    let name_end = text
        .find(|c: char| c.is_whitespace() || c == '>' || c == '/')
        .ok_or("The results end inside a tag.")?;
    let name = &text[..name_end];
    if name.is_empty() {
        return Err("The results have a tag with no name.".into());
    }
    let mut rest = &text[name_end..];
    let mut attributes = Vec::new();
    loop {
        rest = rest.trim_start();
        if let Some(tail) = rest.strip_prefix("/>") {
            return Ok((name.into(), attributes, true, tail));
        }
        if let Some(tail) = rest.strip_prefix('>') {
            return Ok((name.into(), attributes, false, tail));
        }
        let eq = rest
            .find('=')
            .ok_or_else(|| format!("The results have a broken attribute in `{name}`."))?;
        let key = rest[..eq].trim();
        if key.is_empty() || key.contains(|c: char| c.is_whitespace() || c == '>' || c == '<') {
            return Err(format!("The results have a broken attribute in `{name}`."));
        }
        let value = rest[eq + 1..].trim_start();
        let quote = value
            .chars()
            .next()
            .filter(|c| matches!(c, '"' | '\''))
            .ok_or_else(|| format!("The results have an unquoted attribute in `{name}`."))?;
        let value = &value[1..];
        let end = value
            .find(quote)
            .ok_or("The results end inside an attribute.")?;
        attributes.push((key.into(), unescape(&value[..end])?));
        rest = &value[end + 1..];
    }
}

fn unescape(text: &str) -> Result<String, String> {
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(at) = rest.find('&') {
        out.push_str(&rest[..at]);
        let end = rest[at..]
            .find(';')
            .ok_or("The results have a broken character reference.")?;
        let entity = &rest[at + 1..at + end];
        let ch = match entity {
            "lt" => '<',
            "gt" => '>',
            "amp" => '&',
            "quot" => '"',
            "apos" => '\'',
            _ => entity
                .strip_prefix("#x")
                .or_else(|| entity.strip_prefix("#X"))
                .map(|hex| u32::from_str_radix(hex, 16))
                .or_else(|| entity.strip_prefix('#').map(str::parse::<u32>))
                .and_then(Result::ok)
                .and_then(char::from_u32)
                .ok_or_else(|| format!("The results have an unknown reference `&{entity};`."))?,
        };
        out.push(ch);
        rest = &rest[at + end + 1..];
    }
    out.push_str(rest);
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_statuses_and_paths() {
        let cases = read_junit(
            r#"<?xml version="1.0"?>
<!-- a comment -->
<testsuites name="vitest">
  <testsuite name="tests/a.test.ts">
    <testcase classname="tests/a.test.ts" name="adds &amp; keeps"/>
    <testcase classname="tests/a.test.ts" name="skips"><skipped/></testcase>
    <testcase classname="tests/a.test.ts" name="fails"><failure message="x"><![CDATA[<boom>]]></failure></testcase>
    <testcase name="errs" file="./tests/b.test.ts"><system-out>ok</system-out><error/></testcase>
  </testsuite>
</testsuites>"#,
        )
        .unwrap();
        let statuses: Vec<_> = cases.iter().map(|c| (c.name.as_str(), c.status)).collect();
        assert_eq!(
            statuses,
            [
                ("adds & keeps", Status::Passed),
                ("skips", Status::Skipped),
                ("fails", Status::Failed),
                ("errs", Status::Failed),
            ]
        );
        assert_eq!(cases[3].files, ["./tests/b.test.ts", "tests/a.test.ts"]);
    }

    #[test]
    fn refuses_text_that_is_not_junit() {
        for text in [
            "",
            "running 1 test",
            "<html></html>",
            "<testsuites><testsuite></testsuites>",
            "<testsuites>",
            "<testsuite/><testsuite/>",
            "<!DOCTYPE x><testsuites/>",
            "<testsuites a=b/>",
        ] {
            assert!(read_junit(text).is_err(), "{text}");
        }
    }

    #[test]
    fn jest_json_reads_each_file_and_the_status_of_each_test() {
        let files = read_jest_json(
            r#"{"numTotalTests":5,"testResults":[
  {"name":"/repo/src/a.test.ts","status":"passed","assertionResults":[
    {"title":"adds","fullName":"sum adds","status":"passed"},
    {"title":"skips","fullName":"sum skips","status":"skipped"},
    {"title":"waits","fullName":"","status":"pending"},
    {"title":"later","status":"todo"},
    {"fullName":"sum breaks","status":"failed"}]},
  {"name":"/repo/src/b.test.js","status":"failed","assertionResults":[]}
]}"#,
        )
        .unwrap();
        assert_eq!(files.len(), 2);
        assert_eq!(files[0].file, "/repo/src/a.test.ts");
        assert!(!files[0].failed);
        let cases: Vec<_> = files[0]
            .cases
            .iter()
            .map(|case| (case.name.as_str(), case.status))
            .collect();
        assert_eq!(
            cases,
            [
                ("sum adds", Status::Passed),
                ("sum skips", Status::Skipped),
                ("waits", Status::Skipped),
                ("later", Status::Skipped),
                ("sum breaks", Status::Failed),
            ]
        );
        assert_eq!(files[0].cases[0].files, ["/repo/src/a.test.ts"]);
        assert!(files[1].failed && files[1].cases.is_empty());
        // The general reader gives the same cases.
        assert_eq!(read(JEST_JSON, r#"{"testResults":[]}"#), Ok(Vec::new()));
        // A repository cannot name this format in `test.results`: only a runner form does.
        assert!(!readable(JEST_JSON));
    }

    #[test]
    fn jest_json_refuses_text_that_is_not_the_json_of_the_reporter() {
        for text in [
            "",
            "Test Files  1 passed (1)",
            "[]",
            "{}",
            r#"{"testResults":{}}"#,
            r#"{"testResults":[{"status":"passed","assertionResults":[]}]}"#,
            r#"{"testResults":[{"name":"","assertionResults":[]}]}"#,
            r#"{"testResults":[{"name":"/repo/a.test.ts"}]}"#,
            r#"{"testResults":[{"name":"/repo/a.test.ts","assertionResults":[{"title":"adds"}]}]}"#,
            r#"{"testResults":[{"name":"/repo/a.test.ts","assertionResults":[{"status":1}]}]}"#,
            r#"{"testResults":[]} trailing"#,
        ] {
            assert!(read_jest_json(text).is_err(), "{text}");
        }
    }

    #[test]
    fn inside_accepts_only_an_absolute_path_below_a_top() {
        let tops = ["/repo".to_string(), "/private/repo/".to_string()];
        let path = |name: &str| inside(&tops, name);
        assert_eq!(
            path("/repo/src/a.test.ts").as_deref(),
            Some("src/a.test.ts")
        );
        assert_eq!(
            path(r"\repo\src\a.test.ts").as_deref(),
            Some("src/a.test.ts")
        );
        assert_eq!(
            path("/private/repo/a.test.ts").as_deref(),
            Some("a.test.ts")
        );
        for outside in [
            "src/a.test.ts",
            "./src/a.test.ts",
            "/repo",
            "/repo/",
            "/repo-copy/src/a.test.ts",
            "/elsewhere/repo/src/a.test.ts",
            "/repo/../elsewhere/a.test.ts",
            "/repo/src/./a.test.ts",
            "/repo//src/a.test.ts",
            "",
        ] {
            assert_eq!(path(outside), None, "{outside}");
        }
    }

    #[test]
    fn matches_paths_from_the_top_or_a_folder() {
        let top = "/repo";
        assert!(!same(top, "web/tests/a.test.ts", "tests/a.test.ts"));
        assert!(same(top, "tests/a.test.ts", "/repo/tests/a.test.ts"));
        assert!(same(top, "tests/a.test.ts", r".\tests\a.test.ts"));
        assert!(!same(top, "tests/a.test.ts", "a.test.ts.bak"));
        assert!(!same(top, "tests/aa.test.ts", "a.test.ts"));
        assert!(!same(top, "tests/a.test.ts", "/elsewhere/tests/a.test.ts"));
        assert!(!same(top, "tests/a.test.ts", ""));
    }
}
