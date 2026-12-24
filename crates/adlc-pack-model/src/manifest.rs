//! Built-in manifests are data, validated before any step uses them.
use crate::PackError;
use adlc_ticket::schema::Schema;
use serde_json::{Value, json};
use std::collections::{BTreeMap, BTreeSet};
use std::sync::OnceLock;

#[derive(Debug, Clone)]
pub struct TestSpec {
    pub command: Option<String>,
    pub results: Option<String>,
    /// The test runner commands that can report each test file themselves (contract §11.1,
    /// "Runner results at `build`").
    pub runners: Runners,
    /// How `build` picks the packages that can reach a changed file from the imports of the
    /// source files (contract §11.1, "Import-related changes").
    pub imports: Option<TestImports>,
}
/// The test command of a pack whose tests are selected by package, and the rule that finds the
/// packages that import a changed one.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TestImports {
    /// The file at the repository top that names the module, such as `go.mod`.
    pub manifest: String,
    /// The words of the test command before its options, such as `go test`.
    pub words: Vec<String>,
    /// The options that the related command keeps.
    pub keep: Vec<String>,
    /// The word that selects every package, such as `./...`.
    pub all: String,
    /// Globs of files that a related run cannot trace, such as the module file. A change to one
    /// needs an agent's plan.
    pub build_files: Vec<String>,
}
/// The runner commands of a pack that the core can ask for per-file results.
#[derive(Debug, Clone, Default)]
pub struct Runners {
    /// The words that may stand before the runner, such as `npx`. `{dir}` stands for one
    /// folder word.
    pub prefixes: Vec<Vec<String>>,
    pub forms: Vec<RunnerForm>,
}
/// One runner command and the arguments that make it write per-file results.
#[derive(Debug, Clone)]
pub struct RunnerForm {
    /// The program name and the words right after it, such as `vitest run`.
    pub words: Vec<String>,
    /// The arguments that the core appends. One of them holds `{results}`, the results file.
    pub args: Vec<String>,
    /// Option names that the command must not set itself, such as `--reporter`.
    pub refuse_args: Vec<String>,
    /// Literal markers, besides the pack's `testFocusSkipMarkers`, with which a test file
    /// leaves its own tests out, such as `.todo`.
    pub skip_markers: Vec<String>,
    /// The format of the results file.
    pub results: String,
    /// The frozen test files that the runner must report.
    pub files: Vec<String>,
    /// How the core reads the failed tests from the output of the runner at `test-first`,
    /// such as `pytest` (contract §6, "`test-first`: pytest outcomes").
    pub failure_summary: Option<String>,
    /// With these options, and no other word after the runner, the pack narrows the command to
    /// named test files (contract §11.1, "Supported narrowing").
    pub narrow_options: Option<Vec<String>>,
    /// An option of the program that runs it in another folder, such as `-C` of `go`. It can
    /// stand with its folder between the program and the other words of the form.
    pub folder_option: Option<String>,
}
#[derive(Debug, Clone)]
pub struct StaticCheck {
    pub id: String,
    pub command: String,
    pub scripts: Vec<String>,
    pub lint: Option<String>,
    pub format: bool,
    /// The shipped command runs no project code and writes nothing, so build may run it
    /// beside its tests (contract §11.1, "Static checks beside build's tests").
    pub beside_tests: bool,
    /// A pass of the shipped command, in its root form, on a tree means that the pack's
    /// `syntaxCheck` passes on that tree too (contract, "Mutation: the static checks as the
    /// baseline syntax check").
    pub covers_syntax_check: bool,
    pub test_first: Option<TestFirstCheck>,
    pub nearest: Option<Nearest>,
    /// The repository files that show that the repository uses the check's tool. When the
    /// list is not empty, the shipped command runs only when one of them is at the run base
    /// (contract §11.1, "Checks that the repository configures").
    pub configured_by: Vec<ConfigMarker>,
    /// The pack's `setAsideBy` markers, on a command check only. When one of them is at the
    /// run base, the shipped command does not run (contract §11.1, "Packs that step aside").
    pub set_aside_by: Vec<ConfigMarker>,
    /// Check keys that this check also covers, such as `rust/check` on a clippy check.
    pub covers: Vec<String>,
    /// The leading command words that mean this check compiles the same project code, such
    /// as `[["cargo", "check"], ["cargo", "clippy"]]`.
    pub compiles_like: Vec<Vec<String>>,
}
/// A file at the repository root, and optionally a table and a key in it, that shows that the
/// repository configures a tool.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ConfigMarker {
    pub file: String,
    /// A TOML table or INI section, such as `tool.ruff`. Its subtables count too.
    pub table: Option<String>,
    /// A key that the table itself sets, such as `files`.
    pub key: Option<String>,
}
/// A form of a check that runs for the nearest package of the changed files.
#[derive(Debug, Clone)]
pub struct Nearest {
    pub package: PackageKey,
    /// The command, with `{manifest}` as one word for the package manifest path.
    pub command: String,
}
#[derive(Debug, Clone)]
pub struct TestFirstCheck {
    pub allow: Vec<String>,
    pub refuse: Vec<String>,
}
#[derive(Debug, Clone)]
pub struct Grammar {
    pub files: Vec<String>,
    pub wasm: String,
}
#[derive(Debug, Clone)]
pub struct Setup {
    pub tools: Vec<String>,
    pub missing: Vec<String>,
    pub fix: String,
    /// The file that marks a package folder. `syntaxCheck` resolves `tools` from
    /// the nearest package of each file when it is set.
    pub package_file: Option<String>,
    /// The folder next to `package_file` where the package's dependencies are
    /// installed. Base-proof exports get a copy of it from the checkout.
    pub dependencies: Option<String>,
    /// Where the core finds a tool of `tools` that a package installs under another file
    /// name (contract §11, "Tool setup").
    pub bins: Vec<Bin>,
}

/// One `setup.bins` entry: when `tool` is missing, the core reads the `bin` field of the
/// package file `manifest` and uses the entry `name`, or the only entry whose name starts
/// with `name`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Bin {
    /// A path of `setup.tools`.
    pub tool: String,
    /// The package file, relative to the same folder as `tool`.
    pub manifest: String,
    /// The name of the entry in the `bin` field.
    pub name: String,
}
/// A tool that doctor checks with `<program> --version`, as `versionChecks` declares it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VersionCheck {
    /// A plain program name that doctor finds on PATH.
    pub program: String,
    /// What the `pack-tools` line names when the check fails.
    pub missing: String,
    /// How the reader fixes it.
    pub fix: String,
    /// The lowest first number of the version, when the pack needs one.
    pub minimum_major: Option<u64>,
    /// The lowest second number of the version when its first number equals `minimum_major`.
    pub minimum_minor: Option<u64>,
    /// The words after the program that print its version. `--version` when the pack names none.
    pub version_args: Vec<String>,
}
#[derive(Debug, Clone)]
pub struct RelatedForm {
    pub ends_with: Vec<String>,
    pub args: Vec<String>,
    pub require_test: bool,
    pub package: Option<PackageKey>,
    pub same_build: Vec<SameBuild>,
    pub recheck: Option<RecheckForm>,
    pub options: Option<RelatedOptions>,
    /// Words that may follow `endsWith` in the text of a package script that the selected
    /// command runs. The related command keeps them.
    pub script_options: Vec<String>,
    pub dependents: Option<Dependents>,
    pub coverage: Option<Coverage>,
    pub switch: Option<Switch>,
    pub leave_out: Option<LeaveOut>,
    pub build: Option<RelatedBuild>,
}
/// How `build` runs the tests that relate to changed files, for a form without `package`
/// (contract §11.1, "Runner-related changes").
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RelatedBuild {
    /// The words after the runner. `{files}` stands for the changed files, one word each.
    /// Empty for a form that leaves out packages.
    pub args: Vec<String>,
    /// Globs of files that a related run cannot trace, such as the runner's config. A change
    /// to one needs an agent's plan.
    pub build_files: Vec<String>,
    /// Whether `build` runs the selected command without the packages that no changed file
    /// reaches, by the form's `leaveOut` (contract §11.1, "Left-out packages").
    pub leave_out: bool,
}
/// How a related form leaves out the tests of the packages that cannot reach the mutated file
/// (contract, "Mutation: related tests"). The related command is the selected command with
/// the words of `each` for each such package folder.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LeaveOut {
    /// The manifest file name and where it names its package.
    pub package: PackageKey,
    /// Where a manifest lists the names of the packages that it depends on.
    pub dependencies: Vec<DependencyList>,
    /// The words that leave out the tests of one package folder. `{dir}` stands for the folder.
    pub each: Vec<String>,
}
/// One place in a manifest that lists package names as an array of requirement texts.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DependencyList {
    /// The table, such as `project` or `dependency-groups`.
    pub table: String,
    /// The key of the array. Without a key, each array of the table counts.
    pub key: Option<String>,
}
/// How the core builds every mutant of a change into one copy of the source, each behind a
/// switch, and lists the test units of that build (contract, "Mutation: switched build").
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Switch {
    /// Variables for every command on the switched copy. `{dir}` stands for the core's
    /// switched folder.
    pub env: Vec<(String, String)>,
    /// Words added to the full command. That command builds the units and lists them.
    pub list: Vec<String>,
    /// For each kind of unit, the words that select one unit. `{name}` stands for its name.
    pub units: BTreeMap<String, Vec<String>>,
    /// Words added to the full command. That command runs only the tests that are no unit.
    /// Empty when the pack cannot name them.
    pub rest: Vec<String>,
    /// Words added to the pack's `syntaxCheck`, so each error is one line that starts with
    /// its file and line.
    pub check_args: Vec<String>,
    /// The text that follows `<file>:<line>:<column>`, or `<file>(<line>,<column>)`, in the
    /// line of an error.
    pub check_error: String,
    /// The command that checks the switched copy in place of the pack's `syntaxCheck`.
    pub check_command: Option<String>,
    /// Words that run the named test files in place of the form's `args`. `{files}` stands
    /// for the files, one word each. With them, each test file is a unit, the runner's report
    /// names the units, and the check runs before the tests.
    pub files: Option<Vec<String>>,
    /// Present when the switch reads a worker's own value, so that several mutants of the
    /// build can run at the same time (contract, "Mutation: parallel workers").
    pub workers: Option<SwitchWorkers>,
}
/// How mutants of one switched build run at the same time.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SwitchWorkers {
    /// The variable that caps the threads of the test runner of each worker.
    pub threads: Option<String>,
}
/// How the core measures which test units run each line, so a mutant can first run only the
/// units that cover its line (contract, "Mutation: covering tests").
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Coverage {
    /// Variables for the list and unit commands. `{dir}` stands for the core's coverage folder.
    pub env: Vec<(String, String)>,
    /// Words added to the related command. That command builds the units and lists them.
    pub list: Vec<String>,
    /// For each kind of unit, the words that select one unit. `{name}` stands for its name.
    pub units: BTreeMap<String, Vec<String>>,
    /// The kinds of listed programs that are no unit but also hold measured code.
    pub objects: Vec<String>,
    /// The report words for one program. `{object}` stands for its path.
    pub object: Vec<String>,
    /// Where the merge and report programs are, when not on PATH.
    pub tools: Option<CoverageTools>,
    /// Joins the raw profiles in `{raw}` into `{profile}`.
    pub merge: Vec<String>,
    /// Prints the line report of `{profile}` for `{objects}` and `{sources}`.
    pub report: Vec<String>,
    /// What the reader does when the programs are missing.
    pub fix: String,
}
/// A command that prints a folder, and the path from that folder to the coverage programs.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CoverageTools {
    pub dir: Vec<String>,
    pub relative: String,
}
/// The words that may follow `endsWith` in the selected command of a form with `package`.
#[derive(Debug, Clone, Default)]
pub struct RelatedOptions {
    /// Words that the related command and its checks keep.
    pub keep: Vec<String>,
    /// Options whose next word names one package that the selected command tests.
    pub select: Vec<String>,
    /// Options that select every package of the workspace.
    pub select_all: Vec<String>,
}
/// How the core finds the tested packages that depend on the mutated file's package.
#[derive(Debug, Clone)]
pub struct Dependents {
    /// Lists the packages that the selected command tests, one per line, the name first.
    pub roots: Vec<String>,
    /// Lists `{package}` and the packages that depend on it, one per line, the name first.
    pub args: Vec<String>,
    /// The words added to the related command for each dependent `{package}`.
    pub each: Vec<String>,
    /// Paths in a package folder that show that the test command builds a program of the
    /// package. Empty when the pack names none: then every package counts as one with a program.
    pub program_paths: Vec<String>,
    /// Lines of the package manifest that show the same.
    pub program_tables: Vec<String>,
    /// Signs in a package's Rust files that its tests can start a program, such as
    /// `CARGO_BIN_EXE_`. Empty when the pack names none: then every package counts as one
    /// whose tests can start a program.
    pub program_starts: Vec<String>,
    /// Globs of the files that can change how the packages build, such as the manifest. Empty
    /// when the pack names none: then the core selects no package command for a change to a
    /// file that is not a source file of the pack.
    pub build_files: Vec<String>,
}
/// The arguments that run one earlier killing file alone, after the same words as the related form.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RecheckForm {
    /// Contains `{file}` once, as its own word.
    pub args: Vec<String>,
    /// Appended when the killing file names a project. Contains `{project}` once, as its own word.
    pub project: Option<Vec<String>>,
}
/// Where a related form reads the name of the package that holds a file.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PackageKey {
    pub manifest: String,
    pub table: String,
    pub key: String,
}
/// Two argument lists whose outputs must agree before a related form is used.
#[derive(Debug, Clone)]
pub struct SameBuild {
    pub selected: Vec<String>,
    pub related: Vec<String>,
    pub ignore_lines_ending_with: Option<String>,
}
#[derive(Debug, Clone)]
pub struct Mutation {
    pub related: Vec<RelatedForm>,
    pub related_prefixes: Vec<Vec<String>>,
    pub added_test_names: Option<Vec<String>>,
    pub added_test_forbidden_dirs: Vec<String>,
    /// The pack skips style-only mutants (`mutation.styleOnly`).
    pub style_only: bool,
    pub stop_at: Option<StopAt>,
    /// Mutants of this pack may run in worker copies of the tree (`mutation.parallel`).
    pub parallel: Option<Parallel>,
    /// The environment variables that each mutant test run gets (`mutation.env`).
    pub env: Vec<(String, String)>,
}
/// How worker copies of the tree hold a pack's installed dependency folders.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Parallel {
    /// The name of an installed folder that worker copies share by links, if the pack has one.
    pub shared: Option<SharedDir>,
}
/// An installed folder that sits next to a manifest file, such as one per package.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SharedDir {
    pub dir: String,
    pub next_to: String,
    /// Entries of the shared folder that each worker gets as its own empty folder, because
    /// test runners write caches there.
    pub own_dirs: Vec<String>,
}
/// The line of a test runner's own output that reports one failed test. A mutant run stops
/// at the first such line on standard output.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StopAt {
    pub prefix: String,
    /// Ends the line of a failed test.
    pub suffix: String,
    /// Ends the line of a passed test.
    pub passed: String,
    /// The words that, after the test command, run one test alone. `{test}` names it.
    pub alone: Vec<String>,
}
impl StopAt {
    fn name<'a>(&self, line: &'a str, suffix: &str) -> Option<&'a str> {
        line.strip_prefix(self.prefix.as_str())?
            .strip_suffix(suffix)
            .filter(|name| !name.trim().is_empty())
    }
    /// The test that a failed-test line names.
    pub fn failed_name<'a>(&self, line: &'a str) -> Option<&'a str> {
        self.name(line, &self.suffix)
    }
    /// The test that a passed-test line names.
    pub fn passed_name<'a>(&self, line: &'a str) -> Option<&'a str> {
        self.name(line, &self.passed)
    }
}
/// Items inside implementation files that count as tests (contract 11.1).
#[derive(Debug, Clone)]
pub struct TestModules {
    pub files: Vec<String>,
    /// The grammar node kind of the item, such as `mod_item`.
    pub item: String,
    /// The grammar node kind of one attribute before the item, such as `attribute_item`.
    pub attribute_item: String,
    /// The attribute text, without whitespace, that marks the item as a test.
    pub attribute: String,
    /// Attribute text prefixes, without whitespace, that stop an item from being a test module.
    pub exclude_attributes: Vec<String>,
    /// The grammar node kind of an attribute inside an item, such as `inner_attribute_item`.
    pub inner_attribute_item: Option<String>,
    /// The grammar node kind of a first line that starts with `#!`, such as `shebang`. Such a
    /// node whose text, without whitespace, starts with `#![` counts as an inner attribute.
    pub shebang_item: Option<String>,
    /// Prefixes of the inner attributes, without whitespace, that can switch off what they
    /// are in, such as `#![cfg`.
    pub condition_attributes: Vec<String>,
    /// The names that the assertions of a test use, such as `assert_eq`.
    pub assertion_names: Vec<String>,
    /// The grammar node kinds of an item that defines a name, such as `macro_definition`.
    pub definition_items: Vec<String>,
    /// The grammar node kind of an import, such as `use_declaration`.
    pub import_item: Option<String>,
    /// The token between the parts of an import path, such as `::`.
    pub path_separator: Option<String>,
    /// The grammar node kinds of an item whose attributes can import macros, such as `mod_item`.
    pub macro_import_items: Vec<String>,
    /// Texts that mark an attribute, without whitespace, as one that imports macros, such as
    /// `macro_use`.
    pub macro_import_attributes: Vec<String>,
    /// The files that a module declaration without a body loads, relative to the declaring
    /// folder. `{name}` is the module name, such as `{name}.rs`. Empty when the core does not
    /// follow module declarations.
    pub module_files: Vec<String>,
    /// The attribute key that names a module's file instead, such as `path`.
    pub module_path_attribute: Option<String>,
}
/// Folders and environment variables that the core copies to a worker's build folder.
#[derive(Debug, Clone, Default)]
pub struct Copies {
    pub env: Vec<CopyEnv>,
    pub keep: Vec<CopyKeep>,
}
/// One environment variable that a copied build sets.
#[derive(Debug, Clone)]
pub struct CopyEnv {
    pub name: String,
    pub value: String,
}
/// One folder that each build keeps next to a package manifest.
#[derive(Debug, Clone)]
pub struct CopyKeep {
    pub dir: String,
    pub next_to: Vec<String>,
}
#[derive(Debug, Clone)]
pub struct Pack {
    pub id: String,
    pub files: Vec<String>,
    pub test_files: Vec<String>,
    pub test_modules: Option<TestModules>,
    pub test_focus_skip_markers: Vec<String>,
    /// The pack's source files compile into a program, so no test loads one at run time.
    pub compiled: bool,
    pub mutation: Mutation,
    pub test: TestSpec,
    pub static_checks: Vec<StaticCheck>,
    pub syntax_check: Option<String>,
    pub setup: Option<Setup>,
    pub grammars: Vec<Grammar>,
    pub rules: Option<String>,
    /// Exact repository paths that a check may create. The core removes them after the check.
    pub check_outputs: Vec<String>,
    /// Tools that doctor checks with `--version`.
    pub version_checks: Vec<VersionCheck>,
    /// Root files that show that another toolchain runs the pack's files. When one is at the
    /// run base, the pack's tools step aside (contract §11.1, "Packs that step aside").
    pub set_aside_by: Vec<ConfigMarker>,
    /// The environment and folders that the core copies to a worker's build folder.
    pub copies: Copies,
}
/// The packs with the repository's own test file globs of `test.files` (contract §6,
/// "Repository test files"). Each glob joins the `testFiles` of each pack that owns a file
/// that it names.
pub fn with_test_files(packs: &[Pack], globs: &[String]) -> Vec<Pack> {
    let mut packs = packs.to_vec();
    for glob in globs {
        // A file that the glob names: each wildcard stands for one plain letter.
        let sample = glob.replace("**/", "").replace(['*', '?'], "x");
        for pack in packs.iter_mut().filter(|pack| pack.owns(&sample)) {
            if !pack.test_files.contains(glob) {
                pack.test_files.push(glob.clone());
            }
        }
    }
    packs
}
impl Pack {
    pub fn owns(&self, path: &str) -> bool {
        adlc_paths::glob::any_match(&self.files, path)
    }
    pub fn is_test(&self, path: &str) -> bool {
        adlc_paths::glob::any_match(&self.test_files, path)
    }
    /// Whether the pack's `testModules` rule covers `path`.
    pub fn has_test_modules(&self, path: &str) -> bool {
        self.test_modules
            .as_ref()
            .is_some_and(|rule| adlc_paths::glob::any_match(&rule.files, path))
    }
    pub fn has_test_focus_skip_marker(&self, text: &str) -> bool {
        self.find_test_focus_skip_marker(text).is_some()
    }
    /// Returns the matching marker and its byte offset in `text`.
    pub fn find_test_focus_skip_marker(&self, text: &str) -> Option<(&str, usize)> {
        adlc_paths::focus_markers::find(text, &self.test_focus_skip_markers)
    }
}

pub const PACK_SCHEMA: &str = include_str!("../../adlc-packs/schema/adlc.pack-1.schema.json");
struct EmbeddedPack {
    id: &'static str,
    manifest: &'static str,
    files: &'static [(&'static str, &'static [u8])],
}
include!(concat!(env!("OUT_DIR"), "/built_in.rs"));
pub fn builtin_file(id: &str, name: &str) -> Option<&'static [u8]> {
    BUILT_IN
        .iter()
        .find(|p| p.id == id)?
        .files
        .iter()
        .find(|(file, _)| *file == name)
        .map(|(_, bytes)| *bytes)
}

/// The literal words of a command, without leading environment assignments.
fn command_words(command: &str) -> Vec<String> {
    adlc_ticket::program::words(command)
        .unwrap_or_default()
        .into_iter()
        .skip_while(|word| word.assignment_ok)
        .map(|word| word.text)
        .collect()
}

/// `source` is the built-in entry's folder name, not a language-specific switch.
pub fn parse(source: &str, text: &str) -> Result<Pack, PackError> {
    let error = |message| {
        PackError::new(
            format!("Pack `{source}`: {message}"),
            "Fix pack.json against adlc.pack/1, then repeat the request.",
        )
    };
    static SCHEMA: OnceLock<Schema> = OnceLock::new();
    let schema =
        SCHEMA.get_or_init(|| Schema::parse(PACK_SCHEMA).expect("the pack schema is supported"));
    let value: Value =
        serde_json::from_str(text).map_err(|e| error(format!("Invalid JSON: {e}.")))?;
    let violations = schema.validate(&value);
    if !violations.is_empty() {
        return Err(error(
            violations
                .iter()
                .map(|v| {
                    format!(
                        "{}: {}",
                        static_check_pointer(&value, &v.pointer),
                        v.message
                    )
                })
                .collect::<Vec<_>>()
                .join("\n"),
        ));
    }
    if value["id"].as_str() != Some(source) {
        return Err(error(format!(
            "/id must equal the built-in folder name `{source}`."
        )));
    }
    let strings = |v: &Value| {
        v.as_array()
            .unwrap()
            .iter()
            .map(|v| v.as_str().unwrap().to_owned())
            .collect::<Vec<_>>()
    };
    let globs = |field: &str, v: &Value| -> Result<Vec<String>, PackError> {
        // Apply the same relative-pattern checks as the path rules.
        let config = json!({"harnessOwned": v}).to_string();
        adlc_paths::config::harness_owned(Some(&config))
            .map_err(|e| error(format!("/{field}: {e}")))?;
        Ok(strings(v))
    };
    // The signal rules read `testSupport` (contract §5, "Paths that change no behavior").
    if let Some(support) = value.get("testSupport") {
        globs("testSupport", support)?;
    }
    // The repeat guards of `done` skip these folders (contract §7.2, "Rules for `done`: an
    // unchanged repeat").
    if let Some(caches) = value.get("localCaches")
        && strings(caches)
            .iter()
            .any(|name| matches!(name.as_str(), "." | "..") || name.contains(['/', '\\']))
    {
        return Err(error(
            "/localCaches must list folder names, without `/`, `\\`, `.` or `..`.".into(),
        ));
    }
    // The signal rules read the ignore lists too (contract §5, "Paths that change no behavior").
    for field in ["ignoreLists", "ignorePatternConfigs"] {
        if let Some(list) = value.get(field) {
            globs(field, list)?;
        }
    }
    let word_list = |field: &str, v: &Value| -> Result<Vec<String>, PackError> {
        let words = strings(v);
        if words.iter().any(|word| word.contains(['\0', '\r', '\n'])) {
            return Err(error(format!(
                "/mutation/{field} must list literal words without line breaks or NUL."
            )));
        }
        Ok(words)
    };
    let mutation = &value["mutation"];
    let mut related_prefixes = Vec::new();
    if let Some(prefixes) = mutation["relatedPrefixes"].as_array() {
        for (index, prefix) in prefixes.iter().enumerate() {
            let prefix = word_list(&format!("relatedPrefixes/{index}"), prefix)?;
            let placeholders = ["{dir}", "{workspace}"];
            let placeholder = |word: &String| placeholders.contains(&word.as_str());
            // `{workspace}` names a workspace only right after the `workspace` command.
            let workspace = prefix.iter().position(|word| word == "{workspace}");
            if prefix.first().is_some_and(placeholder)
                || prefix.iter().filter(|word| placeholder(word)).count() > 1
                || prefix
                    .iter()
                    .any(|word| !placeholder(word) && placeholders.iter().any(|p| word.contains(p)))
                || workspace.is_some_and(|at| at != 2 || prefix[1] != "workspace")
            {
                return Err(error(format!(
                    "/mutation/relatedPrefixes/{index} may contain one placeholder once as a noninitial word: {{dir}}, or {{workspace}} as the third word after `workspace`."
                )));
            }
            related_prefixes.push(prefix);
        }
    }
    let mut related = Vec::new();
    if let Some(forms) = mutation["related"].as_array() {
        for (index, form) in forms.iter().enumerate() {
            let ends_with = word_list(&format!("related/{index}/endsWith"), &form["endsWith"])?;
            let args = word_list(&format!("related/{index}/args"), &form["args"])?;
            let package = form
                .get("package")
                .map(|package| {
                    package_key(package).ok_or_else(|| {
                        error(format!(
                            "/mutation/related/{index}/package must name a file without slashes and a plain table and key."
                        ))
                    })
                })
                .transpose()?;
            let leave_out = form
                .get("leaveOut")
                .map(|found| {
                    leave_out(found).ok_or_else(|| {
                        error(format!(
                            "/mutation/related/{index}/leaveOut needs a package that names a file without slashes and a plain table and key, dependencies with a dotted table of plain names and an optional plain key, and each words that hold {{dir}} once."
                        ))
                    })
                })
                .transpose()?;
            let placeholder = if package.is_some() {
                "{package}"
            } else {
                "{file}"
            };
            let placeholders =
                |words: &[String]| words.iter().filter(|word| *word == placeholder).count();
            let misplaced = |words: &[String]| {
                words.iter().any(|word| {
                    (word != placeholder && word.contains(placeholder))
                        || (word.contains("{package}") && package.is_none())
                        || (word.contains("{file}") && package.is_some())
                })
            };
            // A form with leaveOut runs the selected tests without the left-out folders, so
            // its args name no file and no package.
            let wanted = usize::from(leave_out.is_none());
            if placeholders(&args) != wanted
                || misplaced(&args)
                || (leave_out.is_some()
                    && (package.is_some() || args.iter().any(|w| w.contains('{'))))
            {
                return Err(error(format!(
                    "/mutation/related/{index}/args must contain {placeholder} exactly once as its own word. Use {{package}} only with package, and {{file}} only without it. A form with leaveOut has no package and no placeholder in args."
                )));
            }
            let mut same_build = Vec::new();
            for (check, same) in form
                .get("sameBuild")
                .and_then(Value::as_array)
                .into_iter()
                .flatten()
                .enumerate()
            {
                let field = format!("related/{index}/sameBuild/{check}");
                let selected = word_list(&format!("{field}/selected"), &same["selected"])?;
                let related = word_list(&format!("{field}/related"), &same["related"])?;
                if placeholders(&selected) != 0
                    || misplaced(&selected)
                    || placeholders(&related) > 1
                    || misplaced(&related)
                {
                    return Err(error(format!(
                        "/mutation/{field}: only related may contain {placeholder}, once as its own word."
                    )));
                }
                same_build.push(SameBuild {
                    selected,
                    related,
                    ignore_lines_ending_with: same["ignoreLinesEndingWith"]
                        .as_str()
                        .map(String::from),
                });
            }
            let recheck = form
                .get("recheck")
                .map(|recheck| {
                    let field = format!("related/{index}/recheck");
                    let args = word_list(&format!("{field}/args"), &recheck["args"])?;
                    let project = recheck
                        .get("project")
                        .map(|words| word_list(&format!("{field}/project"), words))
                        .transpose()?;
                    let count = |words: &[String], name: &str| {
                        words.iter().filter(|word| *word == name).count()
                    };
                    let stray = |words: &[String], own: &str| {
                        words.iter().any(|word| {
                            ["{file}", "{project}", "{package}", "{dir}"]
                                .iter()
                                .any(|name| word.contains(name) && (*name != own || word != own))
                        })
                    };
                    if package.is_some()
                        || count(&args, "{file}") != 1
                        || stray(&args, "{file}")
                        || project.as_deref().is_some_and(|words| {
                            count(words, "{project}") != 1 || stray(words, "{project}")
                        })
                    {
                        return Err(error(format!(
                            "/mutation/{field}: args must contain {{file}} once and project must contain {{project}} once, each as its own word. A form with package cannot recheck."
                        )));
                    }
                    Ok(RecheckForm { args, project })
                })
                .transpose()?;
            let options = form
                .get("options")
                .map(|options| {
                    let field = format!("related/{index}/options");
                    let list = |name: &str| {
                        options
                            .get(name)
                            .map(|words| word_list(&format!("{field}/{name}"), words))
                            .transpose()
                            .map(Option::unwrap_or_default)
                    };
                    let options = RelatedOptions {
                        keep: list("keep")?,
                        select: list("select")?,
                        select_all: list("selectAll")?,
                    };
                    // A form with leaveOut keeps the selected command's words, so its options
                    // can only be kept.
                    let selects = !options.select.is_empty() || !options.select_all.is_empty();
                    if (package.is_none() && (leave_out.is_none() || selects))
                        || [&options.keep, &options.select, &options.select_all]
                            .iter()
                            .flat_map(|words| words.iter())
                            .any(|word| !word.starts_with('-') || word.contains('{'))
                    {
                        return Err(error(format!(
                            "/mutation/{field}: only a form with package or leaveOut has options, a form with leaveOut has only keep, and each option starts with - and has no placeholder."
                        )));
                    }
                    Ok(options)
                })
                .transpose()?;
            let script_options = form
                .get("scriptOptions")
                .map(|words| {
                    let field = format!("related/{index}/scriptOptions");
                    let words = word_list(&field, words)?;
                    if package.is_some()
                        || words
                            .iter()
                            .any(|word| !word.starts_with('-') || word == "--" || word.contains('{'))
                    {
                        return Err(error(format!(
                            "/mutation/{field}: only a form without package has script options, and each option starts with - and has no placeholder."
                        )));
                    }
                    Ok(words)
                })
                .transpose()?
                .unwrap_or_default();
            let dependents = form
                .get("dependents")
                .map(|dependents| {
                    let field = format!("related/{index}/dependents");
                    let roots = word_list(&format!("{field}/roots"), &dependents["roots"])?;
                    let args = word_list(&format!("{field}/args"), &dependents["args"])?;
                    let each = word_list(&format!("{field}/each"), &dependents["each"])?;
                    if package.is_none()
                        || placeholders(&roots) != 0
                        || misplaced(&roots)
                        || placeholders(&args) != 1
                        || misplaced(&args)
                        || placeholders(&each) != 1
                        || misplaced(&each)
                    {
                        return Err(error(format!(
                            "/mutation/{field}: only a form with package has dependents. args and each contain {{package}} once as its own word, and roots has none."
                        )));
                    }
                    let optional = |name: &str| match dependents.get(name) {
                        Some(list) => word_list(&format!("{field}/{name}"), list),
                        None => Ok(Vec::new()),
                    };
                    let program_paths = optional("programPaths")?;
                    let program_tables = optional("programTables")?;
                    let program_starts = optional("programStarts")?;
                    if program_paths.iter().any(|path| {
                        path.starts_with('/')
                            || path.contains('\\')
                            || path.split('/').any(|part| matches!(part, "" | "." | ".."))
                    }) {
                        return Err(error(format!(
                            "/mutation/{field}/programPaths: each path is relative to the package folder, with / and no empty, . or .. part."
                        )));
                    }
                    let build_files = optional("buildFiles")?;
                    if build_files
                        .iter()
                        .any(|glob| glob.starts_with('/') || glob.contains('\\'))
                    {
                        return Err(error(format!(
                            "/mutation/{field}/buildFiles: each glob is relative to the repository root, with /."
                        )));
                    }
                    Ok(Dependents {
                        roots,
                        args,
                        each,
                        program_paths,
                        program_tables,
                        program_starts,
                        build_files,
                    })
                })
                .transpose()?;
            let coverage = form
                .get("coverage")
                .map(|coverage| {
                    let field = format!("related/{index}/coverage");
                    let list = |name: &str| word_list(&format!("{field}/{name}"), &coverage[name]);
                    let found = Coverage {
                        env: coverage["env"]
                            .as_array()
                            .into_iter()
                            .flatten()
                            .map(|entry| {
                                let text = |key: &str| entry[key].as_str().unwrap_or("").to_owned();
                                (text("name"), text("value"))
                            })
                            .collect(),
                        list: list("list")?,
                        units: coverage["units"]
                            .as_array()
                            .into_iter()
                            .flatten()
                            .enumerate()
                            .map(|(unit, entry)| {
                                Ok((
                                    entry["kind"].as_str().unwrap_or("").to_owned(),
                                    word_list(&format!("{field}/units/{unit}/select"), &entry["select"])?,
                                ))
                            })
                            .collect::<Result<_, PackError>>()?,
                        objects: coverage.get("objects").map(strings).unwrap_or_default(),
                        object: list("object")?,
                        tools: coverage
                            .get("tools")
                            .map(|tools| {
                                Ok::<_, PackError>(CoverageTools {
                                    dir: word_list(&format!("{field}/tools/dir"), &tools["dir"])?,
                                    relative: tools["relative"].as_str().unwrap_or("").to_owned(),
                                })
                            })
                            .transpose()?,
                        merge: list("merge")?,
                        report: list("report")?,
                        fix: coverage["fix"].as_str().unwrap_or("").to_owned(),
                    };
                    let once = |words: &[String], names: &[&str]| {
                        names
                            .iter()
                            .all(|name| words.iter().filter(|word| word == name).count() == 1)
                    };
                    // A placeholder is a whole word, except `{dir}` inside a variable's value.
                    let stray = |words: &[String], own: &[&str]| {
                        words
                            .iter()
                            .any(|word| word.contains('{') && !own.contains(&word.as_str()))
                    };
                    let plain_words = [&found.list, &found.merge[..1], &found.report[..1]];
                    if package.is_none()
                        || found.env.iter().any(|(_, value)| {
                            value.contains(['\0', '\r', '\n'])
                                || value.replace("{dir}", "").contains(['{', '}'])
                        })
                        || plain_words.iter().any(|words| stray(words, &[]))
                        || found.units.values().any(|words| {
                            words.iter().filter(|word| *word == "{name}").count() > 1
                                || stray(words, &["{name}"])
                        })
                        || !once(&found.object, &["{object}"])
                        || stray(&found.object, &["{object}"])
                        || !once(&found.merge, &["{profile}", "{raw}"])
                        || stray(&found.merge, &["{profile}", "{raw}"])
                        || !once(&found.report, &["{profile}", "{objects}", "{sources}"])
                        || stray(&found.report, &["{profile}", "{objects}", "{sources}"])
                        || found.tools.as_ref().is_some_and(|tools| {
                            stray(&tools.dir, &[])
                                || tools.relative.contains(['\0', '\r', '\n', '{'])
                        })
                    {
                        return Err(error(format!(
                            "/mutation/{field}: only a form with package has coverage. env values may contain {{dir}}. A units entry may contain {{name}} once, object contains {{object}} once, merge contains {{profile}} and {{raw}} once, and report contains {{profile}}, {{objects}} and {{sources}} once, each as its own word and never as the program. No other word has a placeholder."
                        )));
                    }
                    Ok(found)
                })
                .transpose()?;
            let switch = form
                .get("switch")
                .map(|switch| {
                    let field = format!("related/{index}/switch");
                    let found = Switch {
                        env: switch["env"]
                            .as_array()
                            .into_iter()
                            .flatten()
                            .map(|entry| {
                                let text = |key: &str| entry[key].as_str().unwrap_or("").to_owned();
                                (text("name"), text("value"))
                            })
                            .collect(),
                        list: switch
                            .get("list")
                            .map(|list| word_list(&format!("{field}/list"), list))
                            .transpose()?
                            .unwrap_or_default(),
                        units: switch["units"]
                            .as_array()
                            .into_iter()
                            .flatten()
                            .enumerate()
                            .map(|(unit, entry)| {
                                Ok((
                                    entry["kind"].as_str().unwrap_or("").to_owned(),
                                    word_list(&format!("{field}/units/{unit}/select"), &entry["select"])?,
                                ))
                            })
                            .collect::<Result<_, PackError>>()?,
                        rest: switch
                            .get("rest")
                            .map(|rest| word_list(&format!("{field}/rest"), rest))
                            .transpose()?
                            .unwrap_or_default(),
                        check_args: word_list(
                            &format!("{field}/check/args"),
                            &switch["check"]["args"],
                        )?,
                        check_error: switch["check"]["error"].as_str().unwrap_or("").to_owned(),
                        check_command: switch["check"]["command"].as_str().map(str::to_owned),
                        files: switch
                            .get("files")
                            .map(|files| word_list(&format!("{field}/files"), files))
                            .transpose()?,
                        workers: switch.get("workers").map(|workers| SwitchWorkers {
                            threads: workers["threads"].as_str().map(str::to_owned),
                        }),
                    };
                    let files_ok = found.files.as_ref().is_none_or(|words| {
                        words.iter().filter(|word| *word == "{files}").count() == 1
                            && words
                                .iter()
                                .all(|word| !word.contains('{') || word == "{files}")
                    });
                    // A form without `files` builds and lists its units with its own words.
                    let units_ok = found.files.is_some()
                        || !(found.env.is_empty() || found.list.is_empty() || found.units.is_empty());
                    if (package.is_none() && found.files.is_none())
                        || !files_ok
                        || !units_ok
                        || found.check_command.as_deref().is_some_and(|command| {
                            command.trim().is_empty() || command.contains(['\0', '\r', '\n', '{'])
                        })
                        || found.env.iter().any(|(_, value)| {
                            value.contains(['\0', '\r', '\n'])
                                || value.replace("{dir}", "").contains(['{', '}'])
                        })
                        || [&found.list, &found.check_args, &found.rest]
                            .iter()
                            .any(|words| words.iter().any(|word| word.contains('{')))
                        || found.units.values().any(|words| {
                            words.iter().filter(|word| *word == "{name}").count() > 1
                                || words
                                    .iter()
                                    .any(|word| word.contains('{') && word != "{name}")
                        })
                        || found.check_error.trim().is_empty()
                        || found.check_error.contains(['\0', '\r', '\n'])
                        || found.workers.as_ref().is_some_and(|workers| {
                            found.files.is_some()
                                || workers.threads.as_deref().is_some_and(|name| {
                                    !name.starts_with(|c: char| c.is_ascii_uppercase())
                                        || !name.chars().all(|c| {
                                            c.is_ascii_uppercase() || c.is_ascii_digit() || c == '_'
                                        })
                                })
                        })
                    {
                        return Err(error(format!(
                            "/mutation/{field}: only a form with package or files has switch. env values may contain {{dir}}. A units entry may contain {{name}} once, as its own word, and files contains {{files}} once, as its own word. A form without files needs env, list and units. check needs args and a one-line error text, and its command is one line. Only a form without files has workers, and its threads names a variable in capital letters, digits and underscores. No other word has a placeholder."
                        )));
                    }
                    Ok(found)
                })
                .transpose()?;
            if let Some(key) = leave_out.as_ref().and_then(|_| {
                [
                    "dependents",
                    "sameBuild",
                    "recheck",
                    "scriptOptions",
                    "coverage",
                    "switch",
                    "build",
                ]
                .into_iter()
                .find(|key| {
                    // Its build form has only the leaveOut shape (contract §11.1, "Left-out
                    // packages").
                    form.get(*key).is_some()
                        && (*key != "build" || form["build"].get("args").is_some())
                })
            }) {
                return Err(error(format!(
                    "/mutation/related/{index}/{key}: a form with leaveOut has no dependents, sameBuild, recheck, scriptOptions, coverage or switch, and its build has no args."
                )));
            }
            let build = form
                .get("build")
                .map(|build| {
                    let field = format!("related/{index}/build");
                    let leave = match build.get("leaveOut") {
                        None => false,
                        Some(Value::Bool(true)) if leave_out.is_some() => true,
                        Some(_) => {
                            return Err(error(format!(
                                "/mutation/{field}/leaveOut: only a form with leaveOut has it, and its value is true."
                            )));
                        }
                    };
                    let args = if leave {
                        Vec::new()
                    } else {
                        word_list(&format!("{field}/args"), &build["args"])?
                    };
                    let build_files = build
                        .get("buildFiles")
                        .map(|globs| word_list(&format!("{field}/buildFiles"), globs))
                        .transpose()?
                        .unwrap_or_default();
                    if package.is_some()
                        || (!leave
                            && (args.iter().filter(|word| *word == "{files}").count() != 1
                                || args
                                    .iter()
                                    .any(|word| word.contains('{') && word != "{files}")))
                        || build_files
                            .iter()
                            .any(|glob| glob.starts_with('/') || glob.contains('\\'))
                    {
                        return Err(error(format!(
                            "/mutation/{field}: only a form without package has build. args contains {{files}} once, as its own word, and no other placeholder. Each glob of buildFiles is relative to the repository root, with /."
                        )));
                    }
                    Ok(RelatedBuild {
                        args,
                        build_files,
                        leave_out: leave,
                    })
                })
                .transpose()?;
            related.push(RelatedForm {
                leave_out,
                build,
                switch,
                coverage,
                options,
                script_options,
                dependents,
                ends_with,
                args,
                require_test: form["requireTest"].as_bool().unwrap(),
                package,
                same_build,
                recheck,
            });
        }
    }
    let imports = value["test"]
        .get("imports")
        .map(|found| {
            let words = strings(&found["words"]);
            let keep = found.get("keep").map(strings).unwrap_or_default();
            let all = found["all"].as_str().unwrap_or_default().to_owned();
            let manifest = found["manifest"].as_str().unwrap_or_default().to_owned();
            let build_files = found.get("buildFiles").map(strings).unwrap_or_default();
            let plain = |word: &str| !word.contains(['{', '}', '\0', '\r', '\n']);
            if manifest.contains(['/', '\\'])
                || manifest.starts_with('.')
                || words.iter().any(|word| !plain(word) || word.starts_with('-'))
                || keep.iter().any(|word| !plain(word) || !word.starts_with('-'))
                || !plain(&all)
                || all.starts_with('-')
                || build_files
                    .iter()
                    .any(|glob| glob.starts_with('/') || glob.contains('\\'))
            {
                return Err(error(
                    "/test/imports: manifest is a file name without a folder. words and all have no placeholder and do not start with -, each keep word starts with - and has no placeholder, and each glob of buildFiles is relative to the repository root, with /."
                        .into(),
                ));
            }
            Ok(TestImports {
                manifest,
                words,
                keep,
                all,
                build_files,
            })
        })
        .transpose()?;
    let mut runners = Runners::default();
    if let Some(found) = value["test"].get("runners") {
        let plain = |field: &str, v: &Value| -> Result<Vec<String>, PackError> {
            let words = strings(v);
            if words.iter().any(|word| word.contains(['\0', '\r', '\n'])) {
                return Err(error(format!(
                    "/test/runners/{field} must list literal words without line breaks or NUL."
                )));
            }
            Ok(words)
        };
        for (index, prefix) in found["prefixes"].as_array().unwrap().iter().enumerate() {
            let prefix = plain(&format!("prefixes/{index}"), prefix)?;
            if prefix.first().is_some_and(|word| word == "{dir}")
                || prefix.iter().filter(|word| *word == "{dir}").count() > 1
                || prefix
                    .iter()
                    .any(|word| word != "{dir}" && word.contains("{dir}"))
            {
                return Err(error(format!(
                    "/test/runners/prefixes/{index} may contain {{dir}} once as a noninitial word."
                )));
            }
            runners.prefixes.push(prefix);
        }
        for (index, form) in found["forms"].as_array().unwrap().iter().enumerate() {
            let field = format!("forms/{index}");
            let words = plain(&format!("{field}/words"), &form["words"])?;
            let args = plain(&format!("{field}/args"), &form["args"])?;
            let refuse_args = form
                .get("refuseArgs")
                .map(|v| plain(&format!("{field}/refuseArgs"), v))
                .transpose()?
                .unwrap_or_default();
            let holds = |words: &[String], name: &str| {
                words
                    .iter()
                    .map(|word| word.matches(name).count())
                    .sum::<usize>()
            };
            // `go test -json` has no results file option: the core copies its standard output.
            let wanted_results = usize::from(form["results"] != "go-json");
            if holds(&args, "{results}") != wanted_results
                || holds(&words, "{results}") != 0
                || words.iter().any(|word| word.starts_with('-'))
                || args.iter().any(|word| !word.starts_with('-'))
            {
                return Err(error(format!(
                    "/test/runners/{field}: words must name the program and its subcommand, and args must be options that hold {{results}} exactly once, except for go-json, which holds it never."
                )));
            }
            let narrow_options = form
                .get("narrowOptions")
                .map(|v| plain(&format!("{field}/narrowOptions"), v))
                .transpose()?;
            if narrow_options.as_ref().is_some_and(|options| {
                options.iter().any(|option| {
                    !option.starts_with('-')
                        || option == "--"
                        || option.contains('{')
                        || refuse_args
                            .iter()
                            .any(|refused| option.starts_with(refused.as_str()))
                })
            }) {
                return Err(error(format!(
                    "/test/runners/{field}/narrowOptions must list options that start with -, have no placeholder and set no option of refuseArgs."
                )));
            }
            let folder_option = form["folderOption"].as_str().map(str::to_owned);
            if folder_option.as_ref().is_some_and(|option| {
                words.len() < 2
                    || !option.starts_with('-')
                    || option == "--"
                    || option.contains(['{', '=', ' '])
            }) {
                return Err(error(format!(
                    "/test/runners/{field}/folderOption must be one option that starts with -, with no placeholder or =, in a form whose words name the program and a subcommand."
                )));
            }
            runners.forms.push(RunnerForm {
                narrow_options,
                folder_option,
                words,
                args,
                refuse_args,
                skip_markers: form
                    .get("skipMarkers")
                    .map(|v| plain(&format!("{field}/skipMarkers"), v))
                    .transpose()?
                    .unwrap_or_default(),
                results: form["results"].as_str().unwrap().to_owned(),
                files: globs(&format!("test/runners/{field}/files"), &form["files"])?,
                failure_summary: form["failureSummary"].as_str().map(str::to_owned),
            });
        }
    }
    let mut checks = Vec::<StaticCheck>::new();
    for check in value["staticChecks"].as_array().unwrap() {
        let id = check["id"].as_str().unwrap();
        if checks.iter().any(|c| c.id == id) {
            return Err(error(format!(
                "/staticChecks repeats id `{id}`. Give each check its own id."
            )));
        }
        if !safe_id(id) {
            return Err(error(
                "/staticChecks/id must be a simple name, with letters, numbers or hyphens.".into(),
            ));
        }
        let command = check["command"].as_str();
        let lint = check["lint"].as_str();
        if command.is_some() == lint.is_some() {
            return Err(error(format!(
                "/staticChecks/{id} must name exactly one of command and lint."
            )));
        }
        if lint.is_some() && check.get("kind").is_some() {
            return Err(error(format!(
                "/staticChecks/{id}: a lint check cannot set kind. Remove kind or use a command check."
            )));
        }
        let test_first = check.get("testFirst");
        let format = check["kind"] == "format";
        let beside_tests = check["besideTests"] == true;
        if lint.is_some() && beside_tests {
            return Err(error(format!(
                "/staticChecks/{id}/besideTests: the core runs a lint check itself. Remove besideTests or use a command check."
            )));
        }
        let covers_syntax_check = check["coversSyntaxCheck"] == true;
        if covers_syntax_check && (lint.is_some() || format) {
            return Err(error(format!(
                "/staticChecks/{id}/coversSyntaxCheck: only a command check that is not a format check can cover syntaxCheck. Remove coversSyntaxCheck."
            )));
        }
        if format && test_first.is_some() {
            return Err(error(format!(
                "/staticChecks/{id}/testFirst: format checks already run at test-first. Remove testFirst."
            )));
        }
        for field in ["allow", "refuse"] {
            if lint.is_some() && test_first.is_some_and(|opt| opt.get(field).is_some()) {
                return Err(error(format!(
                    "/staticChecks/{id}/testFirst: a lint check cannot set {field}. Remove {field} or use a command check."
                )));
            }
        }
        let nearest = check
            .get("nearest")
            .map(|nearest| -> Result<Nearest, PackError> {
                let package = package_key(&nearest["package"]).ok_or_else(|| {
                    error(format!(
                        "/staticChecks/{id}/nearest/package must name a file without slashes and a plain table and key."
                    ))
                })?;
                let command = nearest["command"].as_str().unwrap().to_owned();
                let words = command_words(&command);
                if command.contains(['\0', '\r', '\n'])
                    || words.iter().filter(|word| *word == "{manifest}").count() != 1
                    || words
                        .iter()
                        .any(|word| word != "{manifest}" && word.contains("{manifest}"))
                    || command.matches("{manifest}").count() != 1
                {
                    return Err(error(format!(
                        "/staticChecks/{id}/nearest/command must contain {{manifest}} exactly once as its own word."
                    )));
                }
                Ok(Nearest { package, command })
            })
            .transpose()?;
        if nearest.is_some() && (lint.is_some() || format) {
            return Err(error(format!(
                "/staticChecks/{id}/nearest: only a command check that is not a format check can set nearest."
            )));
        }
        let configured_by = match check.get("configuredBy") {
            None => Vec::new(),
            Some(_) if lint.is_some() => {
                return Err(error(format!(
                    "/staticChecks/{id}/configuredBy: the core runs a lint check itself. Remove configuredBy or use a command check."
                )));
            }
            Some(markers) => config_markers(markers).ok_or_else(|| {
                error(format!(
                    "/staticChecks/{id}/configuredBy must list at least one marker, each with a root file name without slashes, an optional dotted table of plain names, and a key only with a table."
                ))
            })?,
        };
        let covers = match check.get("covers") {
            None => Vec::new(),
            Some(covers) => {
                let entries = covers
                    .as_array()
                    .filter(|entries| !entries.is_empty())
                    .ok_or_else(|| {
                        error(format!(
                            "/staticChecks/{id}/covers: list at least one check key such as `{source}/check`. Remove covers or add one."
                        ))
                    })?;
                let mut found: Vec<String> = Vec::new();
                for entry in entries {
                    let key = entry.as_str().ok_or_else(|| {
                        error(format!(
                            "/staticChecks/{id}/covers: entry `{entry}` must be a check key `{source}/<id>`. Use strings such as `{source}/check`."
                        ))
                    })?;
                    let valid = key.split_once('/').is_some_and(|(pack, target)| {
                        pack == source && safe_id(pack) && safe_id(target)
                    });
                    if !valid {
                        return Err(error(format!(
                            "/staticChecks/{id}/covers: entry `{key}` must be a check key of this pack as `{source}/<id>`, with letters, numbers or hyphens in each name. Change it to a check of `{source}`."
                        )));
                    }
                    if key == format!("{source}/{id}") {
                        return Err(error(format!(
                            "/staticChecks/{id}/covers: `{key}` names the check itself. Name another check of `{source}`."
                        )));
                    }
                    if found.iter().any(|entry| entry == key) {
                        return Err(error(format!(
                            "/staticChecks/{id}/covers repeats `{key}`. List each covered check once."
                        )));
                    }
                    found.push(key.to_owned());
                }
                found
            }
        };
        let compiles_like = match check.get("compilesLike") {
            None => Vec::new(),
            Some(entries) => {
                let entries = entries
                    .as_array()
                    .filter(|entries| !entries.is_empty())
                    .ok_or_else(|| {
                        error(format!(
                            "/staticChecks/{id}/compilesLike: list at least one nonempty list of command words, such as [\"cargo\", \"check\"]. Remove compilesLike or add one."
                        ))
                    })?;
                entries
                    .iter()
                    .map(|entry| {
                        let words = entry.as_array().filter(|words| !words.is_empty()).ok_or_else(|| {
                            error(format!(
                                "/staticChecks/{id}/compilesLike: entry `{entry}` must be a nonempty list of command words, such as [\"cargo\", \"check\"]."
                            ))
                        })?;
                        words
                            .iter()
                            .map(|word| {
                                let text = word.as_str().ok_or_else(|| {
                                    error(format!(
                                        "/staticChecks/{id}/compilesLike: word `{word}` must be a plain command word with letters, digits, `-`, `_`, `.` or `/` and no whitespace."
                                    ))
                                })?;
                                if !plain_compiles_word(text) {
                                    return Err(error(format!(
                                        "/staticChecks/{id}/compilesLike: word `{text}` must use only letters, digits, `-`, `_`, `.` or `/`, with no whitespace."
                                    )));
                                }
                                Ok(text.to_owned())
                            })
                            .collect::<Result<Vec<_>, PackError>>()
                    })
                    .collect::<Result<Vec<_>, PackError>>()?
            }
        };
        checks.push(StaticCheck {
            id: id.into(),
            command: command
                .map(String::from)
                .unwrap_or_else(|| format!("adlc-lint {}", lint.unwrap())),
            scripts: check.get("scripts").map(strings).unwrap_or_default(),
            lint: lint.map(String::from),
            format,
            beside_tests,
            covers_syntax_check,
            test_first: test_first.map(|opt| TestFirstCheck {
                allow: opt.get("allow").map(strings).unwrap_or_default(),
                refuse: opt.get("refuse").map(strings).unwrap_or_default(),
            }),
            nearest,
            configured_by,
            set_aside_by: Vec::new(),
            covers,
            compiles_like,
        });
    }
    if !safe_id(source) {
        return Err(error(
            "/id must be a simple name, with letters, numbers or hyphens.".into(),
        ));
    }
    let prefix = format!("{source}/");
    for check in &checks {
        for key in &check.covers {
            let target_id = key.strip_prefix(&prefix).expect("covers key was validated");
            let target = checks.iter().find(|target| target.id == target_id).ok_or_else(|| {
                error(format!(
                    "/staticChecks/{}/covers: `{key}` names no check of this pack. Name a check id from staticChecks, such as `{prefix}check`.",
                    check.id
                ))
            })?;
            if target.lint.is_some() {
                return Err(error(format!(
                    "/staticChecks/{}/covers: `{key}` is a lint check, which the core runs itself and cannot be covered. Remove `{key}` from covers or cover a command check.",
                    check.id
                )));
            }
            if check.format != target.format {
                let kind = if check.format { "format" } else { "non-format" };
                let target_kind = if target.format {
                    "format"
                } else {
                    "non-format"
                };
                return Err(error(format!(
                    "/staticChecks/{}/covers: {kind} check `{}` can cover only a {kind} check, but `{key}` is {target_kind}. Remove `{key}` or cover a {kind} check.",
                    check.id, check.id
                )));
            }
        }
    }
    let graph: Vec<Vec<usize>> = checks
        .iter()
        .map(|check| {
            check
                .covers
                .iter()
                .filter_map(|key| {
                    let target = key.strip_prefix(&prefix)?;
                    checks.iter().position(|check| check.id == target)
                })
                .collect()
        })
        .collect();
    if let Some((from, cycle)) = find_cover_cycle(&graph) {
        let bad = format!(
            "{prefix}{}",
            checks[*cycle.last().expect("a cycle has a node")].id
        );
        let chain = cycle
            .iter()
            .map(|&index| format!("{prefix}{}", checks[index].id))
            .collect::<Vec<_>>()
            .join(" -> ");
        return Err(error(format!(
            "/staticChecks/{}/covers: `{bad}` makes a cover cycle (`{chain}`). Remove one of the covers.",
            checks[from].id
        )));
    }
    let mut grammars = Vec::new();
    if let Some(entries) = value["grammars"].as_array() {
        for entry in entries {
            grammars.push(Grammar {
                files: globs("grammars/files", &entry["files"])?,
                wasm: entry["wasm"].as_str().unwrap().into(),
            });
        }
    }
    let check_outputs = value.get("checkOutputs").map(strings).unwrap_or_default();
    if let Some(bad) = check_outputs.iter().find(|path| !plain_output(path)) {
        return Err(error(format!(
            "/checkOutputs entry `{bad}` must be an exact relative path with no glob, `.` or `..` part."
        )));
    }
    let set_aside_by = match value.get("setAsideBy") {
        None => Vec::new(),
        Some(markers) => config_markers(markers).ok_or_else(|| {
            error(
                "/setAsideBy must list at least one marker, each with a root file name without slashes, an optional dotted table of plain names, and a key only with a table.".into(),
            )
        })?,
    };
    for check in checks.iter_mut().filter(|check| check.lint.is_none()) {
        check.set_aside_by = set_aside_by.clone();
    }
    let mut version_checks = Vec::new();
    for entry in value
        .get("versionChecks")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
    {
        let program = entry["program"].as_str().unwrap_or_default();
        if program.is_empty() || program.contains(['/', '\\']) || program.starts_with('.') {
            return Err(error(format!(
                "/versionChecks program `{program}` must be a plain program name, such as node."
            )));
        }
        version_checks.push(VersionCheck {
            program: program.into(),
            missing: entry["missing"].as_str().unwrap_or_default().into(),
            fix: entry["fix"].as_str().unwrap_or_default().into(),
            minimum_major: entry["minimumMajor"].as_u64(),
            minimum_minor: entry["minimumMinor"].as_u64(),
            version_args: entry
                .get("versionArgs")
                .map(strings)
                .unwrap_or_else(|| vec!["--version".to_owned()]),
        });
    }
    let setup = value.get("setup").map(|setup| Setup {
        tools: strings(&setup["tools"]),
        missing: strings(&setup["missing"]),
        fix: setup["fix"].as_str().unwrap().to_owned(),
        package_file: setup["packageFile"].as_str().map(String::from),
        dependencies: setup["dependencies"].as_str().map(String::from),
        bins: setup["bins"]
            .as_array()
            .into_iter()
            .flatten()
            .map(|bin| Bin {
                tool: bin["tool"].as_str().unwrap_or_default().into(),
                manifest: bin["manifest"].as_str().unwrap_or_default().into(),
                name: bin["name"].as_str().unwrap_or_default().into(),
            })
            .collect(),
    });
    if let Some(setup) = &setup {
        let relative = |path: &str| {
            !path.contains(['\\', ':'])
                && !path.split('/').any(|part| matches!(part, "" | "." | ".."))
        };
        for bin in &setup.bins {
            if !setup.tools.contains(&bin.tool)
                || !relative(&bin.manifest)
                || bin.name.is_empty()
                || bin.name.contains(['/', '\\', ':'])
            {
                return Err(error(
                    "/setup/bins entries must name a path of /setup/tools, a relative package file with forward slashes, and a plain entry name.".into(),
                ));
            }
        }
    }
    if let Some(setup) = &setup
        && setup.tools.iter().any(|tool| {
            tool.contains(['\\', ':'])
                || tool.split('/').any(|part| matches!(part, "" | "." | ".."))
        })
    {
        return Err(error(
            "/setup/tools must list relative file paths with forward slashes.".into(),
        ));
    }
    if let Some(file) = setup.as_ref().and_then(|setup| setup.package_file.as_ref())
        && (file.contains(['/', '\\', ':']) || matches!(file.as_str(), "" | "." | ".."))
    {
        return Err(error(
            "/setup/packageFile must be a plain file name, such as package.json.".into(),
        ));
    }
    if let Some(setup) = &setup
        && let Some(folder) = &setup.dependencies
    {
        if folder.contains(['/', '\\', ':']) || matches!(folder.as_str(), "" | "." | "..") {
            return Err(error(
                "/setup/dependencies must be a plain folder name.".into(),
            ));
        }
        if setup.package_file.is_none() {
            return Err(error(
                "/setup/dependencies needs /setup/packageFile, the file that marks the package folder.".into(),
            ));
        }
    }
    let mut copies = Copies::default();
    if let Some(copies_value) = value.get("copies") {
        if let Some(env) = copies_value.get("env") {
            let entries = env.as_array().ok_or_else(|| {
                error("/copies/env must be a list of {name, value} entries.".into())
            })?;
            for (index, entry) in entries.iter().enumerate() {
                let name = entry["name"].as_str().unwrap_or("");
                let value = entry["value"].as_str().unwrap_or("");
                let plain_name = name
                    .chars()
                    .next()
                    .is_some_and(|c| c.is_ascii_alphabetic() || c == '_')
                    && name.chars().all(|c| c.is_ascii_alphanumeric() || c == '_');
                if !plain_name {
                    return Err(error(format!(
                        "/copies/env/{index}/name: `{name}` must start with an ASCII letter or `_` and use only letters, digits and `_`."
                    )));
                }
                if value.is_empty() || value.contains(['\0', '\r', '\n']) {
                    return Err(error(format!(
                        "/copies/env/{index}/value: the value of `{name}` must be a nonempty string on one line without NUL."
                    )));
                }
                copies.env.push(CopyEnv {
                    name: name.to_owned(),
                    value: value.to_owned(),
                });
            }
        }
        if let Some(keep) = copies_value.get("keep") {
            let entries = keep.as_array().ok_or_else(|| {
                error("/copies/keep must be a list of {dir, nextTo} entries.".into())
            })?;
            for (index, entry) in entries.iter().enumerate() {
                let dir = entry["dir"].as_str().unwrap_or("");
                if !plain_output(dir) {
                    return Err(error(format!(
                        "/copies/keep/{index}/dir: `{dir}` must be a plain relative path with `/` and no empty, `.` or `..` part."
                    )));
                }
                let next_to = entry
                    .get("nextTo")
                    .and_then(Value::as_array)
                    .filter(|names| !names.is_empty())
                    .ok_or_else(|| {
                        error(format!(
                            "/copies/keep/{index}/nextTo: list at least one plain file name such as package.json."
                        ))
                    })?;
                let mut next_to_found = Vec::new();
                for name in next_to {
                    let name = name.as_str().unwrap_or("");
                    if !plain_next_to(name) {
                        return Err(error(format!(
                            "/copies/keep/{index}/nextTo: `{name}` must be a plain file name without `/`, such as package.json."
                        )));
                    }
                    next_to_found.push(name.to_owned());
                }
                copies.keep.push(CopyKeep {
                    dir: dir.to_owned(),
                    next_to: next_to_found,
                });
            }
        }
    }
    Ok(Pack {
        id: source.into(),
        files: globs("files", &value["files"])?,
        test_files: globs("testFiles", &value["testFiles"])?,
        test_modules: value
            .get("testModules")
            .map(|rule| {
                Ok::<_, PackError>(TestModules {
                    files: globs("testModules/files", &rule["files"])?,
                    item: rule["item"].as_str().unwrap().into(),
                    attribute_item: rule["attributeItem"].as_str().unwrap().into(),
                    attribute: rule["attribute"].as_str().unwrap().into(),
                    exclude_attributes: rule
                        .get("excludeAttributes")
                        .map(strings)
                        .unwrap_or_default(),
                    inner_attribute_item: rule["innerAttributeItem"].as_str().map(String::from),
                    shebang_item: rule["shebangItem"].as_str().map(String::from),
                    condition_attributes: rule
                        .get("conditionAttributes")
                        .map(strings)
                        .unwrap_or_default(),
                    assertion_names: rule
                        .get("assertionNames")
                        .map(strings)
                        .unwrap_or_default(),
                    definition_items: rule
                        .get("definitionItems")
                        .map(strings)
                        .unwrap_or_default(),
                    import_item: rule["importItem"].as_str().map(String::from),
                    path_separator: rule["pathSeparator"].as_str().map(String::from),
                    macro_import_items: rule
                        .get("macroImportItems")
                        .map(strings)
                        .unwrap_or_default(),
                    macro_import_attributes: rule
                        .get("macroImportAttributes")
                        .map(strings)
                        .unwrap_or_default(),
                    module_files: rule.get("moduleFiles").map(strings).unwrap_or_default(),
                    module_path_attribute: rule["modulePathAttribute"].as_str().map(String::from),
                })
            })
            .transpose()?,
        compiled: value["compiled"].as_bool().unwrap_or(false),
        test_focus_skip_markers: value
            .get("testFocusSkipMarkers")
            .map(strings)
            .unwrap_or_default(),
        mutation: Mutation {
            stop_at: mutation
                .get("stopAt")
                .map(|stop| {
                    let text = |key: &str| stop[key].as_str().unwrap_or("").to_owned();
                    let stop = StopAt {
                        prefix: text("prefix"),
                        suffix: text("suffix"),
                        passed: text("passed"),
                        alone: stop["alone"]
                            .as_array()
                            .into_iter()
                            .flatten()
                            .map(|word| word.as_str().unwrap_or("").to_owned())
                            .collect(),
                    };
                    // The prefix can be empty, as for a runner whose test lines start with the
                    // test's name.
                    if [&stop.suffix, &stop.passed]
                        .iter()
                        .any(|part| part.trim().is_empty())
                        || [&stop.prefix, &stop.suffix, &stop.passed]
                            .iter()
                            .any(|part| part.contains(['\r', '\n', '\0']))
                        || stop.alone.iter().filter(|word| *word == "{test}").count() != 1
                        || stop.alone.iter().any(|word| {
                            word.contains(['\r', '\n', '\0'])
                                || (word != "{test}" && word.contains("{test}"))
                        })
                    {
                        return Err(error(
                            "/mutation/stopAt needs a prefix, which can be empty, a suffix and a passed suffix, each on one line, and alone words with {test} once as its own word.".to_owned(),
                        ));
                    }
                    Ok(stop)
                })
                .transpose()?,
            related,
            related_prefixes,
            added_test_names: mutation
                .get("addedTestNames")
                .map(|names| globs("mutation/addedTestNames", names))
                .transpose()?,
            added_test_forbidden_dirs: mutation
                .get("addedTestForbiddenDirs")
                .map(|dirs| {
                    let dirs = strings(dirs);
                    if dirs.iter().any(|dir| {
                        dir.is_empty() || dir.contains(['/', '\\', '\0', '\r', '\n'])
                    }) {
                        return Err(error(
                            "/mutation/addedTestForbiddenDirs must list folder names without slashes."
                                .into(),
                        ));
                    }
                    Ok(dirs)
                })
                .transpose()?
                .unwrap_or_default(),
            style_only: mutation["styleOnly"].as_bool().unwrap_or(false),
            env: mutation
                .get("env")
                .map(|env| {
                    let entries = env.as_array().map(Vec::as_slice).unwrap_or_default();
                    entries
                        .iter()
                        .map(|entry| {
                            let name = entry["name"].as_str().unwrap_or("");
                            let value = entry["value"].as_str().unwrap_or("");
                            let plain_name = name
                                .chars()
                                .next()
                                .is_some_and(|c| c.is_ascii_uppercase() || c == '_')
                                && name
                                    .chars()
                                    .all(|c| c.is_ascii_uppercase() || c.is_ascii_digit() || c == '_');
                            if !plain_name || value.contains(['\0', '\r', '\n']) {
                                return Err(error(
                                    "/mutation/env must list {name, value} entries: a name of uppercase letters, digits and `_` that does not start with a digit, and a value on one line.".into(),
                                ));
                            }
                            Ok((name.to_owned(), value.to_owned()))
                        })
                        .collect::<Result<Vec<_>, _>>()
                })
                .transpose()?
                .unwrap_or_default(),
            parallel: mutation
                .get("parallel")
                .map(|parallel| {
                    let plain = |name: &str| {
                        !name.is_empty()
                            && !matches!(name, "." | "..")
                            && !name.contains(['/', '\\', '\0', '\r', '\n'])
                    };
                    let shared = parallel
                        .get("shared")
                        .map(|shared| {
                            let field = |key: &str| shared[key].as_str().unwrap_or("").to_owned();
                            let own_dirs = strings(&shared["ownDirs"]);
                            let shared = SharedDir {
                                dir: field("dir"),
                                next_to: field("nextTo"),
                                own_dirs,
                            };
                            for (key, bad) in [
                                ("dir", !plain(&shared.dir)),
                                ("nextTo", !plain(&shared.next_to)),
                                ("ownDirs", !shared.own_dirs.iter().all(|dir| plain(dir))),
                            ] {
                                if bad {
                                    return Err(error(format!(
                                        "/mutation/parallel/shared/{key} must hold plain folder or file names without slashes."
                                    )));
                                }
                            }
                            Ok(shared)
                        })
                        .transpose()?;
                    Ok(Parallel { shared })
                })
                .transpose()?,
        },
        test: TestSpec {
            command: None,
            results: value["test"]["results"].as_str().map(String::from),
            runners,
            imports,
        },
        static_checks: checks,
        syntax_check: value["syntaxCheck"].as_str().map(String::from),
        setup,
        grammars,
        rules: value["rules"].as_str().map(String::from),
        check_outputs,
        version_checks,
        set_aside_by,
        copies,
    })
}

fn static_check_pointer(value: &Value, pointer: &str) -> String {
    let Some(rest) = pointer.strip_prefix("/staticChecks/") else {
        return pointer.to_owned();
    };
    let (index, tail) = match rest.find('/') {
        Some(at) => (&rest[..at], &rest[at..]),
        None => (rest, ""),
    };
    let named = tail == "/covers"
        || tail.starts_with("/covers/")
        || tail == "/compilesLike"
        || tail.starts_with("/compilesLike/");
    if !named {
        return pointer.to_owned();
    }
    let Some(id) = index
        .parse::<usize>()
        .ok()
        .and_then(|index| value["staticChecks"].get(index))
        .and_then(|check| check.get("id"))
        .and_then(Value::as_str)
    else {
        return pointer.to_owned();
    };
    format!("/staticChecks/{id}{tail}")
}

fn plain_compiles_word(word: &str) -> bool {
    !word.is_empty()
        && word
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.' | '/'))
}

fn plain_next_to(name: &str) -> bool {
    !name.is_empty() && !matches!(name, "." | "..") && !name.contains(['/', '\\', '\0', '\r', '\n'])
}

fn find_cover_cycle(graph: &[Vec<usize>]) -> Option<(usize, Vec<usize>)> {
    fn visit(
        node: usize,
        graph: &[Vec<usize>],
        state: &mut [u8],
        stack: &mut Vec<usize>,
    ) -> Option<(usize, Vec<usize>)> {
        state[node] = 1;
        stack.push(node);
        for &next in &graph[node] {
            if state[next] == 1 {
                let at = stack
                    .iter()
                    .position(|&item| item == next)
                    .expect("a visiting node is on the stack");
                let mut cycle = stack[at..].to_vec();
                cycle.push(next);
                return Some((node, cycle));
            }
            if state[next] == 0
                && let Some(found) = visit(next, graph, state, stack)
            {
                return Some(found);
            }
        }
        stack.pop();
        state[node] = 2;
        None
    }
    let mut state = vec![0u8; graph.len()];
    for start in 0..graph.len() {
        if state[start] == 0 {
            let mut stack = Vec::new();
            if let Some(found) = visit(start, graph, &mut state, &mut stack) {
                return Some(found);
            }
        }
    }
    None
}

/// The `leaveOut` of a related form: a package key, the places of the dependency lists, and
/// words that hold `{dir}` once. `None` when a part breaks these rules.
fn leave_out(found: &Value) -> Option<LeaveOut> {
    let package = package_key(&found["package"])?;
    let plain = |part: &str| {
        !part.is_empty()
            && part
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
    };
    let mut dependencies = Vec::new();
    for list in found["dependencies"].as_array()? {
        let table = list["table"].as_str()?;
        let key = match list.get("key") {
            Some(key) => Some(key.as_str()?),
            None => None,
        };
        if !table.split('.').all(plain) || key.is_some_and(|key| !plain(key)) {
            return None;
        }
        dependencies.push(DependencyList {
            table: table.to_owned(),
            key: key.map(str::to_owned),
        });
    }
    let each = found["each"]
        .as_array()?
        .iter()
        .map(|word| word.as_str().map(str::to_owned))
        .collect::<Option<Vec<_>>>()?;
    let bad = dependencies.is_empty()
        || each.iter().any(|word| word.contains(['\0', '\r', '\n']))
        || each
            .iter()
            .map(|word| word.matches("{dir}").count())
            .sum::<usize>()
            != 1
        || each
            .iter()
            .any(|word| word.replace("{dir}", "").contains(['{', '}']));
    (!bad).then_some(LeaveOut {
        package,
        dependencies,
        each,
    })
}

fn package_key(package: &Value) -> Option<PackageKey> {
    let package = PackageKey {
        manifest: package["manifest"].as_str()?.into(),
        table: package["table"].as_str()?.into(),
        key: package["key"].as_str()?.into(),
    };
    let plain = |part: &str| {
        !part.is_empty()
            && part
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
    };
    (!package.manifest.is_empty()
        && !package.manifest.contains(['/', '\\', '\0', '\r', '\n'])
        && !matches!(package.manifest.as_str(), "." | "..")
        && plain(&package.table)
        && plain(&package.key))
    .then_some(package)
}

fn config_markers(markers: &Value) -> Option<Vec<ConfigMarker>> {
    let plain = |part: &str| {
        !part.is_empty()
            && part
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
    };
    let markers = markers.as_array().filter(|markers| !markers.is_empty())?;
    markers
        .iter()
        .map(|marker| {
            let marker = ConfigMarker {
                file: marker["file"].as_str()?.into(),
                table: match marker.get("table") {
                    None => None,
                    Some(table) => Some(table.as_str()?.to_owned()),
                },
                key: match marker.get("key") {
                    None => None,
                    Some(key) => Some(key.as_str()?.to_owned()),
                },
            };
            (plain_output(&marker.file)
                && !marker.file.contains('/')
                && marker
                    .table
                    .as_deref()
                    .is_none_or(|table| table.split('.').all(plain))
                && marker.key.as_deref().is_none_or(plain)
                && (marker.key.is_none() || marker.table.is_some()))
            .then_some(marker)
        })
        .collect()
}

/// A declared check output is a plain relative path: no glob, no `.` or `..` part.
pub fn plain_output(path: &str) -> bool {
    !path.is_empty()
        && path.split('/').all(|part| {
            !part.is_empty()
                && !matches!(part, "." | "..")
                && part
                    .chars()
                    .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.'))
        })
}

fn safe_id(id: &str) -> bool {
    !id.is_empty() && id.chars().all(|c| c.is_ascii_alphanumeric() || c == '-')
}

/// The environment variables of the `mutation.env` of every built-in pack. Each mutant test
/// run gets them (contract §11.1, "Mutation").
pub fn mutant_env() -> Vec<(&'static str, &'static str)> {
    builtin()
        .map(|packs| {
            packs
                .iter()
                .flat_map(|pack| &pack.mutation.env)
                .map(|(name, value)| (name.as_str(), value.as_str()))
                .collect()
        })
        .unwrap_or_default()
}

/// The names of the dependency and cache folders of every built-in pack (`localCaches`). The
/// repeat guards of `done` leave such folders out of the local ignored files (contract §7.2,
/// "Rules for `done`: an unchanged repeat").
pub fn local_caches() -> BTreeSet<String> {
    BUILT_IN
        .iter()
        .filter_map(|pack| serde_json::from_str::<Value>(pack.manifest).ok())
        .flat_map(|manifest| {
            manifest["localCaches"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(|name| name.as_str().map(str::to_owned))
                .collect::<Vec<_>>()
        })
        .collect()
}

pub fn builtin() -> Result<&'static [Pack], PackError> {
    static PACKS: OnceLock<Result<Vec<Pack>, PackError>> = OnceLock::new();
    PACKS
        .get_or_init(|| BUILT_IN.iter().map(|p| parse(p.id, p.manifest)).collect())
        .as_deref()
        .map_err(Clone::clone)
}
