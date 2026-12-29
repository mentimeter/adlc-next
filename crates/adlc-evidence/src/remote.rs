//! The git transport of remote decisions (contract §7.2, "Remote decisions"). A decision
//! is a parentless commit whose tree holds only `decision.json` and `decision.json.sig`.
//! Its ref on origin is `refs/adlc/remote/<run>/<name>`, or the branch mirror
//! `refs/heads/adlc/remote/<run>/<name>`. The commit's own signature is never the
//! authority: the SSH signature in its tree is.
use crate::Error;
use std::path::Path;
use std::time::Duration;

/// The file that holds the decision in a decision commit.
pub const DECISION_FILE: &str = "decision.json";
/// The file that holds the decision's SSH signature.
pub const SIGNATURE_FILE: &str = "decision.json.sig";

/// The most bytes of each file in a decision commit.
const MAX_FILE: usize = 16 * 1024;

/// How long each network git call may take.
const LIMIT: Duration = Duration::from_secs(30);

/// The local ref of a decision: `refs/adlc/remote/<run>/<name>`.
pub fn remote_decision_ref(run: &str, name: &str) -> Result<String, Error> {
    if !valid_name(name) {
        return Err(Error::new(
            "The decision ref name is not <time>-remote-<12 hex>.",
            "Sign the decision again with adlc-next and --remote.",
        ));
    }
    Ok(format!("{}/{name}", crate::git::reference("remote", run)?))
}

/// The local ref of a run's record: `refs/adlc/record/<run>`.
pub fn record_ref(run: &str) -> Result<String, Error> {
    crate::git::reference("record", run)
}

/// Fetches the record refs from origin, best effort, and advances the local refs only when that
/// is safe. A canonical ref wins over its branch mirror. A local ref that has advanced ahead of
/// origin is kept. Returns whether origin answered.
pub fn fetch_record_refs(repo: &Path) -> bool {
    let Ok(publisher) = crate::program::Publisher::new(repo) else {
        return false;
    };
    let Ok(url) = publisher.text(&["remote", "get-url", "origin"]) else {
        return false;
    };
    let local = crate::program::local_url(&url);
    let pack = if local {
        match publisher.pack("upload-pack", &url) {
            Ok(upload) => Some(format!("--upload-pack={upload}")),
            Err(_) => return false,
        }
    } else {
        None
    };
    let mut list = vec![
        "ls-remote",
        "--refs",
        "--",
        "origin",
        "refs/adlc/record/*",
        "refs/heads/adlc/record/*",
    ];
    if let Some(pack) = &pack {
        list.insert(1, pack);
    }
    let Ok(Some(listed)) = publisher.bounded_text(&list, LIMIT) else {
        return false;
    };
    let mut canonical = std::collections::BTreeMap::new();
    let mut mirror = std::collections::BTreeMap::new();
    for line in listed.lines() {
        let Some((oid, name)) = line.split_once('\t') else {
            continue;
        };
        if !crate::object_id(oid) {
            continue;
        }
        if let Some(run) = name.strip_prefix("refs/adlc/record/")
            && record_ref(run).is_ok()
        {
            canonical.insert(run.to_owned(), oid.to_owned());
        } else if let Some(run) = name.strip_prefix("refs/heads/adlc/record/")
            && record_ref(run).is_ok()
        {
            mirror
                .entry(run.to_owned())
                .or_insert_with(|| oid.to_owned());
        }
    }
    // Each run has one source: its canonical ref when origin has it, else its branch mirror.
    let mut chosen: Vec<(String, String)> = canonical
        .into_keys()
        .map(|run| {
            let remote = format!("refs/adlc/record/{run}");
            (run, remote)
        })
        .collect();
    for run in mirror.into_keys() {
        if !chosen.iter().any(|(kept, _)| kept == &run) {
            let remote = format!("refs/heads/adlc/record/{run}");
            chosen.push((run, remote));
        }
    }
    if chosen.is_empty() {
        return true;
    }
    let specs: Vec<String> = chosen
        .iter()
        .map(|(run, remote)| format!("+{remote}:refs/adlc/record-fetch/{run}"))
        .collect();
    let mut fetch = vec!["fetch", "--quiet", "--no-tags", "--no-write-fetch-head"];
    if let Some(pack) = &pack {
        fetch.push(pack);
    }
    fetch.push("origin");
    fetch.extend(specs.iter().map(String::as_str));
    let fetched = matches!(publisher.bounded_text(&fetch, LIMIT), Ok(Some(_)));
    for (run, _) in &chosen {
        let temp = format!("refs/adlc/record-fetch/{run}");
        if fetched
            && let Ok(Some(incoming)) = crate::git::resolve_live(repo, &temp)
            && let Ok(local_ref) = record_ref(run)
        {
            let local_tip = crate::git::resolve_live(repo, &local_ref).ok().flatten();
            let advance = match &local_tip {
                None => true,
                Some(tip) if *tip == incoming => false,
                Some(tip) => {
                    crate::git::run(repo, &["merge-base", "--is-ancestor", tip, &incoming], &[])
                        .is_ok()
                }
            };
            if advance {
                let mut args = vec![
                    "update-ref",
                    "-m",
                    "Fetch the run record from origin",
                    &local_ref,
                    &incoming,
                ];
                if let Some(tip) = &local_tip {
                    args.push(tip.as_str());
                }
                let _ = crate::git::run(repo, &args, &[]);
            }
        }
        let _ = crate::git::run(repo, &["update-ref", "-d", &temp], &[]);
    }
    fetched
}

/// The ref of the owner's countersignature of a run's closing statement (contract §10,
/// "Owner countersignature"): `refs/adlc/countersign/<run>/<commit>`, where `commit` is
/// the full id of the closing statement commit at the tip of the run's certificate chain.
/// Each closing statement has its own ref, so a new round never replaces an older one.
pub fn countersign_ref(run: &str, commit: &str) -> Result<String, Error> {
    if !crate::object_id(commit) {
        return Err(Error::new(
            "The countersigned commit is not 40 or 64 lowercase hex digits.",
            "Read the run's certificate from origin again, then countersign it.",
        ));
    }
    Ok(format!(
        "{}/{commit}",
        crate::git::reference("countersign", run)?
    ))
}

/// The commit that a local ref names, or `None` when the ref is missing.
pub fn resolve_ref(repo: &Path, reference: &str) -> Result<Option<String>, Error> {
    crate::git::resolve(repo, reference)
}

/// Whether `name` is `YYYYMMDDTHHMMSSZ-remote-<12 lowercase hex>`. Names sort by time.
pub fn valid_name(name: &str) -> bool {
    let shape = b"00000000T000000Z-remote-hhhhhhhhhhhh";
    name.len() == shape.len()
        && name.bytes().zip(shape).all(|(b, s)| match s {
            b'0' => b.is_ascii_digit(),
            b'h' => b.is_ascii_digit() || (b'a'..=b'f').contains(&b),
            _ => b == *s,
        })
}

/// A decision ref that origin lists for a run.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ListedDecision {
    /// The last part of the ref name.
    pub name: String,
    /// The full ref name on origin.
    pub remote_ref: String,
    pub oid: String,
}

impl ListedDecision {
    /// The local ref that the fetch writes for this listing. A decision from the branch
    /// mirror gets its own local ref, so a mirror ref with the same name never replaces
    /// the canonical one, nor the other way round.
    pub fn local_ref(&self, run: &str) -> Result<String, Error> {
        let canonical = remote_decision_ref(run, &self.name)?;
        if self.remote_ref.starts_with("refs/heads/") {
            let base = crate::git::reference("remote", run)?;
            Ok(format!("{base}/mirror/{}", self.name))
        } else {
            Ok(canonical)
        }
    }
}

/// Lists the decision refs of `run` on origin, in both publication namespaces. Refs
/// whose last part is not a valid name are listed too, so a caller can record them as
/// refused. `Ok(None)` when origin did not answer in time.
pub fn list_remote_decisions(repo: &Path, run: &str) -> Result<Option<Vec<ListedDecision>>, Error> {
    let base = crate::git::reference("remote", run)?;
    let mirror = base.replacen("refs/adlc/", "refs/heads/adlc/", 1);
    let publisher = crate::program::Publisher::new(repo)?;
    let url = publisher.text(&["remote", "get-url", "origin"])?;
    let canonical = format!("{base}/*");
    let mirrored = format!("{mirror}/*");
    let pack;
    let mut args = vec!["ls-remote", "--refs"];
    if crate::program::local_url(&url) {
        pack = format!("--upload-pack={}", publisher.pack("upload-pack", &url)?);
        args.push(&pack);
    }
    args.extend(["--", "origin", &canonical, &mirrored]);
    let Some(text) = publisher.bounded_text(&args, LIMIT)? else {
        return Ok(None);
    };
    let mut listed = Vec::new();
    for line in text.lines() {
        let Some((oid, name)) = line.split_once('\t') else {
            continue;
        };
        let Some(rest) = name
            .strip_prefix(&format!("{base}/"))
            .or_else(|| name.strip_prefix(&format!("{mirror}/")))
        else {
            continue;
        };
        if oid.len() < 40 || !oid.bytes().all(|b| b.is_ascii_hexdigit()) {
            continue;
        }
        listed.push(ListedDecision {
            name: rest.to_string(),
            remote_ref: name.to_string(),
            oid: oid.to_string(),
        });
    }
    Ok(Some(listed))
}

/// Fetches the listed decisions to their local refs (`refs/adlc/remote/<run>/<name>`).
/// Only valid names are fetched. `Ok(false)` when origin did not answer in time.
pub fn fetch_remote_decisions(
    repo: &Path,
    run: &str,
    decisions: &[ListedDecision],
) -> Result<bool, Error> {
    let mut specs = Vec::new();
    for decision in decisions.iter().filter(|d| valid_name(&d.name)) {
        let local = decision.local_ref(run)?;
        specs.push(format!("+{}:{local}", decision.remote_ref));
    }
    if specs.is_empty() {
        return Ok(true);
    }
    let publisher = crate::program::Publisher::new(repo)?;
    let url = publisher.text(&["remote", "get-url", "origin"])?;
    let pack;
    let mut args = vec!["fetch", "--quiet", "--no-tags", "--no-write-fetch-head"];
    if crate::program::local_url(&url) {
        pack = format!("--upload-pack={}", publisher.pack("upload-pack", &url)?);
        args.push(&pack);
    }
    args.push("origin");
    args.extend(specs.iter().map(String::as_str));
    Ok(publisher.bounded_text(&args, LIMIT)?.is_some())
}

/// Reads a decision commit: it has no parent, and its tree holds exactly the decision
/// file and its signature, each a regular file of at most 16 KiB. Returns both files.
pub fn read_remote_decision(repo: &Path, commit: &str) -> Result<(Vec<u8>, Vec<u8>), String> {
    let invalid = |what: &str| format!("The decision commit {what}. Sign the decision again.");
    let kind = crate::git::text(repo, &["cat-file", "-t", commit], &[])
        .map_err(|_| invalid("cannot be read"))?;
    if kind != "commit" {
        return Err(invalid("is not a commit"));
    }
    let raw = crate::git::commit(repo, commit).map_err(|_| invalid("cannot be read"))?;
    let text = String::from_utf8_lossy(&raw);
    let header = text.split("\n\n").next().unwrap_or_default();
    if header.lines().any(|line| line.starts_with("parent ")) {
        return Err(invalid("has a parent"));
    }
    let tree = crate::git::run(repo, &["ls-tree", "-z", "-l", commit], &[])
        .map_err(|_| invalid("has no readable tree"))?;
    let mut decision = None;
    let mut signature = None;
    for entry in tree.split(|b| *b == 0).filter(|entry| !entry.is_empty()) {
        let entry = String::from_utf8_lossy(entry);
        let Some((meta, path)) = entry.split_once('\t') else {
            return Err(invalid("has an unreadable tree"));
        };
        let fields: Vec<&str> = meta.split_whitespace().collect();
        let [mode, "blob", oid, size] = fields.as_slice() else {
            return Err(invalid("holds something other than two files"));
        };
        if *mode != "100644" {
            return Err(invalid("holds a file that is not a regular file"));
        }
        let size: usize = size
            .parse()
            .map_err(|_| invalid("has an unreadable tree"))?;
        if size > MAX_FILE {
            return Err(invalid("holds a file larger than 16 KiB"));
        }
        let slot = match path {
            DECISION_FILE => &mut decision,
            SIGNATURE_FILE => &mut signature,
            _ => {
                return Err(invalid(
                    "holds a file other than the decision and its signature",
                ));
            }
        };
        let bytes = crate::git::run(repo, &["cat-file", "blob", oid], &[])
            .map_err(|_| invalid("has an unreadable file"))?;
        *slot = Some(bytes);
    }
    match (decision, signature) {
        (Some(decision), Some(signature)) => Ok((decision, signature)),
        _ => Err(invalid("does not hold both the decision and its signature")),
    }
}

/// Writes a decision commit with no parent and sets its local ref. Returns the commit.
pub fn write_remote_decision(
    repo: &Path,
    reference: &str,
    decision: &[u8],
    signature: &[u8],
) -> Result<String, Error> {
    let decision_blob = crate::git::blob(repo, decision)?;
    let signature_blob = crate::git::blob(repo, signature)?;
    let tree = crate::git::tree(
        repo,
        format!(
            "100644 blob {decision_blob}\t{DECISION_FILE}\0100644 blob {signature_blob}\t{SIGNATURE_FILE}\0"
        )
        .as_bytes(),
    )?;
    let commit = crate::git::text(repo, &["commit-tree", &tree, "-m", "Remote decision"], &[])?;
    crate::git::update(repo, reference, &commit, None)?;
    Ok(commit)
}

/// Writes the owner's countersignature of the closing statement `commit` of `run` as a
/// decision commit (contract §10, "Owner countersignature") and pushes it to origin.
/// The ref is [`countersign_ref`]. A new signature for the same closing statement, such
/// as after the first one expired, replaces the old one, here and on origin. Returns the
/// decision commit and the ref on origin.
pub fn publish_countersignature(
    repo: &Path,
    run: &str,
    commit: &str,
    decision: &[u8],
    signature: &[u8],
) -> Result<(String, String), Error> {
    let reference = countersign_ref(run, commit)?;
    let decision_blob = crate::git::blob(repo, decision)?;
    let signature_blob = crate::git::blob(repo, signature)?;
    let tree = crate::git::tree(
        repo,
        format!(
            "100644 blob {decision_blob}\t{DECISION_FILE}\0100644 blob {signature_blob}\t{SIGNATURE_FILE}\0"
        )
        .as_bytes(),
    )?;
    let written = crate::git::text(
        repo,
        &[
            "commit-tree",
            &tree,
            "--no-gpg-sign",
            "-m",
            "Owner countersignature",
        ],
        &[],
    )?;
    crate::git::run(repo, &["update-ref", &reference, &written], &[])?;
    let publisher = crate::program::Publisher::new(repo)?;
    let pushed = match crate::evidence::push_specs(
        &publisher,
        "origin",
        &[format!("+{reference}:{reference}")],
    ) {
        Ok(()) => reference,
        Err(first) => {
            let mirror = reference.replacen("refs/adlc/", "refs/heads/adlc/", 1);
            crate::evidence::push_specs(&publisher, "origin", &[format!("+{reference}:{mirror}")])
                .map(|()| mirror)
                .map_err(|_| first)?
        }
    };
    Ok((written, pushed))
}

/// Pushes a local `refs/adlc/…` ref to origin: first to `refs/adlc/…`, then, when origin
/// refuses that, to the branch mirror `refs/heads/adlc/…`. Returns the ref on origin.
pub fn push_ref(repo: &Path, reference: &str) -> Result<String, Error> {
    let publisher = crate::program::Publisher::new(repo)?;
    match crate::evidence::push_specs(&publisher, "origin", &[format!("{reference}:{reference}")]) {
        Ok(()) => Ok(reference.to_string()),
        Err(first) => {
            let mirror = reference.replacen("refs/adlc/", "refs/heads/adlc/", 1);
            crate::evidence::push_specs(&publisher, "origin", &[format!("{reference}:{mirror}")])
                .map(|()| mirror)
                .map_err(|_| first)
        }
    }
}

/// Pushes a decision's local ref to origin: first to `refs/adlc/…`, then, when origin
/// refuses that, to the branch mirror `refs/heads/adlc/…`. Returns the ref on origin.
pub fn push_remote_decision(repo: &Path, reference: &str) -> Result<String, Error> {
    push_ref(repo, reference)
}

/// Fetches `refs/heads/<branch>` from origin to `refs/remotes/origin/<branch>` and
/// returns its commit.
pub fn fetch_origin_branch(repo: &Path, branch: &str) -> Result<String, Error> {
    let valid = crate::git::text(repo, &["check-ref-format", "--branch", branch], &[]);
    if valid.is_err() || branch.starts_with('-') {
        return Err(Error::new(
            format!("{branch} is not a branch name."),
            "Pass the run's branch, as adlc-next runs shows it.",
        ));
    }
    let publisher = crate::program::Publisher::new(repo)?;
    let url = publisher.text(&["remote", "get-url", "origin"])?;
    let tracking = format!("refs/remotes/origin/{branch}");
    let spec = format!("+refs/heads/{branch}:{tracking}");
    let pack;
    let mut args = vec!["fetch", "--quiet", "--no-tags", "--no-write-fetch-head"];
    if crate::program::local_url(&url) {
        pack = format!("--upload-pack={}", publisher.pack("upload-pack", &url)?);
        args.push(&pack);
    }
    args.extend(["origin", &spec]);
    if publisher.bounded_text(&args, LIMIT)?.is_none() {
        return Err(Error::new(
            format!("git fetch of {branch} did not finish within 30 s."),
            "Check the connection to origin, then retry.",
        ));
    }
    crate::git::resolve(repo, &tracking)?.ok_or_else(|| {
        Error::new(
            format!("origin has no branch {branch}."),
            "Ask the agent to push the run branch, then retry.",
        )
    })
}

/// Fetches the run's certificate chain from origin and reads it, root first. The tip
/// goes to the local ref `refs/adlc/remote-cert/<run>`, so the clone's own certificate
/// ref of the run never changes. Origin's `refs/adlc/cert/<run>` and its branch mirror
/// must not name two different commits. The chain must pass the chain rules, without
/// signatures.
pub fn fetch_origin_chain(repo: &Path, run: &str) -> Result<Vec<(String, Vec<u8>)>, Error> {
    let canonical = crate::git::reference("cert", run)?;
    let mirror = crate::evidence::mirror_name(&canonical);
    let local = crate::git::reference("remote-cert", run)?;
    let publisher = crate::program::Publisher::new(repo)?;
    let url = publisher.text(&["remote", "get-url", "origin"])?;
    let pack;
    let mut args = vec!["ls-remote", "--refs"];
    if crate::program::local_url(&url) {
        pack = format!("--upload-pack={}", publisher.pack("upload-pack", &url)?);
        args.push(&pack);
    }
    args.extend(["--", "origin", &canonical, &mirror]);
    let late = || {
        Error::new(
            "git did not read the run's certificate from origin within 30 s.",
            "Check the connection to origin, then retry.",
        )
    };
    let text = publisher.bounded_text(&args, LIMIT)?.ok_or_else(late)?;
    let mut found: Vec<(&str, &str)> = Vec::new();
    for line in text.lines() {
        if let Some((oid, name)) = line.split_once('\t')
            && (name == canonical || name == mirror)
        {
            found.push((oid, name));
        }
    }
    let (oid, name) = match found.as_slice() {
        [] => {
            return Err(Error::new(
                format!("origin holds no certificate for run {run}."),
                "Ask the agent to finish the run and push its certificate refs, then retry.",
            ));
        }
        [one] => *one,
        [first, second] if first.0 == second.0 => *first,
        _ => {
            return Err(Error::new(
                format!(
                    "origin holds two different certificate refs for run {run}: {canonical} and {mirror}."
                ),
                "Ask the owner of origin to remove the ref that the run did not publish, then retry.",
            ));
        }
    };
    if oid.len() < 40 || !oid.bytes().all(|b| b.is_ascii_hexdigit()) {
        return Err(Error::new(
            format!("origin lists an invalid object id for {name}."),
            "Check origin, then retry.",
        ));
    }
    let spec = format!("+{name}:{local}");
    let pack;
    let mut args = vec!["fetch", "--quiet", "--no-tags", "--no-write-fetch-head"];
    if crate::program::local_url(&url) {
        pack = format!("--upload-pack={}", publisher.pack("upload-pack", &url)?);
        args.push(&pack);
    }
    args.extend(["origin", &spec]);
    publisher.bounded_text(&args, LIMIT)?.ok_or_else(late)?;
    if crate::git::resolve_live(repo, &local)?.as_deref() != Some(oid) {
        return Err(Error::new(
            format!("origin's {name} moved while it was read."),
            "Retry.",
        ));
    }
    let entries = crate::chain::read_chain_at(repo, &local)?;
    let statements: Vec<_> = entries.iter().map(|(_, bytes)| bytes.clone()).collect();
    crate::chain::check_statements(run, &statements, None)?;
    Ok(entries)
}

/// What origin lists for learn: the commit of its default branch and each certificate and
/// evidence ref, with mirror names (`refs/heads/adlc/...`) read as their canonical names.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct RemoteLearnRefs {
    /// The commit that origin's `HEAD` names, or `None` when origin lists no `HEAD`.
    pub head: Option<String>,
    /// Each canonical ref name and its object id. A canonical ref wins over its mirror.
    pub refs: std::collections::BTreeMap<String, String>,
}

/// Lists origin's `HEAD` and its `refs/adlc/cert/*` and `refs/adlc/evidence/*` refs, in both
/// publication namespaces. `Ok(None)` when origin did not answer in time.
pub fn list_remote_learn_refs(repo: &Path) -> Result<Option<RemoteLearnRefs>, Error> {
    let publisher = crate::program::Publisher::new(repo)?;
    let url = publisher.text(&["remote", "get-url", "origin"])?;
    let pack;
    let mut args = vec!["ls-remote"];
    if crate::program::local_url(&url) {
        pack = format!("--upload-pack={}", publisher.pack("upload-pack", &url)?);
        args.push(&pack);
    }
    args.extend([
        "--",
        "origin",
        "HEAD",
        "refs/adlc/cert/*",
        "refs/adlc/evidence/*",
        "refs/heads/adlc/cert/*",
        "refs/heads/adlc/evidence/*",
    ]);
    let Some(text) = publisher.bounded_text(&args, LIMIT)? else {
        return Ok(None);
    };
    Ok(Some(parse_learn_listing(&text)))
}

fn parse_learn_listing(text: &str) -> RemoteLearnRefs {
    let mut listed = RemoteLearnRefs::default();
    let mut mirrored = std::collections::BTreeMap::new();
    for line in text.lines() {
        let Some((oid, name)) = line.split_once('\t') else {
            continue;
        };
        if !crate::object_id(oid) || name.ends_with("^{}") {
            continue;
        }
        if name == "HEAD" {
            listed.head = Some(oid.to_string());
        } else if let Some(rest) = name.strip_prefix("refs/heads/adlc/") {
            mirrored.insert(format!("refs/adlc/{rest}"), oid.to_string());
        } else if name.starts_with("refs/adlc/") {
            listed.refs.insert(name.to_string(), oid.to_string());
        }
    }
    for (name, oid) in mirrored {
        listed.refs.entry(name).or_insert(oid);
    }
    listed
}

/// The name of origin's default branch, read from origin.
pub fn origin_default_branch(repo: &Path) -> Result<Option<String>, Error> {
    let publisher = crate::program::Publisher::new(repo)?;
    let url = publisher.text(&["remote", "get-url", "origin"])?;
    crate::evidence::remote_default(&publisher, &url)
}

#[cfg(test)]
mod tests {
    use super::{parse_learn_listing, valid_name};

    #[test]
    fn a_learn_listing_reads_mirrors_as_canonical_names() {
        let (a, b, c) = ("a".repeat(40), "b".repeat(40), "c".repeat(40));
        let text = format!(
            "{a}\tHEAD\n{b}\trefs/heads/adlc/cert/T-1\n{c}\trefs/adlc/cert/T-1\n{b}\trefs/heads/adlc/evidence/ab/T-2\nnot-an-id\trefs/adlc/cert/T-3\n"
        );
        let listed = parse_learn_listing(&text);
        assert_eq!(listed.head.as_deref(), Some(a.as_str()));
        // The canonical ref wins over its mirror; a mirror alone keeps its canonical name.
        assert_eq!(listed.refs["refs/adlc/cert/T-1"], c);
        assert_eq!(listed.refs["refs/adlc/evidence/ab/T-2"], b);
        assert_eq!(listed.refs.len(), 2);
    }

    #[test]
    fn names_sort_by_time_and_have_one_shape() {
        assert!(valid_name("20261201T100000Z-remote-0123456789ab"));
        assert!(!valid_name("20261201T100000Z-remote-0123456789AB"));
        assert!(!valid_name("20261201T100000Z-remote-0123456789a"));
        assert!(!valid_name("../x"));
        assert!("20261201T100000Z-remote-0123456789ab" < "20261202T000000Z-remote-000000000000");
    }
}
