//! Team rules for review, the planner and the builder (contract §11.2, "Team
//! rules"). The base-only reader lives in [`adlc_packs::team_rules`], so static
//! checks read the same rules.

use crate::{Result, snapshot};
pub use adlc_packs::team_rules::*;
use std::collections::BTreeSet;
use std::path::Path;

/// The local ref that names the remote default branch.
pub const DEFAULT_BRANCH_REF: &str = "refs/remotes/origin/HEAD";

/// A notice when the remote default branch has newer team rules than `base`.
/// The core reads only local refs and never fetches. It never switches to the
/// newer rules: the run keeps the rules of its base.
pub fn freshness(
    top: &Path,
    base: &str,
    rules_files: &BTreeSet<String>,
    rules: &TeamRules,
) -> Result<Vec<String>> {
    let git = |args: &[&str]| -> Result<Option<String>> {
        let output = snapshot::command(top)?.args(args).output().map_err(|e| {
            format!("Cannot run git for review: {e}. Fix the cause, then retry done.")
        })?;
        Ok(output
            .status
            .success()
            .then(|| String::from_utf8_lossy(&output.stdout).trim().to_string()))
    };
    let Some(target) = git(&["symbolic-ref", "-q", DEFAULT_BRANCH_REF])? else {
        return Ok(vec![]);
    };
    let name = target
        .strip_prefix("refs/remotes/")
        .unwrap_or(&target)
        .to_string();
    let Some(tip) = git(&[
        "rev-parse",
        "--verify",
        "-q",
        "--end-of-options",
        &format!("{target}^{{commit}}"),
    ])?
    else {
        return Ok(vec![]);
    };
    if tip == base || git(&["merge-base", "--is-ancestor", &tip, base])?.is_some() {
        return Ok(vec![]);
    }
    let changed = match read(top, &tip, rules_files) {
        Ok(theirs) => theirs.guides != rules.guides,
        Err(_) => {
            return Ok(vec![format!(
                "Cannot compare team rules with {name}. This run uses the rules of its base."
            )]);
        }
    };
    Ok(changed
        .then(|| format!("Rules changed on {name} since this run's base; rebase to use them."))
        .into_iter()
        .collect())
}

/// The file in a run's state folder that holds the team rules for the planner
/// and the builder.
pub const ROLE_FILE: &str = "team-rules.md";

/// The builder working method that every builder reads in the role file.
const BUILDER_METHOD: &str = "\n## Builder working method\n\n- Read the repository's testing guide and the helpers that a test calls before you write the first line.\n- Compile a small first part of a large test file before you write the rest.\n- Put a large set of new tests in more than one module of an existing test target. Do not add a new top-level test file: it is one more binary to build.\n- Change files with the edit tools, not with inline script code.\n";

/// Render team rules as one Markdown file for the planner and the builder.
pub fn render(base: &str, rules: &TeamRules) -> String {
    let mut out = format!(
        "# Team rules\n\nThese rules come from the run's base commit {base}. Edits to {RULE_FILE} or its imports in the working tree or on the branch do not apply to this run.\n"
    );
    out.push_str(BUILDER_METHOD);
    if rules.guides.is_empty() {
        out.push_str(&format!("\nThe run base has no {RULE_FILE}.\n"));
    }
    for (path, text) in &rules.guides {
        out.push_str(&format!("\n## {path}\n\n{}\n", text.trim_end()));
    }
    if !rules.notices.is_empty() {
        out.push_str("\n## Notices\n\n");
        for notice in &rules.notices {
            out.push_str(&format!("- {notice}\n"));
        }
    }
    out
}

/// Write every team rule of the run base to [`ROLE_FILE`] in `run_dir`, for the
/// planner and the builder. They work before the changed paths are known, so
/// they get every `REVIEW.md` in the base. Returns the file's path.
pub fn write_for_roles(top: &Path, run_dir: &Path) -> Result<std::path::PathBuf> {
    let base = adlc_packs::changes::base(run_dir).map_err(|e| e.to_string())?;
    let rules = read(top, &base, &every(top, &base)?)?;
    let path = run_dir.join(ROLE_FILE);
    std::fs::write(&path, render(&base, &rules)).map_err(|e| {
        format!(
            "Cannot write the team rules to {}: {e}. Check the run folder and retry.",
            path.display()
        )
    })?;
    Ok(path)
}
