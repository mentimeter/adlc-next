//! Run-local data excluded from a change diff (contract 9.2).
use crate::{Error, git};
pub use adlc_base::run_data::*;
use std::{collections::BTreeMap, path::Path};

type Entries = BTreeMap<Vec<u8>, Vec<u8>>;

fn adlc_link(target: &[u8]) -> bool {
    target.split(|b| *b == b'/' || *b == b'\\').any(|part| {
        let end = part
            .iter()
            .rposition(|b| *b != b'.' && *b != b' ')
            .map_or(0, |i| i + 1);
        part[..end].eq_ignore_ascii_case(b".adlc")
    })
}

/// Whether a committed tree permits run-data exemptions.
///
/// The object id must already be resolved. A gitlink or an `.adlc`-related
/// symlink anywhere in the tree disables the exemption.
pub fn allows_run_data_exemption(repo: &Path, tree: &str) -> Result<bool, Error> {
    if !crate::object_id(tree) {
        return Err(Error::new(
            "A checked snapshot is not a Git object id.",
            "Restore the run's saved review and build records, then call done.",
        ));
    }
    Ok(!disables_run_data_exemption(repo, tree)?)
}

fn disables_run_data_exemption(repo: &Path, head: &str) -> Result<bool, Error> {
    let list = ["ls-tree", "-r", "-z", "--full-tree", head];
    let tree = crate::memo::reuse_object_output(repo, &list, || git::run(repo, &list, &[]))?;
    for entry in tree.split(|b| *b == 0).filter(|entry| !entry.is_empty()) {
        let tab = entry.iter().position(|b| *b == b'\t').ok_or_else(invalid)?;
        let header = std::str::from_utf8(&entry[..tab]).map_err(|_| invalid())?;
        let fields: Vec<_> = header.split(' ').collect();
        if fields.len() != 3 {
            return Err(invalid());
        }
        if fields[0] == "160000"
            || fields[0] == "120000"
                && (adlc_link(&entry[tab + 1..]) || {
                    let read = ["cat-file", "blob", fields[2]];
                    adlc_link(&crate::memo::reuse_object_output(repo, &read, || {
                        git::run(repo, &read, &[])
                    })?)
                })
        {
            return Ok(true);
        }
    }
    Ok(false)
}

fn invalid() -> Error {
    Error::new(
        "The change diff did not preserve exactly the non-exempt paths.",
        "Check git's raw diff and run data paths, then retry certification.",
    )
}

fn raw(repo: &Path, base: &str, head: &str, exclusions: &[String]) -> Result<Entries, Error> {
    if exclusions.is_empty() {
        let mut read = crate::memo::TREE_DIFF.to_vec();
        read.extend([base, head, "--"]);
        let bytes = crate::memo::reuse_object_output(repo, &read, || {
            raw_with(repo, base, head, exclusions)
        })?;
        return parse_entries(&bytes);
    }
    let bytes = raw_with(repo, base, head, exclusions)?;
    parse_entries(&bytes)
}

fn parse_entries(bytes: &[u8]) -> Result<Entries, Error> {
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

fn raw_with(repo: &Path, base: &str, head: &str, exclusions: &[String]) -> Result<Vec<u8>, Error> {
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
    git::run(repo, &args, &[])
}

/// The entries of `git diff --raw -z --patch` at the start of `bytes`, and the bytes after
/// them: the empty field before the patch, and the patch.
fn raw_entries(bytes: &[u8]) -> Result<(Entries, &[u8]), Error> {
    let mut entries = BTreeMap::new();
    let mut rest = bytes;
    while let Some(first) = rest.first() {
        if *first != b':' {
            break;
        }
        let mut fields = rest.splitn(3, |b| *b == 0);
        let header = fields.next().ok_or_else(invalid)?;
        let path = fields
            .next()
            .filter(|p| !p.is_empty())
            .ok_or_else(invalid)?;
        if header.split(|b| *b == b' ').count() != 5
            || entries.insert(path.to_vec(), header.to_vec()).is_some()
        {
            return Err(invalid());
        }
        rest = fields.next().ok_or_else(invalid)?;
    }
    Ok((entries, rest))
}

/// The single verified folder of `run` in `commit`: the one folder that `in_tree` finds, or
/// the legacy run id folder when the tree has none (for commits that remove a legacy folder or
/// predate its `ticket.json`, provided no foreign `ticket.json` sits there). Two or more folders
/// in `commit` exempt nothing.
fn resolve_folder(repo: &Path, commit: &str, run: &str) -> Result<Option<String>, Error> {
    if !safe_ticket(run) {
        return Ok(None);
    }
    match crate::run_folder::in_tree(repo, commit, run)?.as_slice() {
        [only] => Ok(Some(only.clone())),
        [] => Ok(crate::run_folder::ticket_id(repo, commit, run)
            .is_none_or(|id| id == run)
            .then(|| run.to_string())),
        _ => Ok(None),
    }
}

fn plan(entries: &Entries, folder: Option<&str>) -> Result<(Entries, Vec<String>), Error> {
    let Some(folder) = folder else {
        return Ok((entries.clone(), Vec::new()));
    };
    let paths: Vec<_> = entries.keys().cloned().collect();
    let mut kept = entries.clone();
    let mut exclusions = Vec::new();
    for (path, header) in entries {
        let mut fields = header[1..].split(|b| *b == b' ');
        let old = fields.next().ok_or_else(invalid)?;
        let new = fields.next().ok_or_else(invalid)?;
        if exempt(folder, path, old, new, &paths) {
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

/// Compare two snapshots directly, ignoring only the run data omitted from a certificate.
pub fn trees_differ(repo: &Path, run: &str, before: &str, after: &str) -> Result<bool, Error> {
    if ![before, after].iter().all(|id| crate::object_id(id)) {
        return Err(Error::new(
            "A checked snapshot is not a Git object id.",
            "Restore the run's saved review and build records, then call done.",
        ));
    }
    if before == after {
        return Ok(false);
    }
    let entries = raw(repo, before, after, &[])?;
    if entries.is_empty() {
        return Ok(false);
    }
    let folder = resolve_folder(repo, after, run)?;
    let (kept, _) = plan(&entries, folder.as_deref())?;
    Ok(!kept.is_empty() || disables_run_data_exemption(repo, after)?)
}

/// Builds the merge-base diff that the patch id hashes.
pub fn change_diff(repo: &Path, head: &str, change: Change<'_>) -> Result<Vec<u8>, Error> {
    let head = git::commit_id(repo, head)?;
    let base = git::commit_id(repo, change.base)?;
    commit_diff(
        repo,
        &head,
        Change {
            base: &base,
            ..change
        },
    )
}

/// [`change_diff`] for a head and base that git already resolved to commit ids.
/// Inside a read scope, the diff of the same commits and run is built once.
pub(crate) fn commit_diff(repo: &Path, head: &str, change: Change<'_>) -> Result<Vec<u8>, Error> {
    let key = crate::memo::diff_key(repo, head, change);
    if let Some(diff) = key.as_ref().and_then(crate::memo::diff) {
        return Ok(diff);
    }
    let diff = build_diff(repo, head, change)?;
    if let Some(key) = key {
        crate::memo::insert_diff(key, diff.clone());
    }
    Ok(diff)
}

fn build_diff(repo: &Path, head: &str, change: Change<'_>) -> Result<Vec<u8>, Error> {
    let base = crate::memo::reuse_merge_base(repo, change.base, head, || {
        git::text(repo, &["merge-base", change.base, head], &[])
    })?;
    let entries = raw(repo, &base, head, &[])?;
    let (kept, exclusions) = if disables_run_data_exemption(repo, head)? {
        (entries.clone(), Vec::new())
    } else {
        let folder = resolve_folder(repo, head, change.run)?;
        plan(&entries, folder.as_deref())?
    };
    // With no exclusions, the check would repeat the same raw diff of the same
    // commits. The kept entries are then exactly that diff.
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
        head,
        "--",
    ];
    args.extend(exclusions.iter().map(String::as_str));
    if exclusions.is_empty() {
        return git::run(repo, &args, &[]);
    }
    // One git process prints the raw entries that the exclusions keep, an empty field, and
    // then the patch. The check sees what git removes, in the same output as the patch.
    let mut both = args.clone();
    let paths = both
        .iter()
        .position(|arg| *arg == "--")
        .expect("pathspec start");
    both.splice(paths..paths, ["--raw", "-z", "--no-abbrev", "--patch"]);
    let bytes = git::run(repo, &both, &[])?;
    let (after, rest) = raw_entries(&bytes)?;
    confirm(&after, &kept)?;
    match rest.split_first() {
        None if after.is_empty() => Ok(Vec::new()),
        Some((0, patch)) if !after.is_empty() => Ok(patch.to_vec()),
        // Another shape: read the check and the patch apart.
        _ => {
            confirm(&raw(repo, &base, head, &exclusions)?, &kept)?;
            git::run(repo, &args, &[])
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn snapshots_must_be_lowercase_object_ids() {
        let repo = Path::new(".");
        let lower = "0123456789abcdef".repeat(4);
        for bad in [lower[..40].to_ascii_uppercase(), lower[..39].to_string()] {
            assert!(allows_run_data_exemption(repo, &bad).is_err(), "{bad}");
            assert!(
                trees_differ(repo, "run", &lower[..40], &bad).is_err(),
                "{bad}"
            );
            assert!(
                trees_differ(repo, "run", &bad, &lower[..40]).is_err(),
                "{bad}"
            );
        }
    }

    #[test]
    fn listed_names_are_byte_exact() {
        for name in [
            "ticket.json",
            "spec.md",
            "practices.json",
            "questions.json",
            "run-record.json",
            "mutation.json",
            "review-verdicts.json",
            "second-opinion-verdicts.json",
            "review-fixes.json",
            "second-opinion-fixes.json",
            "premortem.json",
            "premortem-cover.json",
            "test-removals.json",
            "review-r5-second-opinion.json",
            "review-r6-security.json",
            "review-r255-tests.json",
            "review-r1-dismissal.json",
            "review-r1-review-fix1.json",
            "review-r1-second-opinion-fix1.json",
            "review-r255-review-fix3.json",
            "review-r1-sample.layers.json",
            "review-r255-sample.layers.json",
            "review-eval-1.json",
            "review-eval-65535.json",
        ] {
            assert!(listed(name), "{name}");
            assert!(!listed(&name.to_uppercase()), "{name}");
            assert!(!listed(&format!("{name}.")), "{name}");
            assert!(!listed(&format!("sub/{name}")), "{name}");
        }
        for name in [
            "package.json",
            "AGENTS.override.md",
            "Spec.md",
            "review-r0-security.json",
            "review-r256-security.json",
            "review-r06-security.json",
            "review-r+6-security.json",
            "review-r 6-security.json",
            "review-r1-review-fix0.json",
            "review-r1-review-fix01.json",
            "review-r1-review-fix.json",
            "review-r1-review-fix1x.json",
            "review-r1-fix1.json",
            "review-r1-unknown.json",
            "review-r1-a.json",
            "review-r1-a.b.c.json",
            "review-r1-a..b.json",
            "review-r1-.b.json",
            "review-r1-a..json",
            "review-r1-Sample.layers.json",
            "review-r1-1a.b.json",
            "review-r1-aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa.b.json",
            "review-r0-a.b.json",
            "review-r01-a.b.json",
            "review-r256-a.b.json",
            "review-eval-0.json",
            "review-eval-01.json",
            "review-eval-65536.json",
            "review-eval-x.json",
        ] {
            assert!(!listed(name), "{name}");
        }
    }

    #[test]
    fn symlink_targets_use_portable_adlc_components() {
        for target in [
            b".adlc".as_slice(),
            b"../.adlc".as_slice(),
            b"..\\.ADLC",
            b".adlc.",
            b"x/.AdLc. ./changes",
            b"x\\.adlc \\changes",
        ] {
            assert!(adlc_link(target), "{target:?}");
        }
        for target in [
            b"x/.adlcx".as_slice(),
            b"x.adlc",
            b"x/adlc",
            b"x/.adlc\t",
            b"",
            b"../...",
        ] {
            assert!(!adlc_link(target), "{target:?}");
        }
    }

    #[test]
    fn root_adlc_symlink_disables_exclusions() {
        let repo = crate::git::fixtures::Repo::new();
        let target = git::blob(&repo.0, b"somewhere").unwrap();
        let tree = git::tree(&repo.0, format!("120000 blob {target}\t.adlc\0").as_bytes()).unwrap();
        assert!(disables_run_data_exemption(&repo.0, &tree).unwrap());
    }

    #[test]
    fn symlinks_with_an_adlc_path_disable_exclusions() {
        let repo = crate::git::fixtures::Repo::new();
        let target = git::blob(&repo.0, b"changes").unwrap();
        let directory =
            git::tree(&repo.0, format!("120000 blob {target}\tc\0").as_bytes()).unwrap();
        for (name, expected) in [
            (".adlc", true),
            (".ADLC", true),
            (".AdLc. ", true),
            (".adlcx", false),
        ] {
            let tree = git::tree(
                &repo.0,
                format!("040000 tree {directory}\t{name}\0").as_bytes(),
            )
            .unwrap();
            assert_eq!(
                disables_run_data_exemption(&repo.0, &tree).unwrap(),
                expected,
                "{name}"
            );
        }
    }

    #[test]
    fn confirm_requires_exactly_the_planned_paths() {
        let code = b"code.rs".to_vec();
        let data = b".adlc/changes/T-1/ticket.json".to_vec();
        let header = b":000000 100644 old new A".to_vec();
        let entries = Entries::from([
            (code.clone(), header.clone()),
            (data.clone(), header.clone()),
        ]);
        let (kept, exclusions) = plan(&entries, Some("T-1")).unwrap();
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
            "AGENT.md",
            "agent.md",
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
    fn run_data_is_exempt_only_in_the_runs_own_folder() {
        let run = "T-01M9TQMVKFTVR9BX7M4EP9QW4B";
        let other_same_code = "T-01M9TQMVKFTVR9BX7M4FP9QW4B";
        // Exact folder matching in exempt().
        let rows = [
            ("own folder", "ABC-12-p9qw4b", "ABC-12-p9qw4b", true),
            ("legacy folder", run, run, true),
            (
                "same code, other folder",
                "ABC-12-p9qw4b",
                "XYZ-1-p9qw4b",
                false,
            ),
            ("same code, legacy", "ABC-12-p9qw4b", run, false),
            ("another code", "ABC-12-p9qw4b", "ABC-12-p9qw4c", false),
            ("issue id with no code", "ABC-12-p9qw4b", "ABC-12", false),
        ];
        for (label, own, folder, expected) in rows {
            let path = format!(".adlc/changes/{folder}/spec.md");
            assert_eq!(
                exempt(own, path.as_bytes(), b"000000", b"100644", &[]),
                expected,
                "{label}"
            );
        }

        // End-to-end diff exemption verifies ticket.json ownership in the committed tree.
        let repo = crate::git::fixtures::Repo::new();
        let base = crate::git::text(&repo.0, &["rev-parse", "HEAD"], &[]).unwrap();
        let commit_files = |files: &[(&str, &str)]| {
            for (path, text) in files {
                let full = repo.0.join(path);
                std::fs::create_dir_all(full.parent().unwrap()).unwrap();
                std::fs::write(&full, text).unwrap();
            }
            let paths: Vec<&str> = files.iter().map(|(p, _)| *p).collect();
            let mut add = vec!["add", "--"];
            add.extend(paths);
            // The fixture git ignores the global git config, which may ignore these files.
            let git = |args: &[&str]| crate::git::fixtures::git(&repo.0, args);
            git(&add);
            git(&["commit", "-q", "--no-gpg-sign", "-m", "Synthetic"]);
            git(&["rev-parse", "HEAD"])
        };
        let code_head = commit_files(&[("code.rs", "pub fn answer() -> u32 { 42 }\n")]);
        let change = Change { base: &base, run };
        let baseline = change_diff(&repo.0, &code_head, change).unwrap();

        // A readable folder whose ticket.json holds `run` is exempt.
        let own_head = commit_files(&[
            (
                ".adlc/changes/ABC-12-p9qw4b/ticket.json",
                &format!(r#"{{"id":"{run}"}}"#),
            ),
            (".adlc/changes/ABC-12-p9qw4b/spec.md", "Synthetic spec\n"),
        ]);
        assert_eq!(change_diff(&repo.0, &own_head, change).unwrap(), baseline);

        // The finish folds run files into the record and deletes them: the patch id stays.
        let folded = ".adlc/changes/ABC-12-p9qw4b/premortem.json";
        let with_files = commit_files(&[(folded, r#"{"items":[{"text":"Synthetic"}]}"#)]);
        assert_eq!(change_diff(&repo.0, &with_files, change).unwrap(), baseline);
        crate::git::fixtures::git(&repo.0, &["rm", "-q", "--", folded]);
        let finished = commit_files(&[(
            ".adlc/changes/ABC-12-p9qw4b/run-record.json",
            r#"{"runFiles":{"premortem.json":{"items":[{"text":"Synthetic"}]}}}"#,
        )]);
        assert_eq!(change_diff(&repo.0, &finished, change).unwrap(), baseline);

        // Another folder with the same 6-char code and another run's id is NOT exempt.
        let same_code_head = commit_files(&[
            (
                ".adlc/changes/XYZ-1-p9qw4b/ticket.json",
                &format!(r#"{{"id":"{other_same_code}"}}"#),
            ),
            (".adlc/changes/XYZ-1-p9qw4b/spec.md", "Other run\n"),
        ]);
        let diff_with_other = change_diff(&repo.0, &same_code_head, change).unwrap();
        assert_ne!(diff_with_other, baseline);
        assert!(
            String::from_utf8_lossy(&diff_with_other)
                .contains(".adlc/changes/XYZ-1-p9qw4b/spec.md")
        );
    }

    #[test]
    fn the_finish_folds_each_listed_file_but_the_kept_three_and_never_an_empty_one() {
        for (name, folds) in [
            ("ticket.json", false),
            ("spec.md", false),
            ("run-record.json", false),
            ("questions.json", true),
            ("premortem.json", true),
            ("premortem-cover.json", true),
            ("test-removals.json", true),
            ("mutation.json", true),
            ("review-verdicts.json", true),
            ("second-opinion-verdicts.json", true),
            ("review-fixes.json", true),
            ("second-opinion-fixes.json", true),
            ("review-eval-3.json", true),
            ("review-r2-dismissal.json", true),
            ("review-r2-review-fix1.json", true),
            ("review-r1-second-opinion-fix1.json", true),
            ("review-r1-security.json", true),
            ("notes.json", false),
        ] {
            assert_eq!(super::folds(name), folds, "{name}");
        }
        for (text, kept) in [
            (r#"{"items":[]}"#, None),
            (
                r#"{"schema":"adlc.mutation-notes/1","explanations":[]}"#,
                None,
            ),
            ("[]", None),
            ("{}", None),
            ("null", None),
            ("  \n", None),
            ("", None),
            (r#"[{"id":"D2"}]"#, Some(serde_json::json!([{"id":"D2"}]))),
            (
                r#"{"items":[{"text":"x"}]}"#,
                Some(serde_json::json!({"items":[{"text":"x"}]})),
            ),
            ("not json", Some(serde_json::json!("not json"))),
        ] {
            assert_eq!(folded_value(text.as_bytes()), kept, "{text}");
        }
    }

    #[test]
    fn a_run_file_is_read_from_the_record_after_the_finish_deletes_it() {
        let repo = crate::git::fixtures::Repo::empty();
        let dir = repo.0.clone();
        // Neither the file nor a record: nothing.
        assert_eq!(read_run_file(&dir, "questions.json"), None);
        std::fs::write(
            dir.join(RUN_RECORD),
            r#"{"runFiles":{"questions.json":[{"id":"D2"}],"notes.txt":"plain"}}"#,
        )
        .unwrap();
        // The folded copy, as JSON text or as the kept string.
        assert_eq!(
            read_run_file(&dir, "questions.json").unwrap(),
            br#"[{"id":"D2"}]"#
        );
        assert_eq!(folded(&dir, "notes.txt").unwrap(), b"plain");
        assert_eq!(read_run_file(&dir, "premortem.json"), None);
        // The file, when present, comes first.
        std::fs::write(dir.join("questions.json"), "[]").unwrap();
        assert_eq!(read_run_file(&dir, "questions.json").unwrap(), b"[]");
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
            "review-r0-security.json",
            "review-r256-security.json",
            "review-r06-security.json",
            "review-r+6-security.json",
            "review-r 6-security.json",
            "review-r1-review-fix0.json",
            "review-r1-review-fix01.json",
            "review-r1-review-fix.json",
            "review-r1-review-fix1x.json",
            "review-r1-fix1.json",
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
