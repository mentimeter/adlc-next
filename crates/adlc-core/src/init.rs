//! Create repository settings without changing kept values.
use crate::refusal::Refusal;
use serde_json::{Value, json};
use std::fs::{self, OpenOptions};
use std::io::Write;
use std::path::Path;
use std::sync::atomic::{AtomicU64, Ordering};

mod proposals;

pub use adlc_models::DEFAULT_MODELS;

fn refused(message: impl Into<String>) -> Refusal {
    Refusal::new(
        "init-config",
        message,
        "Fix .adlc/config.json or its folder, then run adlc-next init again.",
    )
}

fn manifest_error(file: &str, message: impl Into<String>) -> Refusal {
    Refusal::new(
        "init-config",
        message,
        format!("Fix {file}, then run adlc-next init again."),
    )
}

#[derive(Debug)]
struct Detection {
    packs: Vec<String>,
    tests: Vec<String>,
    missing_dependencies: Vec<String>,
    /// What a proposed test command does beside the tests, by command.
    effects: Vec<(String, String)>,
}

#[derive(serde::Deserialize)]
struct RootPack {
    id: String,
    files: Vec<String>,
    test: TestKind,
    dependency: Option<String>,
}

#[derive(serde::Deserialize)]
#[serde(rename_all = "lowercase")]
enum TestKind {
    Cargo,
    Package,
    Bundle,
    Python,
    Go,
}

fn root_packs() -> Vec<RootPack> {
    serde_json::from_str(include_str!("../../../packs/init/detection.json"))
        .expect("built-in root detection is valid JSON")
}

fn detected_root_packs(
    top: &Path,
    is_file: impl Fn(&Path) -> bool,
) -> impl Iterator<Item = (RootPack, String)> {
    root_packs().into_iter().filter_map(move |pack| {
        let marker = pack.files.iter().find(|file| is_file(&top.join(file)))?;
        let marker = marker.clone();
        Some((pack, marker))
    })
}

pub(crate) fn detected_pack_ids(top: &Path, is_file: impl Fn(&Path) -> bool) -> Vec<String> {
    detected_root_packs(top, is_file)
        .map(|(pack, _)| pack.id)
        .collect()
}

fn declares(value: &Value, dependency: &str) -> bool {
    ["dependencies", "devDependencies"]
        .iter()
        .any(|key| value[*key].get(dependency).is_some())
}

fn read_package(folder: &Path) -> Option<Value> {
    serde_json::from_str(&fs::read_to_string(folder.join("package.json")).ok()?).ok()
}

/// The folders below the root that hold a `package.json`, outside the pack's installed dependencies.
pub(crate) fn nested_packages(top: &Path, pack_id: &str) -> Vec<String> {
    let skip = adlc_packs::manifest::builtin().ok().and_then(|packs| {
        packs
            .iter()
            .find(|pack| pack.id == pack_id)?
            .setup
            .as_ref()?
            .dependencies
            .clone()
    });
    adlc_packs::nested_package_folders(top, "package.json", skip.as_deref())
}

/// The package folders of `pack_id` that declare its detection dependency, root (`""`) first.
/// Empty when the pack names no dependency.
pub(crate) fn dependency_homes(top: &Path, pack_id: &str) -> Vec<String> {
    let Some(dependency) = root_packs()
        .into_iter()
        .find(|pack| pack.id == pack_id)
        .and_then(|pack| pack.dependency)
    else {
        return Vec::new();
    };
    std::iter::once(String::new())
        .chain(nested_packages(top, pack_id))
        .filter(|folder| {
            read_package(&top.join(folder)).is_some_and(|value| declares(&value, &dependency))
        })
        .collect()
}

/// Whether the repository shows that it runs RSpec: an `.rspec` file, or an `rspec` gem in the `Gemfile`.
fn uses_rspec(top: &Path) -> bool {
    top.join(".rspec").is_file()
        || fs::read_to_string(top.join("Gemfile")).is_ok_and(|gemfile| {
            gemfile.lines().any(|line| {
                let line = line.trim_start();
                line.strip_prefix("gem")
                    .map(str::trim_start)
                    .and_then(|rest| rest.strip_prefix(['"', '\'']))
                    .is_some_and(|name| name.starts_with("rspec"))
            })
        })
}

/// Whether a line of an INI or TOML file is the section header `name`.
fn section(text: &str, name: &str) -> bool {
    text.lines().any(|line| {
        let line = line.split('#').next().unwrap_or("").trim();
        line.strip_prefix('[')
            .and_then(|inner| inner.strip_suffix(']'))
            .is_some_and(|inner| inner.trim() == name)
    })
}

/// Whether the text names the package `pytest` or a `pytest-` plugin as a quoted
/// requirement, such as `"pytest>=8"` or `'pytest-cov'`.
fn names_pytest(text: &str) -> bool {
    ["\"pytest", "'pytest"].iter().any(|start| {
        text.match_indices(start).any(|(at, found)| {
            text[at + found.len()..]
                .chars()
                .next()
                .is_some_and(|next| !(next.is_ascii_alphanumeric() || next == '_'))
        })
    })
}

/// Whether the repository shows that it runs pytest: a pytest config file, a pytest table or
/// section in `pyproject.toml`, `setup.cfg` or `tox.ini`, a root `conftest.py`, or `pytest` as a
/// requirement in `pyproject.toml`. A `pyproject.toml` alone names no test runner.
fn uses_pytest(top: &Path) -> bool {
    let read = |name: &str| fs::read_to_string(top.join(name)).unwrap_or_default();
    let pyproject = read("pyproject.toml");
    ["pytest.ini", ".pytest.ini", "conftest.py"]
        .iter()
        .any(|name| top.join(name).is_file())
        || section(&pyproject, "tool.pytest.ini_options")
        || section(&pyproject, "tool.pytest")
        || names_pytest(&pyproject)
        || section(&read("setup.cfg"), "tool:pytest")
        || section(&read("tox.ini"), "pytest")
}

/// The command prefix of the environment manager that the root lock file names, and what it
/// does beside the command, or `None` when no lock file names one.
fn python_manager(top: &Path) -> Option<(&'static str, &'static str)> {
    [
        (
            "uv.lock",
            "uv run --locked",
            "uv run first syncs the project environment from uv.lock, so it can download and install packages",
        ),
        (
            "poetry.lock",
            "poetry run",
            "poetry run uses the environment of the project and installs nothing",
        ),
        (
            "pdm.lock",
            "pdm run",
            "pdm run uses the environment of the project",
        ),
    ]
    .into_iter()
    .find(|(lock, _, _)| top.join(lock).is_file())
    .map(|(_, prefix, effect)| (prefix, effect))
}

/// The pytest command for the environment manager that the root lock file names, and what
/// it does beside the tests.
fn pytest_command(top: &Path) -> (String, String) {
    let tests = "pytest runs the tests and each conftest.py as they are; the core starts no service, database or container for them";
    match python_manager(top) {
        Some((prefix, effect)) => (format!("{prefix} pytest"), format!("{effect}; {tests}")),
        None => (
            "python3 -m pytest".into(),
            format!(
                "it runs the python3 that is first on PATH, so activate the project's virtual environment first or set test.command; {tests}"
            ),
        ),
    }
}

/// The `staticChecks` that init adds for the Python checks that the working tree configures,
/// and its lines. The checks run through the environment manager of the root lock file. Without
/// one, the pack's commands run the tools on PATH, and init adds nothing.
fn python_static_checks(top: &Path) -> (serde_json::Map<String, Value>, Vec<String>) {
    let mut overrides = serde_json::Map::new();
    let mut lines = Vec::new();
    let Some(pack) = adlc_packs::manifest::builtin()
        .ok()
        .and_then(|packs| packs.iter().find(|pack| pack.id == "python"))
    else {
        return (overrides, lines);
    };
    let manager = python_manager(top);
    let mut on_path = Vec::new();
    for check in &pack.static_checks {
        let key = format!("python/{}", check.id);
        let configured = adlc_packs::static_commands::configured_with(check, |file| {
            let path = top.join(file);
            path.is_file().then(|| fs::read(path).unwrap_or_default())
        });
        if !configured {
            lines.push(format!(
                "static checks: note: {key} does not run until the repository has {}, or staticChecks sets {key}.",
                adlc_packs::static_commands::describe_markers(check)
            ));
        } else if let Some((prefix, _)) = manager {
            overrides.insert(key, json!(format!("{prefix} {}", check.command)));
        } else {
            on_path.push(key);
        }
    }
    if let Some((prefix, effect)) = manager.filter(|_| !overrides.is_empty()) {
        let keys: Vec<&str> = overrides.keys().map(String::as_str).collect();
        lines.insert(
            0,
            format!(
                "static checks: added ({}, through `{prefix}`)",
                keys.join(", ")
            ),
        );
        lines.insert(1, format!("static checks: note: {effect}."));
    } else if !on_path.is_empty() {
        lines.insert(
            0,
            format!(
                "static checks: note: the tools of {} run from PATH; activate the project's virtual environment, or set staticChecks in .adlc/config.json.",
                on_path.join(", ")
            ),
        );
    }
    (overrides, lines)
}

/// The test script of a package that `init` can name as a command, or `None`.
fn test_script(value: &Value) -> Option<&str> {
    value["scripts"]["test"]
        .as_str()
        .filter(|test| !test.trim().is_empty() && !test.contains("no test specified"))
}

/// The command that runs the test script of the package in `folder`, from the repository root.
fn nested_test_command(manager: &str, folder: &str) -> String {
    match manager {
        "pnpm" => format!("pnpm --dir {folder} test"),
        "yarn" => format!("yarn --cwd {folder} test"),
        "bun" => format!("bun --cwd {folder} run test"),
        _ => format!("npm --prefix {folder} test"),
    }
}

fn workspace_header(line: &str) -> bool {
    let line = line.split('#').next().unwrap_or("").trim();
    if line.starts_with("[[") {
        return false;
    }
    line.strip_prefix('[')
        .and_then(|inner| inner.strip_suffix(']'))
        .is_some_and(|inner| inner.split('.').next().unwrap_or("").trim() == "workspace")
}

/// The direct runner command for a test script that is one plain Vitest or Jest call.
/// Mutation can select related tests only for a direct runner, not for `npm test`.
fn direct_runner(script: &str) -> Option<&'static str> {
    match script.split_whitespace().collect::<Vec<_>>().as_slice() {
        ["vitest"] | ["vitest", "run"] => Some("npx vitest run"),
        ["jest"] => Some("npx jest"),
        _ => None,
    }
}

fn detect(top: &Path) -> Result<Detection, Refusal> {
    let mut found = Detection {
        packs: Vec::new(),
        tests: Vec::new(),
        missing_dependencies: Vec::new(),
        effects: Vec::new(),
    };
    for (pack, marker) in detected_root_packs(top, Path::is_file) {
        found.packs.push(format!("{} ({marker})", pack.id));
        match pack.test {
            TestKind::Cargo => {
                let cargo = fs::read_to_string(top.join("Cargo.toml")).map_err(|e| {
                    manifest_error("Cargo.toml", format!("Cannot read Cargo.toml: {e}."))
                })?;
                let workspace = cargo.lines().any(workspace_header);
                found.tests.push(
                    if workspace {
                        "cargo test --workspace"
                    } else {
                        "cargo test"
                    }
                    .into(),
                );
            }
            TestKind::Python => {
                // A pyproject.toml names no test runner and no environment manager. Propose
                // pytest only when the repository shows it.
                if uses_pytest(top) {
                    let (command, effect) = pytest_command(top);
                    found.effects.push((command.clone(), effect));
                    found.tests.push(command);
                }
            }
            TestKind::Go => {
                // Every Go module has the standard test tool, so `go.mod` is enough.
                found.tests.push("go test ./...".into());
            }
            TestKind::Bundle => {
                // A Gemfile does not name a test runner. Propose one only when the repository shows it.
                if uses_rspec(top) {
                    found.tests.push("bundle exec rspec".into());
                }
            }
            TestKind::Package => {
                let package = top.join("package.json");
                let value: Value = if package.is_file() {
                    let text = fs::read_to_string(package).map_err(|e| {
                        manifest_error("package.json", format!("Cannot read package.json: {e}."))
                    })?;
                    serde_json::from_str(&text).map_err(|e| {
                        manifest_error("package.json", format!("Invalid package.json: {e}."))
                    })?
                } else {
                    json!({})
                };
                let nested = nested_packages(top, &pack.id);
                let packages: Vec<(String, Value)> = nested
                    .into_iter()
                    .filter_map(|folder| {
                        let value = read_package(&top.join(&folder))?;
                        Some((folder, value))
                    })
                    .collect();
                if let Some(dependency) = pack.dependency.filter(|dependency| {
                    !declares(&value, dependency)
                        && !packages
                            .iter()
                            .any(|(_, value)| declares(value, dependency))
                }) {
                    found.missing_dependencies.push(dependency);
                }
                let manager = adlc_packs::static_commands::package_manager(top);
                if let Some(test) = test_script(&value) {
                    if let Some(runner) = direct_runner(test) {
                        // `npm test` matches no related-test prefix; `npx` does.
                        found.tests.push(runner.into());
                    } else {
                        // The package manager runs the script; do not copy its shell text.
                        found.tests.push(format!("{manager} test"));
                    }
                } else {
                    // The root has no test script. Name each nested package that has one.
                    found.tests.extend(
                        packages
                            .iter()
                            .filter(|(_, value)| test_script(value).is_some())
                            .map(|(folder, _)| nested_test_command(manager, folder)),
                    );
                }
            }
        }
    }
    Ok(found)
}

pub(crate) fn test_suggestions(top: &Path) -> Vec<String> {
    detect(top).map_or_else(|_| Vec::new(), |found| found.tests)
}

/// How `init` treats proposals.
#[derive(Debug, Default)]
pub struct Proposing {
    /// `--apply-proposals`: write the proposals.
    pub apply: bool,
    /// `--agent-checks <file>`: the agent's `repositoryChecks` proposals.
    pub agent_checks: Option<std::path::PathBuf>,
    /// `--agent-models <file>`: the agent's model families and the models it can reach.
    pub agent_models: Option<std::path::PathBuf>,
}

/// Run from any folder in the working tree. Never stage or commit settings.
/// With `learn_ci`, also add the learn job workflow when it is missing, signed or unsigned.
/// With `verify_ci`, also add the pull request verify workflow when it is missing.
pub fn run(
    out: &mut impl Write,
    learn_ci: Option<crate::learn::ci::Signing>,
    verify_ci: bool,
    proposing: Proposing,
) -> i32 {
    let result = std::env::current_dir()
        .map_err(|e| {
            refused(format!(
                "Cannot read the working folder: {e}. Change to the repository."
            ))
        })
        .and_then(|cwd| {
            initialize(
                &cwd,
                learn_ci,
                verify_ci.then_some(&crate::verify_release::GitHubReleases as _),
                &proposing,
            )
        });
    match result {
        Ok(lines) => {
            for line in lines {
                if writeln!(out, "{line}").is_err() {
                    return 1;
                }
            }
            0
        }
        Err(error) => {
            let _ = writeln!(out, "{}: {} {}", error.code, error.message, error.next);
            1
        }
    }
}

fn check_type(path: &Path, directory: bool) -> Result<bool, Refusal> {
    match fs::symlink_metadata(path) {
        Ok(meta)
            if !meta.file_type().is_symlink()
                && if directory {
                    meta.is_dir()
                } else {
                    meta.is_file()
                } =>
        {
            Ok(true)
        }
        Ok(_) => Err(refused(format!(
            "{} is a symlink or the wrong file type. Replace it with a regular {}.",
            path.display(),
            if directory { "folder" } else { "file" }
        ))),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(false),
        Err(e) => Err(refused(format!("Cannot inspect {}: {e}.", path.display()))),
    }
}

fn validate(text: &str) -> Result<(), Refusal> {
    adlc_evidence::signing_settings(text).map_err(|e| {
        refused(format!(
            ".adlc/config.json: {} Expected signing as {{mode: git or unsigned, emailDomain: a lowercase domain}}.",
            e.message
        ))
    })?;
    adlc_models::ModelsConfig::from_config_json(Some(text)).map_err(|e| {
        let message = e.to_string();
        refused(
            message
                .split_once(" Fix the file: ")
                .map_or(message.as_str(), |(message, _)| message),
        )
    })?;
    adlc_packs::config::check_test_settings(text).map_err(|e| refused(e.message))?;
    // A config that still names the removed built-in `storybook` pack is valid input of `init`,
    // which moves it (contract §11.2, "The storybook practice"). Every other rule applies.
    adlc_packs::rule_packs::choice(Some(&without_builtin_storybook(text)))
        .map_err(|e| refused(format!("{} {}", e.message, e.next)))?;
    Ok(())
}

/// The config text without the names of the removed built-in `storybook` pack. Only the check
/// of `init` reads it.
fn without_builtin_storybook(text: &str) -> String {
    if !adlc_packs::rule_packs::names_removed_storybook(Some(text)) {
        return text.to_owned();
    }
    let Ok(mut value) = serde_json::from_str::<Value>(text) else {
        return text.to_owned();
    };
    if let Some(packs) = value.get_mut("packs").and_then(Value::as_object_mut) {
        packs.remove("storybook");
        if let Some(list) = packs.get_mut("use").and_then(Value::as_array_mut) {
            list.retain(|pack| pack != "storybook");
        }
    }
    value.to_string()
}

pub(crate) fn real_config_path(top: &Path) -> Result<bool, Refusal> {
    check_type(&top.join(".adlc"), true)?;
    check_type(&top.join(".adlc/config.json"), false)
}

/// The order of top-level keys in `.adlc/config.json`. Other keys follow, in their
/// current relative order.
const CONFIG_KEY_ORDER: [&str; 7] = [
    "gate",
    "signing",
    "models",
    "test",
    "packs",
    "humanGates",
    "repositoryChecks",
];

struct ConfigMembers(Vec<(String, Box<serde_json::value::RawValue>)>);

impl<'de> serde::Deserialize<'de> for ConfigMembers {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        struct MembersVisitor;
        impl<'de> serde::de::Visitor<'de> for MembersVisitor {
            type Value = ConfigMembers;
            fn expecting(&self, formatter: &mut std::fmt::Formatter) -> std::fmt::Result {
                formatter.write_str("a JSON object")
            }
            fn visit_map<A: serde::de::MapAccess<'de>>(
                self,
                mut map: A,
            ) -> Result<Self::Value, A::Error> {
                let mut members = Vec::new();
                while let Some(key) = map.next_key::<String>()? {
                    let value = map.next_value::<Box<serde_json::value::RawValue>>()?;
                    members.push((key, value));
                }
                Ok(ConfigMembers(members))
            }
        }
        deserializer.deserialize_map(MembersVisitor)
    }
}

/// Rewrite only the top-level key order of a valid config object. Each member keeps its
/// bytes, indentation and relative order among keys not in `CONFIG_KEY_ORDER`.
fn canonical_top_level_order(text: &str) -> String {
    let Ok(ConfigMembers(mut members)) = serde_json::from_str::<ConfigMembers>(text) else {
        return text.to_owned();
    };
    if members.is_empty() {
        return text.to_owned();
    }
    members.sort_by_key(|(key, _)| {
        CONFIG_KEY_ORDER
            .iter()
            .position(|known| known == key)
            .unwrap_or(CONFIG_KEY_ORDER.len())
    });
    let newline = if text.contains("\r\n") { "\r\n" } else { "\n" };
    let compact = !text.contains(['\r', '\n']);
    let indent = text
        .lines()
        .find_map(|line| {
            let trimmed = line.trim_start_matches([' ', '\t']);
            (trimmed.starts_with('"') && trimmed.len() < line.len())
                .then_some(&line[..line.len() - trimmed.len()])
        })
        .unwrap_or("  ");
    let close = text
        .rfind('}')
        .expect("validated object has a closing brace");
    let mut out = String::from("{");
    for (index, (key, value)) in members.iter().enumerate() {
        if !compact {
            out.push_str(newline);
            out.push_str(indent);
        } else if index > 0 {
            out.push(',');
        }
        out.push_str(&serde_json::to_string(key).expect("JSON keys serialize"));
        out.push(':');
        if !compact {
            out.push(' ');
        }
        out.push_str(value.get());
        if !compact && index + 1 < members.len() {
            out.push(',');
        }
    }
    if !compact {
        out.push_str(newline);
    }
    out.push('}');
    out.push_str(&text[close + 1..]);
    out
}

/// Add the owner's test command without importing init's other defaults.
pub(crate) fn write_test_command(top: &Path, command: &str) -> Result<(), Refusal> {
    let folder = top.join(".adlc");
    let path = folder.join("config.json");
    let original = if real_config_path(top)? {
        Some(
            fs::read_to_string(&path)
                .map_err(|e| refused(format!("Cannot read .adlc/config.json: {e}.")))?,
        )
    } else {
        None
    };
    let text = original.as_deref().unwrap_or("{\n}\n");
    validate(text)?;
    let mut value: Value = serde_json::from_str(text)
        .map_err(|e| refused(format!("Invalid JSON in .adlc/config.json: {e}.")))?;
    let object = value
        .as_object()
        .ok_or_else(|| refused(".adlc/config.json must be an object."))?;
    if object
        .get("test")
        .and_then(|test| test["command"].as_str())
        .is_some()
    {
        return Err(refused("A test.command is already configured."));
    }
    let merged = if object.contains_key("test") {
        value["test"]["command"] = json!(command);
        let rewritten = format!(
            "{}\n",
            serde_json::to_string_pretty(&value).expect("JSON values serialize")
        );
        if text.contains("\r\n") {
            rewritten.replace('\n', "\r\n")
        } else {
            rewritten
        }
    } else {
        append(
            text,
            !object.is_empty(),
            &[("test", json!({"command": command}))],
        )
    };
    let merged = canonical_top_level_order(&merged);
    validate(&merged)?;
    crate::settings::repository_plan_review(&value)?;
    adlc_signals::RepoRules::from_config_json(Some(&merged)).map_err(|e| refused(e.to_string()))?;
    let packs = adlc_packs::manifest::builtin().map_err(|e| refused(e.message))?;
    adlc_packs::config::static_checks_from(&merged, packs).map_err(|e| refused(e.message))?;
    write_file(
        &folder,
        &path,
        ".adlc/config.json",
        original.as_deref(),
        &merged,
    )
}

/// The pull request verify workflow, from the repository root.
pub const VERIFY_WORKFLOW_PATH: &str = ".github/workflows/adlc-verify.yml";

const VERIFY_TEMPLATE: &str = include_str!("verify-ci-workflow.yml");

/// The verify workflow text that installs `version` of adlc-next.
pub fn verify_workflow(version: &str) -> String {
    VERIFY_TEMPLATE.replace("@VERSION@", version)
}

/// The workflows folder and the file to write, or none when the file is present.
/// It refuses a `.github` or `workflows` folder that is a symlink or not a folder.
fn workflow_target(
    top: &Path,
    path: &str,
    flag: &str,
) -> Result<Option<(std::path::PathBuf, std::path::PathBuf)>, Refusal> {
    let error = |message: String| {
        Refusal::new(
            "init-config",
            message,
            format!("Fix {path} or its folder, then run adlc-next init {flag} again."),
        )
    };
    let mut folder = top.to_path_buf();
    for part in [".github", "workflows"] {
        folder.push(part);
        match fs::symlink_metadata(&folder) {
            Ok(meta) if meta.is_dir() && !meta.file_type().is_symlink() => {}
            Ok(_) => {
                return Err(error(format!(
                    "{} is a symlink or not a folder. Replace it with a regular folder.",
                    folder.display()
                )));
            }
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
            Err(e) => return Err(error(format!("Cannot inspect {}: {e}.", folder.display()))),
        }
    }
    let file = top.join(path);
    match fs::symlink_metadata(&file) {
        Ok(_) => Ok(None),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(Some((folder, file))),
        Err(e) => Err(error(format!("Cannot inspect {path}: {e}."))),
    }
}

/// Writes a workflow file when it is missing. It never changes a present file.
/// Returns whether it wrote the file.
fn add_workflow(top: &Path, path: &str, flag: &str, text: &str) -> Result<bool, Refusal> {
    let Some((folder, file)) = workflow_target(top, path, flag)? else {
        return Ok(false);
    };
    write_file(&folder, &file, path, None, text)?;
    Ok(true)
}

/// Adds the learn job workflow when it is missing. It never changes a present file.
fn learn_ci_line(
    top: &Path,
    signing: crate::learn::ci::Signing,
) -> Result<(String, bool), Refusal> {
    let path = crate::learn::ci::WORKFLOW_PATH;
    if !add_workflow(
        top,
        path,
        "--learn-ci",
        &crate::learn::ci::current_workflow_for(signing),
    )? {
        return Ok((format!("learn-ci: kept ({path})"), false));
    }
    let unsigned = if signing == crate::learn::ci::Signing::Unsigned {
        ". Its learn statements are not signed, so no learn pull request verifies"
    } else {
        ""
    };
    Ok((
        format!(
            "learn-ci: added ({path}). It runs every week{unsigned}. Allow GitHub Actions to create pull requests in the repository settings"
        ),
        true,
    ))
}

/// The release that a new verify workflow pins, or none when the file is present.
/// It runs before init writes anything, so a refusal leaves the repository unchanged.
fn verify_ci_version(
    top: &Path,
    releases: &dyn crate::verify_release::ReleaseLister,
) -> Result<Option<String>, Refusal> {
    if workflow_target(top, VERIFY_WORKFLOW_PATH, "--verify-ci")?.is_none() {
        return Ok(None);
    }
    crate::verify_release::version_to_pin(releases, top).map(Some)
}

/// Adds the pull request verify workflow that installs `version` when it is missing.
/// It never changes a present file.
fn verify_ci_line(top: &Path, version: Option<&str>) -> Result<(String, bool), Refusal> {
    let path = VERIFY_WORKFLOW_PATH;
    let added = match version {
        Some(version) => add_workflow(top, path, "--verify-ci", &verify_workflow(version))?,
        None => false,
    };
    if !added {
        return Ok((
            format!("verify-ci: kept ({path}). Init never overwrites it"),
            false,
        ));
    }
    let version = version.unwrap_or_default();
    Ok((
        format!(
            "verify-ci: added ({path}, adlc-next {version}). It checks the certificate of each pull request and installs adlc-next from the public release v{version}. Commit it to the default branch, then make it a required status check"
        ),
        true,
    ))
}

const AGENT_FILE_LIMIT: u64 = 1024 * 1024;

/// Reads an agent proposal file. It must be a regular file of at most [`AGENT_FILE_LIMIT`]
/// bytes, so a pipe or a huge file cannot hang or exhaust `init`.
fn read_agent_file(cwd: &Path, file: &Path, flag: &str, next: &str) -> Result<String, Refusal> {
    use std::io::Read;
    let refuse = |why: String| {
        Refusal::new(
            "init-config",
            format!("Cannot read the {flag} file {}: {why}.", file.display()),
            next,
        )
    };
    let path = cwd.join(file);
    let metadata = fs::metadata(&path).map_err(|e| refuse(e.to_string()))?;
    if !metadata.is_file() {
        return Err(refuse("it is not a regular file".into()));
    }
    let mut bytes = Vec::new();
    fs::File::open(&path)
        .and_then(|file| file.take(AGENT_FILE_LIMIT + 1).read_to_end(&mut bytes))
        .map_err(|e| refuse(e.to_string()))?;
    if bytes.len() as u64 > AGENT_FILE_LIMIT {
        return Err(refuse(format!(
            "it is larger than {AGENT_FILE_LIMIT} bytes"
        )));
    }
    String::from_utf8(bytes).map_err(|_| refuse("it is not UTF-8 text".into()))
}

fn initialize(
    cwd: &Path,
    learn_ci: Option<crate::learn::ci::Signing>,
    verify_ci: Option<&dyn crate::verify_release::ReleaseLister>,
    proposing: &Proposing,
) -> Result<Vec<String>, Refusal> {
    let apply_proposals = proposing.apply;
    let repo = crate::git::discover(cwd)?;
    let agent_checks = match &proposing.agent_checks {
        Some(file) => Some(read_agent_file(
            cwd,
            file,
            "--agent-checks",
            "Write the agent's {\"repositoryChecks\": [...]} to a readable file, then run adlc-next init --agent-checks <file> again.",
        )?),
        None => None,
    };
    let agent_models = match &proposing.agent_models {
        Some(file) => Some(read_agent_file(
            cwd,
            file,
            "--agent-models",
            "Write the agent's {\"available\": [...], \"families\": [...]} to a readable file, then run adlc-next init --agent-models <file> again.",
        )?),
        None => None,
    };
    let folder = repo.top.join(".adlc");
    let path = folder.join("config.json");
    check_type(&folder, true)?;
    let exists = check_type(&path, false)?;
    let original = if exists {
        Some(
            fs::read_to_string(&path)
                .map_err(|e| refused(format!("Cannot read .adlc/config.json: {e}.")))?,
        )
    } else {
        None
    };
    let value: Value = serde_json::from_str(original.as_deref().unwrap_or("{}"))
        .map_err(|e| refused(format!("Invalid JSON in .adlc/config.json: {e}.")))?;
    let object = value
        .as_object()
        .ok_or_else(|| refused(".adlc/config.json must be an object."))?;
    crate::settings::repository_plan_review(&value)?;
    validate(original.as_deref().unwrap_or("{}"))?;
    let rules = adlc_signals::RepoRules::from_config_json(original.as_deref())
        .map_err(|e| refused(e.to_string()))?;
    let found = detect(&repo.top)?;
    let verify_version = match verify_ci {
        Some(releases) => verify_ci_version(&repo.top, releases)?,
        None => None,
    };
    let ignore_path = repo.top.join(".gitignore");
    let ignored = crate::run_documents::check(&repo.top)?;
    let ignore_original =
        if ignored
            .as_ref()
            .is_some_and(|ignored| ignored.lines.is_some())
            && check_type(&ignore_path, false)?
        {
            Some(fs::read_to_string(&ignore_path).map_err(|e| {
                manifest_error(".gitignore", format!("Cannot read .gitignore: {e}."))
            })?)
        } else {
            None
        };
    let mut lines = vec![format!(
        "packs: {}",
        if found.packs.is_empty() {
            format!(
                "none found (built in: {})",
                root_packs()
                    .iter()
                    .map(|pack| pack.id.as_str())
                    .collect::<Vec<_>>()
                    .join(", ")
            )
        } else {
            found.packs.join(", ")
        }
    )];
    for dependency in &found.missing_dependencies {
        lines.push(format!("{dependency}: warning: no {dependency} dependency found. Fix: add {dependency} to devDependencies with your package manager."));
    }
    let mut proposals = proposals::detect(&repo.top, &value, &rules);
    let mut additions = Vec::new();
    if let Some(test) = object.get("test") {
        lines.push("test: kept".into());
        lines.extend(kept_broad_tests_lines(&repo.top, test));
    } else if found.tests.len() == 1 {
        let command = &found.tests[0];
        let ci = crate::ci_tests::detect(&repo.top, Some(command));
        let mut test = json!({"command": command});
        if !ci.checks.is_empty() {
            test["broadTests"] = json!("ci");
            test["ciChecks"] = json!(ci.checks);
        }
        additions.push(("test", test));
        lines.push(format!("test: added ({command})"));
        for (_, effect) in found.effects.iter().filter(|(of, _)| of == command) {
            lines.push(format!("test: note: {effect}."));
        }
        lines.extend(added_broad_tests_lines(&ci));
    } else if found.tests.len() > 1 {
        lines.push(format!(
            "test: skipped (choose {} or {}; set test.command in .adlc/config.json)",
            found.tests[0], found.tests[1]
        ));
    } else {
        lines.push(
            "test: skipped (no test command found; set test.command in .adlc/config.json)".into(),
        );
    }
    if detected_pack_ids(&repo.top, Path::is_file)
        .iter()
        .any(|id| id == "python")
    {
        if object.contains_key("staticChecks") {
            lines.push("static checks: kept".into());
        } else {
            let (overrides, python_lines) = python_static_checks(&repo.top);
            if !overrides.is_empty() {
                additions.push(("staticChecks", Value::Object(overrides)));
            }
            lines.extend(python_lines);
        }
    }
    if object.contains_key("signing") {
        lines.push("signing: kept".into());
    } else {
        let email = crate::git::git(&repo.top, &["config", "user.email"]).unwrap_or_default();
        let domain = email
            .trim()
            .split_once('@')
            .filter(|(local, _)| !local.is_empty() && !local.contains(char::is_whitespace))
            .map(|(_, domain)| domain.to_ascii_lowercase());
        if let Some(domain) = domain.filter(|domain| adlc_evidence::Domain::parse(domain).is_ok()) {
            additions.push(("signing", json!({"mode": "git", "emailDomain": domain})));
            lines.push(format!("signing: added (emailDomain {domain})"));
        } else {
            lines.push("signing: skipped (git user.email has no allowed domain). Fix: git config user.email you@example.test; use your signing identity, not a github.com address.".into());
        }
    }
    if object.contains_key("models") {
        lines.push("models: kept".into());
    } else {
        lines.push("models: built-in defaults apply (no models section written; the installed release picks the models)".into());
    }
    let families_set = object
        .get("models")
        .is_some_and(|models| models.get("families").is_some());
    if agent_models.is_none() && !families_set {
        lines.push(crate::model_proposals::agent_line());
    }
    if object.contains_key("packs") {
        lines.push("rule packs: kept".into());
    } else {
        let recommended = adlc_packs::rule_packs::recommended()
            .map_err(|e| refused(format!("{} {}", e.message, e.next)))?;
        lines.push(format!("rule packs: added ({})", recommended.join(", ")));
        additions.push(("packs", json!({"use": recommended})));
    }
    // Repository check proposals (contract §11.1, "Repository check proposals").
    let test_command = object
        .get("test")
        .and_then(|test| test["command"].as_str())
        .map(str::to_owned)
        .or_else(|| (found.tests.len() == 1).then(|| found.tests[0].clone()));
    let checks = crate::repository_check_proposals::proposals(
        &repo.top,
        &value,
        test_command.as_deref(),
        agent_checks.as_deref(),
    );
    proposals.add_repository_checks(checks);
    if let Some(text) = agent_models.as_deref() {
        proposals.add_model_families(crate::model_proposals::proposals(&value, text));
    }
    let mut merged = if additions.is_empty() {
        original.as_deref().unwrap_or("{\n}\n").to_owned()
    } else {
        append(
            original.as_deref().unwrap_or("{\n}\n"),
            !object.is_empty(),
            &additions,
        )
    };
    let applied = if apply_proposals {
        proposals.apply(&mut merged)
    } else {
        Vec::new()
    };
    for line in &proposals.lines {
        let applied_line = (line.starts_with("proposal: signals.sensitive-code")
            && applied.contains(&"signals.sensitive-code.paths"))
            || (line.starts_with("proposal: signals.behavior-change")
                && applied.contains(&"signals.behavior-change.judgePaths"))
            || (line.starts_with("proposal: Storybook") && applied.contains(&"packs.storybook"))
            || (line.starts_with("proposal: repositoryChecks")
                && applied.contains(&"repositoryChecks"))
            || (line.starts_with("proposal: models.families")
                && applied.contains(&"models.families"));
        lines.push(if applied_line {
            line.replace(
                "review and apply; not written",
                "applied with --apply-proposals",
            )
        } else {
            line.clone()
        });
    }
    if !applied.is_empty() {
        lines.push(format!("proposals: applied ({})", applied.join(", ")));
    } else if !apply_proposals
        && proposals
            .lines
            .iter()
            .any(|line| line.starts_with("proposal:"))
    {
        lines.push("proposals: review these, then run adlc-next init --apply-proposals to apply the available proposals. Init detects them again, so review changes to the source files and tracked paths before applying".into());
    }
    let mut pack_written = false;
    if applied.contains(&"packs.storybook")
        && let Some(files) = proposals.pack_files()
    {
        check_type(&repo.top.join(".adlc-packs"), true)?;
        for (name, text) in files {
            let file = repo.top.join(&name);
            if check_type(&file, false)? {
                lines.push(format!("{name}: kept"));
                continue;
            }
            write_file(file.parent().expect("a file"), &file, &name, None, &text)?;
            pack_written = true;
        }
        lines.push(format!(
            "{}: written (the `storybook` practice; set build and test in settings.json)",
            proposals::STORY_PACK_DIR
        ));
    }
    if applied.contains(&"packs.storybook") && proposals.moves_builtin_storybook() {
        lines.push("storybook: the move is a plain commit to the base branch, made without adlc-next. A run cannot start while the base config names `storybook`, and open pull requests fail the gate until the base has the move".into());
    }
    if !additions.is_empty() || !applied.is_empty() {
        merged = canonical_top_level_order(&merged);
    }
    if original.as_deref() != Some(merged.as_str()) {
        validate(&merged)?;
        adlc_signals::RepoRules::from_config_json(Some(&merged))
            .map_err(|e| refused(e.to_string()))?;
        write_file(
            &folder,
            &path,
            ".adlc/config.json",
            original.as_deref(),
            &merged,
        )?;
    }
    let other_keys = object
        .keys()
        .filter(|key| !["test", "signing", "models", "packs"].contains(&key.as_str()))
        .count();
    let action = if additions.is_empty() && applied.is_empty() {
        "unchanged".into()
    } else {
        let mut changes = additions.iter().map(|(key, _)| *key).collect::<Vec<_>>();
        changes.extend(applied.iter().copied());
        format!("added {}", changes.join(", "))
    };
    lines.push(format!(
        ".adlc/config.json: {action}; kept {other_keys} other keys"
    ));
    let ignore_changed = match ignored {
        Some(ignored) => match ignored.lines {
            Some(additions) => {
                let new_lines = additions
                    .iter()
                    .filter(|line| {
                        !ignore_original
                            .as_deref()
                            .unwrap_or("")
                            .lines()
                            .any(|old| old == **line)
                    })
                    .copied()
                    .collect::<Vec<_>>();
                let text = crate::run_documents::append(
                    ignore_original.as_deref().unwrap_or(""),
                    additions,
                );
                write_file(
                    &repo.top,
                    &ignore_path,
                    ".gitignore",
                    ignore_original.as_deref(),
                    &text,
                )?;
                let action = if new_lines.is_empty() {
                    "reordered run-document lines".into()
                } else {
                    format!("added {}", new_lines.join(", "))
                };
                lines.push(format!(
                    ".gitignore: {action} (run documents were ignored by {})",
                    ignored.source
                ));
                true
            }
            None => {
                lines.push(format!(
                    ".gitignore: warning: {} ignores run documents. Fix: {}",
                    ignored.source,
                    crate::run_documents::fix_text(&ignored)
                ));
                false
            }
        },
        None => {
            lines.push(".gitignore: unchanged (.adlc/changes/ is not ignored)".into());
            false
        }
    };
    let mut changed = vec![".adlc/config.json"];
    if pack_written {
        changed.push(proposals::STORY_PACK_DIR);
    }
    if ignore_changed {
        changed.push(".gitignore");
    }
    // A pack that steps aside needs the repository's own checks (contract §11.1, "Packs that
    // step aside").
    let checks = adlc_packs::config::repository_checks_from(&merged).unwrap_or_default();
    let test_files = adlc_packs::test_data::TestData::from_config(Some(&merged))
        .is_ok_and(|data| !data.test_globs().is_empty());
    lines.extend(crate::doctor::set_aside_lines(
        &repo.top, &checks, test_files,
    ));
    // A formatter must not rewrite run documents (contract §7.1, "Formatters and run documents").
    lines.extend(crate::formatter_ignore::doctor_lines(&repo.top));
    lines.extend(crate::doctor::non_code_scope_lines(&repo.top));
    if let Some(signing) = learn_ci {
        let (line, added) = learn_ci_line(&repo.top, signing)?;
        lines.push(line);
        if added {
            changed.push(crate::learn::ci::WORKFLOW_PATH);
        }
    }
    if verify_ci.is_some() {
        let (line, added) = verify_ci_line(&repo.top, verify_version.as_deref())?;
        lines.push(line);
        if added {
            changed.push(VERIFY_WORKFLOW_PATH);
        }
    }
    let review = match changed.as_slice() {
        [one] => format!("{one}, commit it"),
        [first @ .., last] => format!("{} and {last}, commit them", first.join(", ")),
        [] => unreachable!("the config is always listed"),
    };
    // Probe like `start`: never run SSH. Only a refusal says anything here.
    let mirror = crate::publication::branch_mirror_allowed(&repo.top).unwrap_or(false);
    let probe = adlc_evidence::probe_publication_with(&repo.top, false, mirror, None)
        .ok()
        .map(|(probe, _)| probe);
    let remote = probe
        .as_ref()
        .and_then(|probe| crate::publication::cannot_hold_run_line(probe, mirror));
    if matches!(probe, Some(adlc_evidence::PublicationProbe::Mirror(..))) {
        lines.push(format!(
            "publication: branch mirror. {}",
            crate::publication::mirror_notice()
        ));
    }
    let first = if let Some(line) = remote {
        lines.insert(0, line);
        "make origin accept pushes to refs/adlc/* (see the remote line), then "
    } else {
        ""
    };
    lines.push(format!(
        "next: {first}review {review}, then type /adlc-next <request> in OpenCode"
    ));
    Ok(lines)
}

/// The `broad tests` lines when `init` adds `test`: the CI checks it wrote, or why it wrote none.
fn added_broad_tests_lines(ci: &crate::ci_tests::Found) -> Vec<String> {
    let mut lines = vec![if ci.checks.is_empty() {
        "broad tests: local (no CI job surely runs the tests on each pull request)".to_string()
    } else {
        format!(
            "broad tests: ci (CI checks: {}). build runs only the changed tests, and these checks must pass in CI. To turn it off, remove test.broadTests and test.ciChecks from .adlc/config.json",
            ci.checks.join(", ")
        )
    }];
    lines.extend(not_counted(ci));
    lines
}

/// The `broad tests` lines when `test` is kept. `init` never changes a kept key.
fn kept_broad_tests_lines(top: &Path, test: &Value) -> Vec<String> {
    if test.get("broadTests").is_some() {
        return vec!["broad tests: kept".into()];
    }
    let ci = crate::ci_tests::detect(top, test["command"].as_str());
    if ci.checks.is_empty() {
        return Vec::new();
    }
    vec![format!(
        "broad tests: local (test is kept). CI runs the tests in {}; adlc-next doctor shows the lines to add",
        ci.checks.join(", ")
    )]
}

pub(crate) fn not_counted(ci: &crate::ci_tests::Found) -> impl Iterator<Item = String> + '_ {
    ci.skipped
        .iter()
        .map(|why| format!("broad tests: not counted: {why}"))
}

fn append(original: &str, has_members: bool, additions: &[(&str, Value)]) -> String {
    let newline = if original.contains("\r\n") {
        "\r\n"
    } else {
        "\n"
    };
    let indent = original
        .lines()
        .find_map(|line| {
            let trimmed = line.trim_start_matches([' ', '\t']);
            (trimmed.starts_with('"') && trimmed.len() < line.len())
                .then_some(&line[..line.len() - trimmed.len()])
        })
        .unwrap_or("  ");
    let end = original
        .rfind('}')
        .expect("validated object has a closing brace");
    let mut result = original[..end].trim_end().to_owned();
    if has_members {
        result.push(',');
    }
    result.push_str(newline);
    for (index, (key, value)) in additions.iter().enumerate() {
        if index > 0 {
            result.push(',');
            result.push_str(newline);
        }
        result.push_str(indent);
        result.push('"');
        result.push_str(key);
        result.push_str("\": ");
        let pretty = serde_json::to_string_pretty(value).expect("JSON values serialize");
        for (line_index, line) in pretty.lines().enumerate() {
            if line_index > 0 {
                result.push_str(newline);
                result.push_str(indent);
            }
            let spaces = line.len() - line.trim_start_matches(' ').len();
            for _ in 0..spaces / 2 {
                result.push_str(indent);
            }
            result.push_str(&line[spaces..]);
        }
    }
    result.push_str(newline);
    result.push('}');
    result.push_str(&original[end + 1..]);
    result
}

fn write_file(
    folder: &Path,
    path: &Path,
    label: &str,
    original: Option<&str>,
    text: &str,
) -> Result<(), Refusal> {
    let io_error = |e| {
        manifest_error(
            label,
            format!("Cannot write {label}: {e}. Check folder permissions and retry."),
        )
    };
    fs::create_dir_all(folder).map_err(io_error)?;
    check_type(folder, true)?;
    let Some(original) = original else {
        let mut file = OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(path)
            .map_err(io_error)?;
        let written = file
            .write_all(text.as_bytes())
            .and_then(|()| file.sync_all());
        drop(file);
        if written.is_err() {
            let _ = fs::remove_file(path);
        }
        return written.map_err(io_error);
    };
    static COUNTER: AtomicU64 = AtomicU64::new(0);
    let nonce = adlc_base::clock::system_now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default()
        .as_nanos();
    let tmp = folder.join(format!(
        ".{}.{}.{nonce:x}.{}.tmp",
        path.file_name().unwrap().to_string_lossy(),
        std::process::id(),
        COUNTER.fetch_add(1, Ordering::Relaxed)
    ));
    let mut file = OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&tmp)
        .map_err(io_error)?;
    let written = fs::metadata(path)
        .and_then(|metadata| file.set_permissions(metadata.permissions()))
        .and_then(|()| file.write_all(text.as_bytes()))
        .and_then(|()| file.sync_all());
    drop(file);
    let result = (|| {
        written.map_err(io_error)?;
        check_type(folder, true)?;
        check_type(path, false)?;
        if fs::read(path).map_err(io_error)? != original.as_bytes() {
            return Err(manifest_error(
                label,
                format!("{label} changed during init. Review the change before retrying."),
            ));
        }
        fs::rename(&tmp, path).map_err(io_error)
    })();
    if result.is_err() {
        let _ = fs::remove_file(tmp);
    }
    result
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn detection_data_names_built_in_packs_and_relative_markers() {
        let built_in = adlc_packs::manifest::builtin().unwrap();
        for pack in root_packs() {
            assert!(built_in.iter().any(|known| known.id == pack.id));
            assert!(!pack.files.is_empty());
            for file in pack.files {
                assert_eq!(Path::new(&file).components().count(), 1);
                assert!(matches!(
                    Path::new(&file).components().next(),
                    Some(std::path::Component::Normal(_))
                ));
            }
        }
    }
    #[test]
    fn plain_vitest_and_jest_scripts_propose_the_direct_runner() {
        for (script, expected) in [
            ("vitest run", "npx vitest run"),
            ("vitest", "npx vitest run"),
            ("  vitest   run ", "npx vitest run"),
            ("jest", "npx jest"),
            ("vitest run --coverage", "npm test"),
            ("jest && node check.js", "npm test"),
            ("node test.js", "npm test"),
        ] {
            let root = crate::testutil::temp_dir("init-direct-runner");
            fs::write(
                root.join("package.json"),
                json!({"scripts":{"test":script}}).to_string(),
            )
            .unwrap();
            assert_eq!(detect(&root).unwrap().tests, [expected], "{script}");
        }
    }
    #[test]
    fn a_root_without_dependencies_finds_the_nested_package_and_names_its_folder() {
        let root = crate::testutil::temp_dir("init-nested");
        let dependency = root_packs()
            .into_iter()
            .find_map(|pack| pack.dependency)
            .unwrap();
        fs::write(root.join("package.json"), r#"{"private":true}"#).unwrap();
        fs::create_dir_all(root.join("pkg")).unwrap();
        fs::write(
            root.join("pkg/package.json"),
            json!({"scripts":{"test":"vitest run"},"devDependencies":{dependency:"*"}}).to_string(),
        )
        .unwrap();
        let found = detect(&root).unwrap();
        assert!(found.missing_dependencies.is_empty(), "{found:?}");
        assert_eq!(found.tests, ["npm --prefix pkg test"]);
        fs::write(root.join("pnpm-lock.yaml"), "").unwrap();
        assert_eq!(detect(&root).unwrap().tests, ["pnpm --dir pkg test"]);
    }
    #[test]
    fn a_root_test_script_wins_over_nested_packages_and_two_nested_packages_stay_ambiguous() {
        let root = crate::testutil::temp_dir("init-nested-two");
        fs::write(root.join("package.json"), r#"{"private":true}"#).unwrap();
        for folder in ["a", "b"] {
            fs::create_dir_all(root.join(folder)).unwrap();
            fs::write(
                root.join(folder).join("package.json"),
                r#"{"scripts":{"test":"node t.js"}}"#,
            )
            .unwrap();
        }
        assert_eq!(
            detect(&root).unwrap().tests,
            ["npm --prefix a test", "npm --prefix b test"]
        );
        fs::write(
            root.join("package.json"),
            r#"{"scripts":{"test":"node t.js"}}"#,
        )
        .unwrap();
        assert_eq!(detect(&root).unwrap().tests, ["npm test"]);
    }
}
