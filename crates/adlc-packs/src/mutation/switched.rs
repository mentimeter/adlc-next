//! The switched build: every mutant of the change is built once into a private copy of the
//! source, each behind a switch (contract, "Mutation: switched build"). A mutant is then one
//! test run with the switch set. Anything unclear runs the classic way: the core writes the
//! mutant into the source and the full command decides.
use super::*;
use adlc_mutator::{DecidedBy, Reach, SwitchVars};
use std::collections::BTreeSet;

/// Every switch name starts with this. A lint rule refuses it in test files.
pub(crate) const NAME_PREFIX: &str = "ADLC_SWITCH_";
/// The most syntax checks of the switched copy for one cache key.
pub(crate) const MAX_CHECKS: u64 = 4;
/// The most calls that the end of the time may cut in one stage of a command.
pub(crate) const MAX_CUTS: u64 = 2;
/// Output above this size may be cut, so it cannot be read as a whole list.
const OUTPUT: usize = 8 * 1024 * 1024;
/// The value of the active file with the switch off and reach records on.
const RECORD: &str = "0";
/// The value of the active file with the switch off and no records.
const OFF: &str = "";
/// The value of the active file while workers run: each process reads its worker's value.
pub(crate) const WORKERS: &str = "workers";
/// The end of the name of the variable that holds a worker's value.
const WORKER_VALUE: &str = "_ON";

fn limits(id: &str, timeout: Duration) -> Limits {
    Limits {
        kind: Kind::Baseline,
        id: id.into(),
        timeout,
        tail_bytes: OUTPUT,
        log: None,
        git_config: Default::default(),
    }
}

/// The folders and files of the switched build inside the mutation state folder.
#[derive(Debug, Clone)]
pub(crate) struct Layout {
    /// The folder that the pack's `env` names as `{dir}`.
    pub dir: PathBuf,
    /// The private copy of the source.
    pub copy: PathBuf,
    /// The folder of one switch name: the active file and the reach records.
    pub switch: PathBuf,
}

/// The start of the name of a switched folder in the system temporary folder.
const TEMP_PREFIX: &str = super::switched_folder::PREFIX;

/// Whether a part of `path` names a Git folder, such as `.git` or `repo.git`, as the
/// write guard reads it.
fn names_git_folder(path: &Path) -> bool {
    path.components().any(|part| {
        part.as_os_str().to_str().is_none_or(|part| {
            let part = part.trim_end_matches(['.', ' ']).to_ascii_lowercase();
            part == ".git" || part.ends_with(".git")
        })
    })
}

/// The folder of the copy, its build and its switches. A run's state is in the Git folder,
/// and the write guard and some test runners treat every path under a Git folder as Git's
/// own. So a test of the copy that writes in its build's temporary folder is refused there.
/// Then the folder is in the system temporary folder, named from the state folder.
pub(crate) fn work_dir(state: &Path) -> PathBuf {
    if !names_git_folder(state) {
        return state.join("switched");
    }
    let digest = Sha256::digest(state.as_os_str().as_encoded_bytes());
    let name = adlc_evidence::lower_hex(&digest);
    // scratch: allow: the step builds the switched copy here at run time, not a test folder; the passed step removes it.
    let temp = std::env::temp_dir();
    // The real place, such as `/private/var` for `/var` on macOS: the tests of the copy then
    // see no link above their own folders, as in the checkout.
    let temp = temp.canonicalize().unwrap_or(temp);
    temp.join(format!("{TEMP_PREFIX}{}", &name[..16]))
}

/// The switched folder of a call of the checkout `top` whose mutation state is `state`,
/// with the kept folder's lease when the call uses it. A run's state under a Git folder uses
/// the kept folder of the checkout; a concurrent call of the same checkout that holds its
/// lock gets a cold folder of its own for this call instead. A state outside a Git folder,
/// such as one of a local test, stays in `state/switched`.
pub(crate) fn copy_dir(top: &Path, state: &Path) -> (PathBuf, Option<crate::kept_folder::Lease>) {
    if !names_git_folder(state) {
        return (state.join("switched"), None);
    }
    if let Some(mut lease) = crate::kept_folder::acquire(top) {
        let dir = lease.root.join(crate::kept_folder::SWITCHED_DIR);
        let Some(fresh) = crate::kept_folder::ensure_private_dir(&dir) else {
            drop(lease);
            return (work_dir(state), None);
        };
        if fresh {
            lease.fresh = true;
        }
        let recorded = state
            .parent()
            .ok_or_else(|| std::io::Error::other("no run folder"))
            .and_then(|run_dir| {
                fs::create_dir_all(run_dir)?;
                adlc_evidence::write_atomic(
                    &run_dir.join(super::switched_folder::RECORD),
                    format!("{}\n", json!({"path": dir})).as_bytes(),
                )
                .map_err(std::io::Error::other)
            });
        if recorded.is_ok() {
            return (dir, Some(lease));
        }
    }
    (work_dir(state), None)
}

/// Whether a call of `prepared` on `mutants` can build a switched copy.
pub(crate) fn has_switch(prepared: &related::Prepared, mutants: &[Mutant]) -> bool {
    mutants
        .iter()
        .any(|mutant| prepared.switch.contains_key(&mutant.file))
}

impl Layout {
    fn new(dir: &Path, name: &str) -> Self {
        Self {
            copy: dir.join("src"),
            switch: dir.join(name),
            dir: dir.to_path_buf(),
        }
    }
    fn active(&self) -> PathBuf {
        self.switch.join("active")
    }
    /// The file of the processes that did not find their worker's value.
    pub(crate) fn stray(&self) -> PathBuf {
        self.switch.join("stray")
    }
    fn reach(&self, token: &str) -> PathBuf {
        self.switch.join("reach").join(token)
    }
    /// The file that names the test unit that runs alone in the reach map. It is empty at
    /// any other time.
    fn unit(&self) -> PathBuf {
        self.switch.join("unit")
    }
    /// Names the unit that runs now for a process without the variable of its unit, or no
    /// unit with an empty value.
    fn set_unit(&self, token: &str) -> Result<(), PackError> {
        adlc_evidence::write_atomic(&self.unit(), token.as_bytes()).map_err(|e| {
            error(format!(
                "Cannot name the test unit of the switched build's reach map: {e}."
            ))
        })
    }
    /// Sets the active mutant for the processes that start next.
    pub(crate) fn set_active(&self, value: &str) -> Result<(), PackError> {
        adlc_evidence::write_atomic(&self.active(), value.as_bytes()).map_err(|e| {
            error(format!(
                "Cannot set the active mutant of the switched build: {e}."
            ))
        })
    }
}

fn record_path(state: &Path) -> PathBuf {
    state.join("switched.json")
}

/// The saved stages of `key`, or an empty record.
pub(crate) fn load_record(state: &Path, key: &str) -> Value {
    fs::read(record_path(state))
        .ok()
        .and_then(|bytes| serde_json::from_slice::<Value>(&bytes).ok())
        .filter(|record| record["key"] == key && !key.is_empty())
        .unwrap_or(Value::Null)
}

fn save_record(state: &Path, record: &Value) -> Result<(), PackError> {
    fs::create_dir_all(state).map_err(|e| error(e.to_string()))?;
    adlc_evidence::write_atomic(&record_path(state), format!("{record}\n").as_bytes()).map_err(
        |e| {
            error(format!(
                "Cannot save the stages of the switched build: {e}."
            ))
        },
    )
}

/// A name that no test can know: it is chosen now, from the system's random hash keys.
fn random_name() -> String {
    use std::hash::{BuildHasher, Hasher};
    let mut hasher = std::collections::hash_map::RandomState::new().build_hasher();
    hasher.write_u128(
        adlc_base::clock::system_now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |time| time.as_nanos()),
    );
    format!("{NAME_PREFIX}{:016X}", hasher.finish())
}

/// The folder as template text. A character with a meaning in the source text of a
/// language, such as a quote or a brace, cannot stand in a switch.
fn plain_dir(path: &Path) -> Option<String> {
    let text = path.to_str()?.replace('\\', "/");
    text.chars()
        .all(|c| !c.is_control() && !"\"'`\\{}$".contains(c))
        .then_some(text)
}

/// The full command of a file's mutants, with what selects its test units.
#[derive(Debug, Clone)]
pub(crate) struct Full<'a> {
    pub command: &'a str,
    /// The kept options at the end of the command.
    pub keep: &'a [String],
    /// The words before the form's arguments, when the mutant has a related plan.
    pub prefix: Option<&'a [String]>,
    pub form: &'a manifest::Switch,
    /// For a selected command without a related form: the words that select the units of
    /// its parts, and whether the tests that are no unit run too.
    pub kept: Option<&'a super::kept_switch::KeptFull>,
}

impl Full<'_> {
    /// The command that runs only the units that `words` select. With the form's `files`,
    /// `words` are test files and replace the form's arguments. Otherwise they follow the
    /// full command, before its kept options.
    pub(crate) fn select(&self, words: &[String]) -> Option<String> {
        let Some(files) = &self.form.files else {
            return coverage::with_words(self.command, self.keep, words);
        };
        if words.is_empty() || words.iter().any(|word| word.starts_with('-')) {
            return None;
        }
        let mut command = self.prefix?.to_vec();
        for word in files {
            if word == "{files}" {
                for file in words {
                    command.push(related::literal(file)?);
                }
            } else {
                command.push(related::literal(word)?);
            }
        }
        command.extend(self.keep.iter().cloned());
        Some(command.join(" "))
    }

    /// The command that builds and lists the units. For a selected command without a related
    /// form, only the units that its parts select.
    fn list(&self) -> Option<String> {
        let targets = self.kept.map_or(&[][..], |kept| kept.targets.as_slice());
        if self.form.list.is_empty() && targets.is_empty() {
            return Some(self.command.to_owned());
        }
        let words = [targets, self.form.list.as_slice()].concat();
        coverage::with_words(self.command, self.keep, &words)
    }

    /// Whether the full command runs tests that are no unit, which the form's `rest` words
    /// run. A selected command whose parts each select their units runs none.
    fn has_rest(&self) -> bool {
        self.kept.is_none_or(|kept| kept.rest)
    }
}

/// The full command of a file's mutants, as for covering tests. A form with `files` needs
/// the file's related plan.
fn base<'a>(prepared: &'a related::Prepared, selected: &'a str, file: &str) -> Option<Full<'a>> {
    let form = prepared.switch.get(file)?;
    if let Some(kept) = prepared.kept.get(file) {
        return Some(Full {
            command: &kept.command,
            keep: &kept.keep,
            prefix: None,
            form,
            kept: Some(kept),
        });
    }
    let full = match prepared.related.get(file) {
        Some(command) => {
            let plan = prepared.plans.get(file)?;
            Full {
                command,
                keep: &plan.keep,
                prefix: Some(&plan.prefix),
                form,
                kept: None,
            }
        }
        None => Full {
            command: selected,
            keep: &[],
            prefix: None,
            form,
            kept: None,
        },
    };
    (full.form.files.is_none() || full.prefix.is_some()).then_some(full)
}

/// The test units that the list command printed, as the words that select each. With the
/// form's `files`, each test file of the runner's whole, passing report is a unit.
pub(crate) fn units(form: &manifest::Switch, output: &str) -> Vec<Vec<String>> {
    if form.files.is_some() {
        return test_report::passed_files(output)
            .into_iter()
            .flatten()
            .filter(|file| {
                // A file of a named project cannot be run by its path alone.
                file.project.is_none()
                    && !file.file.starts_with('-')
                    && !file.file.contains(['\0', '\r', '\n'])
            })
            .map(|file| vec![file.file])
            .collect();
    }
    let mut found: Vec<Vec<String>> = Vec::new();
    for line in output.lines() {
        let Ok(value) = serde_json::from_str::<Value>(line.trim()) else {
            continue;
        };
        let (Some(_), Some(kind), Some(name)) = (
            value["executable"].as_str(),
            value["target"]["kind"][0].as_str(),
            value["target"]["name"].as_str(),
        ) else {
            continue;
        };
        if value["profile"]["test"] != true {
            continue;
        }
        let Some(words) = form.units.get(kind) else {
            continue;
        };
        if name.is_empty() || name.starts_with('-') || name.contains(['\0', '\r', '\n']) {
            continue;
        }
        let select = words
            .iter()
            .map(|word| if word == "{name}" { name } else { word }.to_owned())
            .collect::<Vec<_>>();
        if !found.contains(&select) {
            found.push(select);
        }
    }
    found
}

/// The names of the tests that a passed run reports: with the form's `files`, the test
/// files of the runner's whole report, and otherwise the passed-test lines.
fn passed_names(
    form: &manifest::Switch,
    ran: &command::Ran,
    watched: command::Watched,
) -> Option<BTreeSet<String>> {
    if !ran.passed() {
        return None;
    }
    if form.files.is_some() {
        return test_report::passed_files(&ran.tail).map(|files| {
            files
                .into_iter()
                .filter(|file| file.project.is_none())
                .map(|file| file.file)
                .collect()
        });
    }
    (!watched.failed).then_some(watched.passed)
}

/// One line of a reach record.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Line {
    number: u64,
    /// The name of the thread that reached the switch. Empty for a thread without a name.
    test: String,
    program: String,
}

/// The lines of a reach file. A line is `<number>\t<thread name>\t<program>`, or, without a
/// tab, `<number> <program>` with no thread name. `None` when the file holds a line without
/// a number, or no whole last line, so a part of it may be lost.
fn lines(path: &Path) -> Option<Vec<Line>> {
    let text = match fs::read(path) {
        Ok(bytes) => String::from_utf8(bytes).ok()?,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Some(Vec::new()),
        Err(_) => return None,
    };
    if !text.is_empty() && !text.ends_with('\n') {
        return None;
    }
    text.lines()
        .map(|line| {
            let (number, test, program) = match line.split_once('\t') {
                Some((number, rest)) => {
                    let (test, program) = rest.split_once('\t')?;
                    (number, test, program)
                }
                None => {
                    let (number, program) = line.split_once(' ').unwrap_or((line, ""));
                    (number, "", program)
                }
            };
            Some(Line {
                number: number.parse::<u64>().ok()?,
                test: test.to_owned(),
                program: program.to_owned(),
            })
        })
        .collect()
}

/// The records of a reach file: each mutant number with the program that reached it. `None`
/// as for [`lines`].
fn reached(path: &Path) -> Option<BTreeSet<(u64, String)>> {
    Some(
        lines(path)?
            .into_iter()
            .map(|line| (line.number, line.program))
            .collect(),
    )
}

/// True when `name` is a test that `passed` names. A test runner names the thread of each
/// test after the test, and a passed-test line may add words after the name, such as
/// ` - should panic`. `main` is the first thread of any program, so it never names a test.
pub(crate) fn names_test(name: &str, passed: &BTreeSet<String>) -> bool {
    !name.is_empty()
        && name != "main"
        && passed.iter().any(|test| {
            test.strip_prefix(name)
                .is_some_and(|rest| rest.is_empty() || rest.starts_with(' '))
        })
}

fn numbers_of(records: &BTreeSet<(u64, String)>) -> BTreeSet<u64> {
    records.iter().map(|(number, _)| *number).collect()
}

/// The text without colour codes. A tool can colour its output, and the codes are no part
/// of the text.
fn without_colour(output: &str) -> String {
    let mut plain = String::new();
    let mut chars = output.chars();
    while let Some(c) = chars.next() {
        if c == '\u{1b}' {
            for next in chars.by_ref() {
                if next.is_ascii_alphabetic() {
                    break;
                }
            }
        } else {
            plain.push(c);
        }
    }
    plain
}

/// The start of a failed command's output for a note: at most 40 lines and 4000 characters.
fn output_start(output: &str) -> String {
    without_colour(output)
        .lines()
        .filter(|line| !line.trim().is_empty())
        .take(40)
        .collect::<Vec<_>>()
        .join("\n")
        .chars()
        .take(4000)
        .collect()
}

/// The most characters of a failed run's output that the record keeps.
const FAILURE_TAIL: usize = 4000;
/// The most failed tests that the record names. A unit with more failed tests is not
/// retried.
const MAX_FAILED: usize = 20;

/// The end of a failed command's output for the record: its last lines without colour, at
/// most [`FAILURE_TAIL`] characters.
fn output_end(output: &str) -> String {
    let plain = without_colour(output);
    let lines = plain
        .lines()
        .filter(|line| !line.trim().is_empty())
        .collect::<Vec<_>>();
    let mut kept = Vec::new();
    let mut size = 0;
    for line in lines.iter().rev() {
        size += line.chars().count() + 1;
        if size > FAILURE_TAIL {
            break;
        }
        kept.push(*line);
    }
    kept.reverse();
    kept.join("\n")
}

/// The tests that the failed-test lines of `output` name, in order and without repeats.
fn failed_tests(stop: Option<&manifest::StopAt>, output: &str) -> Vec<String> {
    let Some(stop) = stop else {
        return Vec::new();
    };
    let mut names = Vec::new();
    for line in without_colour(output).lines() {
        if let Some(name) = stop.failed_name(line.strip_suffix('\r').unwrap_or(line))
            && !names.iter().any(|known| known == name)
        {
            names.push(name.to_owned());
        }
    }
    names
}

/// What the record keeps of a test run that did not pass: its exit, the tests that it names
/// as failed, at most [`MAX_FAILED`], and the end of its output.
fn failure_of(stop: Option<&manifest::StopAt>, ran: &command::Ran) -> Value {
    let exit = match ran.exit {
        Exit::Code(code) => json!(code),
        Exit::Signal => json!("signal"),
        Exit::TimedOut => json!("timeout"),
    };
    let failed = failed_tests(stop, &ran.tail);
    json!({
        "exit": exit,
        "failedTests": failed.iter().take(MAX_FAILED).collect::<Vec<_>>(),
        "moreFailed": failed.len().saturating_sub(MAX_FAILED),
        "tail": output_end(&ran.tail),
    })
}

/// The words that run only the `failed` tests of a unit, from the pack's `stopAt.alone`
/// words. `None` when a name cannot stand as one plain word.
fn retry_words(stop: &manifest::StopAt, failed: &[String]) -> Option<String> {
    let mut words = Vec::new();
    for word in &stop.alone {
        if word == "{test}" {
            for name in failed {
                words.push(related::literal(name)?);
            }
        } else {
            words.push(related::literal(word)?);
        }
    }
    Some(words.join(" "))
}

/// The failed tests of a failure record, for a note: ` Failed tests: a, b.` or nothing.
fn failed_text(failure: &Value) -> String {
    let names = failure["failedTests"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
        .collect::<Vec<_>>();
    if names.is_empty() {
        return String::new();
    }
    let more = failure["moreFailed"].as_u64().unwrap_or(0);
    let more = if more > 0 {
        format!(" and {more} more")
    } else {
        String::new()
    };
    format!(" Failed tests: {}{more}.", names.join(", "))
}

/// The file, line and column of an error's place: `<file>:<line>:<column>` or
/// `<file>(<line>,<column>)`.
fn place(head: &str) -> Option<(&str, usize, usize)> {
    if let Some((file, at)) = head
        .strip_suffix(')')
        .and_then(|head| str::rsplit_once(head, '('))
    {
        let (number, column) = at.split_once(',')?;
        return Some((file, number.parse().ok()?, column.parse().ok()?));
    }
    let mut parts = str::rsplitn(head, 3, ':');
    let column = parts.next()?.parse::<usize>().ok()?;
    let number = parts.next()?.parse::<usize>().ok()?;
    Some((parts.next()?, number, column))
}

/// The files and lines of the errors in the output of the syntax check. A line counts when
/// `marker` follows `<file>:<line>:<column>` or `<file>(<line>,<column>)`.
#[cfg(test)]
#[cfg_attr(not(unix), allow(dead_code))]
pub(crate) fn error_lines(output: &str, marker: &str, copy: &Path) -> BTreeSet<(String, usize)> {
    error_places(output, marker, copy)
        .into_iter()
        .map(|(file, line, _)| (file, line))
        .collect()
}

/// The files, lines and columns of the errors in the output of the syntax check. A line
/// counts when `marker` follows `<file>:<line>:<column>` or `<file>(<line>,<column>)`.
pub(crate) fn error_places(
    output: &str,
    marker: &str,
    copy: &Path,
) -> BTreeSet<(String, usize, usize)> {
    let plain = without_colour(output);
    plain
        .lines()
        .filter_map(|line| {
            let (head, _) = line.trim_start().split_once(marker)?;
            let (file, number, column) = place(head)?;
            let file = file.replace('\\', "/");
            let file = Path::new(&file)
                .strip_prefix(copy)
                .ok()
                .and_then(Path::to_str)
                .map_or(file.clone(), str::to_owned);
            Some((
                file.strip_prefix("./").unwrap_or(&file).to_owned(),
                number,
                column,
            ))
        })
        .collect()
}

/// The switches that an error at `line` and `column` belongs to: the innermost switch that
/// holds the place, or else every switch on that line. Column 0 is outside every switch.
pub(crate) fn switches_at(
    sites: &[adlc_mutator::Site],
    line: usize,
    column: usize,
) -> Vec<&adlc_mutator::Site> {
    let on_line = sites
        .iter()
        .filter(|site| (site.lines.0..=site.lines.1).contains(&line))
        .collect::<Vec<_>>();
    if column == 0 {
        return on_line;
    }
    let holds = |site: &&&adlc_mutator::Site| {
        (line > site.lines.0 || column >= site.columns.0)
            && (line < site.lines.1 || column < site.columns.1)
    };
    // Nested switches lie inside each other, so the innermost one starts last.
    match on_line
        .iter()
        .filter(holds)
        .max_by_key(|site| (site.lines.0, site.columns.0))
    {
        Some(innermost) => vec![innermost],
        None => on_line,
    }
}

/// The Git-visible files of `top`, without the run data: in `.adlc/`, only the files that
/// Git tracks, such as the repository settings. Folders and unsafe paths are left out.
fn visible_files(top: &Path) -> Result<Vec<(String, fs::Metadata)>, String> {
    let listed = changes::visible_paths(top).map_err(|e| e.message)?;
    let tracked = changes::tracked_paths(top).map_err(|e| e.message)?;
    let tracked = tracked
        .split(|b| *b == 0)
        .filter(|p| p.starts_with(b".adlc/"))
        .collect::<BTreeSet<_>>();
    let mut files = Vec::new();
    for path in listed.split(|b| *b == 0).filter(|p| !p.is_empty()) {
        let run_data = path.starts_with(b".adlc/") && !tracked.contains(path);
        let path = std::str::from_utf8(path).map_err(|_| "a path is not UTF-8".to_owned())?;
        if run_data
            || path.contains('\\')
            || path.split('/').any(|part| ["", ".", ".."].contains(&part))
        {
            continue;
        }
        let Ok(meta) = fs::symlink_metadata(top.join(path)) else {
            continue;
        };
        if meta.is_dir() {
            continue;
        }
        files.push((path.to_owned(), meta));
    }
    files.sort_by(|a, b| a.0.cmp(&b.0));
    Ok(files)
}

/// Makes `copy` hold the Git-visible files of `top`, without the run data. A file that
/// already has the same bytes keeps its time, so a later build does not start over. `true`
/// when a file of `top` had to be written, linked or given new permissions. Removing a file
/// that `top` does not list is no change.
fn sync_copy(
    top: &Path,
    copy: &Path,
    skip: &BTreeSet<&str>,
    packs: &[Pack],
) -> Result<bool, String> {
    let files = visible_files(top)?;
    // The installed folders of the packs are links to the builder's, as in a
    // worker copy.
    let paths = files
        .iter()
        .map(|(path, _)| path.clone())
        .collect::<Vec<_>>();
    let shared = parallel::shared_folders(top, &paths, packs);
    let mut wanted = BTreeSet::new();
    let mut changed = false;
    fs::create_dir_all(copy).map_err(|e| e.to_string())?;
    for (path, meta) in &files {
        let path = path.as_str();
        let from = top.join(path);
        let to = copy.join(path);
        wanted.insert(path.to_owned());
        if skip.contains(path) {
            continue;
        }
        if let Some(parent) = to.parent() {
            fs::create_dir_all(parent).map_err(|e| e.to_string())?;
        }
        if meta.file_type().is_symlink() {
            let target = fs::read_link(&from).map_err(|e| e.to_string())?;
            if fs::read_link(&to).ok().as_ref() == Some(&target) {
                continue;
            }
            let _ = fs::remove_file(&to);
            #[cfg(unix)]
            {
                changed = true;
                std::os::unix::fs::symlink(&target, &to).map_err(|e| e.to_string())?;
                continue;
            }
            #[cfg(not(unix))]
            return Err(format!("`{path}` is a symbolic link"));
        }
        let bytes = fs::read(&from).map_err(|e| format!("cannot read `{path}`: {e}"))?;
        changed |=
            write_if_changed(&to, &bytes).map_err(|e| format!("cannot copy `{path}`: {e}"))?;
        if fs::metadata(&to).map(|now| now.permissions()).ok().as_ref() != Some(&meta.permissions())
        {
            changed = true;
            fs::set_permissions(&to, meta.permissions()).map_err(|e| e.to_string())?;
        }
    }
    if let Some(missing) = skip.iter().find(|file| !wanted.contains(**file)) {
        return Err(format!("Git does not list the mutated file `{missing}`"));
    }
    let kept = shared
        .iter()
        .map(|folder| folder.at.clone())
        .collect::<BTreeSet<_>>();
    remove_others(copy, copy, &wanted, &kept).map_err(|e| e.to_string())?;
    let top = top.canonicalize().map_err(|e| e.to_string())?;
    parallel::link_shared(&top, copy, &shared)
        .map_err(|e| format!("cannot link the installed folders: {e}"))?;
    Ok(changed)
}

/// Makes `copy` a Git repository of its own, so the tests run inside a clone, as on the
/// builder's tree. Git starts as the core's isolated reader of `top`: without the person's
/// config, hooks, filters or remote protocols. The repository has no template, so no hook
/// file, no remote and no commit. Its `.git` folder is new, so it never names the
/// repository of the checkout.
fn init_repository(top: &Path, copy: &Path) -> Result<(), String> {
    let git = copy.join(".git");
    // Only the repository that this function made may stay. Anything else is removed.
    if fs::symlink_metadata(&git).is_ok_and(|meta| !meta.is_dir()) {
        fs::remove_file(&git).map_err(|e| format!("cannot remove `.git`: {e}"))?;
    }
    let mut command = adlc_evidence::git_read_command(top)
        .map_err(|e| format!("cannot find the isolated git of the core: {}", e.message))?;
    command
        .current_dir(copy)
        .stdin(std::process::Stdio::null())
        .args([
            "-c",
            "init.defaultBranch=main",
            "init",
            "--quiet",
            "--template=",
        ])
        .arg(copy);
    let out = adlc_evidence::git_output(&mut command, &[])
        .map_err(|e| format!("cannot run git init: {e}"))?;
    if !out.status.success() {
        return Err(format!("git init {}", changes::git_stopped(&out)));
    }
    // The new repository holds its own objects, with no link to another one.
    let own = fs::symlink_metadata(&git).is_ok_and(|meta| meta.is_dir())
        && git.join("HEAD").is_file()
        && git.join("objects").is_dir()
        && !git.join("commondir").exists()
        && !git.join("objects/info/alternates").exists();
    if !own {
        return Err("git init did not make a repository of its own".into());
    }
    Ok(())
}

/// `true` when the file had other bytes, or was no file, and is written now.
fn write_if_changed(path: &Path, bytes: &[u8]) -> std::io::Result<bool> {
    let same = fs::symlink_metadata(path).is_ok_and(|meta| meta.is_file())
        && fs::read(path).is_ok_and(|old| old == bytes);
    if same {
        return Ok(false);
    }
    // Replace a link, never the file that it names.
    let _ = fs::remove_file(path);
    fs::write(path, bytes)?;
    Ok(true)
}

/// Removes every file of `dir` that `wanted` does not name, and each folder left empty.
/// The folders in `kept` stay as they are.
fn remove_others(
    copy: &Path,
    dir: &Path,
    wanted: &BTreeSet<String>,
    kept: &BTreeSet<String>,
) -> std::io::Result<bool> {
    let mut empty = true;
    for entry in fs::read_dir(dir)? {
        let entry = entry?;
        let path = entry.path();
        // The copy's own repository is no file that Git lists.
        if dir == copy && entry.file_name() == ".git" {
            empty = false;
            continue;
        }
        let relative = path
            .strip_prefix(copy)
            .ok()
            .and_then(Path::to_str)
            .map(|name| name.replace('\\', "/"));
        if relative.is_some_and(|name| kept.contains(&name)) {
            empty = false;
            continue;
        }
        if entry.file_type()?.is_dir() {
            if remove_others(copy, &path, wanted, kept)? {
                fs::remove_dir(&path)?;
            } else {
                empty = false;
            }
            continue;
        }
        let name = path
            .strip_prefix(copy)
            .ok()
            .and_then(Path::to_str)
            .map(|name| name.replace('\\', "/"));
        if name.is_some_and(|name| wanted.contains(&name)) {
            empty = false;
        } else {
            fs::remove_file(&path)?;
        }
    }
    Ok(empty)
}

/// Puts the mutants of one file behind switches. The caller owns the pack engines.
pub(crate) type Render<'a> = dyn FnMut(
        &str,
        &[u8],
        &[(usize, &Mutant)],
        &SwitchVars,
    ) -> Result<adlc_mutator::Switched, PackError>
    + 'a;

/// What the stages need from their caller.
#[derive(Clone, Copy)]
pub(crate) struct Prepare<'a> {
    pub top: &'a Path,
    /// The mutation state folder of the run, outside the checkout.
    pub state: &'a Path,
    /// The switched folder of this call, from [`copy_dir`].
    pub dir: &'a Path,
    /// True when the call uses the kept folder of the checkout.
    pub kept: bool,
    /// True when the call acquired a kept folder that the core rebuilt before this call.
    pub kept_fresh: bool,
    pub key: &'a str,
    pub deadline: Instant,
    /// The selected test command.
    pub selected: &'a str,
    pub packs: &'a [Pack],
    /// Use only a saved ready build of the same inputs, on a checked copy. Build nothing.
    pub reuse_only: bool,
    /// The most time that the stages of one key may use, over all calls. `None` sets no
    /// limit.
    pub cap: Option<Duration>,
}

/// The time of each stage in one call, in milliseconds.
#[derive(Default)]
struct Clock {
    at: Option<(&'static str, Instant)>,
    ms: BTreeMap<&'static str, u128>,
}

impl Clock {
    /// Ends the stage that runs now, and starts `stage`.
    fn enter(&mut self, stage: &'static str) {
        self.stop();
        self.at = Some((stage, adlc_base::clock::now()));
    }

    fn stop(&mut self) {
        if let Some((stage, began)) = self.at.take() {
            *self.ms.entry(stage).or_default() += adlc_base::clock::since(began).as_millis();
        }
    }

    /// Adds the time of each stage to `stageMs` in the record, which holds the earlier calls.
    fn save(mut self, record: &mut Value) {
        self.stop();
        for (stage, ms) in self.ms {
            let earlier = record["stageMs"][stage].as_u64().unwrap_or(0);
            record["stageMs"][stage] =
                json!(earlier.saturating_add(u64::try_from(ms).unwrap_or(u64::MAX)));
        }
    }
}

/// How a call left the stages.
#[derive(Debug, PartialEq, Eq)]
pub(crate) enum Stages {
    /// Every stage is done, or the switched build is not used.
    Done,
    /// The time ran out. `advanced` says whether this call finished a part.
    Cut { stage: String, advanced: bool },
}

fn unavailable(record: &mut Value, note: impl Into<String>) {
    let note = note.into();
    eprintln!("The switched build is not used: {note}");
    record["status"] = json!("unavailable");
    record["note"] = json!(note);
}

fn number_of(record: &Value, id: &str) -> Option<u64> {
    record["numbers"][id].as_u64()
}

/// The switched text of each mutated file, with the place of each switch. Mutants in
/// `dropped` have no switch.
fn rendered(
    top: &Path,
    mutants: &[Mutant],
    files: &BTreeSet<&str>,
    dropped: &BTreeSet<String>,
    vars: &SwitchVars,
    render: &mut Render<'_>,
) -> Result<BTreeMap<String, adlc_mutator::Switched>, PackError> {
    let mut out = BTreeMap::new();
    for file in files {
        let source = fs::read(safe_file(top, file)?).map_err(|e| error(e.to_string()))?;
        let numbered = mutants
            .iter()
            .enumerate()
            .filter(|(_, m)| {
                m.file == *file
                    && m.outcome != "invalid"
                    && m.wrap.is_some()
                    && !dropped.contains(&m.id)
            })
            .map(|(index, m)| (index + 1, m))
            .collect::<Vec<_>>();
        out.insert((*file).to_owned(), render(file, &source, &numbered, vars)?);
    }
    Ok(out)
}

/// `true` when a switched file had other bytes and is written now.
fn write_rendered(
    copy: &Path,
    rendered: &BTreeMap<String, adlc_mutator::Switched>,
) -> Result<bool, String> {
    let mut changed = false;
    for (file, switched) in rendered {
        let path = copy.join(file);
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent).map_err(|e| e.to_string())?;
        }
        changed |= write_if_changed(&path, &switched.bytes)
            .map_err(|e| format!("cannot write `{file}`: {e}"))?;
    }
    Ok(changed)
}

fn numbers(rendered: &BTreeMap<String, adlc_mutator::Switched>) -> Value {
    json!(
        rendered
            .values()
            .flat_map(|switched| switched
                .sites
                .iter()
                .map(|site| (site.id.clone(), site.number)))
            .collect::<BTreeMap<_, _>>()
    )
}

/// Why each mutant of the rendered files has no switch site, by id.
fn left_out(rendered: &BTreeMap<String, adlc_mutator::Switched>) -> Value {
    json!(
        rendered
            .values()
            .flat_map(|switched| switched
                .left_out_reasons
                .iter()
                .map(|(id, reason)| (id.clone(), reason.code())))
            .collect::<BTreeMap<_, _>>()
    )
}

/// Sets the mutant numbers and the reasons of mutants without a switch in `record`.
fn set_sites(record: &mut Value, rendered: &BTreeMap<String, adlc_mutator::Switched>) {
    record["numbers"] = numbers(rendered);
    record["leftOut"] = left_out(rendered);
}

/// The switch values of the rendered text in the input digest. No build uses them.
const INPUT_VARS: SwitchVars<'static> = SwitchVars {
    name: "ADLC_SWITCH_INPUTS",
    dir: "/adlc-switched-inputs",
};

pub(crate) fn digest_part(hash: &mut Sha256, part: &[u8]) {
    hash.update((part.len() as u64).to_le_bytes());
    hash.update(part);
}

/// The digest of the Git-visible files of `top`: each path with its kind, its executable
/// bit, and its bytes or link target.
pub(crate) fn tree_digest(top: &Path, packs: &[Pack]) -> Result<String, String> {
    let files = visible_files(top)?;
    let mut hash = Sha256::new();
    for (path, meta) in &files {
        digest_part(&mut hash, path.as_bytes());
        if meta.file_type().is_symlink() {
            let target = fs::read_link(top.join(path)).map_err(|e| e.to_string())?;
            digest_part(&mut hash, b"link");
            digest_part(&mut hash, target.to_string_lossy().as_bytes());
            continue;
        }
        #[cfg(unix)]
        let executable = std::os::unix::fs::PermissionsExt::mode(&meta.permissions()) & 0o111 != 0;
        #[cfg(not(unix))]
        let executable = false;
        digest_part(&mut hash, if executable { b"exec" } else { b"file" });
        let bytes = fs::read(top.join(path)).map_err(|e| format!("cannot read `{path}`: {e}"))?;
        digest_part(&mut hash, &bytes);
    }
    // The installed folders that the copy links to.
    let paths = files.into_iter().map(|(path, _)| path).collect::<Vec<_>>();
    for folder in parallel::shared_folders(top, &paths, packs) {
        digest_part(&mut hash, b"shared");
        digest_part(&mut hash, folder.at.as_bytes());
    }
    Ok(adlc_evidence::lower_hex(&hash.finalize()))
}

/// The digest of every input of the stages: the core's version, the selected command, each
/// full command with its switch form, the switched text of each mutated file, and the
/// Git-visible files, which hold the test sources. A record with another digest is never
/// reused. `None` when a file cannot be read: then no record is reused.
fn inputs_digest(
    ctx: &Prepare<'_>,
    commands: &Commands<'_>,
    files: &BTreeSet<&str>,
    mutants: &[Mutant],
    render: &mut Render<'_>,
) -> Result<Option<String>, PackError> {
    let Ok(tree) = tree_digest(ctx.top, ctx.packs) else {
        return Ok(None);
    };
    let mut hash = Sha256::new();
    digest_part(&mut hash, crate::binary_version().as_bytes());
    digest_part(&mut hash, ctx.selected.as_bytes());
    for (command, (full, command_files)) in commands {
        digest_part(&mut hash, command.as_bytes());
        digest_part(&mut hash, format!("{:?}", full.keep).as_bytes());
        digest_part(&mut hash, format!("{:?}", full.prefix).as_bytes());
        digest_part(&mut hash, format!("{:?}", full.form).as_bytes());
        digest_part(&mut hash, format!("{:?}", full.kept).as_bytes());
        digest_part(&mut hash, format!("{command_files:?}").as_bytes());
    }
    for (file, switched) in rendered(
        ctx.top,
        mutants,
        files,
        &BTreeSet::new(),
        &INPUT_VARS,
        render,
    )? {
        digest_part(&mut hash, file.as_bytes());
        digest_part(&mut hash, &switched.bytes);
        for site in &switched.sites {
            digest_part(&mut hash, format!("{}={}", site.id, site.number).as_bytes());
        }
    }
    digest_part(&mut hash, tree.as_bytes());
    Ok(Some(adlc_evidence::lower_hex(&hash.finalize())))
}

fn dropped_of(record: &Value) -> BTreeSet<String> {
    record["dropped"]
        .as_object()
        .into_iter()
        .flat_map(|dropped| dropped.keys().cloned())
        .collect()
}

/// A valid saved switch name.
pub(crate) fn saved_name(record: &Value) -> Option<&str> {
    record["name"].as_str().filter(|name| {
        name.starts_with(NAME_PREFIX)
            && name
                .bytes()
                .all(|b| b.is_ascii_uppercase() || b.is_ascii_digit() || b == b'_')
    })
}

/// Checks that the copy of a saved record still holds the files of the builder's tree and
/// the switched text, and sets the switch off. Files that a test run left in the copy go.
/// `false` when a file had to be written again, or the copy is not as the record describes
/// it: then the record is not reused.
fn restored(
    ctx: &Prepare<'_>,
    files: &BTreeSet<&str>,
    mutants: &[Mutant],
    record: &Value,
    render: &mut Render<'_>,
) -> Result<bool, PackError> {
    let Some(name) = saved_name(record) else {
        return Ok(false);
    };
    let layout = Layout::new(ctx.dir, name);
    let Some(switch_dir) = plain_dir(&layout.switch) else {
        return Ok(false);
    };
    let vars = SwitchVars {
        name,
        dir: &switch_dir,
    };
    let texts = rendered(ctx.top, mutants, files, &dropped_of(record), &vars, render)?;
    if numbers(&texts) != record["numbers"] {
        return Ok(false);
    }
    // A copy that differs from the record in a file of the tree, or in a switched file, is
    // not the copy that the stages measured.
    let same = sync_copy(ctx.top, &layout.copy, files, ctx.packs)
        .and_then(|copied| Ok(!copied && !write_rendered(&layout.copy, &texts)?));
    if same != Ok(true) || !layout.switch.is_dir() {
        return Ok(false);
    }
    layout.set_unit("")?;
    layout.set_active(OFF)?;
    Ok(true)
}

/// Runs the stages of the switched build that are left for `ctx.key`: the copy, the build,
/// the baseline and the reach map of each full command. It saves each finished part in
/// `record` and in the state folder at once, so a later call goes on from there.
pub(crate) fn prepare(
    ctx: &Prepare<'_>,
    prepared: &related::Prepared,
    mutants: &[Mutant],
    record: &mut Value,
    render: &mut Render<'_>,
) -> Result<Stages, PackError> {
    // The mutated files of each full command.
    let mut commands = Commands::new();
    for mutant in mutants {
        if let Some(full) = base(prepared, ctx.selected, &mutant.file) {
            commands
                .entry(full.command)
                .or_insert_with(|| (full, BTreeSet::new()))
                .1
                .insert(&mutant.file);
        }
    }
    if commands.is_empty() {
        // A pack of the change can build mutants behind switches, but no mutated file got a
        // switch form. The record says why, so the summary shows it.
        *record = match &prepared.no_switch {
            Some(why) if !ctx.reuse_only => {
                json!({"key": ctx.key, "status": "unavailable", "note": format!("no mutated file has a switch form: {why}."), "ms": 0})
            }
            _ => Value::Null,
        };
        return Ok(Stages::Done);
    }
    // Without a pending mutant that can stand behind a switch, a build decides nothing.
    let wanted = mutants.iter().any(|mutant| {
        mutant.outcome == "pending"
            && mutant.wrap.is_some()
            && base(prepared, ctx.selected, &mutant.file).is_some()
    });
    let files = commands
        .values()
        .flat_map(|(_, files)| files.iter().copied())
        .collect::<BTreeSet<_>>();
    // A saved name that is no switch name is never used, and nothing of its record is.
    if record["key"] == ctx.key && record["name"].is_string() && saved_name(record).is_none() {
        unavailable(record, "the saved switch name is not valid.");
        save_record(ctx.state, record)?;
        return Ok(Stages::Done);
    }
    // Without a saved ready build, a call that only reuses has nothing to use. It reads no
    // more of the tree and leaves the saved record as it is.
    let ready = record["key"] == ctx.key && record["status"] == "ready" && record["copied"] == true;
    if ctx.reuse_only && !ready {
        *record = Value::Null;
        return Ok(Stages::Done);
    }
    // A record is reused only for the same key and the same inputs.
    let inputs = inputs_digest(ctx, &commands, &files, mutants, render)?;
    let same = record["key"] == ctx.key
        && inputs
            .as_deref()
            .is_some_and(|inputs| record["inputs"] == inputs);
    if ctx.reuse_only {
        if !same {
            *record = Value::Null;
        } else if !restored(ctx, &files, mutants, record, render)? {
            // The copy is no longer the one that the stages measured. A later build starts
            // over, as it does after this check in a call that builds.
            *record = json!({"key": ctx.key, "inputs": inputs, "status": "building", "ms": 0});
            save_record(ctx.state, record)?;
            *record = Value::Null;
        }
        return Ok(Stages::Done);
    }
    // The stages already ran for this key and the build was not usable. Another try spends the
    // same build and test runs again, also when an input such as a decided mutant changed.
    if record["key"] == ctx.key && record["status"] == "unavailable" && record["tried"] == true {
        return Ok(Stages::Done);
    }
    if !wanted && !same {
        *record = json!({"key": ctx.key, "inputs": inputs, "status": "unavailable",
            "note": "no pending mutant of this change can stand behind a switch.", "ms": 0});
        save_record(ctx.state, record)?;
        return Ok(Stages::Done);
    }
    if !same || (record["copied"] == true && !restored(ctx, &files, mutants, record, render)?) {
        *record = json!({"key": ctx.key, "inputs": inputs, "status": "building", "ms": 0});
    }
    if record["status"] != "building" {
        return Ok(Stages::Done);
    }
    let started = adlc_base::clock::now();
    let earlier_ms = record["ms"].as_u64().unwrap_or(0);
    // The stages of one key use at most the cap over all calls. So a build that cannot
    // finish in it costs a bounded part of the step, and the classic way decides.
    let cap_left = ctx
        .cap
        .map(|cap| cap.saturating_sub(Duration::from_millis(earlier_ms)));
    let capped = Prepare {
        deadline: cap_left.map_or(ctx.deadline, |left| ctx.deadline.min(started + left)),
        ..*ctx
    };
    let mut clock = Clock::default();
    let mut result = stages(&capped, &commands, mutants, record, render, &mut clock);
    clock.save(record);
    let ms = earlier_ms.saturating_add(
        u64::try_from(adlc_base::clock::since(started).as_millis()).unwrap_or(u64::MAX),
    );
    if let (Some(cap), Ok(Stages::Cut { .. })) = (ctx.cap, &result)
        && u128::from(ms) >= cap.as_millis()
    {
        unavailable(
            record,
            format!(
                "the stages used {} s over all calls, and may use at most {} s, one step budget. The mutants run the classic way.",
                ms / 1000,
                cap.as_secs()
            ),
        );
        result = Ok(Stages::Done);
    }
    if record["status"] == "unavailable" {
        record["tried"] = json!(true);
    }
    record["ms"] = json!(ms);
    save_record(ctx.state, record)?;
    result
}

type Commands<'a> = BTreeMap<&'a str, (Full<'a>, BTreeSet<&'a str>)>;

fn stages(
    ctx: &Prepare<'_>,
    commands: &Commands<'_>,
    mutants: &[Mutant],
    record: &mut Value,
    render: &mut Render<'_>,
    clock: &mut Clock,
) -> Result<Stages, PackError> {
    clock.enter("copy");
    let files = commands
        .values()
        .flat_map(|(_, files)| files.iter().copied())
        .collect::<BTreeSet<_>>();
    // A kill needs the line of a failed test, or the report of a failed test file, and a
    // broken build needs the syntax check.
    for (command, (full, files)) in commands {
        for file in files {
            let pack = ctx.packs.iter().find(|pack| pack.owns(file));
            if pack.is_none_or(|pack| {
                pack.syntax_check.is_none()
                    || (full.form.files.is_none()
                        && stop_at(std::slice::from_ref(pack), command).is_none())
            }) {
                unavailable(
                    record,
                    format!("the pack of `{file}` needs stopAt and syntaxCheck for `{command}`."),
                );
                return Ok(Stages::Done);
            }
        }
    }
    if record["name"].as_str().is_none() {
        // The name is chosen here, after the tests are frozen and their lint passed.
        record["name"] = json!(random_name());
        save_record(ctx.state, record)?;
    }
    let Some(name) = saved_name(record).map(str::to_owned) else {
        unavailable(record, "the saved switch name is not valid.");
        return Ok(Stages::Done);
    };
    let layout = Layout::new(ctx.dir, &name);
    // A folder outside the Git folder names its checkout, so the guard keeps agents out. A
    // folder that was not the core's own is made again; then the saved stages are of no use.
    let claim = if names_git_folder(ctx.state) {
        if ctx.kept {
            if ctx.kept_fresh {
                super::switched_folder::Claim::Fresh
            } else {
                super::switched_folder::Claim::Kept
            }
        } else {
            super::switched_folder::claim(ctx.top, ctx.state, &layout.dir)
        }
    } else {
        super::switched_folder::Claim::Kept
    };
    if claim == super::switched_folder::Claim::Fresh && record["copied"] == true {
        unavailable(
            record,
            "the switched folder was not the core's own, so the core made it again. The next cache key builds again.",
        );
        return Ok(Stages::Done);
    }
    if claim == super::switched_folder::Claim::Failed {
        unavailable(
            record,
            format!(
                "the folder `{}` of the switched build is a link, belongs to another user, others can enter it, or the core cannot write its owner.",
                layout.dir.display()
            ),
        );
        return Ok(Stages::Done);
    }
    let (Some(dir), Some(switch_dir)) = (plain_dir(&layout.dir), plain_dir(&layout.switch)) else {
        unavailable(
            record,
            "the path of the run's state folder holds a character that cannot stand in source text.",
        );
        return Ok(Stages::Done);
    };
    let vars = SwitchVars {
        name: &name,
        dir: &switch_dir,
    };
    let dropped = dropped_of;
    let left = || time_left(ctx.deadline);
    let mut advanced = false;
    let cut = |stage: &str, advanced: bool| {
        Ok(Stages::Cut {
            stage: stage.to_owned(),
            advanced,
        })
    };
    if record["copied"] != true {
        // Earlier names are of no use: remove their folders.
        if let Ok(entries) = fs::read_dir(&layout.dir) {
            for entry in entries.flatten() {
                if entry
                    .file_name()
                    .to_str()
                    .is_some_and(|other| other.starts_with(NAME_PREFIX))
                {
                    let _ = fs::remove_dir_all(entry.path());
                }
            }
        }
        let texts = rendered(ctx.top, mutants, &files, &dropped(record), &vars, render)?;
        let made = fs::create_dir_all(layout.switch.join("reach"))
            .map_err(|e| e.to_string())
            .and_then(|()| sync_copy(ctx.top, &layout.copy, &files, ctx.packs))
            .and_then(|_| write_rendered(&layout.copy, &texts))
            .and_then(|_| init_repository(ctx.top, &layout.copy));
        if let Err(note) = made {
            unavailable(
                record,
                format!("the private copy of the source failed: {note}."),
            );
            return Ok(Stages::Done);
        }
        layout.set_active(OFF)?;
        set_sites(record, &texts);
        if record["numbers"]
            .as_object()
            .is_none_or(serde_json::Map::is_empty)
        {
            unavailable(
                record,
                "no mutant of this change can stand behind a switch.",
            );
            return Ok(Stages::Done);
        }
        record["copied"] = json!(true);
        save_record(ctx.state, record)?;
    }
    let env_text = |form: &manifest::Switch| {
        form.env
            .iter()
            .map(|(name, value)| (name.clone(), value.replace("{dir}", &dir)))
            .collect::<Vec<_>>()
    };
    for (command, (full, command_files)) in commands {
        let (keep, form) = (full.keep, full.form);
        let env_text = env_text(form);
        let env = |token: Option<&'_ str>| -> Vec<(String, String)> {
            let mut env = env_text.clone();
            if let Some(token) = token {
                env.push((name.clone(), token.to_owned()));
            }
            env
        };
        let run = |command: &str,
                   id: &str,
                   timeout: Duration,
                   token: Option<&str>,
                   watch: Option<command::Watch>| {
            let env = env(token);
            let env = env
                .iter()
                .map(|(name, value)| (name.as_str(), std::ffi::OsStr::new(value)))
                .collect::<Vec<_>>();
            crate::trace::without_causes(|| {
                crate::trace::without_tree(|| {
                    command::run_test_watched_with_env(
                        &layout.copy,
                        command,
                        &limits(id, timeout),
                        watch,
                        &env,
                    )
                })
            })
        };
        let pack = command_files
            .iter()
            .find_map(|file| ctx.packs.iter().find(|pack| pack.owns(file)))
            .expect("checked pack");
        // A form with files reads the report of each test file. Any other form reads the
        // lines of the failed and passed tests.
        let stop = form
            .files
            .is_none()
            .then(|| stop_at(std::slice::from_ref(pack), command).expect("checked stopAt"));
        let collect = || stop.cloned().map(command::Watch::Collect);
        // Drops the mutants on the lines of each error, until the copy checks clean.
        // `Some` is how the stages end.
        let check_copy = |record: &mut Value,
                          render: &mut Render<'_>,
                          advanced: &mut bool|
         -> Result<Option<Stages>, PackError> {
            let syntax = form
                .check_command
                .as_deref()
                .or(pack.syntax_check.as_deref())
                .expect("checked syntaxCheck");
            let Some(extra) = form
                .check_args
                .iter()
                .map(|word| related::literal(word))
                .collect::<Option<Vec<_>>>()
            else {
                unavailable(record, "the check words of the switch form are not plain.");
                return Ok(Some(Stages::Done));
            };
            // A tool that the package installs under another file name runs from that file
            // (contract §11, "Tool setup").
            let syntax = crate::setup::resolved(&layout.copy, pack, syntax);
            let check = format!("{syntax} {}", extra.join(" "));
            loop {
                let checks = record["checks"].as_u64().unwrap_or(0);
                if checks >= MAX_CHECKS {
                    unavailable(
                        record,
                        format!(
                            "the switched copy still does not build after {checks} syntax checks."
                        ),
                    );
                    return Ok(Some(Stages::Done));
                }
                if left().is_zero() {
                    return cut("the syntax check of the switched copy", *advanced).map(Some);
                }
                let env = env(None);
                let env = env
                    .iter()
                    .map(|(name, value)| (name.as_str(), std::ffi::OsStr::new(value)))
                    .collect::<Vec<_>>();
                let ran = crate::trace::without_causes(|| {
                    crate::trace::without_tree(|| {
                        command::run_with_env(
                            &layout.copy,
                            &check,
                            &Limits {
                                kind: Kind::Syntax,
                                ..limits("switched-check", left())
                            },
                            &env,
                        )
                    })
                });
                let Ok(ran) = ran else {
                    unavailable(
                        record,
                        "the syntax check of the switched copy cannot start.",
                    );
                    return Ok(Some(Stages::Done));
                };
                if ran.exit == Exit::TimedOut {
                    return cut("the syntax check of the switched copy", *advanced).map(Some);
                }
                record["checks"] = json!(checks + 1);
                if ran.passed() {
                    return Ok(None);
                }
                let texts = rendered(ctx.top, mutants, &files, &dropped(record), &vars, render)?;
                let errors = error_places(&ran.tail, &form.check_error, &layout.copy);
                let mut found = Vec::new();
                for (file, line, column) in &errors {
                    let sites = texts.get(file).map_or(&[][..], |text| &text.sites);
                    // The check of a form with files names the place of each type error. A
                    // build error blames each switch on its line.
                    let column = form.files.as_ref().map_or(0, |_| *column);
                    for site in switches_at(sites, *line, column) {
                        if !found.iter().any(|(id, _)| *id == site.id) {
                            found.push((site.id.clone(), format!("{file}:{line}")));
                        }
                    }
                }
                if found.is_empty() {
                    unavailable(
                        record,
                        format!(
                            "the switched copy does not pass the syntax check, and no switch is on a reported line. The check printed:\n{}",
                            output_start(&ran.tail)
                        ),
                    );
                    return Ok(Some(Stages::Done));
                }
                for (id, at) in found {
                    record["dropped"][id] = json!(format!(
                        "does not compile behind a switch (switched copy {at})"
                    ));
                }
                let texts = rendered(ctx.top, mutants, &files, &dropped(record), &vars, render)?;
                set_sites(record, &texts);
                save_record(ctx.state, record)?;
                if let Err(note) = write_rendered(&layout.copy, &texts) {
                    unavailable(
                        record,
                        format!("the private copy of the source failed: {note}."),
                    );
                    return Ok(Some(Stages::Done));
                }
                *advanced = true;
            }
        };
        // The check reads the whole copy, so one passed check serves every command.
        let check_text = form
            .check_command
            .as_deref()
            .or(pack.syntax_check.as_deref())
            .unwrap_or_default();
        let passed_check = record["checked"]
            .as_array()
            .is_some_and(|checked| checked.iter().any(|done| done == check_text));
        if form.files.is_some() && !passed_check {
            clock.enter("build");
            // The runner of a form with files does not check the types, so the check runs
            // before the tests.
            if let Some(stages) = check_copy(record, render, &mut advanced)? {
                return Ok(stages);
            }
            let mut checked = record["checked"].as_array().cloned().unwrap_or_default();
            checked.push(json!(check_text));
            record["checked"] = json!(checked);
            save_record(ctx.state, record)?;
            advanced = true;
        }
        if record["commands"][command]["units"].as_array().is_none() {
            clock.enter("build");
            // The build. A copy that does not build loses the switches on the reported lines.
            let Some(list) = full.list() else {
                unavailable(record, format!("`{command}` cannot take the list words."));
                return Ok(Stages::Done);
            };
            let mut checked = form.files.is_some();
            let found = loop {
                if left().is_zero() {
                    return cut("the compile of the switched copy", advanced);
                }
                let timeout = left();
                // A form with files lists its units in a run of the whole command with the
                // record `0`. That run is also the baseline of the whole command.
                let token = form.files.as_ref().map(|_| "0");
                if token.is_some() {
                    let _ = fs::remove_file(layout.reach("0"));
                    layout.set_unit("")?;
                    layout.set_active(RECORD)?;
                }
                let began = adlc_base::clock::now();
                let ran = run(&list, "switched-build", timeout, token, None);
                layout.set_active(OFF)?;
                match ran {
                    Ok((ran, _)) if ran.passed() && ran.tail.len() + 3 < OUTPUT => {
                        if form.files.is_some() {
                            record["commands"][command]["listed"] = json!({
                                "ms": adlc_base::clock::since(began).as_millis(),
                                "passedTests": passed_names(form, &ran, command::Watched::default()),
                            });
                        }
                        break units(form, &ran.tail);
                    }
                    Ok((ran, _)) if ran.exit == Exit::TimedOut => {
                        let cuts = record["commands"][command]["cuts"].as_u64().unwrap_or(0) + 1;
                        record["commands"][command]["cuts"] = json!(cuts);
                        if cuts > MAX_CUTS {
                            unavailable(
                                record,
                                format!(
                                    "the build of the switched copy did not finish in {cuts} calls."
                                ),
                            );
                            return Ok(Stages::Done);
                        }
                        // The build keeps what it finished, so the next call goes on.
                        return cut("the compile of the switched copy", true);
                    }
                    _ => {}
                }
                if checked {
                    unavailable(
                        record,
                        if form.files.is_some() {
                            format!(
                                "`{command}` does not pass on the switched copy with the switch off."
                            )
                        } else {
                            "the switched copy passes the syntax check but does not build."
                                .to_owned()
                        },
                    );
                    return Ok(Stages::Done);
                }
                if let Some(stages) = check_copy(record, render, &mut advanced)? {
                    return Ok(stages);
                }
                checked = true;
            };
            if found.is_empty() {
                unavailable(
                    record,
                    format!("the list command of `{command}` named no test unit."),
                );
                return Ok(Stages::Done);
            }
            record["commands"][command]["units"] = json!(found);
            record["commands"][command]["keep"] = json!(keep);
            save_record(ctx.state, record)?;
            advanced = true;
        }
        let listed = serde_json::from_value::<Vec<Vec<String>>>(
            record["commands"][command]["units"].clone(),
        )
        .unwrap_or_default();
        if !record["commands"][command]["reach"]["measured"].is_boolean() {
            clock.enter("reach");
            // The reach map: each test unit alone, with the switch off. The names of the
            // tests that passed are the tests that may kill a mutant.
            let mut saved = record["commands"][command]["reach"]["units"]
                .as_array()
                .cloned()
                .unwrap_or_default();
            for (index, select) in listed.iter().enumerate() {
                // A unit that failed alone makes the record of every mutant incomplete, so the
                // other units cannot change a verdict. The whole command runs next.
                if saved.iter().any(|unit| unit["passed"] != true) {
                    break;
                }
                if saved.iter().any(|unit| unit["select"] == json!(select)) {
                    continue;
                }
                let token = (index + 1).to_string();
                let unit_command = full.select(select);
                if left().is_zero() {
                    return cut("the reach map of the switched copy", advanced);
                }
                let began = adlc_base::clock::now();
                let _ = fs::remove_file(layout.reach(&token));
                // The units run one after the other, so a process that has no variable and
                // reaches a switch while this unit runs writes to this unit's record.
                layout.set_unit(&token)?;
                layout.set_active(RECORD)?;
                let ran = unit_command
                    .as_deref()
                    .map(|unit| run(unit, "switched-reach", left(), Some(&token), collect()));
                layout.set_active(OFF)?;
                layout.set_unit("")?;
                if matches!(&ran, Some(Ok((ran, _))) if ran.exit == Exit::TimedOut)
                    && left().is_zero()
                {
                    // The time ran out, so this says nothing about the unit.
                    return cut("the reach map of the switched copy", advanced);
                }
                let (mut names, mut failure, mut retried) = (None, Value::Null, Value::Null);
                if let Some(Ok((ran, watched))) = ran {
                    let earlier = watched.passed.clone();
                    names = passed_names(form, &ran, watched);
                    if names.is_none() {
                        failure = failure_of(stop, &ran);
                        // A unit whose own tests failed runs those tests once more, alone in
                        // the unit and with the same record. A test that failed under load
                        // passes then, and the unit keeps its reach map.
                        let failed = failed_tests(stop, &ran.tail);
                        let again = stop
                            .filter(|_| {
                                ran.exit != Exit::TimedOut
                                    && !failed.is_empty()
                                    && failed.len() <= MAX_FAILED
                            })
                            .and_then(|stop| retry_words(stop, &failed))
                            .zip(unit_command.as_deref());
                        if let Some((words, unit)) = again {
                            if left().is_zero() {
                                return cut("the reach map of the switched copy", advanced);
                            }
                            layout.set_unit(&token)?;
                            layout.set_active(RECORD)?;
                            let rerun = run(
                                &super::with_alone(unit, &words),
                                "switched-retry",
                                left(),
                                Some(&token),
                                collect(),
                            );
                            layout.set_active(OFF)?;
                            layout.set_unit("")?;
                            retried = json!(failed);
                            match rerun {
                                Ok((rerun, watched)) => match passed_names(form, &rerun, watched) {
                                    Some(more) if failed.iter().all(|name| more.contains(name)) => {
                                        let mut all = earlier;
                                        all.extend(more);
                                        names = Some(all);
                                        failure = Value::Null;
                                    }
                                    _ => failure["retry"] = failure_of(stop, &rerun),
                                },
                                Err(_) => failure["retry"] = json!({"exit": "not started"}),
                            }
                        }
                    }
                }
                let ids = reached(&layout.reach(&token))
                    .filter(|_| names.is_some())
                    .map(|records| numbers_of(&records));
                saved.push(json!({
                    "select": select, "passed": ids.is_some(),
                    "ms": adlc_base::clock::since(began).as_millis(), "reached": ids,
                    "passedTests": names.filter(|_| ids.is_some()),
                    "failure": failure, "retried": retried,
                }));
                record["commands"][command]["reach"]["units"] = json!(saved);
                save_record(ctx.state, record)?;
                advanced = true;
            }
            let failed = saved
                .iter()
                .find(|unit| unit["passed"] != true)
                .map(|unit| unit["select"].clone());
            if let Some(failed) = &failed {
                // The map stops here. The other units and the `rest` run do not run.
                record["commands"][command]["reach"]["stoppedAt"] = failed.clone();
                // The same tests failed alone and again on the retry. The whole command runs
                // the same test program, so it cannot pass, and it does not run.
                let unit = saved
                    .iter()
                    .find(|unit| unit["passed"] != true)
                    .cloned()
                    .unwrap_or_default();
                if unit["failure"]["retry"].is_object() {
                    let words = failed
                        .as_array()
                        .into_iter()
                        .flatten()
                        .filter_map(Value::as_str)
                        .collect::<Vec<_>>()
                        .join(" ");
                    unavailable(
                        record,
                        format!(
                            "`{command}` does not pass on the switched copy with the switch off: the unit `{words}` failed alone and again when its failed tests ran once more.{}",
                            failed_text(&unit["failure"])
                        ),
                    );
                    return Ok(Stages::Done);
                }
            }
            // The tests that are no unit run once, with the record of the whole command.
            let rest_command = (!form.rest.is_empty() && failed.is_none() && full.has_rest())
                .then(|| coverage::with_words(command, keep, &form.rest))
                .flatten();
            // A full command whose parts each select their units runs no test that is no
            // unit. The units are then the whole command, and nothing else reached a mutant.
            if !full.has_rest()
                && failed.is_none()
                && !record["commands"][command]["reach"]["rest"].is_object()
            {
                fs::write(layout.reach("0"), b"").map_err(|e| {
                    error(format!(
                        "Cannot write the reach record of the switched copy: {e}."
                    ))
                })?;
                record["commands"][command]["reach"]["rest"] = json!({
                    "passed": true, "ms": 0, "passedTests": [], "none": true,
                });
                save_record(ctx.state, record)?;
            }
            if let Some(rest) = &rest_command
                && !record["commands"][command]["reach"]["rest"].is_object()
            {
                if left().is_zero() {
                    return cut("the reach map of the switched copy", advanced);
                }
                let began = adlc_base::clock::now();
                let _ = fs::remove_file(layout.reach("0"));
                layout.set_unit("")?;
                layout.set_active(RECORD)?;
                let ran = run(rest, "switched-reach", left(), Some("0"), collect());
                layout.set_active(OFF)?;
                if matches!(&ran, Ok((ran, _)) if ran.exit == Exit::TimedOut) && left().is_zero() {
                    return cut("the reach map of the switched copy", advanced);
                }
                let names = match ran {
                    Ok((ran, watched)) => passed_names(form, &ran, watched),
                    _ => None,
                };
                record["commands"][command]["reach"]["rest"] = json!({
                    "passed": names.is_some(), "ms": adlc_base::clock::since(began).as_millis(),
                    "passedTests": names,
                });
                save_record(ctx.state, record)?;
                advanced = true;
            }
            record["commands"][command]["reach"]["measured"] = json!(true);
            save_record(ctx.state, record)?;
        }
        let reach = record["commands"][command]["reach"].clone();
        let units_passed = reach["units"].as_array().is_some_and(|units| {
            units.len() == listed.len() && units.iter().all(|unit| unit["passed"] == true)
        });
        if !record["commands"][command]["baseline"].is_object() {
            clock.enter("baseline");
            // The baseline. When each unit and the other tests passed alone, they are the
            // baseline. Otherwise the whole command must pass with the switch off.
            let names = |value: &Value| {
                serde_json::from_value::<BTreeSet<String>>(value["passedTests"].clone())
                    .unwrap_or_default()
            };
            let mut passed = BTreeSet::new();
            let mut ms = 0;
            let mut whole = false;
            if units_passed && reach["rest"]["passed"] == true {
                for unit in reach["units"].as_array().into_iter().flatten() {
                    passed.extend(names(unit));
                }
                passed.extend(names(&reach["rest"]));
            } else if record["commands"][command]["listed"]["passedTests"].is_array() {
                // The run that listed the test files was the whole command with the record
                // `0` and the switch off.
                let listed = &record["commands"][command]["listed"];
                passed = names(listed);
                ms = listed["ms"].as_u64().map_or(0, u128::from);
                whole = true;
            } else {
                if left().is_zero() {
                    return cut("the baseline test run on the switched copy", advanced);
                }
                let _ = fs::remove_file(layout.reach("0"));
                layout.set_unit("")?;
                layout.set_active(RECORD)?;
                let began = adlc_base::clock::now();
                let ran = run(command, "switched-baseline", left(), Some("0"), collect());
                layout.set_active(OFF)?;
                match ran {
                    Ok((ran, _)) if ran.exit == Exit::TimedOut => {
                        let cuts = record["commands"][command]["baselineCuts"]
                            .as_u64()
                            .unwrap_or(0)
                            + 1;
                        record["commands"][command]["baselineCuts"] = json!(cuts);
                        if cuts > MAX_CUTS {
                            unavailable(
                                record,
                                format!(
                                    "the baseline of the switched build did not finish in {cuts} calls."
                                ),
                            );
                            return Ok(Stages::Done);
                        }
                        return cut("the baseline test run on the switched copy", advanced);
                    }
                    Ok((ran, watched)) => {
                        passed = passed_names(form, &ran, watched).unwrap_or_default();
                        if passed.is_empty() {
                            record["commands"][command]["baselineFailure"] = failure_of(stop, &ran);
                        }
                    }
                    _ => {}
                }
                ms = adlc_base::clock::since(began).as_millis();
                whole = true;
            }
            // In the run of the whole command, or of the tests that are no unit, a program
            // that no unit run shows reached these mutants.
            let mut alone = BTreeSet::new();
            let mut known = true;
            for index in 0..listed.len() {
                match reached(&layout.reach(&(index + 1).to_string())) {
                    Some(records) => alone.extend(records),
                    None => known = false,
                }
            }
            let others = reached(&layout.reach("0"));
            let (false, Some(others)) = (passed.is_empty(), others) else {
                let failure = &record["commands"][command]["baselineFailure"];
                let failure = if failure.is_object() {
                    failed_text(failure)
                } else {
                    String::new()
                };
                unavailable(
                    record,
                    format!(
                        "`{command}` does not pass on the switched copy with the switch off, or names no passed test.{failure}"
                    ),
                );
                return Ok(Stages::Done);
            };
            let outside = known.then(|| numbers_of(&others.difference(&alone).cloned().collect()));
            let mut all = numbers_of(&alone);
            all.extend(numbers_of(&others));
            // A process without the variable of its test unit wrote here, outside the run of a
            // unit alone.
            let none = reached(&layout.reach("none")).map(|records| numbers_of(&records));
            record["commands"][command]["reach"]["unattributed"] = json!(none);
            record["commands"][command]["reach"]["outside"] = json!(outside);
            record["commands"][command]["reach"]["complete"] =
                json!(none.is_some() && outside.is_some() && units_passed);
            record["commands"][command]["baseline"] = json!({
                "passed": true, "wholeCommand": whole, "ms": ms,
                "passedTests": passed, "reached": all,
            });
            save_record(ctx.state, record)?;
            advanced = true;
        }
        if !record["commands"][command]["testMap"].is_object() {
            clock.enter("testMap");
            // The test map: for each mutant, the single tests that reached it in the runs of
            // the units. It runs nothing, and reads the records of the reach map again.
            let map = test_map(
                &layout,
                &listed,
                &record["commands"][command]["reach"],
                stop,
            );
            record["commands"][command]["testMap"] = map;
            save_record(ctx.state, record)?;
        }
    }
    record["status"] = json!("ready");
    Ok(Stages::Done)
}

/// The test map of one full command. A mutant is in `tests` when every line of every unit's
/// record for it names a test that passed in that unit. Any other line puts it in
/// `unattributed`: a thread without a test's name, such as a thread or a program that a
/// test starts. `select` holds the pack's words that run named tests alone, and is `null`
/// when they cannot name a test, or the form runs test files. `complete` is false when a unit did not pass alone or its
/// record cannot be read whole. Then no mutant is decided by single tests.
fn test_map(
    layout: &Layout,
    listed: &[Vec<String>],
    reach: &Value,
    stop: Option<&manifest::StopAt>,
) -> Value {
    let mut tests = BTreeMap::<u64, BTreeSet<String>>::new();
    let mut unattributed = BTreeSet::new();
    let units = reach["units"].as_array().map_or(&[][..], Vec::as_slice);
    let mut complete = units.len() == listed.len();
    for unit in units {
        let token = listed
            .iter()
            .position(|select| json!(select) == unit["select"])
            .map(|index| (index + 1).to_string());
        let passed = serde_json::from_value::<BTreeSet<String>>(unit["passedTests"].clone()).ok();
        let (Some(token), Some(passed), true) = (token, passed, unit["passed"] == true) else {
            complete = false;
            continue;
        };
        let Some(lines) = lines(&layout.reach(&token)) else {
            complete = false;
            continue;
        };
        for line in lines {
            if names_test(&line.test, &passed) {
                tests.entry(line.number).or_default().insert(line.test);
            } else {
                unattributed.insert(line.number);
            }
        }
    }
    for number in &unattributed {
        tests.remove(number);
    }
    let select = stop
        .filter(|stop| stop.alone.iter().any(|word| word == "{test}"))
        .map(|stop| stop.alone.clone());
    json!({
        "complete": complete,
        "select": select,
        "tests": tests
            .into_iter()
            .map(|(number, names)| (number.to_string(), names))
            .collect::<BTreeMap<_, _>>(),
        "unattributed": unattributed,
    })
}

/// How the switched build decides one mutant.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Plan {
    /// The mutant's number in the build.
    pub number: u64,
    /// The full command of the mutant's file.
    pub full: String,
    /// The command that the words of one test follow to run it alone: the units that reach
    /// the mutant when its record is complete, or else the full command.
    pub alone: String,
    /// The single tests that `reach.command` runs. Empty when it runs whole units.
    pub tests: Vec<String>,
    /// The reach record. Its command runs only the tests, or the units, that reach the mutant.
    pub reach: Reach,
    /// With a complete record and more than one test file that reaches the mutant: the file
    /// that reaches the fewest mutants, the command that runs it alone, and the command of
    /// the other reaching files. That file runs first.
    pub first: Option<(String, String, String)>,
    /// The full command leaves out parts of the selected command that test other packages.
    /// A survivor then runs the classic path, which runs them too.
    pub survivor_classic: bool,
}

/// The longest command that runs single tests. A longer one runs the units instead, so that
/// no system limit on the length of a command line can cut it.
pub(crate) const MAX_TESTS_COMMAND: usize = 32 * 1024;

/// The numbers that a reach list holds.
pub(crate) fn ids(value: &Value) -> Option<BTreeSet<u64>> {
    value.as_array()?.iter().map(Value::as_u64).collect()
}

/// The words that run the tests of `number` alone, after the command of its units, and those
/// tests. `None` when the test map does not name every test that reached the mutant.
fn by_tests(map: &Value, number: u64) -> Option<(String, Vec<String>)> {
    if map["complete"] != true || ids(&map["unattributed"])?.contains(&number) {
        return None;
    }
    let tests = serde_json::from_value::<Vec<String>>(map["tests"][number.to_string()].clone())
        .ok()
        .filter(|tests| !tests.is_empty())?;
    let select = serde_json::from_value::<Vec<String>>(map["select"].clone()).ok()?;
    let mut words = Vec::new();
    for word in &select {
        if word == "{test}" {
            for test in &tests {
                words.push(related::literal(test)?);
            }
        } else {
            words.push(related::literal(word)?);
        }
    }
    Some((words.join(" "), tests))
}

/// The plan of each pending mutant that stands behind a switch of a ready build.
pub(crate) fn plans(
    prepared: &related::Prepared,
    selected: &str,
    mutants: &[Mutant],
    key: &str,
    record: &Value,
) -> BTreeMap<String, Plan> {
    if record["key"] != key || record["status"] != "ready" {
        return BTreeMap::new();
    }
    mutants
        .iter()
        .filter(|mutant| mutant.outcome == "pending")
        .filter_map(|mutant| {
            let number = number_of(record, &mutant.id)?;
            let full = base(prepared, selected, &mutant.file)?;
            let command = full.command;
            let survivor_classic = full.kept.is_some_and(|kept| kept.foreign);
            let saved = &record["commands"][command];
            if saved["baseline"]["passed"] != true {
                return None;
            }
            let units = saved["reach"]["units"].as_array()?;
            let mut words = Vec::new();
            let mut count = 0;
            // Each reaching unit, by how many mutants it reaches.
            let mut reaching = Vec::new();
            for unit in units {
                let reached = ids(&unit["reached"]).unwrap_or_default();
                if reached.contains(&number) {
                    count += 1;
                    let select =
                        serde_json::from_value::<Vec<String>>(unit["select"].clone()).ok()?;
                    reaching.push((reached.len(), select.clone()));
                    words.extend(select);
                }
            }
            // The record is complete for this mutant when every unit passed alone, no process
            // reported the mutant without its unit, and no program outside the units reached it.
            let complete = saved["reach"]["complete"] == true
                && ids(&saved["reach"]["unattributed"]).is_some_and(|none| !none.contains(&number))
                && ids(&saved["reach"]["outside"])
                    .is_some_and(|outside| !outside.contains(&number));
            // A test file that reaches few mutants is the likeliest to fail for this one.
            reaching.sort_by_key(|(reached, _)| *reached);
            let first = match reaching.as_slice() {
                [(_, first), others @ ..]
                    if complete && full.form.files.is_some() && !others.is_empty() =>
                {
                    let others = others
                        .iter()
                        .flat_map(|(_, select)| select.iter().cloned())
                        .collect::<Vec<_>>();
                    Some((first.join(" "), full.select(first)?, full.select(&others)?))
                }
                _ => None,
            };
            let units_command = if complete && count > 0 {
                Some(full.select(&words)?)
            } else {
                None
            };
            // With a complete record, the mutant runs only the single tests that reached it,
            // when the test map names each of them. Otherwise it runs the units. A form
            // that runs test files has no single tests.
            let single = units_command
                .as_ref()
                .filter(|_| full.form.files.is_none())
                .and_then(|units| {
                    let (select, tests) = by_tests(&saved["testMap"], number)?;
                    let command = super::with_alone(units, &select);
                    (command.len() <= MAX_TESTS_COMMAND).then_some((command, tests))
                });
            let (reaching, tests) = match single {
                Some((command, tests)) => (Some(command), tests),
                None => (units_command.clone(), Vec::new()),
            };
            Some((
                mutant.id.clone(),
                Plan {
                    number,
                    full: command.to_owned(),
                    alone: units_command.unwrap_or_else(|| command.to_owned()),
                    reach: Reach {
                        units: count,
                        tests: (!tests.is_empty()).then_some(tests.len()),
                        complete,
                        command: reaching,
                    },
                    tests,
                    first,
                    survivor_classic,
                },
            ))
        })
        .collect()
}

/// True when a saved outcome of the switched build has its own evidence under the result's
/// key: a ready build that holds the mutant behind a switch.
pub(crate) fn verified(result: &Value, mutant: &Value) -> bool {
    let record = &result["switched"];
    result["key"].is_string()
        && record["key"] == result["key"]
        && record["status"] == "ready"
        && mutant["id"]
            .as_str()
            .is_some_and(|id| number_of(record, id).is_some())
}

/// What the runs of one mutant on the switched build showed. Each field that is `None` is
/// not known yet.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct Observed {
    /// The mutant's reach record is complete.
    pub complete: bool,
    /// How many test units reach the mutant.
    pub units: usize,
    /// The run with the switch on: the reaching units, or the whole command.
    pub run: Option<SwitchRun>,
    /// The named test, alone with the switch on, fails with the same line.
    pub fails_alone_on: Option<bool>,
    /// The named test, alone with the switch off, passes with its passed line.
    pub passes_alone_off: Option<bool>,
    /// A run got less than the per-mutant limit and did not finish.
    pub cut: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum SwitchRun {
    Passed,
    /// The run stopped at the failed line of a test that passed in the switched baseline.
    FailedBaselineTest,
    /// Any other failure, such as a failed line of a test that the baseline does not name.
    FailedOther,
    /// The run did not finish within the full per-mutant limit.
    TimedOut,
}

/// What the core does next for a mutant on the switched build.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Decision {
    /// Run the reaching units, or the whole command, with the switch on.
    Run,
    /// Run the named test alone with the switch on.
    AloneOn,
    /// Run the named test alone with the switch off.
    AloneOff,
    Killed,
    Survived,
    /// The mutant stays pending for the next call.
    Pending,
    /// Nothing here is a proof. The classic path decides.
    Classic,
}

/// The verdict rules of the switched build.
pub(crate) fn decide(seen: &Observed) -> Decision {
    if seen.cut {
        return Decision::Pending;
    }
    if seen.complete && seen.units == 0 {
        // No test reaches the mutant, so every reaching test passed.
        return Decision::Survived;
    }
    match seen.run {
        None => Decision::Run,
        Some(SwitchRun::Passed) => Decision::Survived,
        Some(SwitchRun::FailedOther | SwitchRun::TimedOut) => Decision::Classic,
        Some(SwitchRun::FailedBaselineTest) => match (seen.fails_alone_on, seen.passes_alone_off) {
            (None, _) => Decision::AloneOn,
            (Some(false), _) | (Some(true), Some(false)) => Decision::Classic,
            (Some(true), None) => Decision::AloneOff,
            (Some(true), Some(true)) => Decision::Killed,
        },
    }
}

/// The path of a decision made on the switched build.
pub(crate) fn path(seen: &Observed) -> DecidedBy {
    if seen.complete {
        DecidedBy::Switch
    } else {
        DecidedBy::SwitchWhole
    }
}

/// The reply of the in-process conformance check of the verdict rules.
pub fn verdict_reply(input: &Value) -> Value {
    let seen = &input["observed"];
    let flag = |name: &str| seen[name].as_bool();
    let mut observed = Observed {
        complete: flag("complete").unwrap_or(false),
        units: seen["units"].as_u64().unwrap_or(0) as usize,
        run: match seen["run"].as_str() {
            Some("passed") => Some(SwitchRun::Passed),
            Some("failed-baseline-test") => Some(SwitchRun::FailedBaselineTest),
            Some("failed-other") => Some(SwitchRun::FailedOther),
            Some("timeout") => Some(SwitchRun::TimedOut),
            _ => None,
        },
        fails_alone_on: None,
        passes_alone_off: None,
        cut: flag("cut").unwrap_or(false),
    };
    // Each run happens only when the rules ask for it.
    let mut runs = Vec::new();
    let outcome = loop {
        match decide(&observed) {
            Decision::Run if seen["run"].is_string() => unreachable!("the run is known"),
            Decision::Run => break "needs-run",
            Decision::AloneOn => {
                runs.push("alone-on");
                observed.fails_alone_on = Some(flag("failsAloneOn").unwrap_or(false));
            }
            Decision::AloneOff => {
                runs.push("alone-off");
                observed.passes_alone_off = Some(flag("passesAloneOff").unwrap_or(false));
            }
            Decision::Killed => break "killed",
            Decision::Survived => break "survived",
            Decision::Pending => break "pending",
            Decision::Classic => break "classic",
        }
    };
    let decided = match (outcome, path(&observed)) {
        ("classic", _) => json!("classic"),
        ("pending" | "needs-run", _) => Value::Null,
        (_, DecidedBy::Switch) => json!("switch"),
        _ => json!("switch-whole"),
    };
    json!({"id": input["id"], "outcome": outcome, "path": decided, "runs": runs})
}

/// The switch channel of one worker (contract, "Mutation: parallel workers").
#[derive(Debug, Clone)]
pub(crate) struct Worker {
    /// The variable that holds the worker's value.
    pub var: String,
    /// The variable that caps the threads of the test runner, and its value.
    pub threads: Option<(String, String)>,
    /// The worker runs while no other worker runs a test. It then sets the active file, as
    /// the sequential loop does.
    pub alone: bool,
    /// The worker's value: the active mutant, or the switch off.
    pub value: String,
}

/// The switched build of one call, for the mutant loop.
#[derive(Debug, Clone)]
pub(crate) struct Build {
    pub layout: Layout,
    /// The variables of every command on the copy.
    pub env: Vec<(String, String)>,
    pub plans: BTreeMap<String, Plan>,
    /// The files whose pack has a switch form. Their mutants record a path.
    pub files: BTreeSet<String>,
    /// For each full command, the tests that passed in its switched baseline.
    pub passed: BTreeMap<String, std::sync::Arc<BTreeSet<String>>>,
    /// For each alone command, whether its test passes alone with the switch off.
    pub proofs: BTreeMap<String, bool>,
    /// For each full command whose form names its test files: the words before the form's
    /// arguments, the kept options and the form.
    pub by_file: BTreeMap<String, (Vec<String>, Vec<String>, manifest::Switch)>,
    /// The path and reach record of the mutant that ran last.
    pub last: Option<(DecidedBy, Option<Reach>)>,
    /// The switch name of the build.
    pub name: String,
    /// The mutants whose form lets workers run them, with the variable that caps the threads
    /// of the test runner, if the form names one.
    pub workers: BTreeMap<String, Option<String>>,
    /// Present in a worker: its own switch channel.
    pub worker: Option<Worker>,
}

impl Build {
    /// The build that the record describes. With no switch form in the change, there is none.
    pub(crate) fn new(
        dir: &Path,
        prepared: &related::Prepared,
        selected: &str,
        mutants: &[Mutant],
        key: &str,
        record: &Value,
    ) -> Option<Self> {
        let files = mutants
            .iter()
            .filter(|mutant| prepared.switch.contains_key(&mutant.file))
            .map(|mutant| mutant.file.clone())
            .collect::<BTreeSet<_>>();
        if files.is_empty() {
            return None;
        }
        let name = record["name"].as_str().unwrap_or(NAME_PREFIX);
        let layout = Layout::new(dir, name);
        let dir = plain_dir(&layout.dir).unwrap_or_default();
        let env = prepared
            .switch
            .values()
            .flat_map(|form| &form.env)
            .map(|(name, value)| (name.clone(), value.replace("{dir}", &dir)))
            .collect::<BTreeSet<_>>()
            .into_iter()
            .collect();
        let passed = record["commands"]
            .as_object()
            .into_iter()
            .flatten()
            .filter_map(|(command, saved)| {
                let names = serde_json::from_value::<BTreeSet<String>>(
                    saved["baseline"]["passedTests"].clone(),
                )
                .ok()?;
                Some((command.clone(), std::sync::Arc::new(names)))
            })
            .collect();
        let by_file = mutants
            .iter()
            .filter_map(|mutant| base(prepared, selected, &mutant.file))
            .filter(|full| full.form.files.is_some())
            .filter_map(|full| {
                Some((
                    full.command.to_owned(),
                    (full.prefix?.to_vec(), full.keep.to_vec(), full.form.clone()),
                ))
            })
            .collect::<BTreeMap<_, _>>();
        // A test file that passed alone with the switch off in the reach map needs no new
        // proof of that.
        let mut proofs = BTreeMap::new();
        for (command, (prefix, keep, form)) in &by_file {
            let full = Full {
                command,
                keep,
                prefix: Some(prefix),
                form,
                kept: None,
            };
            for unit in record["commands"][command]["reach"]["units"]
                .as_array()
                .into_iter()
                .flatten()
                .filter(|unit| unit["passed"] == true)
            {
                let (Ok(select), Ok(names)) = (
                    serde_json::from_value::<Vec<String>>(unit["select"].clone()),
                    serde_json::from_value::<BTreeSet<String>>(unit["passedTests"].clone()),
                ) else {
                    continue;
                };
                if let ([file], Some(alone)) = (select.as_slice(), full.select(&select))
                    && names.contains(file)
                {
                    proofs.insert(alone, true);
                }
            }
        }
        let workers = mutants
            .iter()
            .filter_map(|mutant| {
                let full = base(prepared, selected, &mutant.file)?;
                let threads = full.form.workers.as_ref()?.threads.clone();
                Some((mutant.id.clone(), threads))
            })
            .collect();
        // A build whose folders are gone decides nothing.
        let present = layout.copy.is_dir() && layout.switch.join("reach").is_dir();
        Some(Self {
            plans: if present {
                plans(prepared, selected, mutants, key, record)
            } else {
                BTreeMap::new()
            },
            layout,
            env,
            files,
            passed,
            proofs,
            by_file,
            last: None,
            name: name.to_owned(),
            workers,
            worker: None,
        })
    }

    /// Sets the active mutant for the processes that start next. A worker that runs among
    /// others keeps the value for its own processes, and the active file keeps the value of
    /// workers. A worker that runs alone sets the active file, and leaves it with the value
    /// of workers when the switch goes off.
    fn set(&mut self, value: &str) -> Result<(), MutatorError> {
        let file = match &mut self.worker {
            Some(worker) => {
                worker.value = value.to_owned();
                match (worker.alone, value) {
                    (false, _) => return Ok(()),
                    (true, OFF) => WORKERS,
                    (true, value) => value,
                }
            }
            None => value,
        };
        self.layout.set_active(file).map_err(|e| MutatorError {
            message: e.message,
            next: e.next,
        })
    }

    /// The variables of a command on the copy: the form's, and in a worker that runs among
    /// others, the worker's value and its cap on threads.
    fn command_env(&self) -> Vec<(String, String)> {
        let mut env = self.env.clone();
        if let Some(worker) = self.worker.as_ref().filter(|worker| !worker.alone) {
            env.push((worker.var.clone(), worker.value.clone()));
            env.extend(worker.threads.clone());
        }
        env
    }

    /// The channel of a worker of this build.
    pub(crate) fn channel(&self, threads: Option<(String, String)>) -> Worker {
        Worker {
            var: format!("{}{WORKER_VALUE}", self.name),
            threads,
            alone: false,
            value: OFF.to_owned(),
        }
    }
}

impl CommandRunner<'_> {
    /// One test command on the switched copy. `stop` names the full command whose baseline
    /// gives the tests that may stop the run, and the command that `command` holds before the
    /// pack's words that run single tests. The pack's line form must hold for that command.
    fn run_on_copy(
        &mut self,
        file: &str,
        command: &str,
        timeout: Duration,
        stop: Option<(&str, &str)>,
    ) -> Result<(command::Ran, command::Watched), MutatorError> {
        let build = self.switched.as_ref().expect("switched build");
        let watch = self
            .packs
            .iter()
            .find(|pack| pack.owns(file))
            .zip(stop)
            .and_then(|(pack, (_, before))| stop_at(std::slice::from_ref(pack), before))
            .zip(stop.and_then(|(full, _)| build.passed.get(full)))
            .map(|(stop, passed)| command::Watch::Stop(stop.clone(), passed.clone()));
        let vars = build.command_env();
        let env = vars
            .iter()
            .map(|(name, value)| (name.as_str(), std::ffi::OsStr::new(value)))
            .collect::<Vec<_>>();
        let limits = Limits {
            kind: Kind::Mutant,
            id: "mutant".into(),
            timeout,
            log: self.log.clone(),
            tail_bytes: 64 * 1024,

            git_config: Default::default(),
        };
        let copy = build.layout.copy.clone();
        crate::trace::without_tree(|| {
            command::run_test_watched_with_env(&copy, command, &limits, watch, &env)
        })
        .map_err(|error| crate::setup::program(error, None, "Test command", false))
        .map_err(|error| self.capture_error(error))
    }

    /// Decides one mutant on the switched build, by the verdict rules of [`decide`].
    /// `None` means that the classic path decides.
    pub(super) fn switched_run(
        &mut self,
        mutant: &Mutant,
        timeout: Duration,
    ) -> Result<Option<RunResult>, MutatorError> {
        self.decided_by = None;
        self.stopped_at = None;
        self.killing_file = None;
        self.rechecks.subset = None;
        let Some(build) = self.switched.as_mut() else {
            return Ok(None);
        };
        let Some(plan) = build.plans.get(&mutant.id).cloned() else {
            build.last = Some((DecidedBy::Classic, None));
            return Ok(None);
        };
        build.last = Some((DecidedBy::Classic, Some(plan.reach.clone())));
        // The form names its test files: a kill is read from the report of one test file.
        let by_file = build.by_file.contains_key(&plan.full);
        let limit = self.rechecks.limit;
        let started = adlc_base::clock::now();
        let mut seen = Observed {
            complete: plan.reach.complete,
            units: plan.reach.units,
            ..Observed::default()
        };
        let command = plan
            .reach
            .command
            .clone()
            .unwrap_or_else(|| plan.full.clone());
        let set = |runner: &mut Self, value: &str| {
            runner.switched.as_mut().expect("switched build").set(value)
        };
        let mut line = None;
        let decision = loop {
            let left = timeout.saturating_sub(adlc_base::clock::since(started));
            match decide(&seen) {
                Decision::Run if by_file => {
                    // The likeliest test file runs alone first, then the other reaching files.
                    let runs = match &plan.first {
                        Some((_, alone, others)) => vec![alone.clone(), others.clone()],
                        None => vec![command.clone()],
                    };
                    let mut result = SwitchRun::Passed;
                    for run in &runs {
                        let left = timeout.saturating_sub(adlc_base::clock::since(started));
                        set(self, &plan.number.to_string())?;
                        let ran = self.run_on_copy(&mutant.file, run, left, None);
                        set(self, OFF)?;
                        let (ran, _) = ran?;
                        result = match ran.exit {
                            Exit::Code(0) => SwitchRun::Passed,
                            Exit::TimedOut => {
                                // Only a run with the full limit says that the mutant hangs.
                                seen.cut = timeout < limit;
                                SwitchRun::TimedOut
                            }
                            Exit::Code(_) => {
                                match self.failed_baseline_file(&plan.full, &ran.tail) {
                                    Some(file) => {
                                        // A run of that test file alone is the run alone with
                                        // the switch on.
                                        if self.alone_file(&plan.full, &file).as_ref() == Some(run)
                                        {
                                            seen.fails_alone_on = Some(true);
                                        }
                                        line = Some(file);
                                        SwitchRun::FailedBaselineTest
                                    }
                                    None => SwitchRun::FailedOther,
                                }
                            }
                            Exit::Signal => SwitchRun::FailedOther,
                        };
                        if result != SwitchRun::Passed {
                            break;
                        }
                    }
                    seen.run = Some(result);
                }
                Decision::Run => {
                    set(self, &plan.number.to_string())?;
                    // A run of single tests adds only the pack's words that run one test
                    // alone, so the pack's lines hold as for the command of the units.
                    let before = if plan.tests.is_empty() {
                        command.as_str()
                    } else {
                        plan.alone.as_str()
                    };
                    let ran =
                        self.run_on_copy(&mutant.file, &command, left, Some((&plan.full, before)));
                    set(self, OFF)?;
                    let (ran, watched) = ran?;
                    // A run of single tests proves nothing unless each of them passed in it.
                    let each_ran = plan
                        .tests
                        .iter()
                        .all(|test| names_test(test, &watched.passed));
                    seen.run = Some(match (ran.exit, watched.stopped) {
                        (_, Some(stopped)) => {
                            line = Some(stopped);
                            SwitchRun::FailedBaselineTest
                        }
                        (Exit::Code(0), None) if each_ran => SwitchRun::Passed,
                        (Exit::TimedOut, None) => {
                            // Only a run with the full limit says that the mutant hangs.
                            seen.cut = timeout < limit;
                            SwitchRun::TimedOut
                        }
                        _ => SwitchRun::FailedOther,
                    });
                }
                Decision::AloneOn => {
                    let line = line.as_deref().expect("stopped line");
                    if left.is_zero() {
                        seen.cut = timeout < limit;
                        seen.fails_alone_on = Some(false);
                        continue;
                    }
                    set(self, &plan.number.to_string())?;
                    let failed = if by_file {
                        self.file_failed_alone_on_copy(&mutant.file, &plan.full, line, left)
                    } else {
                        self.failed_alone_on_copy(&mutant.file, &plan.alone, line, left)
                    };
                    set(self, OFF)?;
                    seen.fails_alone_on = Some(failed?);
                }
                Decision::AloneOff => {
                    let line = line.as_deref().expect("stopped line");
                    let alone = if by_file {
                        self.alone_file(&plan.full, line).map(|alone| (alone, None))
                    } else {
                        self.alone(&mutant.file, &plan.alone, line)
                            .map(|(alone, passed)| (alone, Some(passed)))
                    };
                    let Some((alone, passed)) = alone else {
                        seen.passes_alone_off = Some(false);
                        continue;
                    };
                    let known = self
                        .switched
                        .as_ref()
                        .and_then(|build| build.proofs.get(&alone).copied());
                    let proven = match known {
                        Some(proven) => proven,
                        None if left.is_zero() => {
                            seen.cut = timeout < limit;
                            seen.passes_alone_off = Some(false);
                            continue;
                        }
                        None => {
                            set(self, OFF)?;
                            let (ran, _) = crate::trace::command_rerun(|| {
                                self.run_on_copy(&mutant.file, &alone, left, None)
                            })?;
                            if ran.exit == Exit::TimedOut && timeout < limit {
                                seen.cut = true;
                                seen.passes_alone_off = Some(false);
                                continue;
                            }
                            let proven = ran.exit == Exit::Code(0)
                                && match &passed {
                                    Some(passed) => ran
                                        .tail
                                        .lines()
                                        .any(|out| out.strip_suffix('\r').unwrap_or(out) == passed),
                                    None => {
                                        test_report::passed_files(&ran.tail).is_some_and(|files| {
                                            files.iter().any(|file| {
                                                file.project.is_none() && file.file == *line
                                            })
                                        })
                                    }
                                };
                            if let Some(build) = self.switched.as_mut() {
                                build.proofs.insert(alone, proven);
                            }
                            proven
                        }
                    };
                    seen.passes_alone_off = Some(proven);
                }
                decision => break decision,
            }
        };
        let decided = path(&seen);
        // The mutant keeps the full command and its test selection. The reach record names
        // the command of the units that ran.
        let record = |result: RunResult, runner: &mut Self| {
            if let Some(build) = runner.switched.as_mut() {
                build.last = Some((decided, Some(plan.reach.clone())));
            }
            Some(result)
        };
        Ok(match decision {
            Decision::Killed if by_file => {
                // The kill names the failed test file, as a kill on the classic path does.
                self.killing_file = line.map(|file| adlc_mutator::TestFile {
                    file,
                    project: None,
                });
                record(RunResult::Failed, self)
            }
            Decision::Killed => {
                self.stopped_at = line;
                record(RunResult::Failed, self)
            }
            // Parts of other packages did not run: the classic path decides the survivor.
            Decision::Survived if plan.survivor_classic => None,
            Decision::Survived => record(RunResult::Passed, self),
            Decision::Pending => Some(RunResult::Cut),
            _ => None,
        })
    }

    /// The command that runs the test file `file` of the full command `full` alone.
    fn alone_file(&self, full: &str, file: &str) -> Option<String> {
        let (prefix, keep, form) = self.switched.as_ref()?.by_file.get(full)?;
        Full {
            command: full,
            keep,
            prefix: Some(prefix),
            form,
            kept: None,
        }
        .select(&[file.to_owned()])
    }

    /// The first test file that a verified failed-test report names and that passed in the
    /// switched baseline of `full`.
    fn failed_baseline_file(&self, full: &str, output: &str) -> Option<String> {
        let passed = self.switched.as_ref()?.passed.get(full)?;
        if !test_report::reports_failed_test(output) {
            return None;
        }
        test_report::failed_files(output)?
            .into_iter()
            .find(|file| file.project.is_none() && passed.contains(&file.file))
            .map(|file| file.file)
    }

    /// Runs the test file `file` alone on the switched copy. True only when the run exits
    /// with a failure and its report names that file as the failed one.
    fn file_failed_alone_on_copy(
        &mut self,
        mutant_file: &str,
        full: &str,
        file: &str,
        timeout: Duration,
    ) -> Result<bool, MutatorError> {
        let Some(alone) = self.alone_file(full, file) else {
            return Ok(false);
        };
        let (ran, _) =
            crate::trace::command_rerun(|| self.run_on_copy(mutant_file, &alone, timeout, None))?;
        // The run of one file names only that file.
        Ok(matches!(ran.exit, Exit::Code(code) if code != 0)
            && test_report::reports_failed_test(&ran.tail)
            && test_report::failed_files(&ran.tail).is_some_and(|files| {
                files.len() == 1 && files.iter().all(|f| f.project.is_none() && f.file == file)
            }))
    }

    /// Runs the test that `line` names alone on the switched copy. True only when the run
    /// exits with a failure and prints that same line.
    fn failed_alone_on_copy(
        &mut self,
        file: &str,
        command: &str,
        line: &str,
        timeout: Duration,
    ) -> Result<bool, MutatorError> {
        let Some((alone, _)) = self.alone(file, command, line) else {
            return Ok(false);
        };
        let (ran, _) =
            crate::trace::command_rerun(|| self.run_on_copy(file, &alone, timeout, None))?;
        Ok(matches!(ran.exit, Exit::Code(code) if code != 0)
            && ran
                .tail
                .lines()
                .any(|out| out.strip_suffix('\r').unwrap_or(out) == line))
    }
}

/// The time of the baseline on the switched copy of a ready record: for each full command,
/// the whole command, or else each unit alone and the `rest` run. The longest of the full
/// commands. `None` without a ready record.
pub(crate) fn baseline_ms(record: &Value) -> Option<u64> {
    if record["status"] != "ready" {
        return None;
    }
    record["commands"]
        .as_object()?
        .values()
        .filter(|saved| saved["baseline"]["passed"] == true)
        .map(|saved| {
            if saved["baseline"]["wholeCommand"] == true {
                return saved["baseline"]["ms"].as_u64().unwrap_or(0);
            }
            saved["reach"]["units"]
                .as_array()
                .into_iter()
                .flatten()
                .chain(std::iter::once(&saved["reach"]["rest"]))
                .filter_map(|run| run["ms"].as_u64())
                .fold(0u64, u64::saturating_add)
        })
        .max()
}

/// The part of the step summary about the switched build. Empty when no command has a
/// switch form.
pub(crate) fn summary(result: &Value) -> String {
    let record = &result["switched"];
    if !record.is_object() {
        return String::new();
    }
    let count = |path: &str| {
        result["mutants"]
            .as_array()
            .into_iter()
            .flatten()
            .filter(|mutant| mutant["path"] == path)
            .count()
    };
    let single = result["mutants"]
        .as_array()
        .into_iter()
        .flatten()
        .filter(|mutant| mutant["path"] == "switch" && mutant["reach"]["tests"].is_u64())
        .count();
    let mut text = format!(
        " Switched build: {} decided by the tests that reach the mutant, {} by the whole command on the switched build, {} the classic way, {} ms to build and measure.",
        count("switch"),
        count("switch-whole"),
        count("classic"),
        record["ms"].as_u64().unwrap_or(0)
    );
    if single > 0 {
        text.push_str(&format!(
            " {single} of them ran only the single tests that reach the mutant."
        ));
    }
    if let Some(note) = record["note"].as_str() {
        text.push_str(&format!(" Switched build not used: {note}"));
    }
    text
}
