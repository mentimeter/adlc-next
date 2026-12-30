use crate::{Diff, FileChange, Status};
use adlc_evidence::crlf_checkout;
use std::{
    collections::{HashMap, HashSet},
    ffi::OsString,
    io,
    path::{Path, PathBuf},
    process::Command,
};
mod snapshot;
pub use snapshot::{DiffSnapshot, PlainSnapshot, read_diff_snapshot};

/// Reads two committed trees only. No index, worktree, filters or submodule programs.
pub fn diff_between(top: &Path, base: &str, head: &str) -> io::Result<Diff> {
    diff_between_with(top, base, head, |_| true, false)
}

/// Like [`diff_between`], but folds renames with `-M`. The gate uses it so a pure move
/// counts as a rename and reaches the shared move rule.
pub fn diff_between_renames(top: &Path, base: &str, head: &str) -> io::Result<Diff> {
    diff_between_with(top, base, head, |_| true, true)
}

/// Like [`diff_between_renames`], but opens only the blobs of paths that `include` keeps. A
/// rename is kept when either of its paths matches.
pub fn diff_between_renames_matching(
    top: &Path,
    base: &str,
    head: &str,
    include: impl Fn(&str) -> bool,
) -> io::Result<Diff> {
    diff_between_with(top, base, head, include, true)
}

/// Like [`diff_between_renames`], but both sides are trees, as the review snapshots are.
pub fn diff_between_trees_renames(top: &Path, base: &str, head: &str) -> io::Result<Diff> {
    diff_between_with_head(top, base, head, |_| true, true, true)
}

/// One git read of committed objects for [`diff_between_matching`].
fn read_committed(top: &Path, args: &[&str]) -> io::Result<Vec<u8>> {
    if let ["rev-parse", "--verify", "--end-of-options", name] = args
        && let Some(oid) = adlc_evidence::batched_rev(top, name)
    {
        return Ok(format!("{oid}\n").into_bytes());
    }
    let out = adlc_evidence::git_output(
        adlc_evidence::git_read_command(top)
            .map_err(io::Error::other)?
            // Keep this pure reader's tracing behavior: callers trace the gate
            // and evidence commands, not every blob read used by signal rules.
            .env_remove("GIT_TRACE2_EVENT")
            .env("GIT_OPTIONAL_LOCKS", "0")
            .arg("--work-tree")
            .arg(top)
            .args(args),
        &[],
    )?;
    if !out.status.success() {
        return Err(io::Error::other(
            "Cannot read committed diff objects; fetch the missing objects for the base and head, then retry.",
        ));
    }
    Ok(out.stdout)
}

/// Filters committed paths before opening their blobs. Renames are read as a
/// deletion at the old path and an addition at the new path.
pub fn diff_between_matching(
    top: &Path,
    base: &str,
    head: &str,
    include: impl Fn(&str) -> bool,
) -> io::Result<Diff> {
    diff_between_with(top, base, head, include, false)
}

fn diff_between_with(
    top: &Path,
    base: &str,
    head: &str,
    include: impl Fn(&str) -> bool,
    renames: bool,
) -> io::Result<Diff> {
    diff_between_with_head(top, base, head, include, renames, false)
}

fn diff_between_with_head(
    top: &Path,
    base: &str,
    head: &str,
    include: impl Fn(&str) -> bool,
    renames: bool,
    head_tree: bool,
) -> io::Result<Diff> {
    let top = absolute_top(top)?;
    let top = top.as_path();
    // Each read names objects by full id once `base` and `head` are full ids,
    // so one request reads the same committed diff once.
    let read = |args: &[&str]| -> io::Result<Vec<u8>> {
        adlc_evidence::reuse_object_output(top, args, || read_committed(top, args))
    };
    let base = String::from_utf8(read(&[
        "rev-parse",
        "--verify",
        "--end-of-options",
        &format!("{base}^{{tree}}"),
    ])?)
    .map_err(io::Error::other)?;
    let head = String::from_utf8(read(&[
        "rev-parse",
        "--verify",
        "--end-of-options",
        &format!("{head}^{}", if head_tree { "{tree}" } else { "{commit}" }),
    ])?)
    .map_err(io::Error::other)?;
    let args = [
        "diff",
        "--no-ext-diff",
        "--no-textconv",
        if renames {
            "--find-renames"
        } else {
            "--no-renames"
        },
        "--ignore-submodules=none",
        "--raw",
        "--no-abbrev",
        "-z",
        base.trim(),
        head.trim(),
        "--",
    ];
    let raw = read(&args)?;
    let mut fields = raw.split(|b| *b == 0).filter(|b| !b.is_empty());
    let mut files = vec![];
    while let Some(header) = fields.next() {
        let header = std::str::from_utf8(header).map_err(io::Error::other)?;
        let parts: Vec<_> = header.split_whitespace().collect();
        if parts.len() != 5 {
            return Err(io::Error::other(
                "Invalid raw diff; repair the clone and retry.",
            ));
        }
        let first = String::from_utf8(
            fields
                .next()
                .ok_or_else(|| io::Error::other("Missing diff path; retry."))?
                .to_vec(),
        )
        .map_err(io::Error::other)?;
        let (path, from) = if parts[4].starts_with('R') {
            (
                String::from_utf8(
                    fields
                        .next()
                        .ok_or_else(|| io::Error::other("Missing rename path; retry."))?
                        .to_vec(),
                )
                .map_err(io::Error::other)?,
                Some(first),
            )
        } else {
            (first, None)
        };
        if !include(&path) && from.as_deref().is_none_or(|from| !include(from)) {
            continue;
        }
        let before = parts[0].trim_start_matches(':');
        let after = parts[1];
        let status = match from {
            Some(from) => Status::Renamed { from },
            None => match parts[4] {
                "A" => Status::Added,
                "D" => Status::Deleted,
                _ if before != after && parts[2] == parts[3] => Status::ModeOnly,
                _ => Status::Modified,
            },
        };
        let submodule = before == "160000" || after == "160000";
        let blob = |mode: &str, oid: &str| -> io::Result<Option<Vec<u8>>> {
            if mode == "000000" {
                Ok(None)
            } else if mode == "160000" {
                Ok(Some(oid.as_bytes().to_vec()))
            } else {
                Ok(Some(read(&["cat-file", "blob", oid])?))
            }
        };
        let old_bytes = blob(before, parts[2])?;
        let new_bytes = blob(after, parts[3])?;
        let same_bytes = old_bytes.is_some() && old_bytes == new_bytes;
        let binary = submodule
            || old_bytes
                .iter()
                .chain(new_bytes.iter())
                .any(|b| b.contains(&0) || std::str::from_utf8(b).is_err());
        let mode_changed = match status {
            Status::Added => after == "100755" || after == "120000",
            Status::Deleted => before == "100755" || before == "120000",
            _ => before != after,
        };
        let old_path = status.renamed_from().unwrap_or(&path);
        let old = old_bytes.and_then(|b| side_text(old_path, b, before == "120000"));
        let new = new_bytes.and_then(|b| side_text(&path, b, after == "120000"));
        files.push(FileChange {
            path,
            status,
            old,
            new,
            binary,
            mode_changed,
            symlink_changed: symlink_changed(before, after),
            old_link: before == "120000",
            new_link: after == "120000",
            generated: false,
            same_bytes,
        });
    }
    Ok(Diff {
        files,
        base_rule_imports: base_rule_imports(read, base.trim())?,
        base_links: base_links(read, base.trim())?,
        base_paths: base_paths(read, base.trim()),
        generated_rename_sources: Default::default(),
    })
}

/// A complete, UTF-8 list of base paths. Without it the ownership rule fails closed.
fn base_paths(read: impl Fn(&[&str]) -> io::Result<Vec<u8>>, base: &str) -> Option<Vec<String>> {
    let tree = read(&[
        "ls-tree",
        "-r",
        "-z",
        "--name-only",
        "--end-of-options",
        base,
    ])
    .ok()?;
    tree.split(|b| *b == 0)
        .filter(|path| !path.is_empty())
        .map(|path| std::str::from_utf8(path).ok().map(str::to_owned))
        .collect()
}

/// The symbolic links in the tree `base`, with their targets. A target that is not UTF-8
/// is kept in lossy form, so the rules still see that the link exists.
fn base_links(
    read: impl Fn(&[&str]) -> io::Result<Vec<u8>>,
    base: &str,
) -> io::Result<Vec<(String, String)>> {
    let tree = read(&["ls-tree", "-r", "-z", base])?;
    let mut links = vec![];
    for entry in tree.split(|b| *b == 0).filter(|e| !e.is_empty()) {
        let Some(tab) = entry.iter().position(|b| *b == b'\t') else {
            return Err(io::Error::other(
                "Invalid base tree entry; repair the clone and retry the diff.",
            ));
        };
        let fields: Vec<_> = entry[..tab].split(|b| *b == b' ').collect();
        if fields.first() != Some(&&b"120000"[..]) || fields.len() != 3 {
            continue;
        }
        let oid = std::str::from_utf8(fields[2]).map_err(io::Error::other)?;
        let target = read(&["cat-file", "blob", oid])?;
        links.push((
            String::from_utf8_lossy(&entry[tab + 1..]).into_owned(),
            String::from_utf8_lossy(&target).into_owned(),
        ));
    }
    Ok(links)
}

/// The most files [`base_rule_imports`] follows, so a cycle or a huge rule set
/// stays bounded. Review reads at most 8 imports of one rule set.
const MAX_RULE_IMPORTS: usize = 256;

/// The paths that `REVIEW.md` files in the tree `base` import, directly or
/// through other imports, whether or not the target exists. A change to one
/// changes team rules, so it is a trust root (contract §5).
fn base_rule_imports(
    read: impl Fn(&[&str]) -> io::Result<Vec<u8>>,
    base: &str,
) -> io::Result<Vec<String>> {
    use crate::team_rules::{RULE_FILE, imports, resolve};
    let tree = read(&["ls-tree", "-r", "-z", base])?;
    let mut blobs = std::collections::BTreeMap::new();
    for entry in tree.split(|b| *b == 0).filter(|e| !e.is_empty()) {
        let Some(tab) = entry.iter().position(|b| *b == b'\t') else {
            return Err(io::Error::other(
                "Invalid base tree entry; repair the clone and retry the diff.",
            ));
        };
        let fields: Vec<_> = entry[..tab].split(|b| *b == b' ').collect();
        if let [mode, b"blob", oid] = fields.as_slice()
            && matches!(*mode, b"100644" | b"100755")
        {
            blobs.insert(
                String::from_utf8_lossy(&entry[tab + 1..]).into_owned(),
                String::from_utf8_lossy(oid).into_owned(),
            );
        }
    }
    let mut queue: std::collections::VecDeque<String> = blobs
        .keys()
        .filter(|path| *path == RULE_FILE || path.ends_with(&format!("/{RULE_FILE}")))
        .cloned()
        .collect();
    let mut seen: std::collections::BTreeSet<String> = queue.iter().cloned().collect();
    let mut found = vec![];
    while let Some(from) = queue.pop_front() {
        let Some(oid) = blobs.get(&from) else {
            continue;
        };
        let text = String::from_utf8_lossy(&read(&["cat-file", "blob", oid])?).into_owned();
        for target in imports(&text) {
            let Some(path) = resolve(&from, &target) else {
                continue;
            };
            if found.len() >= MAX_RULE_IMPORTS || !seen.insert(path.clone()) {
                continue;
            }
            found.push(path.clone());
            queue.push_back(path);
        }
    }
    found.sort();
    Ok(found)
}

/// Sets the generated marks for changed paths and rename sources from the base's
/// `linguist-generated` attributes. The diff readers leave them unset. A failed read marks nothing.
pub fn mark_generated(top: &Path, base: &str, diff: &mut Diff) {
    diff.generated_rename_sources.clear();
    for file in &mut diff.files {
        file.generated = false;
    }
    if let Ok(reader) = Git::new(top)
        && let Ok(rules) = CommittedRules::new(&reader, base)
    {
        rules.mark_generated(diff);
    }
}

/// The paths of `paths` that the run's base marks `linguist-generated` or `linguist-vendored`.
/// Unlike [`generated_paths`], a mark counts whatever else the diff changes. `None` when the
/// marks cannot be read.
pub fn generated_or_vendored(
    top: &Path,
    base: &str,
    paths: &[String],
) -> Option<std::collections::BTreeSet<String>> {
    if paths.is_empty() {
        return Some(Default::default());
    }
    let reader = Git::new(top).ok()?;
    let rules = CommittedRules::new(&reader, base).ok()?;
    let mut input = vec![];
    for path in paths {
        input.extend_from_slice(path.as_bytes());
        input.push(0);
    }
    let marked = rules
        .marked(&input, &["linguist-generated", "linguist-vendored"])
        .ok()?;
    Some(
        paths
            .iter()
            .filter(|path| marked.contains(path.as_bytes()))
            .cloned()
            .collect(),
    )
}

/// The folders that hold a package manifest in the base or in the diff, for `wide-change`.
/// `None` when the base tree cannot be read.
pub fn manifests(
    top: &Path,
    base: &str,
    diff: &Diff,
) -> Option<std::collections::BTreeSet<String>> {
    let reader = Git::new(top).ok()?;
    let tree = reader
        .run(&[
            "ls-tree",
            "-r",
            "-z",
            "--name-only",
            "--end-of-options",
            base,
        ])
        .ok()?;
    let listed: Vec<String> = tree
        .split(|b| *b == 0)
        .filter(|b| !b.is_empty())
        .map(|b| String::from_utf8_lossy(b).into_owned())
        .collect();
    let added = diff
        .files
        .iter()
        .filter(|f| f.status != Status::Deleted)
        .map(|f| f.path.as_str());
    Some(crate::manifest_dirs(
        listed.iter().map(String::as_str).chain(added),
    ))
}

/// The changed paths that the base marks generated, when another changed path is not.
/// A failed read gives none, so every path follows the normal rules.
pub fn generated_paths(
    top: &Path,
    base: &str,
    paths: &[String],
) -> std::collections::BTreeSet<String> {
    let mut diff = Diff {
        base_links: vec![],
        base_rule_imports: vec![],
        base_paths: None,
        generated_rename_sources: Default::default(),
        files: paths
            .iter()
            .map(|path| FileChange {
                path: path.clone(),
                status: Status::Modified,
                old: None,
                new: None,
                binary: false,
                mode_changed: false,
                symlink_changed: false,
                old_link: false,
                new_link: false,
                generated: false,
                same_bytes: false,
            })
            .collect(),
    };
    mark_generated(top, base, &mut diff);
    let exempt = crate::rules::generated_exempt(&diff);
    diff.files
        .into_iter()
        .filter(|file| exempt && file.generated)
        .map(|file| file.path)
        .collect()
}

fn symlink_changed(before: &str, after: &str) -> bool {
    before != "000000" && after != "000000" && (before == "120000") != (after == "120000")
}
#[derive(Clone)]
struct Git {
    reader: adlc_evidence::GitReader,
    top: PathBuf,
    overrides: Vec<(OsString, OsString)>,
    objects: Option<PathBuf>,
    autocrlf: bool,
    /// The clone's `core.sparseCheckout`, as the filter scan read it. `None`: git reads it.
    sparse: Option<bool>,
    index: Option<PathBuf>,
    // The temporary attribute index has a write step; do not kill it or its later reads.
    unbounded: bool,
}

impl Git {
    fn context(&self, args: &[&str], error: &dyn std::fmt::Display) -> io::Error {
        io::Error::other(format!(
            "git {} in {} failed: {error}. Check the repository, changed paths and run base; fetch the missing objects, then retry the diff.",
            args.join(" "),
            self.top.display()
        ))
    }

    fn new(top: &Path) -> io::Result<Self> {
        let (reader, settings) =
            adlc_evidence::GitReader::open_with_settings(top).map_err(io::Error::other)?;
        let autocrlf = settings.autocrlf;
        let mut git = Self {
            reader,
            top: absolute_top(top)?,
            overrides: [
                ("core.fileMode", "true"),
                ("core.symlinks", "true"),
                ("core.ignoreStat", "false"),
                ("core.ignoreCase", "false"),
                ("core.trustctime", "true"),
                ("core.checkStat", "default"),
                ("core.autocrlf", "false"),
                (
                    "core.excludesFile",
                    if cfg!(windows) { "NUL" } else { "/dev/null" },
                ),
                ("diff.ignoreSubmodules", "none"),
                // Some Git versions refresh diff's index even without optional
                // locks. Compare stat-only records by raw bytes instead.
                ("diff.autoRefreshIndex", "false"),
                ("diff.external", ""),
            ]
            .into_iter()
            .map(|(key, value)| (key.into(), value.into()))
            .collect(),
            objects: None,
            autocrlf,
            sparse: settings.sparse_checkout,
            index: None,
            unbounded: false,
        };
        if git.autocrlf {
            git.overrides.push(("core.autocrlf".into(), "true".into()));
        }
        Ok(git)
    }

    fn command(&self, args: &[&str]) -> io::Result<Command> {
        let mut command = self.reader.command();
        command
            .current_dir(&self.top)
            .env_remove("GIT_TRACE2_EVENT")
            .env("GIT_OPTIONAL_LOCKS", "0");
        if let Some(objects) = &self.objects {
            command.env("GIT_OBJECT_DIRECTORY", objects);
        }
        if let Some(index) = &self.index {
            command.env("GIT_INDEX_FILE", index);
        }
        // Preserve any config entries the shared command builder supplies.
        // Unlike -c key=value, separate env keys handle '=' in filter names.
        let count = command
            .get_envs()
            .find(|(key, _)| *key == "GIT_CONFIG_COUNT")
            .and_then(|(_, value)| value)
            .map(|value| {
                value
                    .to_str()
                    .and_then(|v| v.parse::<usize>().ok())
                    .ok_or_else(|| {
                        io::Error::other(
                            "Invalid git config count; repair the command configuration and retry.",
                        )
                    })
            })
            .transpose()?
            .unwrap_or(0);
        for (i, (key, value)) in self.overrides.iter().enumerate() {
            command
                .env(format!("GIT_CONFIG_KEY_{}", count + i), key)
                .env(format!("GIT_CONFIG_VALUE_{}", count + i), value);
        }
        command.env(
            "GIT_CONFIG_COUNT",
            (count + self.overrides.len()).to_string(),
        );
        if args.first() == Some(&"check-ignore") {
            // check-ignore rejects literal pathspec magic. Its stdin contains
            // ./-prefixed paths instead, so names cannot introduce magic.
            command.arg("--no-literal-pathspecs");
        }
        command.arg("--work-tree").arg(&self.top).args(args);
        Ok(command)
    }

    fn run(&self, args: &[&str]) -> io::Result<Vec<u8>> {
        self.run_input(args, None)
    }

    fn run_input(&self, args: &[&str], input: Option<&[u8]>) -> io::Result<Vec<u8>> {
        // One snapshot reads the base tree several times. A read of an object by
        // full id gives the same bytes each time, so a request reads it once.
        // A disposable reader with its own object store always reads again.
        if input.is_none() && self.objects.is_none() {
            return adlc_evidence::reuse_object_output(&self.top, args, || {
                self.run_uncached(args, None)
            });
        }
        self.run_uncached(args, input)
    }

    fn run_uncached(&self, args: &[&str], input: Option<&[u8]>) -> io::Result<Vec<u8>> {
        let out = self.output_input(args, input)?;
        if !out.status.success() {
            return Err(self.context(args, &String::from_utf8_lossy(&out.stderr)));
        }
        Ok(out.stdout)
    }

    fn output_input(
        &self,
        args: &[&str],
        input: Option<&[u8]>,
    ) -> io::Result<std::process::Output> {
        let mut command = self.command(args)?;
        // The shared runner drains output while it feeds the batch, even for large repositories.
        let input = input.unwrap_or_default();
        if self.unbounded {
            adlc_evidence::git_output_untimed(&mut command, input)
        } else {
            adlc_evidence::git_output(&mut command, input)
        }
        .map_err(|e| self.context(args, &e))
    }
}

fn absolute_top(top: &Path) -> io::Result<PathBuf> {
    top.canonicalize().map_err(|error| {
        io::Error::other(format!(
            "Cannot locate repository {}: {error}. Check the repository directory, then retry the diff.",
            top.display()
        ))
    })
}

#[cfg(unix)]
fn os_string(bytes: &[u8]) -> io::Result<OsString> {
    use std::os::unix::ffi::OsStringExt;
    Ok(OsString::from_vec(bytes.to_vec()))
}
#[cfg(not(unix))]
fn os_string(bytes: &[u8]) -> io::Result<OsString> {
    String::from_utf8(bytes.to_vec())
        .map(OsString::from)
        .map_err(|_| {
            io::Error::other(
                "Cannot read a non-UTF8 path or config key; rename it and retry the diff.",
            )
        })
}

fn checked_join(top: &Path, path: &[u8]) -> io::Result<PathBuf> {
    let relative = PathBuf::from(os_string(path)?);
    let separator = |byte: &u8| *byte == b'/' || (cfg!(windows) && *byte == b'\\');
    if path.is_empty()
        || path
            .split(separator)
            .any(|part| part == b"." || part == b"..")
        || relative.components().any(|part| match part {
            std::path::Component::Normal(name) => {
                name.as_encoded_bytes().eq_ignore_ascii_case(b".git")
            }
            _ => true,
        })
    {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "Git path is not allowed; repair the clone and retry the diff.",
        ));
    }
    Ok(top.join(relative))
}

fn beyond_symlink(top: &Path, path: &[u8]) -> io::Result<bool> {
    let disk = checked_join(top, path)?;
    let mut parents = disk
        .strip_prefix(top)
        .map_err(io::Error::other)?
        .components();
    parents.next_back();
    let mut prefix = top.to_path_buf();
    for part in parents {
        prefix.push(part);
        match std::fs::symlink_metadata(&prefix) {
            Ok(meta) if meta.file_type().is_symlink() => return Ok(true),
            Ok(_) => {}
            Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(false),
            Err(error) => {
                return Err(io::Error::new(
                    error.kind(),
                    format!(
                        "Cannot inspect Git path {}: {error}. Repair the clone and retry the diff.",
                        prefix.display()
                    ),
                ));
            }
        }
    }
    Ok(false)
}

/// The first bytes in which one NUL byte makes text unreadable. Git uses the same window to
/// call a file binary.
pub const UNREADABLE_PREFIX_BYTES: usize = 8000;

/// Whether these lines are mostly unreadable: a NUL byte in their first
/// [`UNREADABLE_PREFIX_BYTES`], or more than half of the lines that are not empty hold a NUL
/// byte or bytes that are not UTF-8. Each line counts with one byte for its line break.
pub fn mostly_unreadable<'a>(lines: impl IntoIterator<Item = &'a [u8]>) -> bool {
    let (mut offset, mut counted, mut unreadable) = (0usize, 0usize, 0usize);
    for line in lines {
        let window = UNREADABLE_PREFIX_BYTES.saturating_sub(offset);
        if line[..line.len().min(window)].contains(&0) {
            return true;
        }
        offset = offset.saturating_add(line.len() + 1);
        if line.is_empty() {
            continue;
        }
        counted += 1;
        if line.contains(&0) || std::str::from_utf8(line).is_err() {
            unreadable += 1;
        }
    }
    unreadable * 2 > counted
}

/// The text of one side of a file. A side that is not UTF-8 has text when the path has a code
/// file type, or when the side is not mostly unreadable ([`mostly_unreadable`]). Then each
/// invalid byte becomes the replacement character, so no byte hides text from the rules that
/// read it. A link's side is its target, which stays exact bytes.
pub(crate) fn side_text(path: &str, bytes: Vec<u8>, link: bool) -> Option<String> {
    match String::from_utf8(bytes) {
        Ok(text) => Some(text),
        Err(error)
            if !link
                && (crate::code_file(path)
                    || !mostly_unreadable(error.as_bytes().split(|byte| *byte == b'\n'))) =>
        {
            Some(String::from_utf8_lossy(error.as_bytes()).into_owned())
        }
        Err(_) => None,
    }
}

/// A disposable index and ignore worktree, with no clone-local attributes,
/// configured excludes, info/exclude, filters or hooks. The object store is shared.
struct CommittedRules {
    git: Git,
}

#[derive(Default)]
struct Attributes {
    transformed: bool,
    binary: bool,
}

impl Drop for CommittedRules {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.git.top);
    }
}

impl CommittedRules {
    #[expect(
        clippy::disallowed_methods,
        reason = "a unique temporary folder name reads the system clock"
    )]
    fn new(reader: &Git, base: &str) -> io::Result<Self> {
        use std::sync::atomic::{AtomicU64, Ordering};
        static NEXT: AtomicU64 = AtomicU64::new(0);
        let root = loop {
            // scratch: allow, production code; Drop removes this folder.
            let root = std::env::temp_dir().join(format!(
                "adlc-committed-rules-{}-{}-{}",
                std::process::id(),
                std::time::SystemTime::now()
                    .duration_since(std::time::UNIX_EPOCH)
                    .map_err(io::Error::other)?
                    .as_nanos(),
                NEXT.fetch_add(1, Ordering::Relaxed)
            ));
            match std::fs::create_dir(&root) {
                Ok(()) => break root,
                Err(e) if e.kind() == io::ErrorKind::AlreadyExists => continue,
                Err(e) => return Err(e),
            }
        };
        let mut rules = Self {
            git: Git {
                reader: reader.reader.clone(),
                top: root,
                overrides: reader.overrides.clone(),
                objects: None,
                autocrlf: reader.autocrlf,
                sparse: None,
                index: None,
                unbounded: true,
            },
        };
        let gitdir = rules.git.top.join(".git");
        std::fs::create_dir_all(gitdir.join("objects"))?;
        std::fs::create_dir(gitdir.join("refs"))?;
        std::fs::write(gitdir.join("HEAD"), "ref: refs/heads/unused\n")?;
        let format = reader.run(&["rev-parse", "--show-object-format"])?;
        let config = if format == b"sha256\n" {
            "[core]\nrepositoryformatversion = 1\n[extensions]\nobjectformat = sha256\n"
        } else {
            "[core]\nrepositoryformatversion = 0\n"
        };
        std::fs::write(gitdir.join("config"), config)?;
        let objects = reader.run(&[
            "rev-parse",
            "--path-format=absolute",
            "--git-path",
            "objects",
        ])?;
        let objects = objects.strip_suffix(b"\n").unwrap_or(&objects);
        rules.git.objects = Some(PathBuf::from(os_string(objects)?));
        // No info/exclude: an agent can write it, so it must not hide a change.
        let tree = reader.run(&["rev-parse", "--verify", &format!("{base}^{{tree}}")])?;
        let tree = std::str::from_utf8(&tree).map_err(io::Error::other)?;
        rules.git.run(&["read-tree", tree.trim()])?;
        Ok(rules)
    }

    fn attributes(&self, paths: &[u8]) -> io::Result<HashMap<Vec<u8>, Attributes>> {
        let output = self.git.run_input(
            &[
                "check-attr",
                "--cached",
                "--stdin",
                "-z",
                "text",
                "eol",
                "ident",
                "filter",
                "working-tree-encoding",
            ],
            Some(paths),
        )?;
        let mut transformed = HashMap::new();
        let fields: Vec<_> = output.split(|b| *b == 0).collect();
        for triple in fields[..fields.len().saturating_sub(1)].chunks_exact(3) {
            let value = triple[2];
            let entry: &mut Attributes = transformed.entry(triple[0].to_vec()).or_default();
            entry.transformed |= value != b"unspecified" && value != b"unset";
            entry.binary |= triple[1] == b"text" && value == b"unset";
        }
        Ok(transformed)
    }

    /// Paths the base marks `linguist-generated`, from the base's own attribute files.
    fn generated(&self, paths: &[u8]) -> io::Result<HashSet<Vec<u8>>> {
        self.marked(paths, &["linguist-generated"])
    }

    /// Paths the base marks with any of `attributes`, from the base's own attribute files.
    /// A `.gitattributes` file is never marked.
    fn marked(&self, paths: &[u8], attributes: &[&str]) -> io::Result<HashSet<Vec<u8>>> {
        let mut args = vec!["check-attr", "--cached", "--stdin", "-z"];
        args.extend_from_slice(attributes);
        let output = self.git.run_input(&args, Some(paths))?;
        let fields: Vec<_> = output.split(|b| *b == 0).collect();
        Ok(fields[..fields.len().saturating_sub(1)]
            .chunks_exact(3)
            .filter(|triple| !matches!(triple[2], b"unspecified" | b"unset" | b"false"))
            .filter(|triple| {
                triple[0].rsplit(|b| *b == b'/').next() != Some(b".gitattributes".as_slice())
            })
            .map(|triple| triple[0].to_vec())
            .collect())
    }

    /// A failed attribute read marks no path, so every file follows the normal rules.
    fn mark_generated(&self, diff: &mut Diff) {
        let mut paths = vec![];
        for file in &diff.files {
            paths.extend_from_slice(file.path.as_bytes());
            paths.push(0);
            if let Some(from) = file.status.renamed_from() {
                paths.extend_from_slice(from.as_bytes());
                paths.push(0);
            }
        }
        if paths.is_empty() {
            return;
        }
        let Ok(generated) = self.generated(&paths) else {
            return;
        };
        diff.generated_rename_sources = diff
            .files
            .iter()
            .filter_map(|file| file.status.renamed_from())
            .filter(|path| generated.contains(path.as_bytes()))
            .map(str::to_owned)
            .collect();
        for file in &mut diff.files {
            file.generated = generated.contains(file.path.as_bytes());
        }
    }

    fn working_reader(&self, reader: &Git) -> io::Result<Git> {
        // The index file of a checkout is part of its layout: the request reads it once.
        let args = ["rev-parse", "--path-format=absolute", "--git-path", "index"];
        let path = match adlc_evidence::reuse_layout_read(&reader.top, "index file", || {
            String::from_utf8(reader.run(&args)?).map_err(io::Error::other)
        }) {
            Ok(text) => text.into_bytes(),
            Err(_) => reader.run(&args)?,
        };
        let path = path.strip_suffix(b"\n").unwrap_or(&path);
        let path = PathBuf::from(os_string(path)?);
        let mut cached = reader.clone();
        if !path.exists() {
            return Ok(cached);
        }
        let index = self.git.top.join("working-index");
        std::fs::copy(&path, &index)?;
        // A split index names a `sharedindex.<id>` file next to the index. Without one, git
        // names no shared index.
        let split = path
            .parent()
            .and_then(|folder| std::fs::read_dir(folder).ok())
            .is_none_or(|entries| {
                entries.flatten().any(|entry| {
                    entry
                        .file_name()
                        .as_encoded_bytes()
                        .starts_with(b"sharedindex.")
                })
            });
        let shared = if split {
            reader.run(&["rev-parse", "--path-format=absolute", "--shared-index-path"])?
        } else {
            Vec::new()
        };
        let shared = shared.strip_suffix(b"\n").unwrap_or(&shared);
        if !shared.is_empty() {
            let shared = PathBuf::from(os_string(shared)?);
            std::fs::copy(
                &shared,
                checked_join(
                    &self.git.top,
                    shared
                        .file_name()
                        .expect("shared index name")
                        .as_encoded_bytes(),
                )?,
            )?;
        }
        // Avoid Git's racy-index re-cleaning of unchanged filtered files. The
        // raw-byte pass below checks non-transformed files independently of
        // this cache; actual stat changes still appear in the initial diff.
        std::fs::File::options()
            .write(true)
            .open(&index)?
            .set_times(std::fs::FileTimes::new().set_modified(
                adlc_base::clock::system_now() + std::time::Duration::from_secs(60),
            ))?;
        cached.index = Some(index);
        Ok(cached)
    }

    fn ignored(&self, reader: &Git, base: &str, paths: &[u8]) -> io::Result<HashSet<Vec<u8>>> {
        if paths.is_empty() {
            return Ok(HashSet::new());
        }
        let tree = reader.run(&["ls-tree", "-r", "-z", base])?;
        for entry in tree.split(|b| *b == 0).filter(|b| !b.is_empty()) {
            let Some(tab) = entry.iter().position(|b| *b == b'\t') else {
                return Err(io::Error::other(
                    "Invalid ignore tree; repair the clone and retry.",
                ));
            };
            let path = &entry[tab + 1..];
            if path.rsplit(|b| *b == b'/').next() != Some(b".gitignore".as_slice())
                || !entry.starts_with(b"100")
            {
                continue;
            }
            let header = std::str::from_utf8(&entry[..tab]).map_err(io::Error::other)?;
            let oid = header.split_whitespace().nth(2).ok_or_else(|| {
                io::Error::other("Invalid ignore blob; repair the clone and retry.")
            })?;
            let path = checked_join(&self.git.top, path)?;
            std::fs::create_dir_all(path.parent().expect("ignore parent"))?;
            std::fs::write(path, reader.run(&["cat-file", "blob", oid])?)?;
        }
        // Exit 1 means none of the paths are ignored, not a reader failure.
        let args = ["check-ignore", "--no-index", "--stdin", "-z"];
        let mut literal_paths = vec![];
        for path in paths.split(|b| *b == 0).filter(|b| !b.is_empty()) {
            literal_paths.extend_from_slice(b"./");
            literal_paths.extend_from_slice(path);
            literal_paths.push(0);
        }
        let output = self.git.output_input(&args, Some(&literal_paths))?;
        if !output.status.success() && output.status.code() != Some(1) {
            return Err(self
                .git
                .context(&args, &String::from_utf8_lossy(&output.stderr)));
        }
        Ok(output
            .stdout
            .split(|b| *b == 0)
            .filter(|b| !b.is_empty())
            .map(|path| path.strip_prefix(b"./").unwrap_or(path).to_vec())
            .collect())
    }
}

pub fn read_diff(top: &Path, base: Option<&str>) -> io::Result<Diff> {
    let reader = Git::new(top)?;
    read_diff_with(&reader, base)
}

/// Drops from `diff` each untracked file or nested repository that the ignore baseline in
/// `run_dir` exempts now (contract §9.2, "The ignore baseline"), and each untracked file in
/// a tool-owned folder ("Folders that tools own"). A path that changed since `start`, or
/// that is tracked now, always stays, unless a tool owns its folder.
pub fn drop_baseline_exempt(
    top: &Path,
    run_dir: &Path,
    diff: &mut Diff,
) -> Result<(), adlc_evidence::ignore_baseline::Error> {
    let added_ignore_file = diff.files.iter().any(|file| {
        file.status == Status::Added
            && file
                .path
                .rsplit('/')
                .next()
                .is_some_and(|name| name.eq_ignore_ascii_case(".gitignore"))
    });
    if added_ignore_file {
        let owned = adlc_evidence::ignore_baseline::tool_owned_now(top)?;
        diff.files.retain(|file| {
            file.status != Status::Added
                || !adlc_evidence::ignore_baseline::in_tool_owned(&owned, &file.path)
        });
    }
    let Some(baseline) = adlc_evidence::ignore_baseline::saved(run_dir) else {
        return Ok(());
    };
    if !diff
        .files
        .iter()
        .any(|file| file.status == Status::Added && baseline.may_exempt(&file.path))
    {
        return Ok(());
    }
    let exempt = baseline.exempt(top)?;
    let exempt_trimmed: HashSet<&str> = exempt
        .iter()
        .map(|path| path.trim_end_matches('/'))
        .collect();
    diff.files.retain(|file| {
        file.status != Status::Added || !exempt_trimmed.contains(file.path.trim_end_matches('/'))
    });
    Ok(())
}

fn read_diff_with(reader: &Git, base: Option<&str>) -> io::Result<Diff> {
    let top = reader.top.as_path();
    let git = |args: &[&str]| reader.run(args);
    let sparse = match reader.sparse {
        Some(sparse) => sparse,
        None => git(&["config", "--bool", "--get", "core.sparseCheckout"])
            .is_ok_and(|value| value == b"true\n"),
    };
    let mut sparse_absent = HashSet::new();
    let mut flagged = vec![];
    // One listing gives each entry's tag, mode and blob id.
    let staged = git(&["ls-files", "--stage", "-v", "-z"])?;
    let mut entries = vec![];
    let mut blobs = HashMap::new();
    for entry in staged.split(|b| *b == 0).filter(|b| !b.is_empty()) {
        let tab = entry.iter().position(|b| *b == b'\t');
        let fields: Vec<_> = tab.map_or(vec![], |tab| entry[..tab].split(|b| *b == b' ').collect());
        let (Some(tab), [tag, mode, oid, _]) = (tab, fields.as_slice()) else {
            return Err(io::Error::other(
                "Invalid index entry; repair the clone and retry.",
            ));
        };
        let path = &entry[tab + 1..];
        blobs.insert(path, (*mode, *oid));
        entries.push((*tag, path));
    }
    for (tag, path) in entries {
        let [tag] = tag else {
            return Err(io::Error::other(
                "Invalid index entry; repair the clone and retry.",
            ));
        };
        // Most index entries need no decoding. Unchanged non-UTF8 names must
        // not prevent reading unrelated paths; diagnostics can be lossy.
        if !tag.is_ascii_lowercase() && *tag != b'S' {
            continue;
        }
        let absent = if *tag == b'S' && sparse {
            if beyond_symlink(top, path)? {
                true
            } else {
                match std::fs::symlink_metadata(checked_join(top, path)?) {
                    Ok(_) => false,
                    Err(e) if e.kind() == io::ErrorKind::NotFound => true,
                    Err(e) => return Err(e),
                }
            }
        } else {
            false
        };
        if *tag == b'S' && sparse && absent {
            sparse_absent.insert(path.to_vec());
        } else if !flagged_matches_index(reader, path, blobs.get(path).copied())? {
            flagged.push(String::from_utf8_lossy(path).into_owned());
        }
    }
    if !flagged.is_empty() {
        return Err(io::Error::other(format!(
            "Cannot read paths with assume-unchanged or skip-worktree flags: {}. Run git update-index --no-assume-unchanged --no-skip-worktree -- {} and retry the diff.",
            flagged.join(", "),
            flagged
                .iter()
                .map(|p| adlc_paths::quote::shell_quote(p))
                .collect::<Vec<_>>()
                .join(" ")
        )));
    }
    let empty;
    let base = match base {
        Some(base) => base,
        None => {
            empty = String::from_utf8(git(&["mktree"])?).map_err(io::Error::other)?;
            empty.trim()
        }
    };
    // Name the base by its tree id: each later read of the base tree then names a full id,
    // which the request's object batch answers. A base that does not resolve stays as it is,
    // so that its reads fail as before.
    let tree = git(&[
        "rev-parse",
        "--verify",
        "--end-of-options",
        &format!("{base}^{{tree}}"),
    ])
    .ok()
    .and_then(|tree| String::from_utf8(tree).ok());
    let base = tree.as_deref().map_or(base, str::trim);
    let rules = CommittedRules::new(reader, base)?;
    let working_reader = rules.working_reader(reader)?;
    let mut raw = working_reader.run(&[
        "diff",
        "--no-ext-diff",
        "--no-textconv",
        "--no-color",
        "--no-relative",
        "--ignore-submodules=dirty",
        "--raw",
        "--no-abbrev",
        "-M",
        "-z",
        base,
        "--",
    ])?;
    // The index is only a cache. Also inspect committed paths, without
    // rebuilding the index (which would hash every file and run filters).
    let mut fallback = HashSet::new();
    if let Ok(head) = git(&["rev-parse", "--verify", "--quiet", "HEAD"]) {
        // With full ids, the raw diff of two committed trees is a read that the request's
        // object batch answers ([`diff_between_matching`] reads the same form).
        let head = String::from_utf8(head).map_err(io::Error::other)?;
        let committed = match &tree {
            Some(tree) => git(&[
                "diff",
                "--no-ext-diff",
                "--no-textconv",
                "--no-renames",
                "--ignore-submodules=none",
                "--raw",
                "--no-abbrev",
                "-z",
                tree.trim(),
                head.trim(),
                "--",
            ])?,
            None => git(&[
                "diff",
                "--no-ext-diff",
                "--no-textconv",
                "--no-color",
                "--no-relative",
                "--ignore-submodules=none",
                "--no-renames",
                "--raw",
                "--no-abbrev",
                "-z",
                base,
                "HEAD",
                "--",
            ])?,
        };
        let mut present = HashSet::new();
        let mut fields = raw.split(|b| *b == 0).filter(|b| !b.is_empty());
        while let Some(header) = fields.next() {
            if let Some(path) = fields.next() {
                present.insert(path.to_vec());
            }
            if header
                .split(|b| *b == b' ')
                .next_back()
                .is_some_and(|s| s.starts_with(b"R"))
                && let Some(path) = fields.next()
            {
                present.insert(path.to_vec());
            }
        }
        let mut fields = committed.split(|b| *b == 0).filter(|b| !b.is_empty());
        while let Some(header) = fields.next() {
            let path = fields.next().ok_or_else(|| {
                io::Error::other("Missing committed diff path; repair the clone and retry.")
            })?;
            if !present.contains(path) {
                fallback.insert(diff_path(path)?);
                raw.extend_from_slice(header);
                raw.push(0);
                raw.extend_from_slice(path);
                raw.push(0);
            }
        }
    }
    let submodule_heads = complete_raw_diff(
        reader,
        &rules,
        base,
        &mut raw,
        &mut fallback,
        &sparse_absent,
    )?;
    let mut fields = raw.split(|b| *b == 0).filter(|b| !b.is_empty());
    let mut files = vec![];
    while let Some(header) = fields.next() {
        let header = String::from_utf8_lossy(header);
        let parts: Vec<_> = header.split_whitespace().collect();
        if parts.len() != 5 {
            return Err(io::Error::other(
                "Cannot parse git diff. Check the repository and retry.",
            ));
        }
        let first = diff_path(
            fields
                .next()
                .ok_or_else(|| io::Error::other("Missing diff path; retry git diff."))?,
        )?;
        let (path, mut status) =
            match parts[4].as_bytes()[0] {
                b'R' => (
                    diff_path(fields.next().ok_or_else(|| {
                        io::Error::other("Missing rename path; retry git diff.")
                    })?)?,
                    Status::Renamed {
                        from: first.clone(),
                    },
                ),
                b'A' => (first.clone(), Status::Added),
                b'D' => (first.clone(), Status::Deleted),
                _ => (
                    first.clone(),
                    if parts[0].trim_start_matches(':') != parts[1] && parts[2] == parts[3] {
                        Status::ModeOnly
                    } else {
                        Status::Modified
                    },
                ),
            };
        let old_mode = parts[0].trim_start_matches(':');
        let new_mode = if fallback.contains(&path) && !sparse_absent.contains(path.as_bytes()) {
            let disk_mode = working_mode(top, &path)?;
            status = match (old_mode, disk_mode) {
                ("000000", _) => Status::Added,
                (_, "000000") => Status::Deleted,
                _ => Status::Modified,
            };
            disk_mode
        } else {
            parts[1]
        };
        if old_mode == "000000" && new_mode == "000000" {
            continue;
        }
        let mode_changed = match status {
            Status::Added => new_mode == "100755",
            Status::Deleted => matches!(old_mode, "100755" | "120000"),
            _ => old_mode != "000000" && new_mode != "000000" && old_mode != new_mode,
        };
        if old_mode == "160000" || new_mode == "160000" {
            let directory = checked_join(top, path.as_bytes())?;
            let absent = beyond_symlink(top, path.as_bytes())?;
            if absent {
                if old_mode == "000000" {
                    continue;
                }
                status = Status::Deleted;
            }
            if !absent && plain_directory(&directory)? {
                // Its actual files are collected below, not an invented
                // submodule HEAD inherited from the enclosing repository.
                continue;
            }
            // A symlink at the gitlink's own path is a type change, as in git.
            // Report its target and never open what it points to.
            let new_link = status != Status::Deleted && !absent && is_symlink(&directory)?;
            let new =
                if status == Status::Deleted {
                    None
                } else if new_link {
                    String::from_utf8(read_working(top, &path)?).ok()
                } else {
                    Some(submodule_heads.get(&path).cloned().unwrap_or_else(|| {
                        gitlink_head(&directory).unwrap_or_else(|| parts[3].into())
                    }))
                };
            if fallback.contains(&path) && new.as_deref() == Some(parts[2]) && !mode_changed {
                continue;
            }
            files.push(FileChange {
                path,
                status: status.clone(),
                old: (status != Status::Added).then(|| parts[2].into()),
                new,
                binary: true,
                mode_changed,
                symlink_changed: symlink_changed(old_mode, new_mode),
                old_link: false,
                new_link,
                generated: false,
                same_bytes: false,
            });
            continue;
        }
        let old_bytes = if status == Status::Added {
            None
        } else {
            Some(git(&["cat-file", "blob", parts[2]])?)
        };
        let new_bytes = if status == Status::Deleted {
            None
        } else {
            Some(if sparse_absent.contains(path.as_bytes()) {
                git(&["cat-file", "blob", parts[3]])?
            } else {
                read_working(top, &path)?
            })
        };
        if reader.autocrlf
            && status == Status::Modified
            && !mode_changed
            && old_bytes
                .as_deref()
                .zip(new_bytes.as_deref())
                .is_some_and(|(old, new)| crlf_checkout(old, new))
        {
            let mut input = path.as_bytes().to_vec();
            input.push(0);
            if !rules
                .attributes(&input)?
                .get(path.as_bytes())
                .is_some_and(|a| a.binary)
            {
                continue;
            }
        }
        if (fallback.contains(&path) || status == Status::Modified)
            && old_bytes == new_bytes
            && !mode_changed
        {
            continue;
        }
        if status == Status::Modified && old_mode != new_mode && old_bytes == new_bytes {
            status = Status::ModeOnly;
        }
        let same_bytes = old_bytes.is_some() && old_bytes == new_bytes;
        let binary = old_bytes
            .iter()
            .chain(new_bytes.iter())
            .any(|b| b.contains(&0) || std::str::from_utf8(b).is_err());
        // The working file decides: a link on disk is read as its target.
        let new_link = new_mode == "120000"
            || (new_bytes.is_some()
                && !sparse_absent.contains(path.as_bytes())
                && is_symlink(&checked_join(top, path.as_bytes())?)?);
        // A rename keeps the text of a code file that moves to another file type.
        let old_path = status.renamed_from().unwrap_or(&path);
        let old = old_bytes.and_then(|b| side_text(old_path, b, old_mode == "120000"));
        let new = new_bytes.and_then(|b| side_text(&path, b, new_link));
        files.push(FileChange {
            path,
            status,
            old,
            new,
            binary,
            mode_changed,
            symlink_changed: symlink_changed(old_mode, new_mode),
            old_link: old_mode == "120000",
            new_link,
            generated: false,
            same_bytes,
        });
    }
    let mut untracked = git(&["ls-files", "--others", "-z"])?;
    // Git treats gitlinks as opaque even when there is no nested repository.
    // Inspect both base and index links, since either can conceal plain files.
    let mut plain_links = HashSet::new();
    // The index listing read above serves again: this reader never writes the index.
    let base_entries = git(&["ls-tree", "-r", "-z", base])?;
    // The index listing has a tag before the mode, such as `H `.
    let index_entries = staged.split(|b| *b == 0).filter_map(|entry| entry.get(2..));
    for entry in base_entries
        .split(|b| *b == 0)
        .chain(index_entries)
        .filter(|b| b.starts_with(b"160000 "))
    {
        let Some(tab) = entry.iter().position(|b| *b == b'\t') else {
            continue;
        };
        let path = &entry[tab + 1..];
        let disk = checked_join(top, path)?;
        if !beyond_symlink(top, path)?
            && plain_directory(&disk)?
            && plain_links.insert(path.to_vec())
        {
            list_plain_files(top, &disk, &mut untracked)?;
        }
    }
    let ignored = rules.ignored(reader, base, &untracked)?;
    let mut listed: HashSet<_> = files.iter().map(|f| f.path.as_bytes().to_vec()).collect();
    for bytes in untracked.split(|b| *b == 0).filter(|b| !b.is_empty()) {
        if ignored.contains(bytes) || !listed.insert(bytes.to_vec()) {
            continue;
        }
        let path = diff_path(bytes)?;
        if path.ends_with('/') {
            let path = path.trim_end_matches('/').to_string();
            let new = gitlink_head(&checked_join(top, path.as_bytes())?);
            files.push(FileChange {
                path,
                status: Status::Added,
                old: None,
                new,
                binary: true,
                mode_changed: false,
                symlink_changed: false,
                old_link: false,
                new_link: false,
                generated: false,
                same_bytes: false,
            });
            continue;
        }
        let data = read_working(top, &path)?;
        let mode_changed = executable(&checked_join(top, path.as_bytes())?)?;
        let new_link = is_symlink(&checked_join(top, path.as_bytes())?)?;
        let binary = data.contains(&0) || std::str::from_utf8(&data).is_err();
        let new = side_text(&path, data, new_link);
        files.push(FileChange {
            path,
            status: Status::Added,
            old: None,
            new,
            binary,
            mode_changed,
            symlink_changed: false,
            old_link: false,
            new_link,
            generated: false,
            same_bytes: false,
        });
    }
    Ok(Diff {
        files,
        base_rule_imports: base_rule_imports(git, base)?,
        base_links: base_links(git, base)?,
        base_paths: base_paths(git, base),
        generated_rename_sources: Default::default(),
    })
}

fn gitlink_head(directory: &Path) -> Option<String> {
    if !own_repository(directory) {
        return None;
    }
    git_line(directory, &["rev-parse", "--verify", "HEAD"])
}

/// Git run in a folder without its own repository, such as an uninitialised
/// submodule, finds the enclosing repository. Its HEAD is not the folder's.
fn own_repository(directory: &Path) -> bool {
    // `--show-cdup` prints nothing only at the top level of a working tree.
    git_line(directory, &["rev-parse", "--show-cdup"]).is_some_and(|up| up.is_empty())
}

fn git_line(directory: &Path, args: &[&str]) -> Option<String> {
    let output = adlc_evidence::git_output(
        adlc_evidence::git_read_command(directory).ok()?.args(args),
        &[],
    )
    .ok()?;
    if !output.status.success() {
        return None;
    }
    String::from_utf8(output.stdout)
        .ok()
        .map(|s| s.trim().into())
}

fn flagged_matches_index(
    reader: &Git,
    path: &[u8],
    blob: Option<(&[u8], &[u8])>,
) -> io::Result<bool> {
    let Some((mode, oid)) = blob else {
        return Ok(false);
    };
    let mode = std::str::from_utf8(mode).map_err(io::Error::other)?;
    let oid = std::str::from_utf8(oid).map_err(io::Error::other)?;
    reader
        .reader
        .flagged_matches_index(&reader.top, path, mode, oid, reader.autocrlf)
        .map_err(io::Error::other)
}

/// Git's stat cache and built-in attributes can declare raw bytes unchanged.
/// Batch-hash the remaining base paths without either, then reuse the raw-byte
/// fallback. No index refresh, attribute conversion or per-file hash process.
fn complete_raw_diff(
    reader: &Git,
    rules: &CommittedRules,
    base: &str,
    raw: &mut Vec<u8>,
    fallback: &mut HashSet<String>,
    sparse_absent: &HashSet<Vec<u8>>,
) -> io::Result<HashMap<String, String>> {
    let mut present = HashSet::new();
    let mut fields = raw.split(|b| *b == 0).filter(|b| !b.is_empty());
    while let Some(header) = fields.next() {
        if let Some(path) = fields.next() {
            present.insert(path.to_vec());
        }
        if header
            .split(|b| *b == b' ')
            .next_back()
            .is_some_and(|s| s.starts_with(b"R"))
            && let Some(path) = fields.next()
        {
            present.insert(path.to_vec());
        }
    }
    let tree = reader.run(&["ls-tree", "-r", "-z", base])?;
    let mut batch = vec![];
    let mut candidates = vec![];
    let mut links = vec![];
    let mut submodule_heads = HashMap::new();
    let mut mismatches = vec![];
    let mut stamps = vec![];
    // Taken before any file is read, so a later write cannot match a stored stamp.
    let started = adlc_base::clock::system_now();
    for entry in tree.split(|b| *b == 0).filter(|b| !b.is_empty()) {
        let tab = entry.iter().position(|b| *b == b'\t').ok_or_else(|| {
            io::Error::other("Invalid base tree entry; repair the clone and retry the diff.")
        })?;
        let header = std::str::from_utf8(&entry[..tab]).map_err(io::Error::other)?;
        let parts: Vec<_> = header.split_whitespace().collect();
        if parts.len() != 3 {
            return Err(io::Error::other(
                "Invalid base tree entry; repair the clone and retry the diff.",
            ));
        }
        let path = &entry[tab + 1..];
        if (present.contains(path) && parts[0] != "160000") || sparse_absent.contains(path) {
            continue;
        }
        if path.contains(&b'\n') || path.contains(&b'\r') {
            return Err(io::Error::other(
                "Cannot batch-hash a tracked path containing a newline. Rename the path without newlines, then retry the diff.",
            ));
        }
        let disk_path = checked_join(&reader.top, path)?;
        let meta = if beyond_symlink(&reader.top, path)? {
            None
        } else {
            match std::fs::symlink_metadata(&disk_path) {
                Ok(meta) => Some(meta),
                Err(e) if e.kind() == io::ErrorKind::NotFound => None,
                Err(e) => return Err(e),
            }
        };
        if parts[0] == "160000" {
            if meta.as_ref().is_some_and(|m| m.is_dir())
                && disk_path.join(".git").exists()
                && own_repository(&disk_path)
            {
                let module = Git::new(&disk_path)?;
                let head = String::from_utf8(module.run(&["rev-parse", "--verify", "HEAD"])?)
                    .map_err(io::Error::other)?;
                let name = String::from_utf8_lossy(path).into_owned();
                let dirty = (!present.contains(path) || fallback.contains(&name))
                    && !read_diff_with(&module, Some("HEAD"))?.files.is_empty();
                if !present.contains(path) && (dirty || head.trim() != parts[2]) {
                    diff_path(path)?;
                    append_raw(raw, parts[0], parts[2], head.trim(), path);
                }
                // A reverted gitlink with dirty contents is still a change,
                // even when the committed-tree fallback supplied its record.
                if dirty {
                    fallback.remove(&name);
                }
                submodule_heads.insert(name, head.trim().to_string());
            }
        } else if let Some(meta) = meta.as_ref().filter(|m| m.is_file()) {
            let stamp = Stamp::of(meta);
            // A hash of another object format is not used.
            if let Some(hash) = stamp
                .and_then(|stamp| cached_hash(&disk_path, stamp))
                .filter(|hash| hash.len() == parts[2].len())
            {
                if hash != parts[2].as_bytes() {
                    mismatches.push((parts[0], parts[2], path));
                }
                continue;
            }
            // Prefixing ./ avoids hash-object's quoted-path syntax even for a
            // filename beginning with a double quote. Newlines are refused above.
            batch.extend_from_slice(b"./");
            batch.extend_from_slice(path);
            batch.push(b'\n');
            candidates.push((parts[0], parts[2], path));
            stamps.push((disk_path, stamp));
        } else if parts[0] == "120000" && meta.is_some_and(|m| m.file_type().is_symlink()) {
            links.push((parts[0], parts[2], path));
        } else {
            let path = diff_path(path)?;
            fallback.insert(path.clone());
            append_raw(raw, parts[0], parts[2], parts[2], path.as_bytes());
        }
    }
    if !links.is_empty() {
        // hash-object follows symlinks. Compare their target bytes against a
        // single batch of base blobs instead, including dangling links.
        let input = links
            .iter()
            .map(|(_, oid, _)| format!("{oid}\n"))
            .collect::<String>();
        let output = reader.run_input(&["cat-file", "--batch"], Some(input.as_bytes()))?;
        let mut remaining = output.as_slice();
        for (mode, oid, path) in links {
            let invalid = || {
                io::Error::other(
                    "Cannot read the base symlink blob; fetch the missing objects, then retry the diff.",
                )
            };
            let end = remaining
                .iter()
                .position(|b| *b == b'\n')
                .ok_or_else(invalid)?;
            let size = std::str::from_utf8(&remaining[..end])
                .ok()
                .and_then(|header| header.split_whitespace().nth(2))
                .and_then(|size| size.parse::<usize>().ok())
                .ok_or_else(invalid)?;
            remaining = &remaining[end + 1..];
            let bytes = remaining.get(..size).ok_or_else(invalid)?;
            let target = std::fs::read_link(checked_join(&reader.top, path)?)?;
            if target.as_os_str().as_encoded_bytes() != bytes {
                let path = diff_path(path)?;
                fallback.insert(path.clone());
                append_raw(raw, mode, oid, oid, path.as_bytes());
            }
            remaining = remaining.get(size + 1..).ok_or_else(invalid)?;
        }
    }
    if !candidates.is_empty() {
        let hashes = reader.run_input(
            &["hash-object", "--no-filters", "--stdin-paths"],
            Some(&batch),
        )?;
        let hashes: Vec<_> = hashes
            .split(|b| *b == b'\n')
            .filter(|b| !b.is_empty())
            .collect();
        if hashes.len() != candidates.len() {
            return Err(io::Error::other(
                "Cannot hash all tracked paths; check the working tree and retry the diff.",
            ));
        }
        for ((candidate, hash), (disk_path, stamp)) in
            candidates.into_iter().zip(hashes).zip(stamps)
        {
            if let Some(stamp) = stamp.filter(|stamp| stamp.settled(started)) {
                cache_hash(disk_path, stamp, hash);
            }
            if hash != candidate.1.as_bytes() {
                mismatches.push(candidate);
            }
        }
    }
    if !mismatches.is_empty() {
        let mut paths = vec![];
        for (_, _, path) in &mismatches {
            paths.extend_from_slice(path);
            paths.push(0);
        }
        let transformed = rules.attributes(&paths)?;
        for (mode, oid, path) in mismatches {
            if !transformed.get(path).is_some_and(|a| a.transformed) {
                if reader.autocrlf && !transformed.get(path).is_some_and(|a| a.binary) {
                    let old = reader.run(&["cat-file", "blob", oid])?;
                    let new = std::fs::read(checked_join(&reader.top, path)?)?;
                    if crlf_checkout(&old, &new) {
                        continue;
                    }
                }
                let path = diff_path(path)?;
                fallback.insert(path.clone());
                append_raw(raw, mode, oid, oid, path.as_bytes());
            }
        }
    }
    Ok(submodule_heads)
}

/// A file's stat fields that change whenever its bytes change. Unix only: the
/// change time cannot be set back by a process, unlike Windows file times.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Stamp {
    dev: u64,
    ino: u64,
    mode: u32,
    size: u64,
    mtime: (i64, i64),
    ctime: (i64, i64),
}

impl Stamp {
    #[cfg(unix)]
    fn of(meta: &std::fs::Metadata) -> Option<Self> {
        use std::os::unix::fs::MetadataExt;
        Some(Self {
            dev: meta.dev(),
            ino: meta.ino(),
            mode: meta.mode(),
            size: meta.size(),
            mtime: (meta.mtime(), meta.mtime_nsec()),
            ctime: (meta.ctime(), meta.ctime_nsec()),
        })
    }

    #[cfg(not(unix))]
    fn of(_: &std::fs::Metadata) -> Option<Self> {
        None
    }

    /// Both times are well before the read started. A coarse file clock then
    /// cannot give a later write the same stamp as the bytes that were hashed.
    fn settled(&self, started: std::time::SystemTime) -> bool {
        let Some(limit) = started
            .checked_sub(SETTLE)
            .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
        else {
            return false;
        };
        let Ok(secs) = i64::try_from(limit.as_secs()) else {
            return false;
        };
        let limit = (secs, i64::from(limit.subsec_nanos()));
        self.mtime < limit && self.ctime < limit
    }
}

const SETTLE: std::time::Duration = std::time::Duration::from_secs(2);
const CACHE_LIMIT: usize = 1 << 20;

type HashCache = HashMap<PathBuf, (Stamp, Vec<u8>)>;

/// Raw blob hashes of tracked files, kept in this process only. A file on disk
/// can be written by the agent, so no stored cache may vouch for a file.
fn hash_cache() -> Option<std::sync::MutexGuard<'static, HashCache>> {
    static CACHE: std::sync::OnceLock<std::sync::Mutex<HashCache>> = std::sync::OnceLock::new();
    // A poisoned cache is not used: every file is hashed again.
    CACHE.get_or_init(Default::default).lock().ok()
}

fn cached_hash(path: &Path, stamp: Stamp) -> Option<Vec<u8>> {
    match hash_cache()?.get(path) {
        Some((stored, hash)) if *stored == stamp => Some(hash.clone()),
        _ => None,
    }
}

fn cache_hash(path: PathBuf, stamp: Stamp, hash: &[u8]) {
    if let Some(mut cache) = hash_cache() {
        if cache.len() >= CACHE_LIMIT {
            cache.clear();
        }
        cache.insert(path, (stamp, hash.to_vec()));
    }
}

fn list_plain_files(top: &Path, directory: &Path, paths: &mut Vec<u8>) -> io::Result<()> {
    for entry in std::fs::read_dir(directory)? {
        let entry = entry?;
        if entry.file_name() == ".git" {
            continue;
        }
        if entry.file_type()?.is_dir() {
            if entry.path().join(".git").exists() {
                append_relative_path(top, &entry.path(), paths)?;
                paths.extend_from_slice(b"/\0");
            } else {
                list_plain_files(top, &entry.path(), paths)?;
            }
        } else {
            append_relative_path(top, &entry.path(), paths)?;
            paths.push(0);
        }
    }
    Ok(())
}

fn is_symlink(path: &Path) -> io::Result<bool> {
    match std::fs::symlink_metadata(path) {
        Ok(meta) => Ok(meta.file_type().is_symlink()),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(false),
        Err(e) => Err(e),
    }
}

fn plain_directory(path: &Path) -> io::Result<bool> {
    match std::fs::symlink_metadata(path) {
        Ok(meta) => Ok(meta.is_dir() && !path.join(".git").exists()),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(false),
        Err(e) => Err(e),
    }
}

fn append_relative_path(top: &Path, path: &Path, paths: &mut Vec<u8>) -> io::Result<()> {
    let relative = path.strip_prefix(top).map_err(io::Error::other)?;
    #[cfg(not(windows))]
    paths.extend_from_slice(relative.as_os_str().as_encoded_bytes());
    #[cfg(windows)]
    paths.extend_from_slice(
        relative
            .to_str()
            .ok_or_else(|| io::Error::other("Cannot read a non-UTF8 path; rename it and retry."))?
            .replace('\\', "/")
            .as_bytes(),
    );
    Ok(())
}

fn diff_path(path: &[u8]) -> io::Result<String> {
    String::from_utf8(path.to_vec()).map_err(|_| {
        io::Error::other(
            "Cannot represent a changed non-UTF8 path. Rename it to UTF-8, then retry the diff.",
        )
    })
}

fn append_raw(raw: &mut Vec<u8>, mode: &str, old: &str, new: &str, path: &[u8]) {
    raw.extend_from_slice(format!(":{mode} {mode} {old} {new} M\0").as_bytes());
    raw.extend_from_slice(path);
    raw.push(0);
}

fn working_mode(top: &Path, path: &str) -> io::Result<&'static str> {
    if beyond_symlink(top, path.as_bytes())? {
        return Ok("000000");
    }
    let path = checked_join(top, path.as_bytes())?;
    match std::fs::symlink_metadata(&path) {
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok("000000"),
        Err(e) => Err(e),
        Ok(meta) if meta.file_type().is_symlink() => Ok("120000"),
        Ok(meta) if meta.is_dir() => Ok("160000"),
        Ok(_) if executable(&path)? => Ok("100755"),
        Ok(_) => Ok("100644"),
    }
}
/// A working-file read failure, kept distinct from repository or base failures.
#[derive(Debug)]
pub struct WorkingFileError {
    pub path: String,
    pub error: io::Error,
    top: PathBuf,
}
impl std::fmt::Display for WorkingFileError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            f,
            "Cannot read {} while collecting git diff in {}: {}. Check this changed path and its permissions, then retry the diff.",
            self.path,
            self.top.display(),
            self.error
        )
    }
}
impl std::error::Error for WorkingFileError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        Some(&self.error)
    }
}
fn read_working(top: &Path, path: &str) -> io::Result<Vec<u8>> {
    read_path(top, path).map_err(|error| {
        io::Error::new(
            error.kind(),
            WorkingFileError {
                path: path.into(),
                error,
                top: top.into(),
            },
        )
    })
}
#[cfg(unix)]
fn executable(path: &Path) -> io::Result<bool> {
    use std::os::unix::fs::PermissionsExt;
    Ok(std::fs::symlink_metadata(path)?.permissions().mode() & 0o111 != 0)
}
#[cfg(not(unix))]
fn executable(_: &Path) -> io::Result<bool> {
    Ok(false)
}
fn read_path(top: &Path, path: &str) -> io::Result<Vec<u8>> {
    if beyond_symlink(top, path.as_bytes())? {
        return Err(io::Error::new(
            io::ErrorKind::NotFound,
            "Git path is beyond a symlinked folder; repair the clone and retry the diff.",
        ));
    }
    let path = checked_join(top, path.as_bytes())?;
    if std::fs::symlink_metadata(&path)?.file_type().is_symlink() {
        // The raw target bytes, as the base blob holds them; never a lossy decode.
        Ok(std::fs::read_link(path)?
            .into_os_string()
            .into_encoded_bytes())
    } else {
        std::fs::read(path)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn checked_join_accepts_normal_nested_paths() {
        let top = Path::new("clone");
        for path in [
            "file.rs",
            "src/nested/file.rs",
            ".github/workflows/check.yml",
        ] {
            assert_eq!(checked_join(top, path.as_bytes()).unwrap(), top.join(path));
        }
    }

    #[test]
    fn checked_join_rejects_escaping_and_reserved_paths() {
        for path in [
            "",
            "../x",
            "a/../../x",
            "/x",
            ".",
            "./x",
            "a/./x",
            "a/.",
            ".git/config",
            "a/.git/config",
            "a/.GiT/config",
        ] {
            let error = checked_join(Path::new("clone"), path.as_bytes()).unwrap_err();
            assert_eq!(error.kind(), io::ErrorKind::InvalidInput, "{path}");
            assert!(error.to_string().contains("repair the clone"), "{path}");
        }
    }

    #[cfg(windows)]
    #[test]
    fn checked_join_rejects_windows_escapes() {
        for path in [
            r"..\x",
            r"a\..\..\x",
            r"a\.\x",
            r"\x",
            r"C:\x",
            r"C:x",
            r"\\server\share\x",
            r"\\?\C:\x",
            r"a\.git\config",
        ] {
            assert!(checked_join(Path::new(r"C:\clone"), path.as_bytes()).is_err());
        }
    }

    #[cfg(unix)]
    #[test]
    fn checked_join_preserves_non_utf8_names() {
        let path = b"src/\xff.rs";
        assert_eq!(
            checked_join(Path::new("clone"), path).unwrap(),
            Path::new("clone").join(os_string(path).unwrap())
        );
    }

    #[cfg(unix)]
    #[test]
    fn stat_cache_skips_settled_files_and_never_hides_a_rewrite() {
        let top = adlc_conformance::fixture::Scratch::temp("stat-cache");
        let git = |args: &[&str]| {
            let config = [
                "-c",
                "user.name=Fixture",
                "-c",
                "user.email=f@example.test",
                "-c",
                "commit.gpgsign=false",
            ];
            adlc_conformance::test_env::git_in(&top, &[&config[..], args].concat()).unwrap();
        };
        git(&["init", "--quiet"]);
        std::fs::write(top.join("a.rs"), "aaaa\n").unwrap();
        std::fs::write(top.join("b.rs"), "bbbb\n").unwrap();
        git(&["add", "."]);
        git(&["commit", "--quiet", "-m", "base"]);
        let clock = adlc_base::clock::Manual::new();
        let _clock = clock.install();
        // Every base path is a candidate when the raw diff lists none.
        let scan = || {
            let reader = Git::new(&top).unwrap();
            let rules = CommittedRules::new(&reader, "HEAD").unwrap();
            let mut fallback = HashSet::new();
            complete_raw_diff(
                &reader,
                &rules,
                "HEAD",
                &mut vec![],
                &mut fallback,
                &HashSet::new(),
            )
            .unwrap();
            fallback
        };
        let stamp = |name: &str| {
            let path = absolute_top(&top).unwrap().join(name);
            (
                path.clone(),
                Stamp::of(&std::fs::symlink_metadata(path).unwrap()).unwrap(),
            )
        };
        let (a, a_stamp) = stamp("a.rs");
        let (b, b_stamp) = stamp("b.rs");
        // Anchor the manual clock to the files, so real time before the test cannot
        // move their stamps out of the settle window.
        let latest = [a_stamp, b_stamp]
            .into_iter()
            .flat_map(|stamp| [stamp.mtime, stamp.ctime])
            .max()
            .unwrap();
        let latest =
            std::time::UNIX_EPOCH + std::time::Duration::new(latest.0 as u64, latest.1 as u32);
        clock.set_system(latest);
        // A file written within the settle time is not stored.
        assert!(scan().is_empty());
        assert!(cached_hash(&a, a_stamp).is_none());
        clock.advance(SETTLE + std::time::Duration::from_millis(100));
        assert!(scan().is_empty());
        assert!(cached_hash(&a, a_stamp).is_some());
        // A stored hash under a matching stamp is used as is.
        cache_hash(b, b_stamp, &[b'0'; 40]);
        assert_eq!(scan(), HashSet::from(["b.rs".to_string()]));
        // A same-size rewrite with its modified time put back gets a new stamp.
        let modified = std::fs::metadata(&a).unwrap().modified().unwrap();
        std::fs::write(&a, "AAAA\n").unwrap();
        std::fs::File::options()
            .write(true)
            .open(&a)
            .unwrap()
            .set_modified(modified)
            .unwrap();
        assert_ne!(stamp("a.rs").1, a_stamp);
        assert!(scan().contains("a.rs"));
    }
}
