use crate::{Error, EvidenceKind, EvidenceRef, Signer, git, sha, sign};
use std::collections::BTreeMap;
use std::path::Path;

fn contains_known(value: &serde_json::Value, known: &[&str]) -> bool {
    let matches = |text: &str| {
        known
            .iter()
            .any(|secret| !secret.is_empty() && text.contains(secret))
    };
    match value {
        serde_json::Value::String(text) => matches(text),
        serde_json::Value::Array(items) => items.iter().any(|item| contains_known(item, known)),
        serde_json::Value::Object(fields) => fields
            .iter()
            .any(|(key, value)| matches(key) || contains_known(value, known)),
        _ => false,
    }
}

/// Checks that usage bytes are canonical JSON and safe to store without changing them.
pub fn usage_bytes_safe(bytes: &[u8], known: &[&str]) -> bool {
    let Ok(text) = std::str::from_utf8(bytes) else {
        return false;
    };
    let Ok(value) = serde_json::from_str::<serde_json::Value>(text) else {
        return false;
    };
    if !value.is_object()
        || value["schema"] != "adlc.usage/1"
        || serde_json::to_string(&value).ok().as_deref() != Some(text)
        || contains_known(&value, known)
        || crate::scrub(text, known) != text
    {
        return false;
    }
    known
        .iter()
        .filter(|secret| !secret.is_empty())
        .all(|secret| {
            let Ok(escaped) = serde_json::to_string(secret) else {
                return false;
            };
            !text.contains(secret) && !text.contains(&escaped[1..escaped.len() - 1])
        })
}

/// Result of checking usage evidence against local objects.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum UsageCheck {
    NoEntries,
    NotChecked,
    Checked,
}

/// Distinguishes an absent or mismatched blob from other verification errors.
#[derive(Debug)]
pub enum UsageError {
    Missing(Error),
    Mismatch(Error),
    Other(Error),
}

impl From<Error> for UsageError {
    fn from(error: Error) -> Self {
        Self::Other(error)
    }
}

impl std::fmt::Display for UsageError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Missing(e) | Self::Mismatch(e) | Self::Other(e) => e.fmt(f),
        }
    }
}
impl std::error::Error for UsageError {}

fn usage_error(reference: &str, message: &str) -> Error {
    Error::new(
        message,
        format!(
            "Restore the evidence ref {reference} from the remote with git fetch, or re-run the close, then verify again."
        ),
    )
}

fn lower_hex(text: &str) -> bool {
    text.len() == 64
        && text
            .bytes()
            .all(|b| b.is_ascii_digit() || matches!(b, b'a'..=b'f'))
}

/// Reads and checks usage evidence locally, without fetching or changing refs.
pub fn check_usage(repo: &Path, ticket: &str) -> Result<UsageCheck, UsageError> {
    let entries = crate::read_chain(repo, ticket)?;
    check_usage_entries(repo, ticket, &entries)
}

/// Checks the same captured statement bytes used for a chain report.
pub fn check_usage_entries(
    repo: &Path,
    ticket: &str,
    entries: &[(String, Vec<u8>)],
) -> Result<UsageCheck, UsageError> {
    let mut digests = Vec::new();
    for (commit, bytes) in entries {
        let statement = crate::statement::decode(commit, bytes)?;
        for entry in statement
            .predicate
            .evidence
            .into_iter()
            .filter(|e| e.name == "usage")
        {
            let hex = entry.digest.strip_prefix("sha256:").filter(|hex| lower_hex(hex)).ok_or_else(|| Error::new(
                "The usage evidence digest is malformed.",
                "Restore the original certificate ref or re-run the close, then verify again.",
            ))?;
            digests.push(hex.to_owned());
        }
    }
    if digests.is_empty() {
        return Ok(UsageCheck::NoEntries);
    }
    let reference = git::reference(&format!("evidence/{}", sha::shard(ticket)), ticket)?;
    if !usage_ref_exists(repo, &reference)? {
        return Ok(UsageCheck::NotChecked);
    }
    let (commit, blobs) = usage_tree(repo, &reference, &digests)?;
    let bad = || usage_error(&reference, "The usage evidence ref or tree is invalid.");
    for hex in digests {
        let missing = || {
            usage_error(
                &reference,
                &format!("The usage evidence blob sha256:{hex} is missing."),
            )
        };
        let oid = blobs
            .get(hex.as_str())
            .ok_or_else(|| UsageError::Missing(missing()))?;
        let lookup = git::output(
            repo,
            &[
                "rev-parse",
                "--verify",
                "--end-of-options",
                &format!("{commit}:sha256/{hex}"),
            ],
            &[],
        )?;
        if !lookup.status.success() || String::from_utf8_lossy(&lookup.stdout).trim() != *oid {
            return Err(bad().into());
        }
        let blob = git::output(repo, &["cat-file", "blob", oid], &[])?;
        if !blob.status.success() {
            return Err(UsageError::Missing(missing()));
        }
        if sha::hex(&blob.stdout) != hex {
            return Err(UsageError::Mismatch(usage_error(
                &reference,
                &format!("The usage evidence blob sha256:{hex} does not match."),
            )));
        }
    }
    Ok(UsageCheck::Checked)
}

/// Reads and checks the evidence tree. It names each blob and its object id.
fn usage_tree(
    repo: &Path,
    reference: &str,
    digests: &[String],
) -> Result<(String, BTreeMap<String, String>), UsageError> {
    let bad = || usage_error(reference, "The usage evidence ref or tree is invalid.");
    let commit = git::resolve(repo, reference)?.ok_or_else(bad)?;
    let kind = git::output(repo, &["cat-file", "-t", &commit], &[])?;
    if !kind.status.success() || kind.stdout != b"commit\n" {
        return Err(bad().into());
    }
    let root = git::output(repo, &["ls-tree", "-z", &commit], &[])?;
    if !root.status.success() {
        return Err(bad().into());
    }
    let root_entries: Vec<_> = root
        .stdout
        .split(|b| *b == 0)
        .filter(|s| !s.is_empty())
        .collect();
    if root_entries.len() != 1 {
        return Err(bad().into());
    }
    let root_entry = root_entries[0];
    let Some(subtree_oid) = root_entry
        .strip_prefix(b"040000 tree ")
        .and_then(|rest| rest.strip_suffix(b"\tsha256"))
        .and_then(|oid| std::str::from_utf8(oid).ok())
    else {
        return Err(bad().into());
    };
    let root_tree = git::text(
        repo,
        &[
            "rev-parse",
            "--verify",
            "--end-of-options",
            &format!("{commit}^{{tree}}"),
        ],
        &[],
    )
    .map_err(|_| bad())?;
    if !canonical_tree(repo, &root_tree, &[("40000", "sha256", subtree_oid)])? {
        return Err(bad().into());
    }
    let subtree = git::output(repo, &["ls-tree", "-z", subtree_oid], &[])?;
    if !subtree.status.success() {
        return Err(bad().into());
    }
    let mut blobs = BTreeMap::new();
    for entry in subtree.stdout.split(|b| *b == 0).filter(|s| !s.is_empty()) {
        let Some(tab) = entry.iter().position(|b| *b == b'\t') else {
            return Err(bad().into());
        };
        let (meta, name) = (&entry[..tab], &entry[tab + 1..]);
        let Some(oid) = meta.strip_prefix(b"100644 blob ") else {
            return Err(bad().into());
        };
        let (Ok(name), Ok(oid)) = (std::str::from_utf8(name), std::str::from_utf8(oid)) else {
            return Err(bad().into());
        };
        if !lower_hex(name) || blobs.contains_key(name) {
            return Err(bad().into());
        }
        blobs.insert(name, oid);
    }
    let parsed: Vec<_> = blobs
        .iter()
        .map(|(name, oid)| ("100644", *name, *oid))
        .collect();
    if !canonical_tree(repo, subtree_oid, &parsed)? {
        return Err(bad().into());
    }
    for (name, oid) in &blobs {
        let kind = git::output(repo, &["cat-file", "-t", oid], &[])?;
        if !kind.status.success() {
            if digests.iter().any(|hex| hex == name) {
                return Err(UsageError::Missing(usage_error(
                    reference,
                    &format!("The usage evidence blob sha256:{name} is missing."),
                )));
            }
            return Err(bad().into());
        }
        if kind.stdout != b"blob\n" {
            return Err(bad().into());
        }
    }
    let blobs = blobs
        .into_iter()
        .map(|(name, oid)| (name.to_owned(), oid.to_owned()))
        .collect();
    Ok((commit, blobs))
}

/// Usage blobs are small; a larger blob is other evidence and is not read.
const USAGE_BLOB_LIMIT: u64 = 1024 * 1024;

/// Names each usage blob on the local evidence ref that no `usage` entry of
/// the chain references, as `sha256:<hex>`. A chain whose closing statement
/// was removed leaves its usage blob behind. An absent ref names none.
pub fn unreferenced_usage(
    repo: &Path,
    ticket: &str,
    entries: &[(String, Vec<u8>)],
) -> Result<Vec<String>, UsageError> {
    let mut digests = Vec::new();
    for (commit, bytes) in entries {
        let statement = crate::statement::decode(commit, bytes)?;
        digests.extend(
            statement
                .predicate
                .evidence
                .into_iter()
                .filter(|e| e.name == "usage")
                .filter_map(|e| e.digest.strip_prefix("sha256:").map(str::to_owned)),
        );
    }
    let reference = git::reference(&format!("evidence/{}", sha::shard(ticket)), ticket)?;
    if !usage_ref_exists(repo, &reference)? {
        return Ok(Vec::new());
    }
    let (_, blobs) = usage_tree(repo, &reference, &digests)?;
    let bad = || usage_error(&reference, "The usage evidence ref or tree is invalid.");
    let mut unreferenced = Vec::new();
    for (name, oid) in blobs {
        if digests.contains(&name) {
            continue;
        }
        let size = git::text(repo, &["cat-file", "-s", &oid], &[]).map_err(|_| bad())?;
        if size.trim().parse::<u64>().map_err(|_| bad())? > USAGE_BLOB_LIMIT {
            continue;
        }
        let blob = git::output(repo, &["cat-file", "blob", &oid], &[])?;
        if !blob.status.success() {
            return Err(bad().into());
        }
        let usage = serde_json::from_slice::<serde_json::Value>(&blob.stdout)
            .is_ok_and(|value| value.is_object() && value["schema"] == "adlc.usage/1");
        if usage {
            unreferenced.push(format!("sha256:{name}"));
        }
    }
    Ok(unreferenced)
}

/// Rebuilds a tree from parsed entries in git order and compares object ids.
/// `hash-object` without `-w` computes the id only; it writes nothing.
fn canonical_tree(repo: &Path, tree: &str, entries: &[(&str, &str, &str)]) -> Result<bool, Error> {
    let mut sorted = entries.to_vec();
    // Every entry here is a blob or the single root tree, so plain name order is git order.
    sorted.sort_by(|a, b| a.1.cmp(b.1));
    let mut bytes = Vec::new();
    for (mode, name, oid) in sorted {
        bytes.extend_from_slice(format!("{mode} {name}\0").as_bytes());
        if oid.len() % 2 != 0 {
            return Ok(false);
        }
        for pair in oid.as_bytes().chunks_exact(2) {
            let Some(byte) = std::str::from_utf8(pair)
                .ok()
                .and_then(|pair| u8::from_str_radix(pair, 16).ok())
            else {
                return Ok(false);
            };
            bytes.push(byte);
        }
    }
    let mut command = crate::git_read_command(repo)?;
    command.args(["hash-object", "-t", "tree", "--no-filters", "--stdin"]);
    let out = crate::git_output(&mut command, &bytes).map_err(|e| {
        Error::new(
            format!("Cannot run git: {e}."),
            "Check that git is installed, then retry.",
        )
    })?;
    Ok(out.status.success() && String::from_utf8_lossy(&out.stdout).trim() == tree)
}

fn usage_ref_exists(repo: &Path, reference: &str) -> Result<bool, Error> {
    let out = git::output(repo, &["show-ref", "--exists", reference], &[])?;
    match out.status.code() {
        Some(0) => Ok(true),
        Some(2) => Ok(false),
        Some(129) => usage_ref_exists_older_git(repo, reference),
        _ => Err(usage_error(
            reference,
            "Cannot read the usage evidence ref.",
        )),
    }
}

// Git before show-ref --exists needs both the ref listing and on-disk checks:
// the listing alone silently skips broken loose refs.
fn usage_ref_exists_older_git(repo: &Path, reference: &str) -> Result<bool, Error> {
    let bad = || usage_error(reference, "Cannot read the usage evidence ref.");
    let out = git::output(
        repo,
        &["for-each-ref", "--format=%(refname)", reference],
        &[],
    )?;
    if !out.status.success() || !out.stderr.is_empty() {
        return Err(bad());
    }
    if String::from_utf8_lossy(&out.stdout)
        .lines()
        .any(|line| line == reference)
    {
        return Ok(true);
    }
    let path = git::text(repo, &["rev-parse", "--git-path", reference], &[])?;
    match std::fs::symlink_metadata(repo.join(path)) {
        Ok(_) => return Ok(true),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
        Err(_) => return Err(bad()),
    }
    let path = git::text(repo, &["rev-parse", "--git-path", "packed-refs"], &[])?;
    match std::fs::read_to_string(repo.join(path)) {
        Ok(text) => Ok(text.lines().any(|line| {
            line.split_once(' ')
                .is_some_and(|(_, name)| name == reference)
        })),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(false),
        Err(_) => Err(bad()),
    }
}

/// Stores raw bytes by SHA-256, retaining existing files. Diff copies are refused.
pub fn put_evidence(
    repo: &Path,
    ticket: &str,
    kind: EvidenceKind,
    bytes: &[u8],
) -> Result<EvidenceRef, Error> {
    // One entry is one local write: its git writes share one read of the settings.
    crate::memo::reuse_writes(|| put_evidence_once(repo, ticket, kind, bytes))
}

fn put_evidence_once(
    repo: &Path,
    ticket: &str,
    kind: EvidenceKind,
    bytes: &[u8],
) -> Result<EvidenceRef, Error> {
    let known = crate::scrub::known_from_env();
    let known: Vec<_> = known.iter().map(String::as_str).collect();
    let scrubbed;
    let bytes = if matches!(kind, EvidenceKind::Screenshot) {
        if known.iter().any(|secret| {
            bytes
                .windows(secret.len())
                .any(|part| part == secret.as_bytes())
        }) {
            return Err(Error::new(
                "The screenshot contains a known secret value.",
                "Remove the secret from the image, then submit the screenshot again.",
            ));
        }
        bytes
    } else {
        let text = std::str::from_utf8(bytes).map_err(|_| {
            Error::new(
                "Text evidence must be UTF-8.",
                "Encode the evidence as UTF-8, then submit it again.",
            )
        })?;
        scrubbed = crate::scrub(text, &known);
        scrubbed.as_bytes()
    };
    if bytes
        .split(|b| *b == b'\n')
        .any(|line| line.starts_with(b"diff --git "))
    {
        return Err(Error::new(
            "Raw evidence must not contain a diff copy.",
            "Name the reviewed commits instead of storing their diff, then retry.",
        ));
    }
    let reference = git::reference(&format!("evidence/{}", sha::shard(ticket)), ticket)?;
    let old = git::resolve(repo, &reference)?;
    let hex = sha::hex(bytes);
    let name = match kind {
        EvidenceKind::ReviewPacket => "review-packet",
        EvidenceKind::ReviewerAnswer => "reviewer-answer",
        EvidenceKind::Transcript => "transcript",
        EvidenceKind::Screenshot => "screenshot",
        EvidenceKind::TestOutput => "test-output",
        EvidenceKind::Lesson => "lesson",
    };
    let result = EvidenceRef {
        name: name.into(),
        digest: format!("sha256:{hex}"),
    };
    let mut files = BTreeMap::new();
    if let Some(old) = &old {
        let listing = evidence_listing(repo, old)?;
        for line in listing.lines() {
            let Some((meta, name)) = line.split_once('\t') else {
                return Err(bad_tree());
            };
            let Some(blob) = meta.strip_prefix("100644 blob ") else {
                return Err(bad_tree());
            };
            if name.len() != 64 || !name.bytes().all(|b| b.is_ascii_hexdigit()) {
                return Err(bad_tree());
            }
            files.insert(name.to_string(), blob.to_string());
        }
    }
    if files.contains_key(&hex) {
        return Ok(result);
    }
    files.insert(hex, git::blob(repo, bytes)?);
    let mut listing = String::new();
    for (name, blob) in files {
        listing.push_str(&format!("100644 blob {blob}\t{name}\0"));
    }
    let subtree = git::tree(repo, listing.as_bytes())?;
    let tree = git::tree(repo, format!("040000 tree {subtree}\tsha256\0").as_bytes())?;
    let commit = sign::commit(
        repo,
        &tree,
        old.as_deref(),
        "Store raw evidence",
        &Signer::Unsigned,
        "run",
        None,
        None,
    )?;
    git::update(repo, &reference, &commit, old.as_deref())?;
    Ok(result)
}

/// The `sha256` folder of the evidence commit `old`, as `git ls-tree <old>:sha256` prints it.
/// The two reads below name their objects by full id, so the request's object batch answers
/// them. Any other shape runs that git command, which names the problem.
fn evidence_listing(repo: &Path, old: &str) -> Result<String, Error> {
    let read = |args: &[&str]| {
        crate::memo::reuse_object_output(repo, args, || git::uncached(repo, args, &[]))
    };
    let entry = read(&["ls-tree", "-z", old, "--", "sha256"])?;
    let folder = entry
        .strip_suffix(b"\tsha256\0")
        .and_then(|meta| meta.strip_prefix(b"040000 tree "))
        .and_then(|id| std::str::from_utf8(id).ok())
        .filter(|id| crate::object_id(id));
    let Some(folder) = folder else {
        return git::text(repo, &["ls-tree", &format!("{old}:sha256")], &[]);
    };
    let mut listing = String::new();
    for line in read(&["ls-tree", "-z", folder])?.split(|b| *b == 0) {
        if line.is_empty() {
            continue;
        }
        let line = std::str::from_utf8(line).map_err(|_| bad_tree())?;
        listing.push_str(line);
        listing.push('\n');
    }
    Ok(listing)
}

fn bad_tree() -> Error {
    Error::new(
        "The evidence tree has an unexpected entry.",
        "Restore the original evidence ref, then retry.",
    )
}

/// Pins the reviewed commit without altering the current branch.
pub fn set_reviewed(repo: &Path, ticket: &str, commit: &str) -> Result<(), Error> {
    let reference = git::reference("reviewed", ticket)?;
    let old = git::resolve(repo, &reference)?;
    let commit = git::text(
        repo,
        &[
            "rev-parse",
            "--verify",
            "--end-of-options",
            &format!("{commit}^{{commit}}"),
        ],
        &[],
    )?;
    git::update(repo, &reference, &commit, old.as_deref())
}

pub(crate) fn refs(ticket: &str) -> Result<Vec<String>, Error> {
    [
        git::reference("cert", ticket),
        git::reference("reviewed", ticket),
        git::reference(&format!("evidence/{}", sha::shard(ticket)), ticket),
    ]
    .into_iter()
    .collect()
}

/// Where origin holds a run's published refs (contract §9.1).
///
/// Local refs always stay under `refs/adlc/`. Only the name on origin changes.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Namespace {
    /// `refs/adlc/<kind>/…` on origin.
    #[default]
    Adlc,
    /// The branch mirror `refs/heads/adlc/<kind>/…` on origin.
    Branches,
}

impl Namespace {
    /// The name on origin for the local ref `local`, which starts with `refs/adlc/`.
    pub fn remote_name(self, local: &str) -> String {
        match self {
            Self::Adlc => local.to_owned(),
            Self::Branches => mirror_name(local),
        }
    }
}

/// The branch mirror name of a `refs/adlc/` ref: `refs/heads/adlc/…`.
pub fn mirror_name(local: &str) -> String {
    format!(
        "refs/heads/{}",
        local.strip_prefix("refs/").unwrap_or(local)
    )
}

/// Whether the branch `branch`, a short name such as `adlc/work`, lies inside
/// the branch mirror `refs/heads/adlc/*`. A run on that branch cannot publish
/// to the mirror, because its own branch would share the namespace.
pub fn in_branch_mirror(branch: &str) -> bool {
    branch == "adlc" || branch.starts_with("adlc/")
}

/// The folders of `refs/adlc/*` refs that adlc-next can publish to the branch mirror.
pub const MIRROR_KINDS: &[&str] = &[
    "cert",
    "countersign",
    "evidence",
    "grants",
    "probe",
    "record",
    "remote",
    "review-snapshots",
    "reviewed",
    "signer",
];

/// Whether `branch` clashes in Git with a branch-mirror ref, because Git cannot hold
/// both `refs/heads/<branch>` and a mirrored evidence ref below the same name.
pub fn mirror_clash(branch: &str) -> bool {
    if branch == "adlc" {
        return true;
    }
    branch
        .strip_prefix("adlc/")
        .and_then(|rest| rest.split('/').next())
        .is_some_and(|kind| MIRROR_KINDS.contains(&kind))
}

/// Reads the run's existing publication refs and their local object ids, live. Callers
/// compare two snapshots to find refs that another process created, so a kept ref answer
/// ([`crate::reuse_ref`]) must not stand in.
pub fn local_refs(repo: &Path, ticket: &str) -> Result<Vec<(String, String)>, Error> {
    let names = refs(ticket)?;
    let oids = git::resolve_live_refs(repo, &names)?;
    Ok(found_refs(names, oids))
}

/// [`local_refs`] with a new read on every call, also inside a request. A failed `start`
/// compares two such snapshots to find the refs that it created: a git process that the
/// request started, such as a stuck read, can create a ref without a ref change of its own.
pub fn local_refs_live(repo: &Path, ticket: &str) -> Result<Vec<(String, String)>, Error> {
    let names = refs(ticket)?;
    let oids = git::read_live_refs(repo, &names)?;
    Ok(found_refs(names, oids))
}

fn found_refs(names: Vec<String>, oids: Vec<Option<String>>) -> Vec<(String, String)> {
    names
        .into_iter()
        .zip(oids)
        .filter_map(|(reference, oid)| Some((reference, oid?)))
        .collect()
}

/// Removes refs created since the snapshot, only while they still have the observed object ids.
pub fn remove_created_refs(
    repo: &Path,
    ticket: &str,
    before: &[(String, String)],
    seen: &[(String, String)],
) -> Result<(), Error> {
    let allowed = refs(ticket)?;
    if seen.iter().any(|(name, oid)| {
        !allowed.contains(name) || !crate::object_id(oid) || oid.bytes().all(|b| b == b'0')
    }) {
        return Err(Error::new(
            "A ref or object id is not a valid ticket evidence snapshot.",
            "Read the ticket's local refs, then retry cleanup.",
        ));
    }
    let mut failure: Option<Error> = None;
    for (name, oid) in seen {
        if before.iter().any(|(old, _)| old == name) {
            continue;
        }
        let plain = match git::output(repo, &["symbolic-ref", "--quiet", name], &[]) {
            Ok(out) if out.status.success() => Err(Error::new(
                format!("Cannot remove symbolic ref {name}."),
                "Inspect the symbolic ref and its target before cleaning it up.",
            )),
            Ok(out) if out.status.code() == Some(1) => Ok(()),
            Ok(out) => Err(Error::new(
                format!(
                    "Cannot check ref {name}: {}",
                    String::from_utf8_lossy(&out.stderr).trim()
                ),
                "Check the repository and ref, then retry cleanup.",
            )),
            Err(error) => Err(Error::new(
                format!("Cannot check ref {name}: {}", error.message),
                error.next,
            )),
        };
        let result = plain.and_then(|()| {
            git::run(repo, &["update-ref", "--no-deref", "-d", name, oid], &[]).map(|_| ())
        });
        if let Err(error) = result {
            if let Some(previous) = &mut failure {
                previous.message.push_str(&format!(" {}", error.message));
            } else {
                failure = Some(error);
            }
        }
    }
    failure.map_or(Ok(()), Err)
}

/// Returns the run's publication refs to `before`, a [`local_refs_live`] snapshot, in one
/// transaction. Each ref moves only while it still has its object id in `seen`. A ref that
/// `before` does not hold is deleted.
pub(crate) fn restore_refs(
    repo: &Path,
    ticket: &str,
    before: &[(String, String)],
    seen: &[(String, String)],
) -> Result<(), Error> {
    let mut input = String::new();
    for name in refs(ticket)? {
        let old = before.iter().find(|(r, _)| *r == name).map(|(_, o)| o);
        let now = seen.iter().find(|(r, _)| *r == name).map(|(_, o)| o);
        match (old, now) {
            (old, now) if old == now => {}
            (Some(old), Some(now)) => input.push_str(&format!("update {name} {old} {now}\n")),
            (Some(old), None) => input.push_str(&format!("create {name} {old}\n")),
            (None, Some(now)) => input.push_str(&format!("delete {name} {now}\n")),
            (None, None) => {}
        }
    }
    if input.is_empty() {
        return Ok(());
    }
    let result = git::run(repo, &["update-ref", "--stdin"], input.as_bytes()).map(|_| ());
    // Ref answers that the request kept are stale now.
    crate::memo::reset_request_reads();
    result
}

/// Publishes the run's differing refs once. Local-only repositories need no push.
pub fn publish(repo: &Path, ticket: &str) -> Result<(), Error> {
    publish_to(repo, ticket, Namespace::Adlc).map(|_| ())
}

/// Publishes the run's differing refs once, under `namespace` on origin. Returns the local
/// evidence refs and their object ids that the publication read.
pub fn publish_to(
    repo: &Path,
    ticket: &str,
    namespace: Namespace,
) -> Result<Vec<(String, String)>, Error> {
    let publisher = crate::program::Publisher::new(repo)?;
    publish_with(repo, ticket, None, namespace, &publisher)
        .map(|(_, local)| local)
        .map_err(PublishError::into_error)
}

pub(crate) enum PublishError {
    Preparation(Error),
    Push { error: Error, specs: Vec<String> },
    BranchConflict(Error),
    AncestryCheck(Error),
}

impl PublishError {
    fn into_error(self) -> Error {
        match self {
            Self::Preparation(error)
            | Self::Push { error, .. }
            | Self::BranchConflict(error)
            | Self::AncestryCheck(error) => error,
        }
    }
}

impl From<Error> for PublishError {
    fn from(error: Error) -> Self {
        Self::Preparation(error)
    }
}

/// What the closing publication did with the run's branch.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum ClosingBranch {
    /// The publication left the branch out: no branch, or origin's default branch.
    Left,
    /// The branch is at the certified commit on origin.
    Certified,
    /// Origin's branch held an update merge. ADLC pushed this merge of the certified
    /// commit and that update merge (contract §9.3, "The run branch").
    Merged(String),
}

/// Returns what the closing publication did with the run's branch, and the local evidence
/// refs and their object ids that it read.
pub(crate) fn publish_with(
    repo: &Path,
    ticket: &str,
    branch: Option<(&str, &str)>,
    namespace: Namespace,
    publisher: &crate::program::Publisher,
) -> Result<(ClosingBranch, Vec<(String, String)>), PublishError> {
    if !publisher.has_origin()? {
        return Ok((ClosingBranch::Left, Vec::new()));
    }
    let local = local_refs(repo, ticket)?;
    if local.is_empty() {
        return Ok((ClosingBranch::Left, local));
    }
    // ls-remote origin reads the fetch URL, which may not be the push target.
    let (destinations, _) = push_destinations(publisher, "origin")?;
    let branch = match branch {
        Some((name, oid)) if !is_default_branch(repo, name, &destinations, publisher)? => {
            Some((name, oid, format!("refs/heads/{name}")))
        }
        _ => None,
    };
    let mut differing = std::collections::BTreeSet::new();
    let mut branch_differs = false;
    let mut update_merges = std::collections::BTreeSet::new();
    let names: Vec<String> = local
        .iter()
        .map(|(reference, _)| namespace.remote_name(reference))
        .collect();
    for destination in destinations.lines() {
        let mut refs: Vec<_> = names.iter().map(String::as_str).collect();
        if let Some((_, _, reference)) = &branch {
            refs.push(reference);
        }
        let listing = ls_remote(publisher, destination, "--refs", &refs)?;
        let listing: BTreeMap<_, _> = listing
            .lines()
            .filter_map(|line| line.split_once('\t'))
            .map(|(oid, reference)| (reference, oid))
            .collect();
        if let Some((name, certified, reference)) = &branch {
            match origin_branch(
                repo,
                publisher,
                destination,
                name,
                certified,
                listing.get(reference.as_str()).copied(),
                "certified",
            )? {
                OriginBranch::Behind => branch_differs = true,
                OriginBranch::Current => {}
                OriginBranch::UpdateMerge(tip) => {
                    update_merges.insert(tip);
                }
            }
        }
        for ((reference, oid), name) in local.iter().zip(&names) {
            let found = listing.get(name.as_str()).copied();
            if found != Some(oid.as_str()) {
                if namespace == Namespace::Branches {
                    mirror_fast_forward(repo, reference, name, oid, found)?;
                }
                differing.insert(reference.as_str());
            }
        }
    }
    let mut specs: Vec<_> = local
        .iter()
        .zip(&names)
        .filter(|((reference, _), _)| differing.contains(reference.as_str()))
        .map(|((reference, _), name)| format!("{reference}:{name}"))
        .collect();
    let mut outcome = match &branch {
        Some(_) => ClosingBranch::Certified,
        None => ClosingBranch::Left,
    };
    if let Some((name, certified, reference)) = &branch {
        // An update merge on origin joins the certified commit in a merge that ADLC writes,
        // so the push stays a fast-forward and keeps the person's update.
        let tips: Vec<&String> = update_merges.iter().collect();
        match tips.as_slice() {
            [] if branch_differs => specs.push(format!("{certified}:{reference}")),
            [] => {}
            [tip] => {
                let merged = merge_certified(repo, certified, tip)
                    .map_err(PublishError::Preparation)?
                    .ok_or_else(|| {
                        PublishError::BranchConflict(Error::new(
                            format!(
                                "origin's `{name}` is at the update merge `{tip}`, which conflicts with the certified commit `{certified}`. Publication pushed nothing."
                            ),
                            format!(
                                "Ask the owner to resolve the conflict by hand: merge origin's `{name}` into the run's branch, or replace origin's `{name}` with the certified commit. Then retry done."
                            ),
                        ))
                    })?;
                specs.push(format!("{merged}:{reference}"));
                outcome = ClosingBranch::Merged(merged);
            }
            _ => {
                return Err(PublishError::BranchConflict(Error::new(
                    format!(
                        "origin's push URLs hold different update merges of `{name}`, so ADLC cannot choose one."
                    ),
                    format!(
                        "Ask the owner to bring every push URL of origin to the same `{name}`, then retry done."
                    ),
                )));
            }
        }
    }
    if !specs.is_empty() {
        push_specs(publisher, "origin", &specs)
            .map_err(|error| PublishError::Push { error, specs })?;
    }
    Ok((outcome, local))
}

/// ADLC only fast-forwards a branch mirror. A mirror that the local ref
/// does not contain refuses with a next action, before anything is pushed.
fn mirror_fast_forward(
    repo: &Path,
    local: &str,
    mirror: &str,
    head: &str,
    remote: Option<&str>,
) -> Result<(), PublishError> {
    let Some(oid) = remote else { return Ok(()) };
    let out = git::output(
        repo,
        &["merge-base", "--is-ancestor", "--end-of-options", oid, head],
        &[],
    )
    .map_err(|error| mirror_ancestry_error(mirror, &error.message))?;
    match out.status.code() {
        Some(0) => Ok(()),
        Some(1) => Err(PublishError::BranchConflict(Error::new(
            format!(
                "origin's branch mirror `{mirror}` is at `{oid}`, which the local `{local}` at `{head}` does not contain. ADLC only fast-forwards a branch mirror and never forces it."
            ),
            format!(
                "Check who moved `{mirror}`. If its commits are obsolete, ask the owner to delete it with `git push origin :{mirror}`, then retry the operation."
            ),
        ))),
        _ => Err(mirror_ancestry_error(
            mirror,
            String::from_utf8_lossy(&out.stderr).trim(),
        )),
    }
}

fn mirror_ancestry_error(mirror: &str, detail: &str) -> PublishError {
    PublishError::AncestryCheck(Error::new(
        format!(
            "Could not check whether the local evidence contains origin's branch mirror `{mirror}`: {detail}."
        ),
        format!("Fetch `{mirror}` from origin, then retry the operation."),
    ))
}

/// What origin's run branch holds, compared with the commit `head` that ADLC would push.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum OriginBranch {
    /// Origin has no such branch, or `head` continues it: a fast-forward push.
    Behind,
    /// Origin's branch is at `head`.
    Current,
    /// Origin's branch is an update merge of origin's default branch into commits that `head`
    /// holds (contract §9.1, "Update merges"). It holds the tip.
    UpdateMerge(String),
}

/// Reads origin's branch at `destination` against `head`. A tip that `head` does not contain
/// is an update merge, or a refusal that names a rewritten branch.
pub(crate) fn origin_branch(
    repo: &Path,
    publisher: &crate::program::Publisher,
    destination: &str,
    branch: &str,
    head: &str,
    remote: Option<&str>,
    kind: &str,
) -> Result<OriginBranch, PublishError> {
    let Some(oid) = remote else {
        return Ok(OriginBranch::Behind);
    };
    if oid == head {
        return Ok(OriginBranch::Current);
    }
    let checked = |error: Error| ancestry_error(branch, &error.message, kind);
    // A tip that HEAD holds is local: the common fast-forward reads nothing more from origin.
    let local = git::resolve(repo, &format!("{oid}^{{commit}}"))
        .ok()
        .flatten()
        .is_some();
    if local && crate::update_merge::is_ancestor(repo, oid, head).map_err(checked)? {
        return Ok(OriginBranch::Behind);
    }
    // A shallow clone cannot tell a rewritten branch from one that is only behind: the history
    // that joins the tip to HEAD may be missing. So it refuses, as before an update merge counted.
    if !local
        && git::text(repo, &["rev-parse", "--is-shallow-repository"], &[])
            .map_err(checked)?
            .trim()
            == "true"
    {
        return Err(checked(Error::new(
            format!("the clone is shallow and does not hold `{oid}`"),
            "",
        )));
    }
    // HEAD does not hold the tip: it is an update merge, or origin's branch was rewritten.
    let update = match fetch_for_update(repo, publisher, destination, branch, oid)
        .map_err(checked)?
    {
        Some(default_tip) => {
            crate::update_merge::is_update_merge(repo, oid, head, &default_tip).map_err(checked)?
        }
        None => false,
    };
    if update {
        Ok(OriginBranch::UpdateMerge(oid.to_owned()))
    } else {
        Err(PublishError::BranchConflict(rewritten(
            branch, oid, head, kind,
        )))
    }
}

/// The refusal for an origin branch that `head` does not contain and that is no update merge.
fn rewritten(branch: &str, oid: &str, head: &str, kind: &str) -> Error {
    Error::new(
        format!(
            "origin's `{branch}` is at `{oid}`, which the {kind} commit `{head}` does not contain. It is not a clean merge of origin's default branch into the run's commits, so origin's branch was rewritten, for example by \"Update with rebase\", or holds commits that the run does not. A rebase changes the certified change."
        ),
        format!(
            "Ask the owner to choose: replace origin's `{branch}` by hand with the run's commits, which drops the rewrite, or start a new run on a new branch. Then retry done."
        ),
    )
}

/// Fetches origin's branch tip `tip` and the tip of origin's default branch at `destination`
/// when they are not local. Returns the default branch's tip, or `None` when origin names no
/// default branch, or names `branch`.
fn fetch_for_update(
    repo: &Path,
    publisher: &crate::program::Publisher,
    destination: &str,
    branch: &str,
    tip: &str,
) -> Result<Option<String>, Error> {
    let default = match remote_default(publisher, destination)? {
        Some(default) if default != branch => default,
        _ => return Ok(None),
    };
    let reference = format!("refs/heads/{default}");
    let listed = ls_remote(publisher, destination, "--refs", &[&reference])?;
    let Some(default_tip) = listed
        .lines()
        .filter_map(|line| line.split_once('\t'))
        .find_map(|(oid, name)| (name == reference && crate::object_id(oid)).then_some(oid))
        .map(str::to_owned)
    else {
        return Ok(None);
    };
    let have = |oid: &str| {
        git::resolve(repo, &format!("{oid}^{{commit}}"))
            .ok()
            .flatten()
            .is_some()
    };
    let mut wanted = Vec::new();
    if !have(tip) {
        wanted.push(format!("refs/heads/{branch}"));
    }
    if !have(&default_tip) {
        wanted.push(reference);
    }
    if !wanted.is_empty() {
        let pack;
        let mut args = vec![
            "fetch",
            "--quiet",
            "--no-tags",
            "--no-prune",
            "--no-recurse-submodules",
            "--no-auto-maintenance",
            "--no-write-fetch-head",
            "--refmap=",
        ];
        if crate::program::local_url(destination) {
            pack = format!(
                "--upload-pack={}",
                publisher.pack("upload-pack", destination)?
            );
            args.push(&pack);
        }
        args.extend(["--", destination]);
        args.extend(wanted.iter().map(String::as_str));
        publisher.text(&args)?;
    }
    Ok(Some(default_tip))
}

/// Writes the close-time merge of the certified commit `certified` and origin's update merge
/// `tip`, signed as the clone signs its commits. `None` when the two conflict.
fn merge_certified(repo: &Path, certified: &str, tip: &str) -> Result<Option<String>, Error> {
    let Some(tree) = crate::update_merge::clean_merge(repo, certified, tip)? else {
        return Ok(None);
    };
    let sign = git::output(repo, &["config", "--bool", "commit.gpgSign"], &[])
        .is_ok_and(|out| String::from_utf8_lossy(&out.stdout).trim() == "true");
    if sign {
        crate::program::signing_programs(repo)?;
    }
    let commit = git::text(
        repo,
        &[
            "commit-tree",
            if sign { "-S" } else { "--no-gpg-sign" },
            &tree,
            "-p",
            certified,
            "-p",
            tip,
            "-m",
            UPDATE_MERGE_MESSAGE,
        ],
        &[],
    )?;
    Ok(Some(commit))
}

/// The message of ADLC's close-time merge.
pub(crate) const UPDATE_MERGE_MESSAGE: &str =
    "Merge origin's update of the run branch into the certified commit";

fn branch_needs_push(
    repo: &Path,
    publisher: &crate::program::Publisher,
    destination: &str,
    branch: &str,
    head: &str,
    remote: Option<&str>,
    kind: &str,
) -> Result<bool, PublishError> {
    Ok(
        match origin_branch(repo, publisher, destination, branch, head, remote, kind)? {
            OriginBranch::Behind => true,
            OriginBranch::Current | OriginBranch::UpdateMerge(_) => false,
        },
    )
}

fn ancestry_error(branch: &str, detail: &str, kind: &str) -> PublishError {
    PublishError::AncestryCheck(Error::new(
        format!(
            "Could not check whether the {kind} commit contains origin's `{branch}`: {detail}."
        ),
        format!("Fetch origin's `{branch}` (unshallow the clone if needed), then retry done."),
    ))
}

fn is_default_branch(
    repo: &Path,
    branch: &str,
    destinations: &str,
    publisher: &crate::program::Publisher,
) -> Result<bool, Error> {
    let mut is_default = tracking_default(repo)?.as_deref() == Some(branch);
    // One atomic push targets every push URL. If any destination calls this its
    // default branch, leave it out of the shared refspecs for all destinations.
    for destination in destinations.lines() {
        is_default |= remote_default(publisher, destination)?.as_deref() == Some(branch);
    }
    Ok(is_default)
}

fn tracking_default(repo: &Path) -> Result<Option<String>, Error> {
    let git::DefaultBase::Found(reference) = git::default_base(repo)? else {
        return Ok(None);
    };
    Ok(
        git::text(repo, &["rev-parse", "--symbolic-full-name", reference], &[])?
            .strip_prefix("refs/remotes/origin/")
            .map(str::to_owned),
    )
}

/// Reads the default branch of every push URL of origin with
/// `ls-remote --symref`. `None` when a push URL cannot be read, names no
/// default branch, or uses SSH, which this call never runs. Several push URLs
/// that disagree give `None`.
pub fn origin_head_branch(repo: &Path) -> Result<Option<String>, Error> {
    let publisher = crate::program::Publisher::new(repo)?;
    let (destinations, _) = push_destinations(&publisher, "origin")?;
    let mut found: Option<String> = None;
    for destination in destinations.lines() {
        if ssh_url(destination) {
            return Ok(None);
        }
        let Ok(Some(branch)) = remote_default(&publisher, destination) else {
            return Ok(None);
        };
        if found.as_deref().is_some_and(|earlier| earlier != branch) {
            return Ok(None);
        }
        found = Some(branch);
    }
    Ok(found)
}

pub(crate) fn remote_default(
    publisher: &crate::program::Publisher,
    destination: &str,
) -> Result<Option<String>, Error> {
    Ok(ls_remote(publisher, destination, "--symref", &["HEAD"])?
        .lines()
        .find_map(|line| {
            line.strip_prefix("ref: refs/heads/")?
                .strip_suffix("\tHEAD")
        })
        .map(str::to_owned))
}

pub(crate) fn ls_remote(
    publisher: &crate::program::Publisher,
    destination: &str,
    mode: &str,
    refs: &[&str],
) -> Result<String, Error> {
    let mut args = vec!["ls-remote"];
    let pack;
    if crate::program::local_url(destination) {
        pack = format!(
            "--upload-pack={}",
            publisher.pack("upload-pack", destination)?
        );
        args.push(&pack);
    }
    args.extend([mode, "--", destination]);
    args.extend_from_slice(refs);
    publisher.text(&args)
}

/// Publishes only the checked-out plan branch. Returns origin's default branch
/// for the draft pull request, and never forces a ref or pushes evidence refs.
pub fn publish_plan_branch(repo: &Path, branch: &str, head: &str) -> Result<String, Error> {
    let publisher = crate::program::Publisher::new(repo)?;
    let reference = format!("refs/heads/{branch}");
    let refused = |message| {
        Error::new(
            message,
            "Check origin and the run branch, then open the pull request again.",
        )
    };
    if publisher
        .text(&["symbolic-ref", "--quiet", "HEAD"])
        .ok()
        .as_deref()
        != Some(&reference)
        || git::resolve_live(repo, "HEAD")?.as_deref() != Some(head)
    {
        return Err(refused(
            "HEAD is detached, moved, or is not on the run branch.",
        ));
    }
    let (destinations, _) = push_destinations(&publisher, "origin")?;
    let fetch = publisher.text(&["remote", "get-url", "origin"])?;
    let default_error = || refused("Cannot determine origin's default branch.");
    let on_default = || {
        refused("The run is on origin's default branch; ADLC cannot push it for a pull request.")
    };
    let default = remote_default(&publisher, &fetch)?.ok_or_else(default_error)?;
    if default == branch || tracking_default(repo)?.as_deref() == Some(branch) {
        return Err(on_default());
    }
    let mut differs = false;
    for destination in destinations.lines() {
        if destination != fetch
            && remote_default(&publisher, destination)?.as_deref() == Some(branch)
        {
            return Err(on_default());
        }
        let remote = ls_remote(&publisher, destination, "--refs", &[&reference])?;
        let tip = remote
            .lines()
            .filter_map(|line| line.split_once('\t'))
            .find_map(|(oid, name)| (name == reference).then_some(oid));
        differs |= branch_needs_push(repo, &publisher, destination, branch, head, tip, "plan")
            .map_err(PublishError::into_error)?;
    }
    if differs {
        push_specs(&publisher, "origin", &[format!("{head}:{reference}")])?;
    }
    Ok(default)
}

/// What the run branch push after `done` did.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RunBranchPush {
    /// Nothing to push: no origin, or every push URL already holds HEAD.
    Current,
    /// ADLC pushed HEAD.
    Pushed,
    /// Origin's branch holds an update merge, so ADLC pushed nothing. ADLC adds the
    /// update at close (contract §9.1, "Update merges").
    UpdateMerge,
}

/// Pushes the checked-out run branch to origin's branch of the same name, so commits survive a
/// lost checkout. One spec, `<head>:refs/heads/<branch>`, fast-forward only and never forced; no
/// other ref. [`RunBranchPush::Current`] without origin, or when every push URL already holds
/// `head`. An update merge on origin defers the push to close.
pub fn push_run_branch(repo: &Path, branch: &str, head: &str) -> Result<RunBranchPush, Error> {
    let publisher = crate::program::Publisher::new(repo)?;
    if !publisher.has_origin()? {
        return Ok(RunBranchPush::Current);
    }
    let reference = format!("refs/heads/{branch}");
    if publisher
        .text(&["symbolic-ref", "--quiet", "HEAD"])
        .ok()
        .as_deref()
        .map(str::trim)
        != Some(reference.as_str())
        || git::resolve_live(repo, "HEAD")?.as_deref() != Some(head)
    {
        return Err(Error::new(
            "HEAD is detached, moved, or is not on the run branch, so ADLC did not push it.",
            "Check out the run branch, then call done again.",
        ));
    }
    let (destinations, _) = push_destinations(&publisher, "origin")?;
    if is_default_branch(repo, branch, &destinations, &publisher)? {
        return Err(Error::new(
            format!("`{branch}` is origin's default branch, so ADLC does not push it."),
            "Run on a branch of its own. ADLC pushes only a run branch.",
        ));
    }
    let mut differs = false;
    let mut deferred = false;
    for destination in destinations.lines() {
        let remote = ls_remote(&publisher, destination, "--refs", &[&reference])?;
        let tip = remote
            .lines()
            .filter_map(|line| line.split_once('\t'))
            .find_map(|(oid, name)| (name == reference).then_some(oid));
        match origin_branch(
            repo,
            &publisher,
            destination,
            branch,
            head,
            tip,
            "run branch",
        )
        .map_err(PublishError::into_error)?
        {
            OriginBranch::Behind => differs = true,
            OriginBranch::Current => {}
            OriginBranch::UpdateMerge(_) => deferred = true,
        }
    }
    if deferred {
        return Ok(RunBranchPush::UpdateMerge);
    }
    if differs {
        push_specs(&publisher, "origin", &[format!("{head}:{reference}")])?;
        return Ok(RunBranchPush::Pushed);
    }
    Ok(RunBranchPush::Current)
}

/// Whether the clone has a remote named `origin` (contract §9.1, "The run branch").
pub fn has_origin(repo: &Path) -> Result<bool, Error> {
    crate::program::Publisher::new(repo)?.has_origin()
}

/// What [`sync_run_branch`] found on origin.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum BaseSync {
    /// Origin's default branch tip is already in origin's run branch.
    Current,
    /// ADLC pushed a clean update merge of the default branch.
    Updated {
        head: String,
        default_tip: String,
        files: Vec<String>,
    },
    /// The update merge conflicts. ADLC pushed nothing. `default` is origin's default
    /// branch name, `head` is the tip of origin's run branch that the resolution builds on,
    /// and `files` are the conflicting files.
    Conflict {
        default: String,
        default_tip: String,
        head: String,
        files: Vec<String>,
    },
    /// Origin was unreachable, or the fetch or push failed.
    Failed,
}

/// Brings origin's run branch `branch` up to date with origin's default branch for the
/// certified commit `certified`. ADLC writes and pushes the update merge itself, fast-forward
/// only and never forced. The local branch stays at the certified commit.
pub fn sync_run_branch(repo: &Path, branch: &str, certified: &str) -> Result<BaseSync, Error> {
    let result = sync_run_branch_inner(repo, branch, certified);
    Ok(result.unwrap_or(BaseSync::Failed))
}

fn sync_run_branch_inner(repo: &Path, branch: &str, certified: &str) -> Result<BaseSync, Error> {
    let publisher = crate::program::Publisher::new(repo)?;
    if !publisher.has_origin()? {
        return Ok(BaseSync::Current);
    }
    let (destinations, _) = push_destinations(&publisher, "origin")?;
    let mut default_branch: Option<String> = None;
    let mut default_tip: Option<String> = None;
    let mut branch_tip: Option<Option<String>> = None;
    for destination in destinations.lines() {
        let Some(default) = remote_default(&publisher, destination)? else {
            return Ok(BaseSync::Failed);
        };
        if default == branch {
            return Ok(BaseSync::Failed);
        }
        if default_branch
            .as_deref()
            .is_some_and(|earlier| earlier != default)
        {
            return Ok(BaseSync::Failed);
        }
        default_branch = Some(default.clone());
        let default_ref = format!("refs/heads/{default}");
        let branch_ref = format!("refs/heads/{branch}");
        let listing = ls_remote(
            &publisher,
            destination,
            "--refs",
            &[default_ref.as_str(), branch_ref.as_str()],
        )?;
        let mut found_default = None;
        let mut found_branch = None;
        for line in listing.lines() {
            let Some((oid, reference)) = line.split_once('\t') else {
                continue;
            };
            if !crate::object_id(oid) {
                continue;
            }
            if reference == default_ref {
                found_default = Some(oid.to_owned());
            } else if reference == branch_ref {
                found_branch = Some(oid.to_owned());
            }
        }
        let Some(found_default) = found_default else {
            return Ok(BaseSync::Failed);
        };
        if default_tip
            .as_deref()
            .is_some_and(|earlier| earlier != found_default)
            || branch_tip
                .as_ref()
                .is_some_and(|earlier| *earlier != found_branch)
        {
            return Ok(BaseSync::Failed);
        }
        default_tip = Some(found_default);
        branch_tip = Some(found_branch);
    }
    let Some(default_tip) = default_tip else {
        return Ok(BaseSync::Failed);
    };
    let Some(default_branch) = default_branch else {
        return Ok(BaseSync::Failed);
    };
    let branch_tip = branch_tip.flatten();
    // Fetch the tips when the clone does not hold them, without moving any ref yet.
    let have = |oid: &str| {
        git::resolve(repo, &format!("{oid}^{{commit}}"))
            .ok()
            .flatten()
            .is_some()
    };
    let mut needed = Vec::new();
    if !have(&default_tip) {
        needed.push(format!("refs/heads/{default_branch}"));
    }
    if branch_tip.as_deref().is_some_and(|tip| !have(tip)) {
        needed.push(format!("refs/heads/{branch}"));
    }
    if !needed.is_empty() {
        fetch_object_refs(&publisher, &destinations, &needed)?;
    }
    if !have(&default_tip) || branch_tip.as_deref().is_some_and(|tip| !have(tip)) {
        return Ok(BaseSync::Failed);
    }
    track_default(repo, &default_branch, &default_tip)?;
    if let Some(tip) = branch_tip.as_deref()
        && (tip == default_tip || crate::update_merge::is_ancestor(repo, &default_tip, tip)?)
    {
        return Ok(BaseSync::Current);
    }
    let first = match branch_tip.as_deref() {
        Some(tip) if tip != certified => {
            if crate::update_merge::merge_drivers(repo)? {
                return Ok(BaseSync::Failed);
            }
            if !crate::update_merge::is_update_merge(repo, tip, certified, &default_tip)? {
                return Ok(BaseSync::Failed);
            }
            tip
        }
        _ => certified,
    };
    if crate::update_merge::merge_drivers(repo)? {
        return Ok(BaseSync::Failed);
    }
    let Some(head) = write_merge(repo, first, &default_tip, BASE_SYNC_MERGE_MESSAGE)? else {
        let files = conflict_files(repo, first, &default_tip)?;
        return Ok(BaseSync::Conflict {
            default: default_branch,
            default_tip,
            head: first.to_owned(),
            files,
        });
    };
    let reference = format!("refs/heads/{branch}");
    if push_specs(&publisher, "origin", &[format!("{head}:{reference}")]).is_err() {
        return Ok(BaseSync::Failed);
    }
    let files = changed_files(repo, first, &head)?;
    Ok(BaseSync::Updated {
        head,
        default_tip,
        files,
    })
}

/// The message of ADLC's merge of origin's default branch into the run branch at `pull-request`.
pub(crate) const BASE_SYNC_MERGE_MESSAGE: &str =
    "Merge origin's default branch into the run branch";

fn fetch_object_refs(
    publisher: &crate::program::Publisher,
    destinations: &str,
    refs: &[String],
) -> Result<(), Error> {
    let destination = destinations.lines().next().unwrap_or("origin");
    let pack;
    let mut args = vec![
        "fetch",
        "--quiet",
        "--no-tags",
        "--no-prune",
        "--no-recurse-submodules",
        "--no-auto-maintenance",
        "--no-write-fetch-head",
        "--refmap=",
    ];
    if crate::program::local_url(destination) {
        pack = format!(
            "--upload-pack={}",
            publisher.pack("upload-pack", destination)?
        );
        args.push(&pack);
    }
    args.extend(["--", destination]);
    args.extend(refs.iter().map(String::as_str));
    publisher.text(&args)?;
    Ok(())
}

/// Moves the local `refs/remotes/origin/<branch>` ref to `tip`, as `git fetch` would, also
/// when origin's default branch was rewritten.
fn track_default(repo: &Path, branch: &str, tip: &str) -> Result<(), Error> {
    if branch.is_empty() {
        return Ok(());
    }
    let reference = format!("refs/remotes/origin/{branch}");
    let old = git::resolve(repo, &reference)?;
    match old {
        Some(old) if old == tip => {}
        Some(old) => {
            git::text(
                repo,
                &[
                    "update-ref",
                    "-m",
                    "adlc-next: base sync",
                    &reference,
                    tip,
                    &old,
                ],
                &[],
            )?;
        }
        None => {
            git::text(
                repo,
                &["update-ref", "-m", "adlc-next: base sync", &reference, tip],
                &[],
            )?;
        }
    }
    Ok(())
}

fn conflict_files(repo: &Path, ours: &str, theirs: &str) -> Result<Vec<String>, Error> {
    let out = git::output(
        repo,
        &[
            "-c",
            "merge.conflictStyle=merge",
            "merge-tree",
            "--write-tree",
            "-z",
            "--name-only",
            "--no-messages",
            "--end-of-options",
            ours,
            theirs,
        ],
        &[],
    )?;
    let mut files = std::collections::BTreeSet::new();
    if out.status.code() == Some(1) {
        let mut fields = out.stdout.split(|b| *b == 0).filter(|f| !f.is_empty());
        let _tree = fields.next();
        for field in fields {
            files.insert(String::from_utf8_lossy(field).into_owned());
        }
    }
    Ok(files.into_iter().collect())
}

fn changed_files(repo: &Path, from: &str, to: &str) -> Result<Vec<String>, Error> {
    let bytes = git::run(
        repo,
        &["diff", "--name-only", "-z", "--no-renames", from, to, "--"],
        &[],
    )?;
    let set: std::collections::BTreeSet<String> = bytes
        .split(|b| *b == 0)
        .filter(|path| !path.is_empty())
        .map(|path| String::from_utf8_lossy(path).into_owned())
        .collect();
    Ok(set.into_iter().collect())
}

/// Writes a merge commit with `first` and `second` as parents, signed as the clone signs its
/// commits. `None` when the merge conflicts.
fn write_merge(
    repo: &Path,
    first: &str,
    second: &str,
    message: &str,
) -> Result<Option<String>, Error> {
    let Some(tree) = crate::update_merge::clean_merge(repo, first, second)? else {
        return Ok(None);
    };
    let sign = git::output(repo, &["config", "--bool", "commit.gpgSign"], &[])
        .is_ok_and(|out| String::from_utf8_lossy(&out.stdout).trim() == "true");
    if sign {
        crate::program::signing_programs(repo)?;
    }
    let commit = git::text(
        repo,
        &[
            "commit-tree",
            if sign { "-S" } else { "--no-gpg-sign" },
            &tree,
            "-p",
            first,
            "-p",
            second,
            "-m",
            message,
        ],
        &[],
    )?;
    Ok(Some(commit))
}

/// Whether every path that differs between the last pushed head and `head` is run data, so a
/// push of `head` would start CI on code that did not change (contract §9.1, "The run branch at
/// done").
///
/// The comparison starts at `pushed`, the head that ADLC pushed before. With none, it starts at
/// origin's run branch, or at the merge base with the default branch when origin has no run
/// branch. `false` whenever the start is unknown, is not in `head`'s history, or is `head`
/// itself, so the caller then pushes as before.
pub fn only_run_data_since_push(
    repo: &Path,
    branch: &str,
    head: &str,
    run: &str,
    pushed: Option<&str>,
) -> Result<bool, Error> {
    let since = match pushed {
        Some(pushed) => pushed.to_owned(),
        None => {
            let publisher = crate::program::Publisher::new(repo)?;
            let reference = format!("refs/heads/{branch}");
            let (destinations, _) = push_destinations(&publisher, "origin")?;
            let mut tips = std::collections::BTreeSet::new();
            for destination in destinations.lines() {
                let remote = ls_remote(&publisher, destination, "--refs", &[&reference])?;
                tips.insert(
                    remote
                        .lines()
                        .filter_map(|line| line.split_once('\t'))
                        .find_map(|(oid, name)| (name == reference).then(|| oid.to_owned())),
                );
            }
            // Push URLs that disagree on the run branch leave the decision to the push.
            let (1, Some(tip)) = (tips.len(), tips.pop_first()) else {
                return Ok(false);
            };
            match tip {
                Some(tip) => tip,
                None => {
                    let git::DefaultBase::Found(default) = git::default_base(repo)? else {
                        return Ok(false);
                    };
                    let Some(default) = git::resolve(repo, &format!("{default}^{{commit}}"))?
                    else {
                        return Ok(false);
                    };
                    git::text(repo, &["merge-base", &default, head], &[])?
                        .trim()
                        .to_owned()
                }
            }
        }
    };
    if since == head
        || !crate::object_id(&since)
        || git::resolve(repo, &format!("{since}^{{commit}}"))?.is_none()
        || !crate::update_merge::is_ancestor(repo, &since, head)?
    {
        return Ok(false);
    }
    Ok(!crate::run_data::trees_differ(repo, run, &since, head)?)
}

/// Pushes only the named run's existing refs, with no force or wildcard.
pub fn push(repo: &Path, remote: &str, ticket: &str) -> Result<(), Error> {
    let mut specs = Vec::new();
    for reference in refs(ticket)? {
        if git::resolve(repo, &reference)?.is_some() {
            specs.push(format!("{reference}:{reference}"));
        }
    }
    if specs.is_empty() {
        return Err(Error::new(
            "There are no evidence refs to push.",
            "Write the certificate first, then push it.",
        ));
    }
    push_specs(
        crate::program::Publisher::new(repo)?.as_ref(),
        remote,
        &specs,
    )
}

/// Pushes one terminal grant ref to origin.
pub(crate) fn push_grant(
    publisher: &crate::program::Publisher,
    reference: &str,
) -> Result<(), Error> {
    push_specs(publisher, "origin", &[format!("{reference}:{reference}")])
}

pub(crate) fn push_specs(
    publisher: &crate::program::Publisher,
    remote: &str,
    specs: &[String],
) -> Result<(), Error> {
    let args = push_args(publisher, remote, specs)?;
    let args: Vec<&str> = args.iter().map(String::as_str).collect();
    publisher
        .text(&args)
        .map_err(|error| name_refused(error, remote, specs))?;
    Ok(())
}

fn push_args(
    publisher: &crate::program::Publisher,
    remote: &str,
    specs: &[String],
) -> Result<Vec<String>, Error> {
    let (destinations, local) = push_destinations(publisher, remote)?;
    let mut args: Vec<String> = [
        "push",
        "--atomic",
        "--no-follow-tags",
        "--no-verify",
        "--no-recurse-submodules",
    ]
    .map(String::from)
    .into();
    if local {
        args.push(format!(
            "--receive-pack={}",
            publisher.pack("receive-pack", &destinations)?
        ));
    }
    args.extend(["--".into(), remote.into()]);
    args.extend(specs.iter().cloned());
    Ok(args)
}

/// The family of a ref: `refs/adlc/<kind>/*`, or its first two parts and `*`.
fn ref_family(reference: &str) -> String {
    let keep = if reference.starts_with("refs/adlc/") {
        3
    } else if reference.starts_with("refs/heads/adlc/") {
        4
    } else {
        2
    };
    let parts: Vec<&str> = reference.split('/').collect();
    if parts.len() <= keep {
        return reference.to_owned();
    }
    format!("{}/*", parts[..keep].join("/"))
}

/// Names the refs that the remote refused. When git names none of them, the
/// whole push was refused, so every ref in it counts.
fn refused_refs(stderr: &str, specs: &[String]) -> Vec<String> {
    let destinations: Vec<&str> = specs
        .iter()
        .map(|spec| spec.rsplit_once(':').map_or(spec.as_str(), |(_, d)| d))
        .collect();
    let named: Vec<String> = destinations
        .iter()
        .filter(|destination| {
            let short = destination
                .strip_prefix("refs/heads/")
                .unwrap_or(destination);
            stderr.lines().any(|line| {
                let line = line.trim();
                line.starts_with('!')
                    && !line.ends_with("(atomic push failed)")
                    && [*destination, short]
                        .iter()
                        .any(|name| line.contains(&format!("-> {name} (")))
            })
        })
        .map(|destination| (*destination).to_owned())
        .collect();
    if named.is_empty() {
        destinations.into_iter().map(str::to_owned).collect()
    } else {
        named
    }
}

fn name_refused(error: Error, remote: &str, specs: &[String]) -> Error {
    let refused = refused_refs(&error.message, specs);
    let families: std::collections::BTreeSet<String> =
        refused.iter().map(|r| ref_family(r)).collect();
    let families: Vec<String> = families.into_iter().collect();
    let adlc = refused.iter().any(|r| r.starts_with("refs/adlc/"));
    let mirror = refused.iter().any(|r| r.starts_with("refs/heads/adlc/"));
    let mut message = format!(
        "{}\n{remote} refused the push of {} (ref family {}).",
        error.message,
        refused.join(", "),
        families.join(", ")
    );
    let next = if mirror {
        message.push_str(&format!(
            " {remote} must accept fast-forward pushes to the branch mirror refs/heads/adlc/*."
        ));
        format!(
            "Make {remote} accept pushes to refs/heads/adlc/*, or fix the git error above, then retry the operation."
        )
    } else if adlc {
        message.push_str(&format!(" {remote} must accept pushes to refs/adlc/*."));
        format!(
            "Make {remote} accept pushes to refs/adlc/*, or fix the git error above, then retry the operation."
        )
    } else {
        error.next
    };
    Error::new(message, next)
}

/// How long the publication probe may take for each of its two pushes.
pub const PUBLICATION_PROBE_LIMIT: std::time::Duration = std::time::Duration::from_secs(30);

/// The result of a publication probe.
#[derive(Debug)]
pub enum PublicationProbe {
    /// The repository has no `origin`, so publication pushes nothing.
    NoOrigin,
    /// `HEAD` has no commit, so there is nothing to push yet.
    NoCommit,
    /// Origin accepted a ref under `refs/adlc/` and the probe deleted it.
    Accepted,
    /// Origin accepted the probe ref but did not delete it. The text names the ref.
    Left(String),
    /// ADLC cannot read a push destination of origin, or the probe push did
    /// not finish in time. The text says why.
    Unreachable(String),
    /// Origin refused the probe push. The error names `refs/adlc/*` and the fix.
    Refused(Error),
    /// Origin refused `refs/adlc/*` but accepted a branch mirror probe under
    /// `refs/heads/adlc/`. The error is the `refs/adlc/*` refusal. The text,
    /// when present, says that origin kept the mirror probe ref, for example
    /// because a ruleset blocks its deletion.
    Mirror(Error, Option<String>),
    /// A push URL uses SSH and the caller asked to skip SSH, so nothing ran.
    SkippedSsh,
}

/// Whether git reaches `url` over SSH: `ssh://`, `git+ssh://`, `ssh+git://`
/// or the scp-like `host:path` form.
fn ssh_url(url: &str) -> bool {
    match url.split_once("://") {
        Some((scheme, _)) => matches!(scheme, "ssh" | "git+ssh" | "ssh+git"),
        None => !crate::program::local_url(url),
    }
}

/// Read one branch of origin and obtain its commit without updating refs or FETCH_HEAD.
/// The caller supplies the Git deadline and can fall back to its local tracking ref.
pub fn fetch_branch_tip(repo: &Path, branch: &str) -> Option<String> {
    let publisher = crate::program::Publisher::new(repo).ok()?;
    let read = |args: &[&str]| {
        let mut command = crate::git_publish_command(repo).ok()?;
        let output = crate::git_output_limited(command.args(args), &[], 64 * 1024).ok()?;
        output
            .status
            .success()
            .then(|| String::from_utf8(output.stdout).ok())
            .flatten()
    };
    let (push, _) = push_destinations(&publisher, "origin").ok()?;
    let destination = read(&["remote", "get-url", "origin"])?;
    let destination = destination.trim_end_matches(['\r', '\n']);
    if ssh_url(destination) || push.lines().any(ssh_url) {
        return None;
    }
    let reference = format!("refs/heads/{branch}");
    let pack = if crate::program::local_url(destination) {
        Some(format!(
            "--upload-pack={}",
            publisher.pack("upload-pack", destination).ok()?
        ))
    } else {
        None
    };
    let mut args = vec!["ls-remote", "--refs"];
    args.extend(pack.as_deref());
    args.extend(["--", "origin", &reference]);
    let refs = read(&args)?;
    let tip = refs.lines().find_map(|line| {
        let (oid, name) = line.split_once('\t')?;
        (name == reference && crate::object_id(oid)).then_some(oid)
    })?;
    let commit = format!("{tip}^{{commit}}");
    let have_tip = || git::resolve(repo, &commit).ok().flatten().is_some();
    if !have_tip() {
        let mut args = vec![
            "fetch",
            "--quiet",
            "--no-tags",
            "--no-prune",
            "--no-recurse-submodules",
            "--no-auto-maintenance",
            "--no-write-fetch-head",
            "--refmap=",
        ];
        args.extend(pack.as_deref());
        args.extend(["--", "origin", &reference]);
        read(&args)?;
        if !have_tip() {
            return None;
        }
    }
    Some(tip.to_owned())
}

/// Checks that origin accepts a push to a ref under `refs/adlc/`.
///
/// A dry run cannot answer this: it never reaches the server's ref rules. So
/// the probe reads each push destination with `ls-remote`, pushes `HEAD` to a
/// fresh `refs/adlc/probe/` ref with the same trusted git and pins as
/// publication, then deletes that ref. Each git call has
/// [`PUBLICATION_PROBE_LIMIT`]; ADLC kills git when it passes.
///
/// With `ssh` false, a push URL that uses SSH skips the probe, so the call
/// never runs the SSH command.
pub fn probe_publication(repo: &Path, ssh: bool) -> Result<PublicationProbe, Error> {
    probe_publication_reading(repo, ssh, None).map(|(probe, _)| probe)
}

/// Runs [`probe_publication`] and reads one more ref of origin in the same
/// `ls-remote` call, so the caller needs no second network read.
///
/// `branch` is a full ref name, such as `refs/heads/main`. The second value
/// holds the object ID that each push destination reports for it. It is empty
/// when no destination has the ref or when the probe did not read origin.
pub fn probe_publication_reading(
    repo: &Path,
    ssh: bool,
    branch: Option<&str>,
) -> Result<(PublicationProbe, Vec<String>), Error> {
    probe_publication_with(repo, ssh, false, branch)
}

/// Runs [`probe_publication_reading`]. With `mirror`, a refusal of
/// `refs/adlc/*` is followed by a second probe of the branch mirror
/// `refs/heads/adlc/probe/<nonce>`. When origin accepts it, the result is
/// [`PublicationProbe::Mirror`].
pub fn probe_publication_with(
    repo: &Path,
    ssh: bool,
    mirror: bool,
    branch: Option<&str>,
) -> Result<(PublicationProbe, Vec<String>), Error> {
    probe_publication_cache(repo, ssh, mirror, branch, false)
}

/// Runs [`probe_publication_with`], and with `cached` reuses a fresh result
/// for the same push URLs of origin: the probe still reads origin with
/// `ls-remote`, but pushes nothing. A missing, stale or unreadable cache means
/// the probe runs in full. Only an accepted probe or a mirror probe is cached.
pub fn probe_publication_cache(
    repo: &Path,
    ssh: bool,
    mirror: bool,
    branch: Option<&str>,
    cached: bool,
) -> Result<(PublicationProbe, Vec<String>), Error> {
    let mut tips = Vec::new();
    let probe = probe_publication_inner(repo, ssh, mirror, branch, cached, &mut tips)?;
    if !matches!(
        probe,
        PublicationProbe::Accepted
            | PublicationProbe::Left(_)
            | PublicationProbe::Refused(_)
            | PublicationProbe::Mirror(..)
    ) {
        tips.clear();
    }
    Ok((probe, tips))
}

fn probe_publication_inner(
    repo: &Path,
    ssh: bool,
    mirror: bool,
    branch: Option<&str>,
    cached: bool,
    tips: &mut Vec<String>,
) -> Result<PublicationProbe, Error> {
    let publisher = crate::program::Publisher::new(repo)?;
    if !publisher.has_origin()? {
        return Ok(PublicationProbe::NoOrigin);
    }
    let Some(head) = git::resolve(repo, "HEAD")? else {
        return Ok(PublicationProbe::NoCommit);
    };
    let limit = PUBLICATION_PROBE_LIMIT.as_secs();
    // Push only where git can read: an origin that git cannot reach at all is
    // not a ref rule, and publication reports it when it first pushes.
    let (destinations, _) = push_destinations(&publisher, "origin")?;
    if !ssh && destinations.lines().any(ssh_url) {
        return Ok(PublicationProbe::SkippedSsh);
    }
    // One fixed probe ref per set of push URLs, so probes never pile up.
    let key = probe_key(&destinations);
    let probe = format!("refs/adlc/probe/{key}");
    let branch_probe = mirror_name(&probe);
    let mut seen: Vec<ProbeSeen> = Vec::new();
    for destination in destinations.lines() {
        let mut args = vec!["ls-remote".to_owned()];
        if crate::program::local_url(destination) {
            args.push(format!(
                "--upload-pack={}",
                publisher.pack("upload-pack", destination)?
            ));
        }
        args.extend(["--refs", "--", destination, &probe, &branch_probe].map(String::from));
        args.extend(branch.map(String::from));
        let args: Vec<&str> = args.iter().map(String::as_str).collect();
        match publisher.bounded_text(&args, PUBLICATION_PROBE_LIMIT) {
            Ok(Some(text)) => {
                let mut here = (None, None);
                for (oid, name) in text.lines().filter_map(|line| line.split_once('\t')) {
                    if !crate::object_id(oid) {
                        continue;
                    }
                    if Some(name) == branch {
                        tips.push(oid.to_owned());
                    }
                    if name == probe {
                        here.0 = Some(oid.to_owned());
                    } else if name == branch_probe {
                        here.1 = Some(oid.to_owned());
                    }
                }
                seen.push(here);
            }
            Ok(None) => {
                return Ok(PublicationProbe::Unreachable(format!(
                    "Reading origin did not finish within {limit} s."
                )));
            }
            Err(error) => return Ok(PublicationProbe::Unreachable(error.message)),
        }
    }
    let cache = probe_cache_path(&publisher, &key);
    if cached
        && let Some(path) = &cache
        && let Some(hit) = read_probe_cache(path, &key, mirror)
    {
        return Ok(hit);
    }
    // The lease names what origin holds now. Push URLs that disagree give no
    // single value, so the probe then forces its own ref.
    let lease_of = |pick: fn(&ProbeSeen) -> Option<String>| -> Lease {
        let first = pick(seen.first()?);
        seen.iter().all(|one| pick(one) == first).then_some(first)
    };
    let probe_lease = lease_of(|one| one.0.clone());
    let branch_lease = lease_of(|one| one.1.clone());
    let run = |spec: String, lease: Lease| -> Result<Option<String>, Error> {
        let mut args = push_args(&publisher, "origin", std::slice::from_ref(&spec))?;
        // `spec` is `<commit>:<ref>`, or `:<ref>` for a delete.
        let target = spec.split_once(':').map_or("", |(_, target)| target);
        if let Some(expect) = lease.filter(|_| !spec.starts_with(':'))
            && let Some(at) = args.iter().position(|arg| arg == "--")
        {
            args.insert(
                at,
                format!("--force-with-lease={target}:{}", expect.unwrap_or_default()),
            );
        }
        let args: Vec<&str> = args.iter().map(String::as_str).collect();
        publisher.bounded_text(&args, PUBLICATION_PROBE_LIMIT)
    };
    let remember = |result: PublicationProbe| {
        if let Some(path) = &cache {
            write_probe_cache(path, &key, &result);
        }
        result
    };
    let result = push_probe(&run, &head, &probe, probe_lease, limit)?;
    let PublicationProbe::Refused(refused) = result else {
        return Ok(if matches!(result, PublicationProbe::Accepted) {
            remember(result)
        } else {
            result
        });
    };
    if !mirror {
        return Ok(PublicationProbe::Refused(refused));
    }
    // A branch push can start push-triggered workflows, which read the pushed
    // tree. So the mirror probe pushes a commit with an empty tree, not HEAD.
    let Ok(inert) = inert_commit(&publisher) else {
        return Ok(PublicationProbe::Refused(refused));
    };
    match push_probe(&run, &inert, &branch_probe, branch_lease, limit)? {
        PublicationProbe::Accepted => Ok(remember(PublicationProbe::Mirror(refused, None))),
        // Origin took the branch but kept it: the mirror can hold the run.
        PublicationProbe::Left(text) => Ok(PublicationProbe::Mirror(refused, Some(text))),
        PublicationProbe::Refused(error) => Ok(PublicationProbe::Refused(Error::new(
            format!(
                "{} Origin also refused the branch mirror probe {branch_probe}: {}",
                refused.message, error.message
            ),
            "Make origin accept pushes to refs/adlc/* or to the branch mirror refs/heads/adlc/*, for example in the server's ref rules or the git proxy, or point origin at a remote that accepts them. Then retry.",
        ))),
        // A mirror probe that did not finish keeps the run off the mirror.
        _ => Ok(PublicationProbe::Refused(refused)),
    }
}

/// What the probe expects origin to hold at its ref: `None` for no lease,
/// `Some(None)` for a ref that must not exist, `Some(Some(oid))` for that value.
type Lease = Option<Option<String>>;

/// What one push URL holds at the two probe refs.
type ProbeSeen = (Option<String>, Option<String>);

/// How long `start` trusts an accepted probe.
pub const PUBLICATION_PROBE_TTL: std::time::Duration = std::time::Duration::from_secs(600);

/// The name of the fixed probe ref for a set of push URLs: 16 hex digits of
/// the SHA-256 of the URLs.
fn probe_key(destinations: &str) -> String {
    crate::sha::hex(destinations.as_bytes())[..16].to_owned()
}

/// `<git common dir>/adlc-next/publication-probe.json`.
fn probe_cache_path(
    publisher: &crate::program::Publisher,
    _key: &str,
) -> Option<std::path::PathBuf> {
    let dir = publisher
        .text(&["rev-parse", "--path-format=absolute", "--git-common-dir"])
        .ok()?;
    Some(
        Path::new(dir.trim())
            .join("adlc-next")
            .join("publication-probe.json"),
    )
}

fn now_secs() -> u64 {
    adlc_base::clock::now_ms() / 1000
}

/// A cached result, when it is for the same `key`, younger than the TTL and
/// usable under the current `mirror` setting. Any doubt gives `None`.
fn read_probe_cache(path: &Path, key: &str, mirror: bool) -> Option<PublicationProbe> {
    let value: serde_json::Value = serde_json::from_slice(&std::fs::read(path).ok()?).ok()?;
    if value.get("key")?.as_str()? != key {
        return None;
    }
    let at = value.get("at")?.as_u64()?;
    let now = now_secs();
    if at > now || now - at >= PUBLICATION_PROBE_TTL.as_secs() {
        return None;
    }
    match value.get("result")?.as_str()? {
        "accepted" => Some(PublicationProbe::Accepted),
        "mirror" if mirror => {
            let refusal = value.get("refusal")?.as_object()?;
            let error = Error::new(
                refusal.get("message")?.as_str()?,
                refusal.get("next")?.as_str()?,
            );
            let left = value.get("left").and_then(|left| left.as_str());
            Some(PublicationProbe::Mirror(error, left.map(str::to_owned)))
        }
        _ => None,
    }
}

/// Writes the cache. A write that fails costs only the next probe.
fn write_probe_cache(path: &Path, key: &str, result: &PublicationProbe) {
    let value = match result {
        PublicationProbe::Accepted => {
            serde_json::json!({"key": key, "at": now_secs(), "result": "accepted"})
        }
        PublicationProbe::Mirror(error, left) => serde_json::json!({
            "key": key, "at": now_secs(), "result": "mirror",
            "refusal": {"message": error.message, "next": error.next}, "left": left,
        }),
        _ => return,
    };
    let Some(dir) = path.parent() else { return };
    if std::fs::create_dir_all(dir).is_err() {
        return;
    }
    let _ = crate::write_atomic(path, value.to_string().as_bytes());
}

/// A parentless commit with the empty tree. It writes no ref.
fn inert_commit(publisher: &crate::program::Publisher) -> Result<String, Error> {
    let limit = PUBLICATION_PROBE_LIMIT;
    let timed_out = || Error::new("git did not finish.", "Retry the operation.");
    let tree = publisher
        .bounded_text(&["hash-object", "-t", "tree", "--stdin"], limit)?
        .ok_or_else(timed_out)?;
    publisher
        .bounded_text(
            &[
                "-c",
                "user.name=adlc-next",
                "-c",
                "user.email=probe@adlc-next.invalid",
                "-c",
                "commit.gpgSign=false",
                "commit-tree",
                "--no-gpg-sign",
                "-m",
                "adlc-next publication probe",
                &tree,
            ],
            limit,
        )?
        .ok_or_else(timed_out)
}

/// Pushes `HEAD` to the probe ref `probe`, then deletes it.
fn push_probe(
    run: &dyn Fn(String, Lease) -> Result<Option<String>, Error>,
    head: &str,
    probe: &str,
    lease: Lease,
    limit: u64,
) -> Result<PublicationProbe, Error> {
    let family = if probe.starts_with("refs/heads/adlc/") {
        "the branch mirror refs/heads/adlc/*"
    } else {
        "refs/adlc/*"
    };
    match run(format!("{head}:{probe}"), lease) {
        Ok(Some(_)) => {}
        Ok(None) => {
            // The ref may have arrived. Try one delete and report once.
            let gone = matches!(run(format!(":{probe}"), None), Ok(Some(_)));
            let advice = if gone {
                String::new()
            } else {
                format!(" If it arrived, delete it with `git push origin :{probe}`.")
            };
            return Ok(PublicationProbe::Unreachable(format!(
                "The probe push of {probe} to origin did not finish within {limit} s.{advice}"
            )));
        }
        Err(error) => {
            // A refused push normally leaves no ref. Try one delete in case a
            // hook refused after origin took the ref. A failure here is
            // expected, so it is not reported.
            let _ = run(format!(":{probe}"), None);
            return Ok(PublicationProbe::Refused(Error::new(
                format!(
                    "Origin refused a probe push to {probe}. Publication pushes the run's evidence under {family}, so a run cannot publish. {}",
                    error.message
                ),
                "Make origin accept pushes to refs/adlc/*, for example in the server's ref rules or the git proxy, or point origin at a remote that accepts them. Then retry.",
            )));
        }
    }
    // One delete attempt. A failure is reported once, never retried.
    let left = match run(format!(":{probe}"), None) {
        Ok(Some(_)) => return Ok(PublicationProbe::Accepted),
        Ok(None) => format!("the delete did not finish within {limit} s"),
        // Raw git output is noise here. One clean line says what to do.
        Err(_) => "origin refused deleting it".to_owned(),
    };
    Ok(PublicationProbe::Left(format!(
        "{KEPT_PROBE_PREFIX}{probe}: {left}. The ref stays and is harmless: it is one commit, the next probe reuses it, and no run reads it. No action is needed."
    )))
}

/// How a [`PublicationProbe::Left`] text, or a kept mirror probe text, starts.
const KEPT_PROBE_PREFIX: &str = "Origin kept the probe ref ";

/// The full ref name that a kept-probe text from the probe names, such as
/// `refs/heads/adlc/probe/<key>`. `None` for any other text.
pub fn kept_probe_ref(text: &str) -> Option<&str> {
    let (name, _) = text.strip_prefix(KEPT_PROBE_PREFIX)?.split_once(':')?;
    name.starts_with("refs/").then_some(name)
}

fn push_destinations(
    publisher: &crate::program::Publisher,
    remote: &str,
) -> Result<(String, bool), Error> {
    let destinations = publisher
        .text(&["remote", "get-url", "--push", "--all", remote])
        .unwrap_or_else(|_| remote.to_owned());
    let local = destinations.lines().any(crate::program::local_url);
    if local
        && destinations
            .lines()
            .any(|url| !crate::program::local_url(url))
    {
        return Err(Error::new(
            format!("Cannot publish: {remote} mixes local and network push URLs."),
            format!("Use one kind of push URL for {remote}, then retry."),
        ));
    }
    Ok((destinations, local))
}

#[cfg(test)]
mod remove_created_refs_tests {
    use super::*;
    use crate::git::fixtures::{Repo, git};

    #[test]
    fn remove_created_refs_rejects_symbolic_refs_without_touching_target() {
        let repo = Repo::new();
        let oid = git(&repo.0, &["rev-parse", "HEAD"]);
        let name = "refs/adlc/cert/T-one";
        let target = "refs/adlc/cert/T-other";
        git(&repo.0, &["update-ref", target, &oid]);
        git(&repo.0, &["symbolic-ref", name, target]);
        let seen = local_refs(&repo.0, "T-one").unwrap();
        let error = remove_created_refs(&repo.0, "T-one", &[], &seen).unwrap_err();
        assert!(error.message.contains(name), "{}", error.message);
        assert_eq!(git(&repo.0, &["symbolic-ref", name]), target);
        assert_eq!(git::resolve(&repo.0, target).unwrap(), Some(oid));
    }

    #[test]
    fn remove_created_refs_rejects_invalid_snapshots_without_deleting_anything() {
        let repo = Repo::new();
        let oid = git(&repo.0, &["rev-parse", "HEAD"]);
        let name = "refs/adlc/cert/T-one";
        let other = "refs/adlc/cert/T-other";
        git(&repo.0, &["update-ref", name, &oid]);
        git(&repo.0, &["update-ref", other, &oid]);
        for invalid in [
            (name.to_string(), String::new()),
            (name.to_string(), "0".repeat(oid.len())),
            (name.to_string(), oid[..8].to_string()),
            (other.to_string(), oid.clone()),
        ] {
            let seen = vec![(name.to_string(), oid.clone()), invalid];
            assert!(remove_created_refs(&repo.0, "T-one", &[], &seen).is_err());
            assert_eq!(git::resolve(&repo.0, name).unwrap(), Some(oid.clone()));
            assert_eq!(git::resolve(&repo.0, other).unwrap(), Some(oid.clone()));
        }
    }

    #[test]
    fn remove_created_refs_preserves_ownership_and_changed_oids() {
        let repo = Repo::new();
        let old = git(&repo.0, &["rev-parse", "HEAD"]);
        let kept = "refs/adlc/cert/T-one";
        let changed = "refs/adlc/reviewed/T-one";
        let created = refs("T-one").unwrap()[2].clone();
        let other = "refs/adlc/cert/T-other";
        git(&repo.0, &["update-ref", kept, &old]);
        git(&repo.0, &["update-ref", other, &old]);
        let before = local_refs(&repo.0, "T-one").unwrap();
        git(&repo.0, &["update-ref", changed, &old]);
        git(&repo.0, &["update-ref", &created, &old]);
        let seen = local_refs(&repo.0, "T-one").unwrap();
        let current = repo.commit("later.txt", "later\n");
        git(&repo.0, &["update-ref", changed, &current]);
        assert!(remove_created_refs(&repo.0, "T-one", &before, &seen).is_err());
        assert_eq!(git::resolve(&repo.0, kept).unwrap(), Some(old.clone()));
        assert_eq!(git::resolve(&repo.0, changed).unwrap(), Some(current));
        assert_eq!(git::resolve(&repo.0, &created).unwrap(), None);
        assert_eq!(git::resolve(&repo.0, other).unwrap(), Some(old));
    }
}
