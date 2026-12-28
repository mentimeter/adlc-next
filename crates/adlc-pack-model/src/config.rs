//! Repository config types shared by the pack checks and other crates.
use serde_json::Value;
use std::path::Path;

/// Where a reader takes `.adlc/config.json` from.
#[derive(Debug, Clone, Copy)]
pub enum At<'a> {
    /// The file in the working tree, as `doctor` and the planning steps read it.
    Worktree,
    /// The run's config (contract §6, "The run's config"): the file at the run's config
    /// commit, whose run folder this is. When that file has
    /// no test command, the file committed at HEAD counts instead, so a test command that an
    /// older run repaired at `test-first` counts.
    Run(&'a Path),
}

/// The pack id in the key `repository/<name>` of a repository check.
pub const REPOSITORY_CHECK_PACK: &str = "repository";

/// A check of the repository's own, from `.adlc/config.json` `repositoryChecks` (contract
/// §11.1, "Repository checks").
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RepositoryCheck {
    pub name: String,
    pub command: String,
    /// The path globs of which a changed path must match one. `None` runs the check for
    /// every change.
    pub paths: Option<Vec<String>>,
    /// `"kind"`: a format or lint check also runs at `test-first` on the changed test files
    /// that it matches, and refuses a test file that its output names. `None` runs the check
    /// only at `static-checks`.
    pub kind: Option<RepositoryCheckKind>,
    /// Check keys that this check also covers, such as `rust/check` on a clippy check.
    pub covers: Vec<String>,
}

/// The `kind` of a repository check (contract §11.1, "Repository checks").
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RepositoryCheckKind {
    /// `"format"`: it runs with the format checks at `test-first`.
    Format,
    /// `"lint"`: it runs after the pack checks at `test-first`.
    Lint,
}

impl RepositoryCheckKind {
    /// The text of the kind in `.adlc/config.json`.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Format => "format",
            Self::Lint => "lint",
        }
    }

    /// The kind that `text` names, or `None` for an unknown kind.
    pub fn parse(text: &str) -> Option<Self> {
        match text {
            "format" => Some(Self::Format),
            "lint" => Some(Self::Lint),
            _ => None,
        }
    }
}

impl RepositoryCheck {
    /// Whether the check has `"kind": "format"`.
    pub fn is_format(&self) -> bool {
        self.kind == Some(RepositoryCheckKind::Format)
    }

    /// Whether the check has `"kind": "lint"`.
    pub fn is_lint(&self) -> bool {
        self.kind == Some(RepositoryCheckKind::Lint)
    }

    /// `repository/<name>`.
    pub fn key(&self) -> String {
        format!("{REPOSITORY_CHECK_PACK}/{}", self.name)
    }

    /// The changed paths that make the check run: all of them without `paths`, or the
    /// ones that match. Run data never counts. Empty means the check does not run.
    pub fn matching<'a>(&self, changed: &'a [String]) -> Vec<&'a String> {
        changed
            .iter()
            .filter(|path| !adlc_signals::ignored(path))
            .filter(|path| {
                self.paths
                    .as_ref()
                    .is_none_or(|globs| adlc_paths::glob::any_match(globs, path))
            })
            .collect()
    }
}

/// One selected `test.scopes` entry.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SelectedScope {
    pub command: String,
    pub paths: Vec<String>,
    /// Whether this scope was derived by ADLC rather than configured in `test.scopes`.
    pub derived: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SelectedTest {
    /// `test.command`, or the command of the first selected entry.
    pub command: String,
    /// The paths of the first selected entry. `None` when `test.command` runs.
    pub paths: Option<Vec<String>>,
    /// Further selected entries, in config order. Empty unless several entries cover the change.
    pub more: Vec<SelectedScope>,
    /// The changed files that no entry covers, when that made the step run `test.command`
    /// (rule 8 of "Scoped test commands"). Empty otherwise.
    pub uncovered: Vec<String>,
    /// When rule 8 runs `test.command`, the configured and derived entries that cover the
    /// other changed files, in run order. Mutation uses them when every uncovered file is
    /// inert or when `broadTests` is `"ci"`. Build with `broadTests: "ci"` uses them only when
    /// every uncovered file is inert. Empty otherwise.
    pub partial: Vec<SelectedScope>,
    /// Whether the first selected entry was derived by ADLC rather than configured.
    pub derived: bool,
    /// Whether `build` runs no test command, because every changed file is inert (a document
    /// or an image) and no entry covers any of them. `command` then still holds
    /// `test.command`, but nothing runs it.
    pub skipped: bool,
    /// The changed files that `test.ciOnlyPaths` matched, so that they selected no test
    /// command. CI tests them. Empty without that setting.
    pub ci_only: Vec<String>,
    /// Whether `.adlc/config.json` left the changed files because its change keeps how the
    /// tests run (rule 3 of "Scoped test commands"). A `test.command` repair does not count.
    pub config_keeps_tests: bool,
}

impl SelectedTest {
    /// The commands to run, in config order, without repeats. Each command comes with
    /// the paths of every selected entry that names it, or `None` for `test.command`.
    /// Empty when `skipped` is set.
    pub fn runs(&self) -> Vec<(&str, Option<Vec<&str>>)> {
        if self.skipped {
            return Vec::new();
        }
        let mut runs: Vec<(&str, Option<Vec<&str>>)> = vec![(
            self.command.as_str(),
            self.paths
                .as_ref()
                .map(|paths| paths.iter().map(String::as_str).collect()),
        )];
        for scope in &self.more {
            let paths = scope.paths.iter().map(String::as_str);
            match runs
                .iter_mut()
                .find(|(command, _)| *command == scope.command)
            {
                Some((_, Some(known))) => known.extend(paths),
                Some((_, None)) => {}
                None => runs.push((scope.command.as_str(), Some(paths.collect()))),
            }
        }
        runs
    }

    /// The commands to run, in config order, without repeats.
    pub fn commands(&self) -> Vec<&str> {
        self.runs()
            .into_iter()
            .map(|(command, _)| command)
            .collect()
    }

    /// The commands for a message: one command, or `a && b`.
    pub fn label(&self) -> String {
        self.commands().join(" && ")
    }

    /// Whether every changed file left the selection: a CI-only file, or a config change that
    /// keeps how the tests run. Only that made it fall back to `test.command`, and `build`
    /// then runs no test command.
    pub fn selects_nothing(&self) -> bool {
        self.paths.is_none()
            && self.uncovered.is_empty()
            && self.partial.is_empty()
            && (!self.ci_only.is_empty() || self.config_keeps_tests)
    }

    /// Statement evidence: `None` for `test.command`, `{"command","paths"}` for one entry,
    /// `{"scopes":[{"command","paths"},…]}` for several. Core-derived entries carry
    /// `"derived": true`. `ciOnly` lists the changed files that `test.ciOnlyPaths` left to
    /// CI, also when `test.command` runs or no test command runs.
    pub fn scope_evidence(&self) -> Option<Value> {
        let scopes = self.selected_scope_evidence();
        if self.ci_only.is_empty() {
            return scopes;
        }
        let mut evidence = scopes.unwrap_or_else(|| serde_json::json!({}));
        evidence["ciOnly"] = serde_json::json!(self.ci_only);
        Some(evidence)
    }

    fn selected_scope_evidence(&self) -> Option<Value> {
        let entry = |command: &str, paths: &[String], derived: bool| {
            if derived {
                serde_json::json!({"command":command,"paths":paths,"derived":true})
            } else {
                serde_json::json!({"command":command,"paths":paths})
            }
        };
        let paths = self.paths.as_ref()?;
        let first = entry(&self.command, paths, self.derived);
        if self.more.is_empty() {
            return Some(first);
        }
        let mut scopes = vec![first];
        scopes.extend(
            self.more
                .iter()
                .map(|scope| entry(&scope.command, &scope.paths, scope.derived)),
        );
        Some(serde_json::json!({"scopes":scopes}))
    }
}

pub struct ReviewTests {
    pub commands: Vec<String>,
    pub full: bool,
}

/// Whether a run's mutation step runs mutants (`on`) or only writes a preview (`off`).
/// The repository's `mutation.mode`, the personal `mutation.mode` and the owner's words give
/// it (contract §6, "Mutation: off").
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MutationMode {
    Off,
    On,
}

impl MutationMode {
    /// The mode that `text` names: `off` or `on`.
    pub fn parse(text: &str) -> Option<Self> {
        match text {
            "off" => Some(Self::Off),
            "on" => Some(Self::On),
            _ => None,
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Off => "off",
            Self::On => "on",
        }
    }
}

/// Whether a run writes a failing test first (`on`), or the builder writes the tests at
/// `build` (`off`). The repository's `testFirst.mode`, the personal `testFirst.mode` and the
/// owner's words give it (contract §6, "Test-first: off").
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TestFirstMode {
    Off,
    On,
}

impl TestFirstMode {
    /// The mode that `text` names: `off` or `on`.
    pub fn parse(text: &str) -> Option<Self> {
        match text {
            "off" => Some(Self::Off),
            "on" => Some(Self::On),
            _ => None,
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Off => "off",
            Self::On => "on",
        }
    }
}
