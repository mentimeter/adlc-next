//! Repository format checks that can rewrite run documents (contract §7.1, "Formatters and run
//! documents"). A formatter that rewrites an approved `spec.md`, even for whitespace only,
//! voids the approval. `doctor` and `init` run each repository check with `"kind": "format"`
//! on a sample run document and report a check whose output names it.
use std::path::Path;

/// The folder that must stay out of each formatter.
pub const IGNORE_LINE: &str = ".adlc/changes/";

/// The sample run document: a `spec.md` with extra spaces and blank lines that a formatter
/// rewrites.
const SAMPLE: &str = "#   Sample   spec\n\n\n\nThis   sample   run   document   has   extra   spaces.   \n\n\n\n*   one\n*   two\n\n\n";

/// A repository format check whose output names a run document.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Unignored {
    /// The check's `name` in `repositoryChecks`.
    pub name: String,
    pub command: String,
}

impl Unignored {
    /// The `doctor` and `init` line.
    pub fn line(&self) -> String {
        format!(
            "formatter: note: format check repository/{} (`{}`) checks run documents in {IGNORE_LINE}, so the formatter can rewrite an approved spec.md and void the approval. Fix: keep {IGNORE_LINE} out of the check: narrow its paths in .adlc/config.json, or add {IGNORE_LINE} to the formatter's own ignore list",
            self.name, self.command
        )
    }
}

/// The repository format checks in the working tree's `.adlc/config.json` whose output names
/// a sample run document. A check whose `paths` do not match the sample does not run. A check
/// that cannot run is not reported.
pub fn unignored(top: &Path) -> Vec<Unignored> {
    let Ok(checks) = adlc_packs::config::repository_checks(top, adlc_packs::config::At::Worktree)
    else {
        return Vec::new();
    };
    let checks: Vec<_> = checks
        .into_iter()
        .filter(adlc_packs::config::RepositoryCheck::is_format)
        .collect();
    if checks.is_empty() {
        return Vec::new();
    }
    let sample = format!(
        "{IGNORE_LINE}{}/spec.md",
        crate::format_probe::unique_name("run")
    );
    let Ok(_probe) = crate::format_probe::ProbeFile::create(top, &sample, SAMPLE.as_bytes())
    else {
        return Vec::new();
    };
    checks
        .into_iter()
        .filter(|check| {
            check
                .paths
                .as_ref()
                .is_none_or(|globs| adlc_paths::glob::any_match(globs, &sample))
        })
        .filter(|check| {
            crate::format_probe::run(top, &check.command, &sample)
                == crate::format_probe::Ran::NamedFile
        })
        .map(|check| Unignored {
            name: check.name,
            command: check.command,
        })
        .collect()
}

/// The `doctor` lines: one per format check that names run documents.
pub fn doctor_lines(top: &Path) -> Vec<String> {
    unignored(top).iter().map(Unignored::line).collect()
}
