//! Reuse of passing test command results (contract §11.1, "Test results reuse").
//!
//! Each passing test command is kept in a run-scoped ledger with the change snapshot it ran
//! on. A later step reuses the result when the command can read only files that did not
//! change since that snapshot. With `test.broadTests: "ci"` a result also carries across
//! trees of the same run; with `"local"` it stays on the same tree. The ledger is a cache: a
//! damaged, linked or oversized file reuses nothing and never refuses a step.

use crate::config::{self, At, ScopeRule};
use crate::manifest::{self, PackageKey};
use crate::steps::{Ctx, ENV_POLICY};
use crate::{PackError, changes, command};
use serde_json::{Value, json};
use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;

/// Run-folder file with the passing test command results of the whole run.
const OVERLAP_FILE: &str = "test-overlap.json";
/// Run-folder file that names the test results that each step reused.
const REUSED_FILE: &str = "test-results-reused.json";
/// The schema of the result ledger and of the reused evidence.
pub const SCHEMA: &str = "adlc.test-overlap/1";
/// The evidence name on the checked statements.
pub const EVIDENCE: &str = "reused-test-results";
/// The most entries kept in the run folder.
const MAX_ENTRIES: usize = 128;
/// The largest ledger file that the core reads.
const MAX_BYTES: u64 = 1024 * 1024;

/// One passing test command in `test-overlap.json`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Entry {
    pub key: String,
    pub cwd: String,
    pub base: String,
    pub binary_version: String,
    pub config_digest: String,
    pub env_policy: String,
    pub snapshot: Value,
    pub result: String,
    pub tree: String,
    pub step: String,
    pub ms: u64,
    pub log: String,
    /// The step budget of a timed-out command.
    pub budget_ms: Option<u64>,
    /// The time limit of a timed-out command.
    pub available_ms: Option<u64>,
}

/// The snapshots around a test command: before it ran and after the checks ran.
pub(crate) struct Snapshots<'a> {
    pub before: &'a Value,
    pub now: &'a Value,
}

/// One passing test command whose ledger entry waits for the post-check snapshot.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct PendingRecord {
    pub command: String,
    pub id: String,
    pub ms: u64,
}

/// One reused test result for a statement's `reused-test-results` evidence.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct ReusedResult {
    pub command: String,
    pub result: String,
    pub ms: u64,
    /// The step that ran the command.
    pub from: String,
    /// The Git tree the command ran on.
    pub tree: String,
    pub config_digest: String,
}

impl ReusedResult {
    fn of(entry: &Entry, command: &str) -> Self {
        Self {
            command: command.to_owned(),
            result: entry.result.clone(),
            ms: entry.ms,
            from: entry.step.clone(),
            tree: entry.tree.clone(),
            config_digest: entry.config_digest.clone(),
        }
    }
}

/// A test command that timed out on this tree earlier in this run.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TimedOut {
    pub ms: u64,
    pub budget_ms: u64,
    pub available_ms: u64,
}

/// The commands that a round reuses, by command text, and the commands that must not start
/// again on this tree because they timed out there.
#[derive(Debug, Default)]
pub(crate) struct Settled {
    reused: BTreeMap<String, ReusedResult>,
    timed_out: BTreeMap<String, TimedOut>,
}

impl Settled {
    pub(crate) fn reused(&self, command: &str) -> Option<&ReusedResult> {
        self.reused.get(command)
    }
    pub(crate) fn timed_out(&self, command: &str) -> Option<&TimedOut> {
        self.timed_out.get(command)
    }
}

/// The Git tree of `HEAD`, when it can be read.
fn head_tree(top: &Path) -> Option<String> {
    adlc_evidence::subject(top, "HEAD", None)
        .ok()
        .map(|subject| subject.git_tree)
}

/// A change snapshot without the run's own recognized data files, as the ledger stores it.
fn normalized(folder: &str, snapshot: &Value) -> Value {
    changes::without_run_data(folder, snapshot)
}

fn entry_json(entry: &Entry) -> Value {
    let mut value = json!({
        "commandKey": entry.key,
        "cwd": entry.cwd,
        "base": entry.base,
        "binaryVersion": entry.binary_version,
        "configDigest": entry.config_digest,
        "envPolicy": entry.env_policy,
        "snapshot": entry.snapshot,
        "result": entry.result,
        "tree": entry.tree,
        "step": entry.step,
        "ms": entry.ms,
        "log": entry.log,
    });
    if let Some(ms) = entry.budget_ms {
        value["budgetMs"] = json!(ms);
    }
    if let Some(ms) = entry.available_ms {
        value["availableMs"] = json!(ms);
    }
    value
}

fn parse_entry(value: &Value) -> Option<Entry> {
    let snapshot = value.get("snapshot")?.clone();
    snapshot["files"].as_array()?;
    let entry = Entry {
        key: value["commandKey"].as_str()?.to_owned(),
        cwd: value["cwd"].as_str()?.to_owned(),
        base: value["base"].as_str()?.to_owned(),
        binary_version: value["binaryVersion"].as_str()?.to_owned(),
        config_digest: value["configDigest"].as_str()?.to_owned(),
        env_policy: value["envPolicy"].as_str()?.to_owned(),
        snapshot,
        result: value["result"].as_str()?.to_owned(),
        tree: value["tree"].as_str()?.to_owned(),
        step: value["step"].as_str()?.to_owned(),
        ms: value["ms"].as_u64()?,
        log: value["log"].as_str()?.to_owned(),
        budget_ms: value["budgetMs"].as_u64(),
        available_ms: value["availableMs"].as_u64(),
    };
    (entry.cwd == "." && !entry.key.is_empty() && !entry.tree.is_empty()).then_some(entry)
}

/// Reads the valid entries of `test-overlap.json`. A missing, linked, oversized, damaged or
/// unknown-schema file gives an empty list.
fn load(run_dir: &Path) -> Vec<Entry> {
    let path = run_dir.join(OVERLAP_FILE);
    let Ok(meta) = std::fs::symlink_metadata(&path) else {
        return Vec::new();
    };
    if !meta.file_type().is_file() || meta.len() > MAX_BYTES {
        return Vec::new();
    }
    let Ok(bytes) = std::fs::read(&path) else {
        return Vec::new();
    };
    let Ok(record) = serde_json::from_slice::<Value>(&bytes) else {
        return Vec::new();
    };
    if record["schema"] != SCHEMA {
        return Vec::new();
    }
    let Some(entries) = record["entries"].as_array() else {
        return Vec::new();
    };
    if entries.len() > MAX_ENTRIES {
        return Vec::new();
    }
    entries
        .iter()
        .map(parse_entry)
        .collect::<Option<Vec<_>>>()
        .unwrap_or_default()
}

/// Records one passing test command when it left the tree as it found it. A result with the
/// same command key and folder replaces the earlier one, and the oldest entries are dropped
/// above the bounds. A failed write keeps nothing new and never refuses.
pub(crate) fn record(
    ctx: &Ctx,
    step: &str,
    command_text: &str,
    id: &str,
    ms: u64,
    before: &Value,
) -> bool {
    let Ok(now) = changes::snapshot(ctx.top, ctx.run_dir) else {
        return false;
    };
    record_with_snapshots(
        ctx,
        step,
        command_text,
        id,
        ms,
        Snapshots { before, now: &now },
        None,
    )
}

/// [`record`] with the post-command snapshot that the caller already read.
pub(crate) fn record_with_snapshots(
    ctx: &Ctx,
    step: &str,
    command_text: &str,
    id: &str,
    ms: u64,
    snapshots: Snapshots<'_>,
    tree: Option<&str>,
) -> bool {
    let Snapshots { before, now } = snapshots;
    if now != before {
        return false;
    }
    let Ok(base) = changes::base(ctx.run_dir) else {
        return false;
    };
    let Some(tree) = tree.map(str::to_owned).or_else(|| head_tree(ctx.top)) else {
        return false;
    };
    let entry = Entry {
        key: command::running::key(command_text),
        cwd: ".".into(),
        base,
        binary_version: crate::binary_version().to_owned(),
        config_digest: crate::steps::config_digest(ctx.top, ctx.run_dir),
        env_policy: ENV_POLICY.into(),
        snapshot: normalized(ctx.folder, before),
        result: "pass".into(),
        tree,
        step: step.to_owned(),
        ms,
        log: format!("output/{step}/{id}.log"),
        budget_ms: None,
        available_ms: None,
    };
    store(ctx.run_dir, entry)
}

/// Records that `command_text` timed out at `step` in this run. The entry keeps the tree,
/// the step, the time the command ran and the budget it had, so `settle` refuses to start
/// the same command again on the same tree with the same or a smaller budget.
pub fn record_timeout(
    ctx: &Ctx,
    step: &str,
    command_text: &str,
    id: &str,
    ms: u64,
    budget: std::time::Duration,
    available: std::time::Duration,
) -> bool {
    let Ok(before) = changes::snapshot(ctx.top, ctx.run_dir) else {
        return false;
    };
    record_timeout_at(
        ctx.top,
        ctx.run_dir,
        ctx.folder,
        step,
        command_text,
        id,
        ms,
        &before,
        budget,
        available,
    )
}

/// [`record_timeout`] for a run folder without a [`Ctx`], such as a mutation baseline.
#[allow(clippy::too_many_arguments)]
pub(crate) fn record_timeout_at(
    top: &Path,
    run_dir: &Path,
    folder: &str,
    step: &str,
    command_text: &str,
    id: &str,
    ms: u64,
    before: &Value,
    budget: std::time::Duration,
    available: std::time::Duration,
) -> bool {
    let Ok(base) = changes::base(run_dir) else {
        return false;
    };
    let Some(tree) = head_tree(top) else {
        return false;
    };
    let entry = Entry {
        key: command::running::key(command_text),
        cwd: ".".into(),
        base,
        binary_version: crate::binary_version().to_owned(),
        config_digest: crate::steps::config_digest(top, run_dir),
        env_policy: ENV_POLICY.into(),
        snapshot: normalized(folder, before),
        result: "timeout".into(),
        tree,
        step: step.to_owned(),
        ms,
        log: format!("output/{step}/{id}.log"),
        budget_ms: Some(u64::try_from(budget.as_millis()).unwrap_or(u64::MAX)),
        available_ms: Some(u64::try_from(available.as_millis()).unwrap_or(u64::MAX)),
    };
    store(run_dir, entry)
}

fn store(run_dir: &Path, entry: Entry) -> bool {
    let mut entries = load(run_dir);
    entries.retain(|existing| !(existing.key == entry.key && existing.cwd == entry.cwd));
    entries.push(entry);
    let path = run_dir.join(OVERLAP_FILE);
    loop {
        if entries.len() > MAX_ENTRIES {
            let drop_count = entries.len() - MAX_ENTRIES;
            entries.drain(0..drop_count);
        }
        let record = json!({
            "schema": SCHEMA,
            "entries": entries.iter().map(entry_json).collect::<Vec<_>>(),
        });
        let bytes = record.to_string();
        if bytes.len() as u64 <= MAX_BYTES {
            if adlc_evidence::write_atomic(&path, format!("{bytes}\n").as_bytes()).is_err() {
                let _ = std::fs::remove_file(&path);
                return false;
            }
            return true;
        }
        if entries.len() <= 1 {
            return false;
        }
        entries.remove(0);
    }
}

/// Records the passing test commands that waited for `now`, the snapshot after the checks.
pub(crate) fn record_pending(
    ctx: &Ctx,
    step: &str,
    pending: &[PendingRecord],
    before: &Value,
    now: &Value,
    tree: Option<&str>,
) {
    for pending in pending {
        record_with_snapshots(
            ctx,
            step,
            &pending.command,
            &pending.id,
            pending.ms,
            Snapshots { before, now },
            tree,
        );
    }
}

/// The code words of a command for matching it to its configured scope entry, with
/// `--no-fail-fast` removed because the core may add it to a whole-suite command.
fn normalized_words(command: &str) -> Vec<String> {
    command::words(command)
        .into_iter()
        .filter(|word| word != "--no-fail-fast")
        .collect()
}

/// The configured scope rules that belong to `command`: exact commands, commands that the
/// core narrowed by appending words, and commands that name the same Cargo packages.
fn own_rules(command: &str, rules: &[ScopeRule]) -> Vec<usize> {
    let words = normalized_words(command);
    let packages = command_packages(command);
    rules
        .iter()
        .enumerate()
        .filter(|(_, rule)| {
            let configured = normalized_words(&rule.command);
            if !configured.is_empty()
                && words.len() >= configured.len()
                && words[..configured.len()] == configured[..]
            {
                return true;
            }
            if let (Some(packages), Some(configured_packages)) =
                (&packages, &command_packages(&rule.command))
            {
                let same_program =
                    words.first() == configured.first() && words.get(1) == configured.get(1);
                same_program
                    && packages
                        .iter()
                        .all(|package| configured_packages.contains(package))
            } else {
                false
            }
        })
        .map(|(index, _)| index)
        .collect()
}

/// The path globs that can make `command` stale: its own scope entries and each entry that
/// names one of them in `dependents`, transitively.
fn scope_globs(command: &str, rules: &[ScopeRule]) -> Vec<String> {
    let mut included = vec![false; rules.len()];
    for index in own_rules(command, rules) {
        included[index] = true;
    }
    loop {
        let mut changed = false;
        for (index, rule) in rules.iter().enumerate() {
            if !included[index] && rule.dependents.iter().any(|&target| included[target]) {
                included[index] = true;
                changed = true;
            }
        }
        if !changed {
            break;
        }
    }
    rules
        .iter()
        .zip(included)
        .filter(|(_, included)| *included)
        .flat_map(|(rule, _)| rule.paths.iter().cloned())
        .collect()
}

/// The package names that a Cargo command selects with `-p` or `--package`. `None` when the
/// command has no package selection, including `--workspace` and non-Cargo commands.
fn command_packages(command: &str) -> Option<Vec<String>> {
    if !command::is_cargo_command(command) {
        return None;
    }
    let words = command::words(command);
    if words
        .iter()
        .any(|word| matches!(word.as_str(), "--workspace" | "--all"))
    {
        return None;
    }
    let name = |value: &str| {
        value
            .trim_start_matches('=')
            .split('@')
            .next()
            .unwrap_or(value)
            .to_owned()
    };
    let mut packages = Vec::new();
    let mut index = 0;
    while index < words.len() {
        let word = &words[index];
        if word == "--" {
            break;
        }
        if matches!(word.as_str(), "-p" | "--package") {
            if let Some(value) = words.get(index + 1) {
                packages.push(name(value));
                index += 2;
                continue;
            }
        } else if let Some(value) = word
            .strip_prefix("--package=")
            .or_else(|| word.strip_prefix("-p").filter(|_| word.len() > 2))
        {
            packages.push(name(value));
        }
        index += 1;
    }
    packages.retain(|package| !package.is_empty());
    packages.sort();
    packages.dedup();
    (!packages.is_empty()).then_some(packages)
}

/// Whether `path` matches a build file glob of a built-in pack.
fn is_build_file(packs: &[manifest::Pack], path: &str) -> bool {
    packs.iter().any(|pack| {
        pack.mutation.related.iter().any(|form| {
            form.dependents.as_ref().is_some_and(|dependents| {
                adlc_paths::glob::any_match(&dependents.build_files, path)
            }) || form
                .build
                .as_ref()
                .is_some_and(|build| adlc_paths::glob::any_match(&build.build_files, path))
        })
    })
}

/// The Cargo packages of a repository and which workspace packages depend on each package.
struct PackageGraph {
    dependencies: BTreeMap<String, BTreeSet<String>>,
    uncertain: bool,
}

impl PackageGraph {
    fn read(top: &Path, key: &PackageKey) -> Self {
        let mut packages = BTreeMap::new();
        let mut dependencies = BTreeMap::new();
        let Ok(paths) = changes::visible_paths(top) else {
            return Self {
                dependencies,
                uncertain: true,
            };
        };
        let mut uncertain = false;
        let manifest_time = key.manifest.as_str();
        for raw in paths
            .split(|byte| *byte == 0)
            .filter(|path| !path.is_empty())
        {
            let Ok(path) = std::str::from_utf8(raw) else {
                continue;
            };
            if path != manifest_time
                && !path
                    .strip_suffix(manifest_time)
                    .is_some_and(|prefix| prefix.ends_with('/'))
            {
                continue;
            }
            let Ok(text) = std::fs::read_to_string(top.join(path)) else {
                uncertain = true;
                continue;
            };
            let Some(name) = crate::mutation::related::manifest_value(&text, key) else {
                continue;
            };
            let folder = Path::new(path)
                .parent()
                .map(|folder| folder.to_string_lossy().replace('\\', "/"))
                .unwrap_or_default();
            packages.insert(name.clone(), folder);
            dependencies.insert(name, manifest_dependencies(&text));
        }
        let known: BTreeSet<String> = packages.keys().cloned().collect();
        for deps in dependencies.values_mut() {
            deps.retain(|dependency| known.contains(dependency));
        }
        Self {
            dependencies,
            uncertain,
        }
    }

    /// The package that holds `file`, when the core can read it.
    fn package_of(&self, top: &Path, file: &str, key: &PackageKey) -> Option<String> {
        let (_, name) = crate::mutation::related::nearest_package(top, file, key)?;
        Some(name)
    }

    /// `package` and every package that depends on it, directly or transitively.
    fn with_dependents(&self, package: &str) -> BTreeSet<String> {
        let mut found = BTreeSet::new();
        let mut pending = vec![package.to_owned()];
        while let Some(current) = pending.pop() {
            if !found.insert(current.clone()) {
                continue;
            }
            for (dependent, deps) in &self.dependencies {
                if deps.contains(&current) && !found.contains(dependent) {
                    pending.push(dependent.clone());
                }
            }
        }
        found
    }
}

/// The dependency names in a manifest: normal, development and build dependencies, including
/// target-specific tables. The parser is conservative: every table entry counts.
fn manifest_dependencies(text: &str) -> BTreeSet<String> {
    let mut deps = BTreeSet::new();
    let mut table: Option<Option<String>> = None;
    let mut subtable_dep: Option<String> = None;
    for raw in text.lines() {
        let line = raw.split('#').next().unwrap_or("").trim();
        if line.is_empty() {
            continue;
        }
        if line.starts_with('[') && line.ends_with(']') {
            let section = line[1..line.len() - 1].trim();
            table = dependency_table(section);
            subtable_dep = match &table {
                Some(Some(dep)) => Some(dep.clone()),
                _ => None,
            };
            if let Some(dep) = &subtable_dep {
                deps.insert(dep.clone());
            }
            continue;
        }
        let Some(kind) = &table else {
            continue;
        };
        let Some((key, value)) = line.split_once('=') else {
            continue;
        };
        let key = key
            .trim()
            .trim_matches('"')
            .split('.')
            .next()
            .unwrap_or("")
            .trim_matches('"');
        let value = value.trim();
        let package = quoted_field(value, "package");
        match kind {
            None => {
                let dep = package.as_deref().unwrap_or(key);
                if !dep.is_empty() {
                    deps.insert(dep.to_owned());
                }
            }
            Some(_) if key == "package" => {
                if let Some(package) = package
                    && let Some(dep) = subtable_dep.as_mut()
                {
                    deps.remove(dep);
                    *dep = package.clone();
                    deps.insert(package);
                }
            }
            Some(_) => {}
        }
    }
    deps
}

/// The dependency table that a TOML section names: `Some(None)` for a key-value dependency
/// table, `Some(Some(name))` for a subtable of one dependency, and `None` for another table.
fn dependency_table(section: &str) -> Option<Option<String>> {
    if section.starts_with("workspace.") {
        return None;
    }
    for name in ["dependencies", "dev-dependencies", "build-dependencies"] {
        if section == name {
            return Some(None);
        }
        if let Some(rest) = section.strip_prefix(&format!("{name}.")) {
            return Some(Some(rest.split('.').next().unwrap_or(rest).to_owned()));
        }
        if section.starts_with("target.") {
            let marker = format!(".{name}");
            if let Some(at) = section.find(&marker) {
                let after = &section[at + marker.len()..];
                if after.is_empty() {
                    return Some(None);
                }
                if let Some(rest) = after.strip_prefix('.') {
                    return Some(Some(rest.split('.').next().unwrap_or(rest).to_owned()));
                }
            }
        }
    }
    None
}

/// The quoted value of a field such as `package = "name"` in an inline dependency table.
fn quoted_field(value: &str, field: &str) -> Option<String> {
    let start = value.find(field)?;
    let rest = value[start + field.len()..].trim_start();
    let rest = rest.strip_prefix('=')?.trim_start();
    let rest = rest.strip_prefix('"')?;
    let end = rest.find('"')?;
    Some(rest[..end].to_owned())
}

/// Whether a delta path reaches `command` when the change adds only paths in `delta`. The
/// caller has already checked the inputs, the build files and the uncovered files.
fn stale_for_paths(
    top: &Path,
    command: &str,
    delta: &[String],
    rules: &[ScopeRule],
    key: Option<&PackageKey>,
    graph: &PackageGraph,
) -> bool {
    let globs = scope_globs(command, rules);
    let packages = command_packages(command);
    for path in delta {
        if adlc_paths::glob::any_match(&globs, path) {
            return true;
        }
        if crate::scope_derive::is_inert(path) {
            continue;
        }
        let Some(selected) = &packages else {
            return true;
        };
        let Some(key) = key else {
            continue;
        };
        let Some(package) = graph.package_of(top, path, key) else {
            if graph.uncertain {
                return true;
            }
            continue;
        };
        if selected.contains(&package) {
            return true;
        }
        let source = path.ends_with(".rs")
            && crate::related_data::test_package(top, path, key)
                .ok()
                .flatten()
                .is_none();
        if source {
            if graph.uncertain {
                return true;
            }
            let dependents = graph.with_dependents(&package);
            if selected.iter().any(|name| dependents.contains(name)) {
                return true;
            }
        }
    }
    false
}

/// Settles the test commands of a round: the commands whose recorded pass still covers the
/// current tree are reused; every other command runs. A damaged ledger or unreadable input
/// reuses nothing and never refuses.
pub(crate) fn settle(ctx: &Ctx, step: &str, commands: &[String]) -> Settled {
    if commands.is_empty() || load(ctx.run_dir).is_empty() {
        return Settled::default();
    }
    let Ok(current) = changes::snapshot(ctx.top, ctx.run_dir) else {
        return Settled::default();
    };
    settle_with(ctx, step, commands, &current)
}

/// [`settle`] with the change snapshot that the caller already read.
pub(crate) fn settle_with(
    ctx: &Ctx,
    step: &str,
    commands: &[String],
    current_raw: &Value,
) -> Settled {
    let mut settled = Settled::default();
    if commands.is_empty() {
        return settled;
    }
    // A static-checks call with no known built tree runs a fresh build check, not a repeat
    // of an earlier passing build. It still honors a timeout record from this tree.
    let repeat_passes = !(step == "static-checks" && ctx.built_tree.is_none());
    let entries = load(ctx.run_dir);
    if entries.is_empty() {
        return settled;
    }
    let current = normalized(ctx.folder, current_raw);
    let Ok(base) = changes::base(ctx.run_dir) else {
        return settled;
    };
    let Ok(ci) = config::ci_checks(ctx.top, At::Run(ctx.run_dir)) else {
        return settled;
    };
    let ci = ci.is_some();
    let Ok(rules) = config::test_scope_rules(ctx.top, At::Run(ctx.run_dir)) else {
        return settled;
    };
    let Ok(config_commands) = config::test_commands(ctx.top, At::Run(ctx.run_dir)) else {
        return settled;
    };
    let Ok(packs) = manifest::builtin() else {
        return settled;
    };
    let rust_key = packs
        .iter()
        .find(|pack| pack.id == "rust")
        .and_then(|pack| {
            pack.mutation
                .related
                .iter()
                .find_map(|form| form.package.clone())
        });
    let graph = rust_key
        .as_ref()
        .map(|key| PackageGraph::read(ctx.top, key));
    let binary = crate::binary_version();
    let config_digest = crate::steps::config_digest(ctx.top, ctx.run_dir);
    let script_commands: Vec<&str> = config_commands.iter().map(String::as_str).collect();
    let scripts_changed = ci
        && !script_commands.is_empty()
        && crate::test_proof::scripts_unchanged(ctx.top, &base, &script_commands).is_err();
    let current_tree = head_tree(ctx.top);
    let step_budget = u64::try_from(crate::steps::step_budget(ctx.top, ctx.run_dir).as_millis())
        .unwrap_or(u64::MAX);
    let remaining = u64::try_from(
        ctx.deadline
            .saturating_duration_since(adlc_base::clock::now())
            .as_millis(),
    )
    .unwrap_or(u64::MAX);

    for command_text in commands {
        let key = command::running::key(command_text);
        let Some(entry) = entries
            .iter()
            .rev()
            .find(|entry| entry.key == key && entry.cwd == ".")
        else {
            continue;
        };
        if entry.base != base
            || entry.binary_version != binary
            || entry.config_digest != config_digest
            || entry.env_policy != ENV_POLICY
        {
            continue;
        }
        if entry.result == "timeout" {
            let budget = entry.budget_ms.unwrap_or(step_budget);
            let available = entry.available_ms.unwrap_or(budget);
            if entry.snapshot == current
                && current_tree.as_deref() == Some(entry.tree.as_str())
                && step_budget <= budget
                && remaining <= available.saturating_add(1_000)
            {
                settled.timed_out.insert(
                    command_text.clone(),
                    TimedOut {
                        ms: entry.ms,
                        budget_ms: budget,
                        available_ms: available,
                    },
                );
            }
            continue;
        }
        if entry.result != "pass" || !repeat_passes {
            continue;
        }
        if !ci {
            if entry.snapshot == current {
                settled
                    .reused
                    .insert(command_text.clone(), ReusedResult::of(entry, command_text));
            }
            continue;
        }
        let delta = changes::differ(&entry.snapshot, &current);
        if delta.is_empty() {
            settled
                .reused
                .insert(command_text.clone(), ReusedResult::of(entry, command_text));
            continue;
        }
        if scripts_changed {
            continue;
        }
        let global_stale = delta.iter().any(|path| {
            path == ".adlc/config.json"
                || is_build_file(packs, path)
                || (!rules
                    .iter()
                    .any(|rule| adlc_paths::glob::any_match(&rule.paths, path))
                    && !crate::scope_derive::is_inert(path))
        });
        if global_stale {
            continue;
        }
        if stale_for_paths(
            ctx.top,
            command_text,
            &delta,
            &rules,
            rust_key.as_ref(),
            graph.as_ref().unwrap_or(&PackageGraph {
                dependencies: BTreeMap::new(),
                uncertain: true,
            }),
        ) {
            continue;
        }
        settled
            .reused
            .insert(command_text.clone(), ReusedResult::of(entry, command_text));
    }
    settled
}

pub(crate) fn clear_reused(run_dir: &Path) -> Result<(), PackError> {
    match std::fs::remove_file(run_dir.join(REUSED_FILE)) {
        Err(error) if error.kind() != std::io::ErrorKind::NotFound => Err(PackError::new(
            format!("Cannot remove {REUSED_FILE}: {error}."),
            "Make the run folder writable, then call done.",
        )),
        _ => Ok(()),
    }
}

/// Remember which test results a step reused on `tree`, for its statement.
pub(crate) fn save_reused(
    run_dir: &Path,
    step: &str,
    tree: &str,
    reused: &[ReusedResult],
) -> Result<(), PackError> {
    if reused.is_empty() {
        return Ok(());
    }
    let mut records = match std::fs::read(run_dir.join(REUSED_FILE)) {
        Ok(bytes) => serde_json::from_slice::<Value>(&bytes)
            .ok()
            .and_then(|value| value["records"].as_array().cloned())
            .unwrap_or_default(),
        Err(_) => Vec::new(),
    };
    records.retain(|record| record["reusedBy"] != step);
    let commands: Vec<Value> = reused
        .iter()
        .map(|result| {
            json!({
                "command": result.command,
                "result": result.result,
                "ms": result.ms,
                "step": result.from,
                "tree": result.tree,
            })
        })
        .collect();
    records.push(json!({
        "reusedBy": step,
        "schema": SCHEMA,
        "step": step,
        "tree": tree,
        "configDigest": reused.first().map_or("", |result| result.config_digest.as_str()),
        "commands": commands,
    }));
    let record = json!({"records": records});
    std::fs::write(run_dir.join(REUSED_FILE), record.to_string()).map_err(|error| {
        PackError::new(
            format!("Cannot write {REUSED_FILE}: {error}."),
            "Make the run folder writable, then call done.",
        )
    })
}

/// The record of the test results that `step` reused, if any.
pub fn reused(run_dir: &Path, step: &str) -> Result<Option<Value>, PackError> {
    let bytes = match std::fs::read(run_dir.join(REUSED_FILE)) {
        Ok(bytes) => bytes,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(error) => {
            return Err(PackError::new(
                format!("Cannot read {REUSED_FILE}: {error}."),
                "Make the run folder readable, then call done.",
            ));
        }
    };
    let value: Value = serde_json::from_slice(&bytes).map_err(|_| {
        PackError::new(
            format!("Invalid {REUSED_FILE}."),
            format!(
                "Delete {REUSED_FILE} from the run folder, then call done to rerun the checks."
            ),
        )
    })?;
    let Some(records) = value["records"].as_array() else {
        return Ok(None);
    };
    let mut matching = records
        .iter()
        .filter(|record| record["reusedBy"].as_str() == Some(step));
    let Some(first) = matching.next() else {
        return Ok(None);
    };
    let mut record = first.clone();
    if let Some(object) = record.as_object_mut() {
        object.remove("reusedBy");
        let mut commands = object
            .get("commands")
            .and_then(Value::as_array)
            .cloned()
            .unwrap_or_default();
        for other in matching {
            commands.extend(other["commands"].as_array().cloned().unwrap_or_default());
        }
        object.insert("commands".into(), Value::Array(commands));
    }
    Ok(Some(record))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::steps::{Ctx, STEP_BUDGET};
    use adlc_conformance::fixture::Scratch;

    fn put(top: &Path, path: &str, text: &str) {
        let path = top.join(path);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, text).unwrap();
    }

    fn git(top: &Path, args: &[&str]) {
        adlc_conformance::test_env::git_in(top, args).unwrap();
    }

    fn base_files(top: &Path, config: &Value) {
        adlc_conformance::test_env::init_repo(top);
        put(
            top,
            "Cargo.toml",
            "[workspace]\nresolver = \"3\"\nmembers = [\"crates/*\"]\n",
        );
        for (lifetime, name, deps) in [
            ("alpha", "alpha", ""),
            ("beta", "beta", "alpha = { path = \"../alpha\" }\n"),
            ("gamma", "gamma", ""),
        ] {
            put(
                top,
                &format!("crates/{lifetime}/Cargo.toml"),
                &format!(
                    "[package]\nname = \"{name}\"\nversion = \"0.1.0\"\n\n[dependencies]\n{deps}"
                ),
            );
            put(
                top,
                &format!("crates/{lifetime}/src/lib.rs"),
                "pub fn value() -> u8 { 1 }\n",
            );
        }
        put(top, ".adlc/config.json", &config.to_string());
        git(top, &["add", "-A"]);
        git(top, &["commit", "--quiet", "-m", "base"]);
    }

    fn config(ci: bool, scopes: Value) -> Value {
        let mut config = json!({
            "test": {
                "command": "cargo test --workspace --offline",
                "selection": "configured",
                "scopes": scopes,
                "broadTests": if ci { "ci" } else { "local" }
            }
        });
        if ci {
            config["test"]["ciChecks"] = json!(["tests"]);
        }
        config
    }

    fn scopes() -> Value {
        json!([
            {"name":"alpha","paths":["crates/alpha/**"],"command":"cargo test --offline -p alpha"},
            {"name":"beta","paths":["crates/beta/**"],"command":"cargo test --offline -p beta"},
            {"name":"gamma","paths":["crates/gamma/**"],"command":"cargo test --offline -p gamma"}
        ])
    }

    fn ctx<'a>(top: &'a Path, run: &'a Path) -> Ctx<'a> {
        Ctx {
            top,
            run: "run",
            folder: "run",
            run_dir: run,
            deadline: adlc_base::clock::now() + STEP_BUDGET,
            tests_required: false,
            config_only_no_test: false,
            frozen_at: None,
            frozen_base: None,
            built_tree: None,
            retroactive: None,
            verification: Vec::new(),
            reuse: None,
            later_review: false,
            round_base: None,
        }
    }

    fn recorded(top: &Scratch, run: &Scratch, command: &str, change: (&str, &str)) {
        put(top, change.0, change.1);
        let before = changes::snapshot(top, run).unwrap();
        assert!(
            record(&ctx(top, run), "build", command, "test", 7, &before),
            "{change:?}"
        );
    }

    fn reused(top: &Scratch, run: &Scratch, command: &str) -> bool {
        settle(
            &ctx(top, run),
            "build",
            std::slice::from_ref(&command.to_owned()),
        )
        .reused(command)
        .is_some()
    }

    /// Each row: name, CI mode, a delta after the recorded pass, the command, and whether
    /// the result still applies. All rows start from the same workspace and a recorded pass
    /// of `cargo test --offline -p alpha` on a changed alpha test file.
    #[test]
    fn a_pass_is_stale_when_a_file_that_the_command_can_read_changes() {
        type Row<'a> = (&'a str, bool, Option<(&'a str, &'a str)>, &'a str, bool);
        let rows: [Row; 12] = [
            (
                "the same tree",
                true,
                None,
                "cargo test --offline -p alpha",
                true,
            ),
            (
                "an unlocked package test file",
                true,
                Some((
                    "crates/alpha/tests/a.rs",
                    "#[test]\nfn case() {}\n// edit\n",
                )),
                "cargo test --offline -p alpha",
                false,
            ),
            (
                "another package's test file",
                true,
                Some(("crates/beta/tests/b.rs", "#[test]\nfn case() {}\n")),
                "cargo test --offline -p alpha",
                true,
            ),
            (
                "a dependency's source for a dependent package",
                true,
                Some(("crates/alpha/src/lib.rs", "pub fn value() -> u8 { 2 }\n")),
                "cargo test --offline -p beta",
                false,
            ),
            (
                "a source file of the package",
                true,
                Some(("crates/alpha/src/lib.rs", "pub fn value() -> u8 { 2 }\n")),
                "cargo test --offline -p alpha",
                false,
            ),
            (
                "a build file",
                true,
                Some((
                    "Cargo.toml",
                    "[workspace]\nresolver = \"3\"\nmembers = [\"crates/*\"]\n# edit\n",
                )),
                "cargo test --offline -p alpha",
                false,
            ),
            (
                "the config",
                true,
                Some((".adlc/config.json", "{}")),
                "cargo test --offline -p alpha",
                false,
            ),
            (
                "an uncovered code file",
                true,
                Some(("notes/notes.rs", "// Notes.\n")),
                "cargo test --offline -p alpha",
                false,
            ),
            (
                "an uncovered inert file",
                true,
                Some(("NOTES.md", "# Notes\n")),
                "cargo test --offline -p alpha",
                true,
            ),
            (
                "a command without -p",
                true,
                Some(("NOTES.md", "# Notes\n")),
                "cargo test --workspace --offline",
                true,
            ),
            (
                "a moved tree in local mode",
                false,
                Some(("NOTES.md", "# Notes\n")),
                "cargo test --offline -p alpha",
                false,
            ),
            (
                "a narrowed command",
                true,
                Some(("NOTES.md", "# Notes\n")),
                "cargo test --offline -p alpha --test a",
                false,
            ),
        ];
        for (name, ci, delta, command, expected) in rows {
            let top = Scratch::temp("test-overlap-unit-top");
            let files = config(ci, scopes());
            base_files(&top, &files);
            let run = Scratch::temp("test-overlap-unit-run");
            changes::record_base(&top, &run).unwrap();
            if command.contains("--workspace") {
                recorded(
                    &top,
                    &run,
                    command,
                    ("crates/alpha/tests/a.rs", "#[test]\nfn case() {}\n"),
                );
            } else if command.contains("--test a") {
                recorded(
                    &top,
                    &run,
                    "cargo test --offline -p alpha",
                    ("crates/alpha/tests/a.rs", "#[test]\nfn case() {}\n"),
                );
            } else {
                recorded(
                    &top,
                    &run,
                    command,
                    ("crates/alpha/tests/a.rs", "#[test]\nfn case() {}\n"),
                );
            }
            if let Some((path, text)) = delta {
                put(&top, path, text);
            }
            assert_eq!(reused(&top, &run, command), expected, "{name}");
        }
    }

    #[test]
    fn a_scope_that_names_a_dependent_shares_its_staleness() {
        let top = Scratch::temp("test-overlap-dependents-top");
        adlc_conformance::test_env::init_repo(&top);
        let config = json!({
            "test": {
                "command": "./a && ./b",
                "selection": "configured",
                "broadTests": "ci",
                "ciChecks": ["tests"],
                "scopes": [
                    {"name":"a","paths":["config/**"],"command":"./a","dependents":["b"]},
                    {"name":"b","paths":["code/**"],"command":"./b"}
                ]
            }
        });
        put(&top, ".adlc/config.json", &config.to_string());
        put(&top, "config/one.txt", "one\n");
        put(&top, "code/two.txt", "two\n");
        git(&top, &["add", "-A"]);
        git(&top, &["commit", "--quiet", "-m", "base"]);
        let run = Scratch::temp("test-overlap-dependents-run");
        changes::record_base(&top, &run).unwrap();
        recorded(&top, &run, "./b", ("code/two.txt", "two\nchanged\n"));
        assert!(reused(&top, &run, "./b"));
        put(&top, "config/one.txt", "one\nchanged\n");
        assert!(
            !reused(&top, &run, "./b"),
            "a change in a scope that names b in dependents stales b"
        );
    }

    #[test]
    fn a_changed_package_script_stales_every_result() {
        let top = Scratch::temp("test-overlap-script-top");
        let config = json!({
            "test": {
                "command": "npm test",
                "selection": "configured",
                "broadTests": "ci",
                "ciChecks": ["tests"],
                "scopes": [
                    {"paths":["src/**"],"command":"npm test"},
                    {"paths":["package.json"],"command":"true"}
                ]
            }
        });
        adlc_conformance::test_env::init_repo(&top);
        put(&top, ".adlc/config.json", &config.to_string());
        put(
            &top,
            "package.json",
            "{\"scripts\":{\"test\":\"node test.js\"}}\n",
        );
        put(&top, "src/a.js", "export const a = 1;\n");
        git(&top, &["add", "-A"]);
        git(&top, &["commit", "--quiet", "-m", "base"]);
        let run = Scratch::temp("test-overlap-script-run");
        changes::record_base(&top, &run).unwrap();
        recorded(
            &top,
            &run,
            "npm test",
            ("src/a.js", "export const a = 2;\n"),
        );
        assert!(reused(&top, &run, "npm test"));
        put(
            &top,
            "package.json",
            "{\"scripts\":{\"test\":\"node other.js\"}}\n",
        );
        assert!(
            !reused(&top, &run, "npm test"),
            "a changed test script stales the result"
        );
    }
}
