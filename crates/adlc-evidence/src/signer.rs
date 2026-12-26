//! Delegated run signers (contract §9.3, "Delegated run signers"). A run on a machine
//! without a signer of the allowed domain signs its statements with a run key. The owner's
//! remote plan approval, or the owner's remote delegation for a run without one, names that
//! key. The gate then lets the key certify statements of that one run, for a limited time.
//! The key is never a person: a person's statement certifies under it only when it came
//! from a remote decision.
use crate::{ApprovalSource, Error};
use std::path::Path;
use std::time::Duration;

/// The file that holds the public key in a signer commit.
pub const SIGNER_FILE: &str = "signer.pub";

/// The evidence entry of a closing statement that holds the owner's `delegate` decisions
/// for the run: a JSON list of `adlc.remote-record/1` records (contract §9.3).
pub const SIGNER_DELEGATIONS_EVIDENCE: &str = "signer-delegations";

/// The most `delegate` decisions that one closing statement records.
pub const MAX_SIGNER_DELEGATIONS: usize = 8;

/// The most bytes of the public key file.
const MAX_FILE: usize = 1024;

/// How long each network git call may take.
const LIMIT: Duration = Duration::from_secs(30);

/// One delegation that the gate found to hold: the owner's remote decision `id` lets
/// `key` sign statements of the run before `expires`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Delegation {
    /// The id of the remote decision that carries the delegation.
    pub id: String,
    /// The delegated public key: `ssh-ed25519` and its base64 text.
    pub key: String,
    /// A UTC time `YYYY-MM-DDTHH:MM:SSZ`.
    pub expires: String,
    /// `None` for a delegation in the owner's remote plan approval. For a delegation in
    /// the owner's remote `delegate` decision, the decision's issue time, a UTC time: the
    /// delegation covers only statements from that time on, and it also covers an
    /// express or policy plan approval.
    pub from: Option<String>,
}

/// Whether `time` has the shape `YYYY-MM-DDTHH:MM:SSZ`. Two such times compare as text.
fn utc_shape(time: &str) -> bool {
    let shape = b"0000-00-00T00:00:00Z";
    time.len() == shape.len()
        && time.bytes().zip(shape).all(|(b, s)| match s {
            b'0' => b.is_ascii_digit(),
            _ => b == *s,
        })
}

/// Judges one statement whose signature verifies with the delegated key of `delegation`.
/// Returns the reason when the delegation does not certify the statement.
///
/// - A waiver never certifies under a delegated key, whoever wrote it: the holder of the
///   key could otherwise sign a policy waiver of any step.
/// - A statement with the actor `person` certifies only when it is a plan approval or a
///   feedback round whose source is `remote`. The gate checks the remote decision of
///   each of these.
/// - Under the owner's remote plan approval, a plan approval certifies only from a
///   person's remote decision. The holder of the key could otherwise sign an express or
///   policy approval of another plan. Under the owner's `delegate` decision, an express
///   or policy plan approval certifies too: the owner delegated a run that has no
///   person's approval, and the gate's express and policy checks still apply.
/// - The checker's own clock `now` must be before the delegation's expiry. The run writes
///   the statement's time, so that time alone cannot end a delegation.
/// - The statement's time must be before the expiry too.
/// - Under a `delegate` decision, the statement's time must not be before the decision's
///   issue time: the owner delegates only what the run signs after the owner signed.
pub fn judge_delegated(
    delegation: &Delegation,
    step: &str,
    actor: &str,
    source: Option<ApprovalSource>,
    time: &str,
    now: &str,
) -> Result<(), &'static str> {
    if step == crate::WAIVER_STEP {
        return Err("delegated-signer-waiver");
    }
    let remote_decision = source == Some(ApprovalSource::Remote)
        && matches!(step, "plan-approval" | crate::FEEDBACK_ROUND_STEP);
    if actor == "person" && !remote_decision {
        return Err("delegated-signer-person");
    }
    let delegated_run =
        delegation.from.is_some() && matches!(actor, "express" | "policy" | "leader");
    if step == "plan-approval" && actor != "person" && !delegated_run {
        return Err("delegated-signer-approval");
    }
    let expires = delegation.expires.as_str();
    if !utc_shape(time)
        || !utc_shape(now)
        || !utc_shape(expires)
        || time >= expires
        || now >= expires
    {
        return Err("delegated-signer-expired");
    }
    if let Some(from) = delegation.from.as_deref()
        && (!utc_shape(from) || time < from)
    {
        return Err("delegated-signer-early");
    }
    Ok(())
}

/// The delegation whose key is `signer`, the public key that signed a statement. `None`
/// when `signer` is not a valid signer key or is another key than the delegated one. The
/// chain check proves the signer with the commit's SSH signature ([`signed_by`]); this
/// compares two keys that are already known.
pub fn delegation_for_signer<'a>(
    delegation: &'a Delegation,
    signer: &str,
) -> Option<&'a Delegation> {
    (valid_signer_key(signer) && signer == delegation.key).then_some(delegation)
}

/// Whether a delegation may replace `outcome`: the statement has a signature, and only
/// the host's check of the signer or the domain rule kept it from certifying. An
/// unsigned statement, an eval statement and a refused approval stay as they are.
pub fn delegable(outcome: &crate::Outcome) -> bool {
    matches!(
        outcome,
        crate::Outcome::EvidenceOnly { reason }
            if reason == "signature-not-verified" || reason == "identity-not-allowed"
    )
}

/// The outcome of a statement after the delegations. `outcome` is the judgement by the
/// host and the domain. `signed_by` is the holding delegation whose key verifies the
/// statement's signature, when there is one. `now` is the checker's own clock. Returns the outcome and, when the
/// delegation certified the statement, the delegation's id.
pub fn delegated_outcome(
    outcome: crate::Outcome,
    signed_by: Option<&Delegation>,
    step: &str,
    actor: &str,
    source: Option<ApprovalSource>,
    time: &str,
    now: &str,
) -> (crate::Outcome, Option<String>) {
    let Some(delegation) = signed_by.filter(|_| delegable(&outcome)) else {
        return (outcome, None);
    };
    match judge_delegated(delegation, step, actor, source, time, now) {
        Ok(()) => (crate::Outcome::Certified, Some(delegation.id.clone())),
        Err(reason) => (
            crate::Outcome::EvidenceOnly {
                reason: reason.into(),
            },
            None,
        ),
    }
}

/// Chooses the delegation that judges a statement, from the holding delegations whose key
/// verifies its signature. A run can hold more than one delegation of the same key: a
/// newer remote plan approval delegates it again. Returns the first one that
/// [`judge_delegated`] accepts. When none does, returns the first one, so that its refusal
/// names the reason. Returns `None` only when `verifying` is empty.
pub fn judging_delegation<'a>(
    verifying: &[&'a Delegation],
    step: &str,
    actor: &str,
    source: Option<ApprovalSource>,
    time: &str,
    now: &str,
) -> Option<&'a Delegation> {
    verifying
        .iter()
        .find(|d| judge_delegated(d, step, actor, source, time, now).is_ok())
        .or_else(|| verifying.first())
        .copied()
}

/// A private folder that is removed on drop.
struct Scratch(std::path::PathBuf);

impl Scratch {
    #[expect(
        clippy::disallowed_methods,
        reason = "a unique temporary folder name reads the system clock"
    )]
    fn new() -> Result<Self, Error> {
        // scratch: allow: production code; a private folder for the allowed-signers file.
        let temp = std::env::temp_dir();
        for attempt in 0..16 {
            let stamp = std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap_or_default()
                .as_nanos();
            let path = temp.join(format!(
                "adlc-signer-{}-{stamp}-{attempt}",
                std::process::id()
            ));
            #[cfg_attr(not(unix), allow(unused_mut))]
            let mut builder = std::fs::DirBuilder::new();
            #[cfg(unix)]
            std::os::unix::fs::DirBuilderExt::mode(&mut builder, 0o700);
            match builder.create(&path) {
                Ok(()) => return Ok(Self(path)),
                Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => continue,
                Err(_) => break,
            }
        }
        Err(Error::new(
            "Cannot create a private folder for the signer check.",
            "Make the system temporary folder writable, then retry.",
        ))
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// Whether `text` is `ssh-ed25519`, one space and 68 base64 characters.
pub fn valid_signer_key(text: &str) -> bool {
    text.strip_prefix("ssh-ed25519 ").is_some_and(|data| {
        data.len() == 68
            && data
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'+' | b'/'))
    })
}

/// Whether the commit carries one SSH signature that verifies with `key`. Any doubt is
/// `false`: an invalid key, another signature format or a failed check.
pub fn signed_by(repo: &Path, commit: &str, key: &str) -> bool {
    if !valid_signer_key(key) {
        return false;
    }
    let Ok(scratch) = Scratch::new() else {
        return false;
    };
    let file = scratch.0.join("allowed_signers");
    if std::fs::write(&file, format!("* namespaces=\"git\" {key}\n")).is_err() {
        return false;
    }
    crate::sign::verify(repo, commit, &crate::Verify::AllowedSigners(file)).is_ok()
}

/// Makes the run key at `key`: an Ed25519 SSH key pair with no passphrase and no comment.
/// The folder of `key` must exist. Returns the public key.
pub fn generate_run_key(repo: &Path, key: &Path) -> Result<String, Error> {
    let program = crate::sign::signing_ssh_keygen(repo)?;
    let cannot = || {
        Error::new(
            "Cannot make the run's signer key.",
            "Install ssh-keygen outside the repository and make the run folder writable, then retry.",
        )
    };
    // The key is an absolute path, so ssh-keygen never reads it as an option. No shell
    // reads any argument.
    if !key.is_absolute() {
        return Err(cannot());
    }
    let status = std::process::Command::new(&program.executable)
        .args(["-q", "-t", "ed25519", "-N", "", "-C", "", "-f"])
        .arg(crate::sign::ssh_path(key))
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .status()
        .map_err(|_| cannot())?;
    if !status.success() {
        return Err(cannot());
    }
    run_public_key(repo, key)
}

/// The public half of the run key at `key`, read from the private key itself.
pub fn run_public_key(repo: &Path, key: &Path) -> Result<String, Error> {
    let public = crate::sign::eval_public_key(repo, key).map_err(|_| {
        Error::new(
            "Cannot read the run's signer key.",
            "Start a new run; its core makes a new signer key.",
        )
    })?;
    if !valid_signer_key(&public) {
        return Err(Error::new(
            "The run's signer key is not an Ed25519 SSH key.",
            "Start a new run; its core makes a new signer key.",
        ));
    }
    Ok(public)
}

/// The local ref of a run's signer key: `refs/adlc/signer/<run>`.
pub fn signer_ref(run: &str) -> Result<String, Error> {
    crate::git::reference("signer", run)
}

/// Writes the signer commit, with no parent and `key` as its only file, and sets the
/// run's signer ref. Then pushes the ref to origin: first to `refs/adlc/…`, then, when
/// origin refuses that, to the branch mirror. Returns the ref on origin.
pub fn publish_signer(repo: &Path, run: &str, key: &str) -> Result<String, Error> {
    let reference = signer_ref(run)?;
    let blob = crate::git::blob(repo, format!("{key}\n").as_bytes())?;
    let tree = crate::git::tree(
        repo,
        format!("100644 blob {blob}\t{SIGNER_FILE}\0").as_bytes(),
    )?;
    let existing = crate::git::resolve(repo, &reference)?;
    let same = existing.as_deref().is_some_and(|commit| {
        crate::git::text(repo, &["rev-parse", &format!("{commit}^{{tree}}")], &[])
            .is_ok_and(|found| found == tree)
    });
    if !same {
        let commit = crate::git::text(
            repo,
            &["commit-tree", &tree, "--no-gpg-sign", "-m", "Run signer"],
            &[],
        )?;
        crate::git::run(repo, &["update-ref", &reference, &commit], &[])?;
    }
    crate::remote::push_remote_decision(repo, &reference)
}

/// Reads the signer key that origin holds for `run`, in either publication namespace.
/// `Ok(None)` when origin holds none. Two different commits, a commit with a parent, or
/// a tree that is not exactly one valid public key file is an error.
pub fn fetch_origin_signer(repo: &Path, run: &str) -> Result<Option<String>, Error> {
    let canonical = signer_ref(run)?;
    let mirror = crate::evidence::mirror_name(&canonical);
    let local = crate::git::reference("remote-signer", run)?;
    let publisher = crate::program::Publisher::new(repo)?;
    let url = publisher.text(&["remote", "get-url", "origin"])?;
    let late = || {
        Error::new(
            "git did not read the run's signer key from origin within 30 s.",
            "Check the connection to origin, then retry.",
        )
    };
    let invalid = |what: &str| {
        Error::new(
            format!("origin's signer ref for run {run} {what}."),
            "Ask the agent to call next for the run, so that its core publishes the signer key again. Then approve again.",
        )
    };
    let pack;
    let mut args = vec!["ls-remote", "--refs"];
    if crate::program::local_url(&url) {
        pack = format!("--upload-pack={}", publisher.pack("upload-pack", &url)?);
        args.push(&pack);
    }
    args.extend(["--", "origin", &canonical, &mirror]);
    let text = publisher.bounded_text(&args, LIMIT)?.ok_or_else(late)?;
    let found: Vec<(&str, &str)> = text
        .lines()
        .filter_map(|line| line.split_once('\t'))
        .filter(|(_, name)| *name == canonical || *name == mirror)
        .collect();
    let (oid, name) = match found.as_slice() {
        [] => return Ok(None),
        [one] => *one,
        [first, second] if first.0 == second.0 => *first,
        _ => return Err(invalid("names two different commits")),
    };
    if !crate::object_id(oid) {
        return Err(invalid("lists an invalid object id"));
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
        return Err(invalid("moved while it was read"));
    }
    let kind = crate::git::text(repo, &["cat-file", "-t", oid], &[])
        .map_err(|_| invalid("cannot be read"))?;
    if kind != "commit" {
        return Err(invalid("is not a commit"));
    }
    let raw = crate::git::commit(repo, oid).map_err(|_| invalid("cannot be read"))?;
    let header = String::from_utf8_lossy(&raw);
    let header = header.split("\n\n").next().unwrap_or_default();
    if header.lines().any(|line| line.starts_with("parent ")) {
        return Err(invalid("has a parent"));
    }
    let tree = crate::git::run(repo, &["ls-tree", "-z", "-l", oid], &[])
        .map_err(|_| invalid("has no readable tree"))?;
    let entries: Vec<_> = tree
        .split(|b| *b == 0)
        .filter(|entry| !entry.is_empty())
        .collect();
    let [entry] = entries.as_slice() else {
        return Err(invalid("does not hold exactly one file"));
    };
    let entry = String::from_utf8_lossy(entry);
    let Some((meta, SIGNER_FILE)) = entry.split_once('\t') else {
        return Err(invalid("holds a file other than the signer key"));
    };
    let fields: Vec<&str> = meta.split_whitespace().collect();
    let ["100644", "blob", blob, size] = fields.as_slice() else {
        return Err(invalid("holds a file that is not a regular file"));
    };
    if size.parse::<usize>().map_or(true, |size| size > MAX_FILE) {
        return Err(invalid("holds a file larger than 1 KiB"));
    }
    let bytes = crate::git::run(repo, &["cat-file", "blob", blob], &[])
        .map_err(|_| invalid("has an unreadable file"))?;
    let text = String::from_utf8(bytes).map_err(|_| invalid("holds a key that is not text"))?;
    let key = text.strip_suffix('\n').unwrap_or(&text);
    if !valid_signer_key(key) {
        return Err(invalid("does not hold one Ed25519 SSH public key"));
    }
    Ok(Some(key.to_string()))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The checker's clock in these tests, before the expiry.
    const NOW: &str = "2026-12-03T00:00:00Z";

    fn delegation() -> Delegation {
        Delegation {
            id: "remote-0123456789ab".into(),
            key: format!("ssh-ed25519 {}", "A".repeat(68)),
            expires: "2026-12-08T10:00:00Z".into(),
            from: None,
        }
    }

    #[test]
    fn a_delegated_key_certifies_the_run_and_never_a_person_without_a_remote_decision() {
        let d = delegation();
        let at = "2026-12-02T10:00:00Z";
        for actor in ["run", "express", "policy"] {
            assert_eq!(judge_delegated(&d, "build", actor, None, at, NOW), Ok(()));
        }
        for actor in ["express", "policy"] {
            assert_eq!(
                judge_delegated(&d, "plan-approval", actor, None, at, NOW),
                Err("delegated-signer-approval")
            );
        }
        for actor in ["policy", "person", "run"] {
            assert_eq!(
                judge_delegated(&d, crate::WAIVER_STEP, actor, None, at, NOW),
                Err("delegated-signer-waiver")
            );
        }
        for step in ["plan-approval", crate::FEEDBACK_ROUND_STEP] {
            assert_eq!(
                judge_delegated(&d, step, "person", Some(ApprovalSource::Remote), at, NOW),
                Ok(())
            );
        }
        assert_eq!(
            judge_delegated(
                &d,
                crate::WAIVER_STEP,
                "person",
                Some(ApprovalSource::Remote),
                at,
                NOW
            ),
            Err("delegated-signer-waiver")
        );
        for source in [
            None,
            Some(ApprovalSource::Terminal),
            Some(ApprovalSource::Chat),
            Some(ApprovalSource::Prompt),
        ] {
            assert_eq!(
                judge_delegated(&d, "plan-approval", "person", source, at, NOW),
                Err("delegated-signer-person")
            );
        }
    }

    #[test]
    fn a_delegate_decision_certifies_express_and_policy_runs_from_its_issue_time() {
        let d = Delegation {
            from: Some("2026-12-02T00:00:00Z".into()),
            ..delegation()
        };
        let at = "2026-12-02T10:00:00Z";
        for actor in ["express", "policy"] {
            assert_eq!(
                judge_delegated(&d, "plan-approval", actor, None, at, NOW),
                Ok(())
            );
        }
        assert_eq!(judge_delegated(&d, "build", "run", None, at, NOW), Ok(()));
        // At the issue time, the statement is covered; one second before, it is not.
        assert_eq!(
            judge_delegated(&d, "build", "run", None, "2026-12-02T00:00:00Z", NOW),
            Ok(())
        );
        for time in ["2026-12-01T23:59:59Z", "2026-11-30T00:00:00Z"] {
            assert_eq!(
                judge_delegated(&d, "plan-approval", "express", None, time, NOW),
                Err("delegated-signer-early")
            );
        }
        // The other rules stay: waivers, persons without a remote decision, expiry.
        assert_eq!(
            judge_delegated(&d, crate::WAIVER_STEP, "policy", None, at, NOW),
            Err("delegated-signer-waiver")
        );
        assert_eq!(
            judge_delegated(
                &d,
                "plan-approval",
                "person",
                Some(ApprovalSource::Prompt),
                at,
                NOW
            ),
            Err("delegated-signer-person")
        );
        assert_eq!(
            judge_delegated(&d, "build", "run", None, at, "2026-12-08T10:00:00Z"),
            Err("delegated-signer-expired")
        );
        let unreadable = Delegation {
            from: Some("today".into()),
            ..delegation()
        };
        assert_eq!(
            judge_delegated(&unreadable, "build", "run", None, at, NOW),
            Err("delegated-signer-early")
        );
    }

    #[test]
    fn a_delegated_key_certifies_only_before_its_expiry() {
        let d = delegation();
        assert_eq!(
            judge_delegated(&d, "build", "run", None, "2026-12-08T09:59:59Z", NOW),
            Ok(())
        );
        // A statement with an earlier time does not certify once the checker's clock is at
        // the expiry: the run writes that time.
        for now in ["2026-12-08T10:00:00Z", "2026-12-20T00:00:00Z", "later", ""] {
            assert_eq!(
                judge_delegated(&d, "build", "run", None, "2026-12-02T10:00:00Z", now),
                Err("delegated-signer-expired")
            );
        }
        for time in ["2026-12-08T10:00:00Z", "2026-12-09T00:00:00Z", "soon", ""] {
            assert_eq!(
                judge_delegated(&d, "build", "run", None, time, NOW),
                Err("delegated-signer-expired")
            );
        }
    }

    #[test]
    fn a_newer_delegation_of_the_same_key_judges_after_the_older_one_expires() {
        let old = Delegation {
            id: "remote-000000000001".into(),
            expires: "2026-12-04T00:00:00Z".into(),
            ..delegation()
        };
        let new = Delegation {
            id: "remote-000000000002".into(),
            ..delegation()
        };
        let at = "2026-12-02T10:00:00Z";
        let pick = |verifying: &[&Delegation], now: &str| {
            judging_delegation(verifying, "build", "run", None, at, now).map(|d| d.id.clone())
        };
        // Before both expiries, the first one judges.
        assert_eq!(pick(&[&old, &new], NOW), Some(old.id.clone()));
        // From the older expiry on, the newer one still holds, in either order.
        let later = "2026-12-05T00:00:00Z";
        assert_eq!(pick(&[&old, &new], later), Some(new.id.clone()));
        assert_eq!(pick(&[&new, &old], later), Some(new.id.clone()));
        // When none holds, the first one judges, so the statement stays evidence only.
        let expired = "2026-12-08T10:00:00Z";
        assert_eq!(pick(&[&old, &new], expired), Some(old.id.clone()));
        let (outcome, by) = delegated_outcome(
            crate::Outcome::EvidenceOnly {
                reason: "identity-not-allowed".into(),
            },
            judging_delegation(&[&old, &new], "build", "run", None, at, expired),
            "build",
            "run",
            None,
            at,
            expired,
        );
        assert_eq!(
            outcome,
            crate::Outcome::EvidenceOnly {
                reason: "delegated-signer-expired".into()
            }
        );
        assert_eq!(by, None);
        // A refusal that no delegation can lift keeps its reason.
        assert_eq!(
            judging_delegation(&[&old, &new], "plan-approval", "run", None, at, NOW)
                .map(|d| d.id.clone()),
            Some(old.id.clone())
        );
        assert_eq!(pick(&[], NOW), None);
    }

    #[test]
    fn a_signer_key_has_one_type_and_one_length() {
        assert!(valid_signer_key(&delegation().key));
        assert!(!valid_signer_key(&format!("ssh-rsa {}", "A".repeat(68))));
        assert!(!valid_signer_key(&format!(
            "ssh-ed25519 {}",
            "A".repeat(67)
        )));
        assert!(!valid_signer_key(&format!(
            "ssh-ed25519 {} x",
            "A".repeat(68)
        )));
    }
}
