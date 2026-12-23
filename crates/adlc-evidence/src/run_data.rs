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

/// Whether a raw changed entry is data belonging only to the run folder `folder`.
///
/// `folder` is the run's verified folder name under `.adlc/changes/` (contract §2, "Run folders").
pub fn exempt(folder: &str, path: &[u8], old: &[u8], new: &[u8], paths: &[Vec<u8>]) -> bool {
    if !safe_ticket(folder)
        || ![old, new]
            .iter()
            .all(|m| *m == b"000000" || *m == b"100644")
    {
        return false;
    }
    let Some(rest) = path.strip_prefix(b".adlc/changes/".as_slice()) else {
        return false;
    };
    let Ok(rest) = std::str::from_utf8(rest) else {
        return false;
    };
    let Some((entry_folder, file)) = rest.split_once('/') else {
        return false;
    };
    if entry_folder != folder {
        return false;
    }
    listed(file)
        && !paths.iter().any(|other| {
            other
                .strip_prefix(path)
                .is_some_and(|rest| rest.starts_with(b"/"))
        })
}

/// The core-owned record of a run's decisions. Only the core writes it.
pub const RUN_RECORD: &str = "run-record.json";

/// The exact run-folder names omitted from a change's patch id.
pub fn listed(file: &str) -> bool {
    const NAMES: &[&str] = &[
        "ticket.json",
        "spec.md",
        "practices.json",
        "questions.json",
        RUN_RECORD,
        "mutation.json",
        "review-verdicts.json",
        "second-opinion-verdicts.json",
        "review-fixes.json",
        "second-opinion-fixes.json",
        "premortem.json",
        "premortem-cover.json",
    ];
    if NAMES.contains(&file) {
        return true;
    }
    // A review eval answer in a run. Its number is never used twice in a run.
    if let Some(digits) = file
        .strip_prefix("review-eval-")
        .and_then(|name| name.strip_suffix(".json"))
    {
        return digits
            .parse::<u16>()
            .is_ok_and(|n| n >= 1 && n.to_string() == digits);
    }
    let Some((digits, id)) = file
        .strip_prefix("review-r")
        .and_then(|name| name.strip_suffix(".json"))
        .and_then(|name| name.split_once('-'))
    else {
        return false;
    };
    // State::round in adlc-review is u8. Owner grants can reach its full range,
    // beyond the configured limit. Canonical decimal keeps this an exact finite set.
    digits
        .parse::<u8>()
        .is_ok_and(|round| round >= 1 && round.to_string() == digits)
        && (practice_reviewer(id)
            || [
                "accessibility",
                "contract",
                "correctness",
                "security",
                "spec-diff",
                "tests",
                "second-opinion",
                "dismissal",
            ]
            .contains(&id))
}

/// Whether `part` is a pack id or a practice id: 1 to 32 characters of `a-z`, `0-9` and `-`,
/// starting with a letter.
pub fn id_part_valid(part: &str) -> bool {
    (1..=32).contains(&part.len())
        && part.starts_with(|c: char| c.is_ascii_lowercase())
        && part
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
}

/// Whether `id` is the id of a practice reviewer: `<pack id>.<practice id>`. No built-in
/// reviewer id holds a `.`.
pub fn practice_reviewer(id: &str) -> bool {
    id.split_once('.')
        .is_some_and(|(pack, practice)| id_part_valid(pack) && id_part_valid(practice))
}

/// The run files that stay on the branch after a finish. The finish folds every other listed
/// file into the run record and deletes it (contract §7.2, "Folded run files").
pub const KEPT: &[&str] = &["ticket.json", "spec.md", "practices.json", RUN_RECORD];

/// The key of the run record that holds the folded run files, by file name.
pub const FOLDED_KEY: &str = "runFiles";

/// Whether the finish folds `file` into the run record and deletes it.
pub fn folds(file: &str) -> bool {
    listed(file) && !KEPT.contains(&file)
}

/// The value that a folded run file keeps in the record. JSON text keeps its value; other text
/// keeps a string. `None` for an empty file: no text, or a JSON value that holds nothing, such
/// as `{"items":[]}`. The record never keeps an empty file.
pub fn folded_value(bytes: &[u8]) -> Option<serde_json::Value> {
    let value = match serde_json::from_slice::<serde_json::Value>(bytes) {
        Ok(value) => value,
        Err(_) => {
            let text = String::from_utf8_lossy(bytes);
            return (!text.trim().is_empty()).then(|| serde_json::Value::String(text.into_owned()));
        }
    };
    (!empty(&value)).then_some(value)
}

fn empty(value: &serde_json::Value) -> bool {
    match value {
        serde_json::Value::Null => true,
        serde_json::Value::String(text) => text.trim().is_empty(),
        serde_json::Value::Array(items) => items.is_empty(),
        // An object holds nothing when each value is empty. A field such as `schema` alone does
        // not count as content.
        serde_json::Value::Object(map) => map
            .iter()
            .all(|(key, value)| key == "schema" || empty(value)),
        _ => false,
    }
}

/// Reads run file `name` of the run folder `folder_dir` in a checkout. When the file is absent,
/// it reads the copy that the finish folded into the folder's run record. `None` when
/// neither holds it.
pub fn read_run_file(folder_dir: &Path, name: &str) -> Option<Vec<u8>> {
    match std::fs::read(folder_dir.join(name)) {
        Ok(bytes) => Some(bytes),
        Err(_) => folded(folder_dir, name),
    }
}

/// The copy of run file `name` that the run record in `folder_dir` holds. `None` when the
/// record is absent, unreadable, or holds no such file.
pub fn folded(folder_dir: &Path, name: &str) -> Option<Vec<u8>> {
    let record: serde_json::Value =
        serde_json::from_slice(&std::fs::read(folder_dir.join(RUN_RECORD)).ok()?).ok()?;
    match record.get(FOLDED_KEY)?.get(name)? {
        serde_json::Value::String(text) => Some(text.clone().into_bytes()),
        value => serde_json::to_vec(value).ok(),
    }
}

/// The broader signals-only file-name rule, without a run or mode exemption.
pub fn data_name(file: &str) -> bool {
    let folded: String = file
        .chars()
        .flat_map(char::to_uppercase)
        .flat_map(char::to_lowercase)
        .collect();
    !file.contains('/')
        && (file.ends_with(".json") || file.ends_with(".md"))
        && !["agents.md", "agent.md", "claude.md", "gemini.md"].contains(&folded.as_str())
}

fn safe_ticket(run: &str) -> bool {
    !run.is_empty() && run.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-')
}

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
    let tree = git::run(repo, &["ls-tree", "-r", "-z", "--full-tree", head], &[])?;
    for entry in tree.split(|b| *b == 0).filter(|entry| !entry.is_empty()) {
        let tab = entry.iter().position(|b| *b == b'\t').ok_or_else(invalid)?;
        let header = std::str::from_utf8(&entry[..tab]).map_err(|_| invalid())?;
        let fields: Vec<_> = header.split(' ').collect();
        if fields.len() != 3 {
            return Err(invalid());
        }
        if fields[0] == "160000"
            || fields[0] == "120000"
                && (adlc_link(&entry[tab + 1..])
                    || adlc_link(&git::run(repo, &["cat-file", "blob", fields[2]], &[])?))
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
            "review-r5-second-opinion.json",
            "review-r6-security.json",
            "review-r255-tests.json",
            "review-r1-dismissal.json",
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
            ("mutation.json", true),
            ("review-verdicts.json", true),
            ("second-opinion-verdicts.json", true),
            ("review-fixes.json", true),
            ("second-opinion-fixes.json", true),
            ("review-eval-3.json", true),
            ("review-r2-dismissal.json", true),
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
