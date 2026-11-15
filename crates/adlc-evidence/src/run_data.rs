//! Run-local data excluded from a change diff (contract 9.2).
use crate::{Error, git};
use std::{collections::BTreeMap, path::Path};

type Entries = BTreeMap<Vec<u8>, Vec<u8>>;

/// The trusted base and verified ticket of a change.
#[derive(Clone, Copy)]
pub struct Change<'a> {
    pub base: &'a str,
    pub run: &'a str,
}

/// Whether a raw changed entry is data belonging only to this run.
pub fn exempt(run: &str, path: &[u8], old: &[u8], new: &[u8], paths: &[Vec<u8>]) -> bool {
    if !safe_ticket(run)
        || ![old, new]
            .iter()
            .all(|m| *m == b"000000" || *m == b"100644")
    {
        return false;
    }
    let prefix = format!(".adlc/changes/{run}/");
    let Some(file) = path.strip_prefix(prefix.as_bytes()) else {
        return false;
    };
    let Ok(file) = std::str::from_utf8(file) else {
        return false;
    };
    data_name(file)
        && !paths.iter().any(|other| {
            other
                .strip_prefix(path)
                .is_some_and(|rest| rest.starts_with(b"/"))
        })
}

/// The file-name rule shared with signals, without a run or mode exemption.
pub fn data_name(file: &str) -> bool {
    let folded: String = file
        .chars()
        .flat_map(char::to_uppercase)
        .flat_map(char::to_lowercase)
        .collect();
    !file.contains('/')
        && (file.ends_with(".json") || file.ends_with(".md"))
        && !["agents.md", "claude.md", "gemini.md"].contains(&folded.as_str())
}

fn safe_ticket(run: &str) -> bool {
    !run.is_empty() && run.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-')
}

fn invalid() -> Error {
    Error::new(
        "The change diff did not preserve exactly the non-exempt paths.",
        "Check git's raw diff and run data paths, then retry certification.",
    )
}

fn raw(repo: &Path, base: &str, head: &str, exclusions: &[String]) -> Result<Entries, Error> {
    // The safe reader defaults to literal pathspecs. Enable explicit magic only
    // for this builder's own top/exclude/literal pathspecs, never caller input.
    let mut args = vec![
        "-c",
        "core.quotePath=true",
        "--no-literal-pathspecs",
        "diff",
        "--raw",
        "-z",
        "--no-abbrev",
        "--no-renames",
        "--no-ext-diff",
        "--no-textconv",
        "--ignore-submodules=none",
        base,
        head,
        "--",
    ];
    args.extend(exclusions.iter().map(String::as_str));
    let bytes = git::run(repo, &args, &[])?;
    let mut fields = bytes.split(|b| *b == 0);
    let mut entries = BTreeMap::new();
    while let Some(header) = fields.next() {
        if header.is_empty() {
            continue;
        }
        let path = fields
            .next()
            .filter(|p| !p.is_empty())
            .ok_or_else(invalid)?;
        if !header.starts_with(b":")
            || header.split(|b| *b == b' ').count() != 5
            || entries.insert(path.to_vec(), header.to_vec()).is_some()
        {
            return Err(invalid());
        }
    }
    Ok(entries)
}

fn plan(entries: &Entries, run: &str) -> Result<(Entries, Vec<String>), Error> {
    let paths: Vec<_> = entries.keys().cloned().collect();
    let mut kept = entries.clone();
    let mut exclusions = Vec::new();
    for (path, header) in entries {
        let mut fields = header[1..].split(|b| *b == b' ');
        let old = fields.next().ok_or_else(invalid)?;
        let new = fields.next().ok_or_else(invalid)?;
        if exempt(run, path, old, new, &paths) {
            let path_text = std::str::from_utf8(path).map_err(|_| invalid())?;
            exclusions.push(format!(":(top,exclude,literal){path_text}"));
            kept.remove(path);
        }
    }
    Ok((kept, exclusions))
}

fn confirm(after: &Entries, kept: &Entries) -> Result<(), Error> {
    // Literal pathspecs can still match directories. Check what git actually
    // removes, rather than trusting pathspec behavior to preserve code paths.
    if after != kept {
        return Err(invalid());
    }
    Ok(())
}

/// Builds the merge-base diff used by both patch-id modes.
pub fn change_diff(repo: &Path, head: &str, change: Change<'_>) -> Result<Vec<u8>, Error> {
    let resolve = |reference: &str| {
        git::text(
            repo,
            &[
                "rev-parse",
                "--verify",
                "--end-of-options",
                &format!("{reference}^{{commit}}"),
            ],
            &[],
        )
    };
    let head = resolve(head)?;
    let base = resolve(change.base)?;
    let base = git::text(repo, &["merge-base", &base, &head], &[])?;
    let entries = raw(repo, &base, &head, &[])?;
    let (kept, exclusions) = plan(&entries, change.run)?;
    confirm(&raw(repo, &base, &head, &exclusions)?, &kept)?;
    let mut args = vec![
        "-c",
        "core.quotePath=true",
        "--no-literal-pathspecs",
        "diff",
        "--no-color",
        "--no-ext-diff",
        "--no-textconv",
        "--no-renames",
        "--binary",
        "--text",
        "--submodule=short",
        "--ignore-submodules=none",
        "--full-index",
        "--diff-algorithm=myers",
        "--unified=3",
        "--src-prefix=a/",
        "--dst-prefix=b/",
        "--inter-hunk-context=0",
        "--indent-heuristic",
        &base,
        &head,
        "--",
    ];
    args.extend(exclusions.iter().map(String::as_str));
    git::run(repo, &args, &[])
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn confirm_requires_exactly_the_planned_paths() {
        let code = b"code.rs".to_vec();
        let data = b".adlc/changes/T-1/ticket.json".to_vec();
        let header = b":000000 100644 old new A".to_vec();
        let entries = Entries::from([
            (code.clone(), header.clone()),
            (data.clone(), header.clone()),
        ]);
        let (kept, exclusions) = plan(&entries, "T-1").unwrap();
        assert_eq!(kept, Entries::from([(code.clone(), header.clone())]));
        assert_eq!(
            exclusions,
            [format!(
                ":(top,exclude,literal){}",
                String::from_utf8(data).unwrap()
            )]
        );
        assert!(confirm(&kept, &kept).is_ok());
        assert!(
            confirm(&Entries::new(), &kept).is_err(),
            "dropped a kept path"
        );
        assert!(confirm(&entries, &kept).is_err(), "kept an excluded path");
    }

    #[test]
    fn ticket_ids_are_safe_ascii_components_only() {
        for run in ["", ".", "..", "T/1", "T_1", "T 1", "T:1", "T\n1", "T-é"] {
            assert!(!safe_ticket(run), "{run:?}");
        }
        for run in ["T-1", "abc123", "A-Z-0"] {
            assert!(safe_ticket(run), "{run:?}");
        }
    }

    #[test]
    fn instruction_name_case_folding_keeps_the_signals_rule() {
        for name in [
            "agents.md",
            "AGENTS.md",
            "agent\u{017f}.md",
            "CLAUDE.md",
            "GeMiNi.md",
        ] {
            assert!(!data_name(name), "{name}");
        }
        for name in ["verdicts.json", "spec.md", "agent.json"] {
            assert!(data_name(name), "{name}");
        }
    }

    #[test]
    fn descendant_check_uses_whole_components() {
        let path = b".adlc/changes/T-1/ticket.json";
        assert!(exempt(
            "T-1",
            path,
            b"100644",
            b"000000",
            &[b".adlc/changes/T-1/ticket.json-other/code.rs".to_vec()]
        ));
        assert!(!exempt(
            "T-1",
            path,
            b"100644",
            b"000000",
            &[b".adlc/changes/T-1/ticket.json/code.rs".to_vec()]
        ));
    }

    #[test]
    fn only_exact_core_names_are_exempt() {
        for name in [
            "package.json",
            "project.json",
            "AGENTS.override.md",
            "CLAUDE.local.md",
            "Spec.md",
            "Ticket.json",
            "review-r6-security.json",
            "review-r1-unknown.json",
        ] {
            assert!(
                !exempt(
                    "T-1",
                    format!(".adlc/changes/T-1/{name}").as_bytes(),
                    b"000000",
                    b"100644",
                    &[]
                ),
                "{name}"
            );
        }
    }
}
