//! Core-derived test scopes and related-test fallbacks for uncovered files.
//!
//! Never invents arbitrary shell commands: every derived command comes from a fixed template,
//! rejects unsafe package names or paths, and passes [`crate::command::parse`].
use crate::{
    command, manifest,
    mutation::related::{
        file_arg, literal, match_prefix, matches_words, program_name, render_prefix,
    },
    static_commands, test_proof, test_runner,
};
use adlc_ticket::program::{Word, words};
use serde_json::Value;
use std::{
    collections::{BTreeMap, BTreeSet},
    fs,
    path::Path,
};

/// Root workspace or configuration files that can fall back to `test:affected` / `check:affected`
/// when root `package.json` defines such a script and `test.command` is a plain non-affected
/// package-manager test command.
const ROOT_WORKSPACE_CONFIG_FILES: &[&str] = &[
    "package.json",
    "pnpm-lock.yaml",
    "package-lock.json",
    "yarn.lock",
    "bun.lock",
    "turbo.json",
    "nx.json",
];

fn is_root_workspace_config(file: &str) -> bool {
    ROOT_WORKSPACE_CONFIG_FILES.contains(&file)
        || (!file.contains('/') && file.ends_with("config.json"))
}

/// The extensions of documents and images, in lowercase.
const INERT_EXTENSIONS: &[&str] = &[
    "md", "mdx", "markdown", "txt", "rst", "adoc", "png", "jpg", "jpeg", "gif", "webp", "avif",
    "bmp", "ico", "pdf",
];

/// Whether a changed file changes no test result by itself: a document or an image that no
/// built-in pack owns or calls a test (contract §11, "Scoped test commands", rule 8).
pub fn is_inert(file: &str) -> bool {
    let name = file.rsplit('/').next().unwrap_or(file);
    let Some((stem, extension)) = name.rsplit_once('.') else {
        return false;
    };
    if stem.is_empty() || !INERT_EXTENSIONS.contains(&extension.to_ascii_lowercase().as_str()) {
        return false;
    }
    let Ok(packs) = manifest::builtin() else {
        return false;
    };
    !packs
        .iter()
        .any(|pack| pack.owns(file) || pack.is_test(file) || pack.has_test_modules(file))
}

/// Whether every changed file in `files` is inert.
pub fn all_inert(files: &[String]) -> bool {
    files.iter().all(|file| is_inert(file))
}

fn is_ignored_dir(name: &str) -> bool {
    if name == ".git" {
        return true;
    }
    manifest::builtin().is_ok_and(|packs| {
        packs.iter().any(|pack| {
            pack.mutation
                .parallel
                .as_ref()
                .and_then(|parallel| parallel.shared.as_ref())
                .is_some_and(|shared| shared.dir == name)
        })
    })
}

/// One core-derived test scope entry `{paths, command}` proposed from workspace layout.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProposedScope {
    pub paths: Vec<String>,
    pub command: String,
    /// Package folder relative to the repository top (never empty).
    pub dir: String,
    /// Package name when known.
    pub name: Option<String>,
}

impl ProposedScope {
    /// Serialized `{paths, command}` entry for `.adlc/config.json`.
    pub fn to_config_value(&self) -> Value {
        serde_json::json!({
            "paths": self.paths,
            "command": self.command,
        })
    }
}

/// Workspace test scopes proposed from the repository layout.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ScopeProposal {
    pub scopes: Vec<ProposedScope>,
}

/// One core-derived scope covering a set of uncovered changed files.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DerivedScope {
    pub command: String,
    pub paths: Vec<String>,
}

/// Result of trying to cover uncovered changed files with derived test commands.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct DerivedCoverage {
    pub scopes: Vec<DerivedScope>,
    pub remaining: Vec<String>,
}

/// Whether the words of `command` limit it to affected packages or related tests
/// (`--affected`, `--filter "[...]"`, `nx affected`, `vitest related`, `--findRelatedTests`).
/// It reads only the words, so it fits the commands that ADLC derives itself. For a
/// configured command, rule 7 resolves package scripts and wrappers first
/// ([`crate::auto_selection::limits_to_changes`]).
pub fn is_affected_command(command: &str) -> bool {
    let words = command::words(command);
    let bracketed = |value: &str| {
        value
            .find('[')
            .is_some_and(|start| value[start + 1..].contains(']'))
    };
    let mut index = 0;
    while index < words.len() {
        let word = words[index].as_str();
        if matches!(word, "--affected" | "--findRelatedTests") {
            return true;
        }
        if matches!(word, "--filter" | "-F")
            && words.get(index + 1).is_some_and(|next| bracketed(next))
        {
            return true;
        }
        if let Some(value) = word
            .strip_prefix("--filter=")
            .or_else(|| word.strip_prefix("-F="))
            && bracketed(value)
        {
            return true;
        }
        if let Some(next) = words.get(index + 1).map(String::as_str)
            && ((program_name(word) == "nx" && next == "affected")
                || (program_name(word) == "vitest" && next == "related"))
        {
            return true;
        }
        index += 1;
    }
    false
}

/// Inspect the repository (at `base` when given, else worktree) for workspace packages
/// (`pnpm-workspace.yaml`, root `package.json` `workspaces`, Cargo workspace members) and
/// derive fixed-template safe `{paths, command}` scope entries.
pub fn propose_scopes(top: &Path, base: Option<&str>) -> ScopeProposal {
    let tree = TreeSource::new(top, base);
    let test_command = tree.read_json(".adlc/config.json").and_then(|value| {
        value
            .get("test")
            .and_then(|test| test.get("command"))
            .and_then(Value::as_str)
            .map(str::to_owned)
    });
    propose_scopes_for_command(top, base, test_command.as_deref())
}

pub(crate) fn propose_scopes_for_command(
    top: &Path,
    base: Option<&str>,
    test_command: Option<&str>,
) -> ScopeProposal {
    let tree = TreeSource::new(top, base);
    let mut by_dir: BTreeMap<String, ProposedScope> = BTreeMap::new();
    for scope in js_workspace_scopes(&tree, test_command) {
        by_dir.entry(scope.dir.clone()).or_insert(scope);
    }
    for scope in cargo_workspace_scopes(&tree, test_command) {
        by_dir.entry(scope.dir.clone()).or_insert(scope);
    }
    ScopeProposal {
        scopes: by_dir.into_values().collect(),
    }
}

/// Cover `uncovered` changed files with workspace sub-package scopes only, from
/// [`propose_scopes`]. Mutation uses this when `test.command` limits itself to the change
/// (contract §11.1, "Scoped test commands", rule 7, and "Mutation: scope commands").
/// Files outside a package with a test script stay in [`DerivedCoverage::remaining`].
pub fn derive_workspace_packages(
    top: &Path,
    base: Option<&str>,
    test_command: &str,
    uncovered: &[&str],
) -> DerivedCoverage {
    if uncovered.is_empty() {
        return DerivedCoverage::default();
    }
    let (scopes, remaining) = workspace_scopes(top, base, test_command, uncovered);
    let remaining = remaining.into_iter().map(|path| path.to_owned()).collect();
    DerivedCoverage { scopes, remaining }
}

fn workspace_scopes<'a>(
    top: &Path,
    base: Option<&str>,
    test_command: &str,
    uncovered: &[&'a str],
) -> (Vec<DerivedScope>, Vec<&'a str>) {
    let proposal = propose_scopes_for_command(top, base, Some(test_command));
    let mut matched_proposed: BTreeSet<usize> = BTreeSet::new();
    let mut remaining: Vec<&'a str> = Vec::new();
    for &file in uncovered {
        let best = proposal
            .scopes
            .iter()
            .enumerate()
            .filter(|(_, scope)| inside_dir(file, &scope.dir))
            .max_by_key(|(_, scope)| scope.dir.len())
            .map(|(index, _)| index);
        match best {
            Some(index) => {
                matched_proposed.insert(index);
            }
            None => remaining.push(file),
        }
    }
    let scopes = matched_proposed
        .into_iter()
        .map(|index| {
            let scope = &proposal.scopes[index];
            DerivedScope {
                command: scope.command.clone(),
                paths: scope.paths.clone(),
            }
        })
        .collect();
    (scopes, remaining)
}

/// Try to cover `uncovered` changed files using:
/// 1. Workspace sub-package scopes from [`propose_scopes`];
/// 2. `vitest related <files...> --run` or `jest --findRelatedTests <files...>` for
///    pack files with a file-related runner when `test_command` runs Vitest or Jest;
/// 3. `<pm> run test:affected` (or `check:affected`) for root workspace/config files when
///    root `package.json` defines that script and `test_command` is a plain non-affected
///    package-manager test command.
///
/// Any file none of these cover stays in [`DerivedCoverage::remaining`].
pub fn derive_for_uncovered(
    top: &Path,
    base: Option<&str>,
    test_command: &str,
    uncovered: &[&str],
) -> DerivedCoverage {
    if uncovered.is_empty() {
        return DerivedCoverage::default();
    }
    if crate::auto_selection::limits_to_changes(top, base, test_command) {
        return DerivedCoverage {
            scopes: Vec::new(),
            remaining: uncovered.iter().map(|path| (*path).to_owned()).collect(),
        };
    }

    let (mut derived, after_workspace) = workspace_scopes(top, base, test_command, uncovered);

    let file_related_pack = manifest::builtin().ok().and_then(|packs| {
        packs.iter().find(|pack| {
            pack.mutation
                .related
                .iter()
                .any(|rule| rule.args.iter().any(|arg| arg == "{file}"))
        })
    });
    let mut related_candidates: Vec<&str> = Vec::new();
    let mut other_files: Vec<&str> = Vec::new();
    for file in after_workspace {
        if let Some(pack) = file_related_pack
            && (pack.owns(file) || pack.is_test(file))
            && !is_js_runner_config(file)
        {
            related_candidates.push(file);
        } else {
            other_files.push(file);
        }
    }
    if !related_candidates.is_empty() {
        if let Some(pack) = file_related_pack
            && let Some(command) =
                derive_js_related(top, base, pack, test_command, &related_candidates)
        {
            derived.push(DerivedScope {
                command,
                paths: related_candidates
                    .iter()
                    .map(|path| (*path).to_owned())
                    .collect(),
            });
        } else {
            other_files.extend(related_candidates);
        }
    }

    let mut root_config: Vec<&str> = Vec::new();
    let mut remaining: Vec<String> = Vec::new();
    for file in other_files {
        if is_root_workspace_config(file) {
            root_config.push(file);
        } else {
            remaining.push(file.to_owned());
        }
    }
    if !root_config.is_empty() {
        if let Some(command) = derive_root_affected(top, base, test_command) {
            derived.push(DerivedScope {
                command,
                paths: root_config.iter().map(|path| (*path).to_owned()).collect(),
            });
        } else {
            remaining.extend(root_config.into_iter().map(str::to_owned));
        }
    }

    DerivedCoverage {
        scopes: derived,
        remaining,
    }
}

/// `derived` with explicit targets for a mixed change, when `test.broadTests` is `"ci"`
/// (contract §11.1, "Broad tests in CI"). Rule 7 derives nothing for a `test.command` that
/// limits itself to the change, so rule 8 would run it for the files that no entry covers,
/// and it would read the whole branch diff again, also the files that `test.scopes` covers
/// (`some_covered`). When `test.command` limits itself to the change, these forms replace it
/// for the remaining files that are not inert:
/// - `turbo run <task>`: the task of only the workspace packages that hold the files
///   ([`crate::test_targets::turbo_package_targets`]);
/// - `vitest run --changed` or a changed Jest form: the related-test form for the files,
///   when the TypeScript/JavaScript pack owns all of them ([`derive_js_related`]).
///
/// In any other case `derived` stays as it is.
pub(crate) fn with_explicit_targets(
    top: &Path,
    at: crate::config::At<'_>,
    base: Option<&str>,
    test_command: &str,
    some_covered: bool,
    derived: DerivedCoverage,
) -> DerivedCoverage {
    if !some_covered
        || all_inert(&derived.remaining)
        || !matches!(crate::config::ci_checks(top, at), Ok(Some(_)))
    {
        return derived;
    }
    let Some(runner) = crate::auto_selection::limits_runner(top, base, test_command) else {
        return derived;
    };
    let files: Vec<&str> = derived
        .remaining
        .iter()
        .map(String::as_str)
        .filter(|file| !is_inert(file))
        .collect();
    let command = match runner {
        "turbo" => crate::test_targets::turbo_package_targets(top, test_command, &files),
        "vitest-changed" | "jest-changed" => {
            let changed = if runner == "vitest-changed" {
                JsRunner::Vitest
            } else {
                JsRunner::Jest
            };
            let Some(pack) = crate::test_targets::file_test_pack() else {
                return derived;
            };
            if !files
                .iter()
                .all(|file| pack.owns(file) || pack.is_test(file))
            {
                return derived;
            }
            derive_js_related_for(top, base, pack, test_command, &files, Some(changed))
        }
        _ => None,
    };
    let Some(command) = command else {
        return derived;
    };
    let mut scopes = derived.scopes;
    scopes.push(DerivedScope {
        command,
        paths: files.iter().map(|file| (*file).to_owned()).collect(),
    });
    DerivedCoverage {
        scopes,
        remaining: Vec::new(),
    }
}

/// Read-only view of either a Git base commit or the working tree, never following symlinks.
enum TreeSource<'a> {
    Worktree(&'a Path),
    Commit { top: &'a Path, base: &'a str },
}

impl<'a> TreeSource<'a> {
    fn new(top: &'a Path, base: Option<&'a str>) -> Self {
        match base {
            Some(base) => Self::Commit { top, base },
            None => Self::Worktree(top),
        }
    }

    fn read_text(&self, rel: &str) -> Option<String> {
        if !safe_rel_path(rel) {
            return None;
        }
        let text = match self {
            Self::Worktree(top) => {
                let path = top.join(rel);
                let meta = fs::symlink_metadata(&path).ok()?;
                if !meta.is_file() {
                    return None;
                }
                fs::read_to_string(path).ok()?
            }
            Self::Commit { top, base } => crate::team_rules::base_text(top, base, rel).ok()??,
        };
        Some(text.strip_prefix('\u{feff}').unwrap_or(&text).to_owned())
    }

    fn read_json(&self, rel: &str) -> Option<Value> {
        let text = self.read_text(rel)?;
        serde_json::from_str(&text).ok()
    }

    fn file_exists(&self, rel: &str) -> bool {
        if !safe_rel_path(rel) {
            return false;
        }
        match self {
            Self::Worktree(top) => {
                fs::symlink_metadata(top.join(rel)).is_ok_and(|meta| meta.is_file())
            }
            Self::Commit { top, base } => {
                let Some(entries) = git_ls_tree(top, base, Some(rel)) else {
                    return false;
                };
                entries
                    .iter()
                    .any(|(mode, kind, path)| kind == "blob" && mode != "120000" && path == rel)
            }
        }
    }

    fn list_dirs(&self, dir: &str) -> Option<Vec<String>> {
        if !dir.is_empty() && !safe_rel_path(dir) {
            return None;
        }
        match self {
            Self::Worktree(top) => {
                let path = if dir.is_empty() {
                    top.to_path_buf()
                } else {
                    top.join(dir)
                };
                let meta = fs::symlink_metadata(&path).ok()?;
                if meta.file_type().is_symlink() || !meta.is_dir() {
                    return None;
                }
                let mut out = Vec::new();
                for entry in fs::read_dir(path).ok()? {
                    let Ok(entry) = entry else {
                        continue;
                    };
                    let Ok(kind) = fs::symlink_metadata(entry.path()) else {
                        continue;
                    };
                    if kind.file_type().is_symlink() || !kind.is_dir() {
                        continue;
                    }
                    if let Some(name) = entry.file_name().to_str()
                        && !is_ignored_dir(name)
                    {
                        out.push(name.to_owned());
                    }
                }
                out.sort();
                Some(out)
            }
            Self::Commit { top, base } => {
                let prefix = if dir.is_empty() {
                    None
                } else {
                    Some(format!("{dir}/"))
                };
                let entries = git_ls_tree(top, base, prefix.as_deref())?;
                let mut out = Vec::new();
                for (mode, kind, path) in entries {
                    if mode == "040000" && kind == "tree" {
                        let name = match &prefix {
                            Some(prefix) => path.strip_prefix(prefix.as_str()),
                            None => Some(path.as_str()),
                        };
                        if let Some(name) = name
                            && !name.is_empty()
                            && !name.contains('/')
                            && !is_ignored_dir(name)
                        {
                            out.push(name.to_owned());
                        }
                    }
                }
                out.sort();
                Some(out)
            }
        }
    }

    fn dir_exists(&self, dir: &str) -> bool {
        if dir.is_empty() || !safe_rel_path(dir) {
            return false;
        }
        match self {
            Self::Worktree(top) => fs::symlink_metadata(top.join(dir))
                .is_ok_and(|meta| !meta.file_type().is_symlink() && meta.is_dir()),
            Self::Commit { .. } => {
                let (parent, name) = dir.rsplit_once('/').unwrap_or(("", dir));
                self.list_dirs(parent)
                    .is_some_and(|dirs| dirs.iter().any(|entry| entry == name))
            }
        }
    }
}

fn git_ls_tree(
    top: &Path,
    base: &str,
    pathspec: Option<&str>,
) -> Option<Vec<(String, String, String)>> {
    if !adlc_evidence::object_id(base) {
        return None;
    }
    let mut args = vec!["-c", "core.quotePath=false", "ls-tree", "-z", base];
    if let Some(path) = pathspec {
        args.push("--");
        args.push(path);
    }
    let stdout = adlc_evidence::reuse_object_output(top, &args, || {
        let mut cmd = adlc_evidence::git_read_command(top)
            .map_err(|error| format!("{} {}", error.message, error.next))?;
        let out = cmd
            .args(&args)
            .stdin(std::process::Stdio::null())
            .output()
            .map_err(|error| error.to_string())?;
        if !out.status.success() {
            return Err(String::from("git ls-tree failed"));
        }
        Ok(out.stdout)
    })
    .ok()?;
    let mut entries = Vec::new();
    for record in stdout.split(|byte| *byte == 0) {
        if record.is_empty() {
            continue;
        }
        let Ok(record) = std::str::from_utf8(record) else {
            continue;
        };
        let Some((header, path)) = record.split_once('\t') else {
            continue;
        };
        let mut parts = header.split(' ');
        let Some(mode) = parts.next() else {
            continue;
        };
        let Some(kind) = parts.next() else {
            continue;
        };
        entries.push((mode.to_owned(), kind.to_owned(), path.to_owned()));
    }
    Some(entries)
}

fn js_workspace_scopes(tree: &TreeSource<'_>, test_command: Option<&str>) -> Vec<ProposedScope> {
    let (pm, dirs) = if let Some(yaml) = tree.read_text("pnpm-workspace.yaml")
        && let Some((patterns, excludes)) = parse_pnpm_workspace_patterns(&yaml)
    {
        ("pnpm", expand_patterns(tree, &patterns, &excludes))
    } else if let Some(root) = tree.read_json("package.json")
        && let Some((patterns, excludes)) = parse_package_json_workspaces(&root)
    {
        let pm = detect_js_package_manager(tree, &root, test_command);
        (pm, expand_patterns(tree, &patterns, &excludes))
    } else {
        return Vec::new();
    };

    let mut packages: Vec<(String, Option<String>)> = Vec::new();
    let mut name_counts: BTreeMap<String, usize> = BTreeMap::new();
    for dir in dirs {
        let Some(manifest) = tree.read_json(&format!("{dir}/package.json")) else {
            continue;
        };
        let has_test = manifest
            .get("scripts")
            .and_then(|scripts| scripts.get("test"))
            .and_then(Value::as_str)
            .is_some_and(|script| !script.trim().is_empty());
        if !has_test {
            continue;
        }
        let name = manifest
            .get("name")
            .and_then(Value::as_str)
            .filter(|name| safe_js_package_name(name))
            .map(str::to_owned);
        if let Some(ref name) = name {
            *name_counts.entry(name.clone()).or_insert(0) += 1;
        }
        packages.push((dir, name));
    }

    let mut scopes = Vec::new();
    for (dir, name) in packages {
        let unique_name = name
            .as_deref()
            .filter(|name| name_counts.get(*name).copied().unwrap_or(0) == 1);
        let command = match pm {
            "pnpm" => match unique_name {
                Some(name) => format!("pnpm --silent --filter {name} test"),
                None => format!("pnpm --dir {dir} test"),
            },
            "npm" => format!("npm -w {dir} test"),
            "yarn" => match unique_name {
                Some(name) => format!("yarn workspace {name} test"),
                None => continue,
            },
            "bun" => format!("bun --cwd {dir} test"),
            _ => continue,
        };
        if let Some(scope) = build_proposed_scope(dir, name, command) {
            scopes.push(scope);
        }
    }
    scopes
}

fn detect_js_package_manager(
    tree: &TreeSource<'_>,
    root_package_json: &Value,
    test_command: Option<&str>,
) -> &'static str {
    for (lock, pm) in [
        ("pnpm-lock.yaml", "pnpm"),
        ("yarn.lock", "yarn"),
        ("bun.lock", "bun"),
        ("bun.lockb", "bun"),
        ("package-lock.json", "npm"),
        ("npm-shrinkwrap.json", "npm"),
    ] {
        if tree.file_exists(lock) {
            return pm;
        }
    }
    if let Some(field) = root_package_json
        .get("packageManager")
        .and_then(Value::as_str)
    {
        for pm in ["pnpm", "yarn", "bun", "npm"] {
            if field
                .strip_prefix(pm)
                .is_some_and(|rest| rest.starts_with('@'))
            {
                return pm;
            }
        }
    }
    if let Some(command) = test_command
        && let Some(first) = command::words(command).first()
    {
        match program_name(first) {
            "pnpm" => return "pnpm",
            "yarn" => return "yarn",
            "bun" => return "bun",
            "npm" => return "npm",
            _ => {}
        }
    }
    "npm"
}

fn cargo_workspace_scopes(tree: &TreeSource<'_>, test_command: Option<&str>) -> Vec<ProposedScope> {
    let Some(root_toml) = tree.read_text("Cargo.toml") else {
        return Vec::new();
    };
    let Some((members, excludes)) = parse_cargo_workspace_members(&root_toml) else {
        return Vec::new();
    };
    let kept = cargo_kept_flags(test_command);
    let dirs = expand_patterns(tree, &members, &excludes);
    let mut scopes = Vec::new();
    for dir in dirs {
        let Some(manifest) = tree.read_text(&format!("{dir}/Cargo.toml")) else {
            continue;
        };
        let Some(crate_name) = crate::test_targets::manifest_package(&manifest) else {
            continue;
        };
        if !safe_cargo_package_name(&crate_name) {
            continue;
        }
        let mut command = String::from("cargo test");
        for flag in &kept {
            command.push(' ');
            command.push_str(flag);
        }
        command.push_str(" -p ");
        command.push_str(&crate_name);
        if let Some(scope) = build_proposed_scope(dir, Some(crate_name), command) {
            scopes.push(scope);
        }
    }
    scopes
}

fn cargo_kept_flags(test_command: Option<&str>) -> Vec<&'static str> {
    let Some(command) = test_command else {
        return Vec::new();
    };
    let words = command::words(command);
    let Some((program, args)) = words.split_first() else {
        return Vec::new();
    };
    if !matches!(program_name(program), "cargo") {
        return Vec::new();
    }
    let rest = match args
        .iter()
        .map(String::as_str)
        .collect::<Vec<_>>()
        .as_slice()
    {
        [toolchain, "test", rest @ ..] if toolchain.starts_with('+') => rest.to_vec(),
        ["test", rest @ ..] => rest.to_vec(),
        _ => return Vec::new(),
    };
    let mut kept = Vec::new();
    for arg in rest {
        if arg == "--" {
            break;
        }
        let flag = match arg {
            "--offline" => "--offline",
            "--locked" => "--locked",
            "--frozen" => "--frozen",
            _ => continue,
        };
        if !kept.contains(&flag) {
            kept.push(flag);
        }
    }
    kept
}

fn build_proposed_scope(
    dir: String,
    name: Option<String>,
    command: String,
) -> Option<ProposedScope> {
    if !safe_dir(&dir) {
        return None;
    }
    let glob = format!("{dir}/**");
    adlc_paths::config::relative_pattern(&glob).ok()?;
    command::parse(&command).ok()?;
    Some(ProposedScope {
        paths: vec![glob],
        command,
        dir,
        name,
    })
}

fn parse_pnpm_workspace_patterns(text: &str) -> Option<(Vec<String>, Vec<String>)> {
    let mut patterns: Option<Vec<String>> = None;
    let mut inside = false;
    for line in text.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() || trimmed.starts_with('#') {
            continue;
        }
        let top_level = !line.starts_with([' ', '\t']);
        if inside {
            if let Some(item) = trimmed.strip_prefix("- ") {
                let list = patterns.as_mut()?;
                list.push(yaml_scalar(item.trim())?);
                continue;
            }
            if !top_level {
                return None;
            }
            inside = false;
        }
        if top_level && let Some(rest) = line.strip_prefix("packages:") {
            let rest = rest.trim();
            if patterns.is_some() || !(rest.is_empty() || rest.starts_with('#')) {
                return None;
            }
            patterns = Some(Vec::new());
            inside = true;
        }
    }
    let list = patterns.filter(|list| !list.is_empty())?;
    Some(split_negations(list))
}

fn yaml_scalar(text: &str) -> Option<String> {
    let text = strip_yaml_comment(text);
    for quote in ['"', '\''] {
        if let Some(inner) = text.strip_prefix(quote) {
            let inner = inner.strip_suffix(quote)?;
            return (!inner.contains([quote, '\\'])).then(|| inner.to_owned());
        }
    }
    (!text.is_empty()
        && text.chars().all(|c| {
            c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.' | '/' | '*' | '@' | '!')
        }))
    .then(|| text.to_owned())
}

fn strip_yaml_comment(text: &str) -> &str {
    if text.starts_with(['"', '\'']) {
        return text;
    }
    text.split(" #").next().unwrap_or(text).trim()
}

fn parse_package_json_workspaces(root: &Value) -> Option<(Vec<String>, Vec<String>)> {
    let list = match root.get("workspaces") {
        Some(Value::Array(list)) => list,
        Some(Value::Object(fields)) => fields.get("packages").and_then(Value::as_array)?,
        _ => return None,
    };
    let patterns = list
        .iter()
        .map(|item| item.as_str().map(str::to_owned))
        .collect::<Option<Vec<_>>>()?;
    if patterns.is_empty() {
        return None;
    }
    Some(split_negations(patterns))
}

fn split_negations(patterns: Vec<String>) -> (Vec<String>, Vec<String>) {
    let mut include = Vec::new();
    let mut exclude = Vec::new();
    for pattern in patterns {
        if let Some(negated) = pattern.strip_prefix('!') {
            let normalized = negated
                .strip_prefix("./")
                .unwrap_or(negated)
                .trim_end_matches('/');
            if !normalized.is_empty() {
                exclude.push(normalized.to_owned());
            }
        } else {
            include.push(pattern);
        }
    }
    (include, exclude)
}

fn parse_cargo_workspace_members(toml: &str) -> Option<(Vec<String>, Vec<String>)> {
    let mut section = String::new();
    let mut members: Option<Vec<String>> = None;
    let mut excludes: Vec<String> = Vec::new();
    let mut collecting: Option<(&str, String)> = None;

    for raw_line in toml.lines() {
        let line = strip_toml_comment(raw_line).trim();
        if line.is_empty() {
            continue;
        }
        if let Some((key, mut buf)) = collecting.take() {
            buf.push(' ');
            buf.push_str(line);
            if let Some(end) = buf.find(']') {
                let items = parse_toml_string_array(&buf[..=end])?;
                if key == "members" {
                    members = Some(items);
                } else {
                    excludes = items;
                }
            } else {
                collecting = Some((key, buf));
            }
            continue;
        }
        if line.starts_with('[') {
            section = line.to_owned();
            continue;
        }
        if section != "[workspace]" {
            continue;
        }
        let Some((key, value)) = line.split_once('=') else {
            continue;
        };
        let key = key.trim();
        if !matches!(key, "members" | "exclude") {
            continue;
        }
        let value = value.trim();
        if !value.starts_with('[') {
            continue;
        }
        if let Some(end) = value.find(']') {
            let items = parse_toml_string_array(&value[..=end])?;
            if key == "members" {
                members = Some(items);
            } else {
                excludes = items;
            }
        } else {
            collecting = Some((
                if key == "members" {
                    "members"
                } else {
                    "exclude"
                },
                value.to_owned(),
            ));
        }
    }
    let members = members.filter(|list| !list.is_empty())?;
    Some((members, excludes))
}

fn strip_toml_comment(line: &str) -> &str {
    let mut in_single = false;
    let mut in_double = false;
    let mut escaped = false;
    for (index, ch) in line.char_indices() {
        if escaped {
            escaped = false;
            continue;
        }
        if in_double && ch == '\\' {
            escaped = true;
            continue;
        }
        if ch == '"' && !in_single {
            in_double = !in_double;
        } else if ch == '\'' && !in_double {
            in_single = !in_single;
        } else if ch == '#' && !in_single && !in_double {
            return &line[..index];
        }
    }
    line
}

fn parse_toml_string_array(text: &str) -> Option<Vec<String>> {
    let inner = text.trim().strip_prefix('[')?.strip_suffix(']')?.trim();
    if inner.is_empty() {
        return Some(Vec::new());
    }
    let mut items = Vec::new();
    let mut rest = inner;
    while !rest.is_empty() {
        rest = rest.trim_start_matches(|c: char| c.is_whitespace() || c == ',');
        if rest.is_empty() {
            break;
        }
        let quote = rest.chars().next()?;
        if !matches!(quote, '"' | '\'') {
            return None;
        }
        let after_open = &rest[1..];
        let close = after_open.find(quote)?;
        let value = &after_open[..close];
        if value.contains('\\') {
            return None;
        }
        items.push(value.to_owned());
        rest = &after_open[close + 1..];
    }
    Some(items)
}

fn expand_patterns(
    tree: &TreeSource<'_>,
    patterns: &[String],
    excludes: &[String],
) -> BTreeSet<String> {
    let mut folders = BTreeSet::new();
    for pattern in patterns {
        let path = pattern
            .strip_prefix("./")
            .unwrap_or(pattern)
            .trim_end_matches('/');
        if path.is_empty()
            || path.starts_with('/')
            || path.contains(['\\', '\0', '\r', '\n'])
            || path.split('/').any(|part| {
                part.is_empty()
                    || part == "."
                    || part == ".."
                    || (part != "*" && part.contains(['*', '?', '[', ']', '{', '}', '!', '(', ')']))
            })
        {
            continue;
        }
        let mut current = vec![String::new()];
        for part in path.split('/') {
            let mut next = Vec::new();
            for base in &current {
                if part == "*" {
                    if let Some(dirs) = tree.list_dirs(base) {
                        for name in dirs {
                            next.push(join_rel(base, &name));
                        }
                    }
                } else {
                    let candidate = join_rel(base, part);
                    if tree.dir_exists(&candidate) {
                        next.push(candidate);
                    }
                }
            }
            current = next;
        }
        for dir in current {
            if safe_dir(&dir) && !is_excluded(&dir, excludes) {
                folders.insert(dir);
            }
        }
    }
    folders
}

fn is_excluded(dir: &str, excludes: &[String]) -> bool {
    excludes.iter().any(|pattern| {
        let pattern = pattern
            .strip_prefix("./")
            .unwrap_or(pattern)
            .trim_end_matches('/');
        dir == pattern || adlc_paths::glob::matches(pattern, dir)
    })
}

fn join_rel(base: &str, name: &str) -> String {
    if base.is_empty() {
        name.to_owned()
    } else {
        format!("{base}/{name}")
    }
}

fn inside_dir(file: &str, dir: &str) -> bool {
    file.strip_prefix(dir)
        .is_some_and(|rest| rest.starts_with('/'))
}

fn safe_rel_path(path: &str) -> bool {
    !path.is_empty()
        && !path.starts_with('/')
        && !path.contains(['\\', '\0', '\r', '\n'])
        && path
            .split('/')
            .all(|part| !part.is_empty() && part != "." && part != "..")
}

/// Safe relative package directory usable as one unquoted command argument and glob prefix.
fn safe_dir(dir: &str) -> bool {
    !dir.is_empty()
        && !dir.starts_with(['/', '-', '.'])
        && dir.split('/').all(|part| {
            !part.is_empty()
                && part != "."
                && part != ".."
                && part
                    .chars()
                    .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.'))
        })
}

/// Safe single path segment, such as the value of a templated scope: the same check as a
/// derived package directory, for one segment.
pub(crate) fn safe_segment(value: &str) -> bool {
    !value.contains('/') && safe_dir(value)
}

/// Safe JS package name (`name` or `@scope/name`) without selector or shell characters.
fn safe_js_package_name(value: &str) -> bool {
    let part = |part: &str| {
        !part.is_empty()
            && !part.starts_with(['.', '-'])
            && !part.ends_with('.')
            && !part.contains("..")
            && part
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.'))
    };
    match value.strip_prefix('@') {
        Some(scoped) => scoped
            .split_once('/')
            .is_some_and(|(scope, name)| part(scope) && part(name)),
        None => part(value),
    }
}

/// Safe Cargo package name usable after `-p`.
fn safe_cargo_package_name(value: &str) -> bool {
    !value.is_empty()
        && !value.starts_with('-')
        && value
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
}

fn is_js_runner_config(file: &str) -> bool {
    let name = file.rsplit('/').next().unwrap_or(file);
    name.starts_with("vitest.config.") || name.starts_with("jest.config.")
}

/// Derive `vitest related <files...> --run` or `jest --findRelatedTests <files...>`
/// (without `--bail`, preserving runner prefix) when `test_command` runs Vitest or Jest
/// directly or through a plain `package.json` script (verified unchanged against `base`
/// when `base` is given). With `changed`, `test_command` runs Vitest or Jest with an option
/// that limits it to changed tests, and that option is left out of the related command.
fn derive_js_related(
    top: &Path,
    base: Option<&str>,
    pack: &manifest::Pack,
    test_command: &str,
    files: &[&str],
) -> Option<String> {
    derive_js_related_for(top, base, pack, test_command, files, None)
}

fn derive_js_related_for(
    top: &Path,
    base: Option<&str>,
    pack: &manifest::Pack,
    test_command: &str,
    files: &[&str],
    changed: Option<JsRunner>,
) -> Option<String> {
    let parsed = words(test_command).ok()?;
    let program = parsed.iter().position(|word| !word.assignment_ok)?;
    if let Some(cmd) = derive_direct_js_related(pack, &parsed, program, files, &[], changed) {
        return Some(cmd);
    }
    derive_script_js_related(top, base, pack, test_command, files, changed)
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum JsRunner {
    Vitest,
    Jest,
}

/// Whether `text` is an option that limits the runner to changed tests, as
/// [`crate::auto_selection::limits_runner`] classifies it.
fn is_changed_option(runner: JsRunner, text: &str) -> bool {
    match runner {
        JsRunner::Vitest => text == "--changed" || text.starts_with("--changed="),
        JsRunner::Jest => {
            matches!(
                text,
                "-o" | "--onlyChanged" | "--changedSince" | "--lastCommit"
            ) || text.starts_with("--changedSince=")
        }
    }
}

/// The kept options of a runner tail, or `None` when a word is neither a plain runner option
/// nor, with `changed`, an option that limits the runner to changed tests. A changed option
/// is left out, with its value when it takes one.
fn js_tail_options(
    runner: JsRunner,
    tail: &[Word],
    script_options: &[String],
    changed: Option<JsRunner>,
) -> Option<Vec<String>> {
    let mut kept = Vec::new();
    let mut index = 0;
    while index < tail.len() {
        let text = &tail[index].text;
        if changed == Some(runner) && is_changed_option(runner, text) {
            index += 1;
            if runner == JsRunner::Jest
                && text == "--changedSince"
                && let Some(value) = tail.get(index)
            {
                if value.text.starts_with('-') {
                    return None;
                }
                index += 1;
            }
            continue;
        }
        if !script_options.iter().any(|option| option == text) {
            return None;
        }
        kept.push(text.clone());
        index += 1;
    }
    Some(kept)
}

fn match_js_runner<'a>(
    pack: &'a manifest::Pack,
    args: &'a [Word],
    changed: Option<JsRunner>,
) -> Option<(usize, JsRunner, Option<&'a str>, Vec<String>)> {
    for rule in &pack.mutation.related {
        let runner = match rule.ends_with.as_slice() {
            [a, b] if a == "vitest" && b == "run" => JsRunner::Vitest,
            [a] if a == "jest" => JsRunner::Jest,
            _ => continue,
        };
        if changed.is_some_and(|want| want != runner) {
            continue;
        }
        let Some(last) = args.len().checked_sub(rule.ends_with.len()) else {
            continue;
        };
        for start in (0..=last).rev() {
            let (prefix, rest) = args.split_at(start);
            let (runner_words, tail) = rest.split_at(rule.ends_with.len());
            if !matches_words(runner_words, &rule.ends_with) {
                continue;
            }
            let Some(kept) = js_tail_options(runner, tail, &rule.script_options, changed) else {
                continue;
            };
            let dir = if prefix.is_empty() {
                None
            } else {
                match pack
                    .mutation
                    .related_prefixes
                    .iter()
                    .find_map(|allowed| match_prefix(prefix, allowed))
                {
                    Some(dir) => dir,
                    None => continue,
                }
            };
            return Some((start, runner, dir, kept));
        }
    }
    None
}

fn derive_direct_js_related(
    pack: &manifest::Pack,
    all_words: &[Word],
    program: usize,
    files: &[&str],
    extra_options: &[String],
    changed: Option<JsRunner>,
) -> Option<String> {
    let (start, runner, dir, mut kept) = match_js_runner(pack, &all_words[program..], changed)?;
    kept.extend(extra_options.iter().cloned());
    let rendered_files = relative_file_args(dir, files)?;
    let mut parts = render_prefix(&all_words[..=program + start], program)?;
    match runner {
        JsRunner::Vitest => {
            parts.push("related".into());
            parts.extend(rendered_files);
            parts.push("--run".into());
        }
        JsRunner::Jest => {
            parts.push("--findRelatedTests".into());
            parts.extend(rendered_files);
        }
    }
    for option in &kept {
        parts.push(literal(option)?);
    }
    let command = parts.join(" ");
    command::parse(&command).ok()?;
    Some(command)
}

fn derive_script_js_related(
    top: &Path,
    base: Option<&str>,
    pack: &manifest::Pack,
    test_command: &str,
    files: &[&str],
    changed: Option<JsRunner>,
) -> Option<String> {
    let all_words = words(test_command).ok()?;
    let program = all_words.iter().position(|word| !word.assignment_ok)?;
    let script = test_proof::script_of(test_command)?;
    let separator = script.pass_through()?;
    let (script_text, has_hooks) = read_verified_script(top, base, &script.file, &script.name)?;
    if !test_runner::plain_script(&script_text) {
        return None;
    }
    let script_words = words(&script_text).ok()?;
    let script_words = match changed {
        Some(_) => &script_words[script_words.iter().position(|word| !word.assignment_ok)?..],
        None => {
            if script_words.first().is_none_or(|word| word.assignment_ok) {
                return None;
            }
            &script_words[..]
        }
    };
    let (runner, rule_ends, script_options) = pack.mutation.related.iter().find_map(|rule| {
        let runner = match rule.ends_with.as_slice() {
            [a, b] if a == "vitest" && b == "run" => JsRunner::Vitest,
            [a] if a == "jest" => JsRunner::Jest,
            _ => return None,
        };
        if changed.is_some_and(|want| want != runner) {
            return None;
        }
        let ends = rule.ends_with.len();
        (script_words.len() >= ends
            && script_words[0].text == rule.ends_with[0]
            && matches_words(&script_words[..ends], &rule.ends_with))
        .then_some((runner, ends, &rule.script_options))
    })?;
    let options = js_tail_options(runner, &script_words[rule_ends..], script_options, changed)?;
    let folder = script
        .file
        .strip_suffix("package.json")?
        .trim_end_matches('/');
    let dir = (!folder.is_empty()).then_some(folder);
    match runner {
        JsRunner::Jest if changed.is_none() => {
            let rendered_files = relative_file_args(dir, files)?;
            let mut command = test_command.trim_end().to_owned();
            for word in separator
                .iter()
                .copied()
                .chain(std::iter::once("--findRelatedTests"))
            {
                command.push(' ');
                command.push_str(&literal(word)?);
            }
            for file in rendered_files {
                command.push(' ');
                command.push_str(&file);
            }
            command::parse(&command).ok()?;
            Some(command)
        }
        JsRunner::Vitest | JsRunner::Jest => {
            if has_hooks {
                return None;
            }
            let manager = &all_words[program].text;
            let exec: Vec<&str> = match (script.manager.as_str(), folder) {
                ("npm", "") => vec![manager, "exec", "--no", "--"],
                ("pnpm", "") => vec![manager, "exec"],
                ("pnpm", folder) => vec![manager, "--dir", folder, "exec"],
                ("yarn", "") => vec![manager, "exec", "--"],
                ("bun", "") if manager == "bun" => vec!["bunx", "--no-install"],
                _ => return None,
            };
            let mut direct = render_prefix(&all_words[..program], program)?;
            for word in exec.into_iter().chain(
                script_words[..rule_ends]
                    .iter()
                    .map(|word| word.text.as_str()),
            ) {
                direct.push(literal(word)?);
            }
            let direct_words = words(&direct.join(" ")).ok()?;
            derive_direct_js_related(pack, &direct_words, program, files, &options, None)
        }
    }
}

fn read_verified_script(
    top: &Path,
    base: Option<&str>,
    file: &str,
    name: &str,
) -> Option<(String, bool)> {
    match base {
        Some(base) => {
            let texts = static_commands::script_texts(top, base, file, name)?;
            if texts.working_unreadable {
                return None;
            }
            let text = match (texts.base, texts.working) {
                (Some(before), Some(after)) if texts.in_base && before == after => after,
                _ => return None,
            };
            let has_hooks = ["pre", "post"].iter().any(|when| {
                static_commands::script_texts(top, base, file, &format!("{when}{name}"))
                    .is_none_or(|t| t.base.is_some() || t.working.is_some())
            });
            Some((text, has_hooks))
        }
        None => {
            let tree = TreeSource::Worktree(top);
            let manifest = tree.read_json(file)?;
            let scripts = manifest.get("scripts")?.as_object()?;
            let text = scripts.get(name)?.as_str()?.to_owned();
            let has_hooks = ["pre", "post"]
                .iter()
                .any(|when| scripts.contains_key(&format!("{when}{name}")));
            Some((text, has_hooks))
        }
    }
}

fn relative_file_args(dir: Option<&str>, files: &[&str]) -> Option<Vec<String>> {
    let mut rendered = Vec::with_capacity(files.len());
    for &file in files {
        if !safe_rel_path(file) {
            return None;
        }
        let relative = match dir {
            Some(dir) => {
                let dir = dir.strip_prefix("./").unwrap_or(dir).trim_end_matches('/');
                if !safe_dir(dir) {
                    return None;
                }
                file.strip_prefix(dir)?.strip_prefix('/')?
            }
            None => file,
        };
        if relative.is_empty() {
            return None;
        }
        let arg = literal(&file_arg(relative))?;
        if !rendered.contains(&arg) {
            rendered.push(arg);
        }
    }
    (!rendered.is_empty()).then_some(rendered)
}

/// Derive `<pm> run test:affected` (or `check:affected`) when root `package.json` defines it
/// and `test_command` is a plain non-affected package-manager test command at repo root.
fn derive_root_affected(top: &Path, base: Option<&str>, test_command: &str) -> Option<String> {
    if crate::auto_selection::limits_to_changes(top, base, test_command) {
        return None;
    }
    let pm = plain_root_pm_test_command(test_command)?;
    let tree = TreeSource::new(top, base);
    let root = tree.read_json("package.json")?;
    let scripts = root.get("scripts")?.as_object()?;
    let script_name = ["test:affected", "check:affected"]
        .into_iter()
        .find(|name| {
            scripts
                .get(*name)
                .and_then(Value::as_str)
                .is_some_and(|text| !text.trim().is_empty())
        })?;
    let command = format!("{pm} run {script_name}");
    command::parse(&command).ok()?;
    Some(command)
}

fn plain_root_pm_test_command(test_command: &str) -> Option<&'static str> {
    let words = command::words(test_command);
    let (program, args) = words.split_first()?;
    let pm = match program_name(program) {
        "pnpm" => "pnpm",
        "npm" => "npm",
        "yarn" => "yarn",
        "bun" => "bun",
        _ => return None,
    };
    let mut has_test = false;
    for arg in args.iter().map(String::as_str) {
        if matches!(arg, "--dir" | "-C" | "--prefix" | "--cwd")
            || ["--dir=", "--prefix=", "--cwd="]
                .iter()
                .any(|opt| arg.starts_with(opt))
        {
            return None;
        }
        if matches!(arg, "test" | "t" | "tst") {
            has_test = true;
        }
    }
    has_test.then_some(pm)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn affected_command_detection() {
        let rows = [
            ("turbo run test --affected", true),
            ("pnpm --filter \"[origin/main]\" test", true),
            ("pnpm --filter=[HEAD^1] test", true),
            ("pnpm -F \"...[main]\" test", true),
            ("npx nx affected -t test", true),
            ("pnpm exec nx affected --target=test", true),
            ("vitest related src/a.ts --run", true),
            ("npx vitest related src/a.ts --run", true),
            ("jest --findRelatedTests src/a.ts", true),
            ("npx jest --findRelatedTests src/a.ts", true),
            ("pnpm test", false),
            ("pnpm -r test", false),
            ("pnpm --silent --filter @repo/web test", false),
            ("vitest run", false),
            ("jest --ci", false),
            ("cargo test --workspace --offline", false),
        ];
        for (command, expected) in rows {
            assert_eq!(is_affected_command(command), expected, "{command}");
        }
    }

    #[test]
    fn propose_scopes_covers_pnpm_npm_yarn_bun_and_cargo_and_rejects_unsafe() {
        // pnpm workspace with named, unnamed, no-test, and unsafe-named packages.
        let pnpm = adlc_conformance::fixture::Scratch::temp("propose-pnpm");
        fs::write(
            pnpm.join("pnpm-workspace.yaml"),
            "packages:\n  - 'apps/*'\n  - 'packages/*'\n",
        )
        .unwrap();
        for (dir, pkg) in [
            (
                "apps/web",
                r#"{"name":"@repo/web","scripts":{"test":"vitest run"}}"#,
            ),
            (
                "apps/admin",
                r#"{"name":"@repo/admin","scripts":{"test":"vitest run"}}"#,
            ),
            ("packages/unnamed", r#"{"scripts":{"test":"vitest run"}}"#),
            (
                "packages/notest",
                r#"{"name":"@repo/notest","scripts":{"build":"build-tool"}}"#,
            ),
            (
                "packages/badname",
                r#"{"name":"bad;name","scripts":{"test":"vitest run"}}"#,
            ),
        ] {
            fs::create_dir_all(pnpm.join(dir)).unwrap();
            fs::write(pnpm.join(dir).join("package.json"), pkg).unwrap();
        }
        let proposal = propose_scopes(&pnpm, None);
        assert_eq!(
            proposal
                .scopes
                .iter()
                .map(|s| (s.dir.as_str(), s.command.as_str()))
                .collect::<Vec<_>>(),
            vec![
                ("apps/admin", "pnpm --silent --filter @repo/admin test"),
                ("apps/web", "pnpm --silent --filter @repo/web test"),
                ("packages/badname", "pnpm --dir packages/badname test"),
                ("packages/unnamed", "pnpm --dir packages/unnamed test"),
            ]
        );

        // npm, yarn, bun workspaces via root package.json.
        for (case, lock, expected) in [
            ("npm", "package-lock.json", "npm -w packages/ui test"),
            ("yarn", "yarn.lock", "yarn workspace @repo/ui test"),
            ("bun", "bun.lock", "bun --cwd packages/ui test"),
        ] {
            let root = adlc_conformance::fixture::Scratch::temp(&format!("propose-{case}"));
            fs::write(root.join(lock), "").unwrap();
            fs::write(
                root.join("package.json"),
                r#"{"private":true,"workspaces":["packages/*"]}"#,
            )
            .unwrap();
            fs::create_dir_all(root.join("packages/ui")).unwrap();
            fs::write(
                root.join("packages/ui/package.json"),
                r#"{"name":"@repo/ui","scripts":{"test":"vitest run"}}"#,
            )
            .unwrap();
            let proposal = propose_scopes(&root, None);
            assert_eq!(proposal.scopes.len(), 1, "{case}");
            assert_eq!(proposal.scopes[0].command, expected, "{case}");
            assert_eq!(proposal.scopes[0].paths, vec!["packages/ui/**"], "{case}");
        }

        // Cargo workspace keeping --offline / --locked from test.command.
        let cargo = adlc_conformance::fixture::Scratch::temp("propose-cargo");
        fs::create_dir_all(cargo.join(".adlc")).unwrap();
        fs::write(
            cargo.join(".adlc/config.json"),
            r#"{"test":{"command":"cargo test --workspace --offline --locked"}}"#,
        )
        .unwrap();
        fs::write(
            cargo.join("Cargo.toml"),
            "[workspace]\nmembers = [\"crates/*\"]\nexclude = [\"crates/skip\"]\n",
        )
        .unwrap();
        for (dir, name) in [("crates/api", "demo-api"), ("crates/skip", "demo-skip")] {
            fs::create_dir_all(cargo.join(dir)).unwrap();
            fs::write(
                cargo.join(dir).join("Cargo.toml"),
                format!("[package]\nname = \"{name}\"\nversion = \"0.1.0\"\n"),
            )
            .unwrap();
        }
        let proposal = propose_scopes(&cargo, None);
        assert_eq!(proposal.scopes.len(), 1);
        assert_eq!(
            proposal.scopes[0].command,
            "cargo test --offline --locked -p demo-api"
        );
        assert_eq!(proposal.scopes[0].paths, vec!["crates/api/**"]);
    }
}
