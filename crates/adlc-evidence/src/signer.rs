//! Delegated run signers (contract §9.3, "Delegated run signers"). A run on a machine
//! without a signer of the allowed domain signs its statements with a run key. An owner
//! key signs a delegation file that binds that key to one run of one repository, for a
//! limited time. The gate then lets the key certify statements of that run. The key is
//! never a person: a person's statement certifies under it only when it came from a
//! remote decision that holds.
use crate::{ApprovalSource, Error};
use std::path::Path;
use std::time::Duration;

/// The file that holds the public key in a signer commit.
pub const SIGNER_FILE: &str = "signer.pub";

/// The name of the closing statement's evidence entry that records the run's signer
/// delegations (contract §9.2).
pub const SIGNER_DELEGATIONS: &str = "signer-delegations";

/// The most bytes of the public key file.
const MAX_FILE: usize = 1024;

/// How long each network git call may take.
const LIMIT: Duration = Duration::from_secs(30);

/// One delegation that the checker found to hold: an owner key signed that `key` may
/// sign statements of the run from `issued` until before `expires`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Delegation {
    /// The id of the delegation file: `signer-` and 12 hex digits.
    pub id: String,
    /// The delegated public key: `ssh-ed25519` and its base64 text.
    pub key: String,
    /// UTC times `YYYY-MM-DDTHH:MM:SSZ`.
    pub issued: String,
    pub expires: String,
    /// The SHA-256 fingerprint of the owner key that signed the delegation.
    pub owner: String,
}

/// What the checker knows about one statement that a delegated key signed.
#[derive(Debug, Clone, Copy)]
pub struct Delegated<'a> {
    pub step: &'a str,
    pub actor: &'a str,
    pub source: Option<ApprovalSource>,
    /// Whether the statement's own remote decision holds against the trusted base. Only
    /// a remote plan approval or a remote feedback round has one.
    pub remote_holds: bool,
    /// The statement's `time`, which the run writes.
    pub time: &'a str,
    /// The checker's own clock.
    pub now: &'a str,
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
/// Returns the reason when the delegation does not certify the statement. The rules
/// apply in this order:
///
/// 1. A waiver never certifies under a delegated key, whoever wrote it.
/// 2. A statement with the actor `person` certifies only when it is a plan approval or a
///    feedback round whose source is `remote`, and only when its remote decision holds.
/// 3. The statement's time must be from `issued` until before `expires`, and the
///    checker's own clock must be before `expires`. The run writes the statement's time,
///    so that time alone can never keep a delegation alive.
///
/// Any other statement certifies, including an express or policy approval: the
/// checker's own rules for those approvals apply before this one.
pub fn judge_delegated(delegation: &Delegation, st: Delegated<'_>) -> Result<(), &'static str> {
    if st.step == crate::WAIVER_STEP {
        return Err("delegated-signer-waiver");
    }
    if st.actor == "person" {
        let remote = st.source == Some(ApprovalSource::Remote)
            && matches!(st.step, "plan-approval" | crate::FEEDBACK_ROUND_STEP);
        if !remote {
            return Err("delegated-signer-person");
        }
        if !st.remote_holds {
            return Err("delegated-signer-remote");
        }
    }
    let (issued, expires) = (delegation.issued.as_str(), delegation.expires.as_str());
    if !utc_shape(st.time) || !utc_shape(st.now) || !utc_shape(issued) || !utc_shape(expires) {
        return Err("delegated-signer-expired");
    }
    if st.time < issued {
        return Err("delegated-signer-not-yet");
    }
    if st.time >= expires || st.now >= expires {
        return Err("delegated-signer-expired");
    }
    Ok(())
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
/// statement's signature, when there is one. `delegated` says whether the run holds any
/// delegation at all: then a delegable statement that no delegated key signed is
/// `delegated-signer-key`. Returns the outcome and, when a delegation certified the
/// statement, its id.
pub fn delegated_outcome(
    outcome: crate::Outcome,
    signed_by: Option<&Delegation>,
    delegated: bool,
    st: Delegated<'_>,
) -> (crate::Outcome, Option<String>) {
    if !delegable(&outcome) {
        return (outcome, None);
    }
    let Some(delegation) = signed_by else {
        if delegated {
            return (
                crate::Outcome::EvidenceOnly {
                    reason: "delegated-signer-key".into(),
                },
                None,
            );
        }
        return (outcome, None);
    };
    match judge_delegated(delegation, st) {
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
/// verifies its signature. A run can hold more than one delegation of the same key: the
/// owner delegates it again for a later window. Returns the first one that
/// [`judge_delegated`] accepts. When none does, returns the first one, so that its refusal
/// names the reason. Returns `None` only when `verifying` is empty.
pub fn judging_delegation<'a>(
    verifying: &[&'a Delegation],
    st: Delegated<'_>,
) -> Option<&'a Delegation> {
    verifying
        .iter()
        .find(|d| judge_delegated(d, st).is_ok())
        .or_else(|| verifying.first())
        .copied()
}

/// A private folder that is removed on drop.
struct Scratch(std::path::PathBuf);

impl Scratch {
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
    let program = crate::program::trusted_program("ssh-keygen", repo)?;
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
        .arg(key)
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
    if crate::git::resolve(repo, &local)?.as_deref() != Some(oid) {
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

    /// The checker's clock in these tests, inside the window.
    const NOW: &str = "2026-12-03T00:00:00Z";

    fn delegation() -> Delegation {
        Delegation {
            id: "signer-0123456789ab".into(),
            key: format!("ssh-ed25519 {}", "A".repeat(68)),
            issued: "2026-12-01T10:00:00Z".into(),
            expires: "2026-12-08T10:00:00Z".into(),
            owner: "SHA256:synthetic".into(),
        }
    }

    fn st<'a>(step: &'a str, actor: &'a str, source: Option<ApprovalSource>) -> Delegated<'a> {
        Delegated {
            step,
            actor,
            source,
            remote_holds: true,
            time: "2026-12-02T10:00:00Z",
            now: NOW,
        }
    }

    #[test]
    fn a_delegated_key_certifies_the_run_express_and_policy_but_never_a_waiver() {
        let d = delegation();
        for actor in ["run", "express", "policy"] {
            assert_eq!(judge_delegated(&d, st("build", actor, None)), Ok(()));
            assert_eq!(
                judge_delegated(&d, st("plan-approval", actor, None)),
                Ok(())
            );
        }
        for actor in ["policy", "person", "run"] {
            assert_eq!(
                judge_delegated(
                    &d,
                    st(crate::WAIVER_STEP, actor, Some(ApprovalSource::Terminal))
                ),
                Err("delegated-signer-waiver")
            );
        }
    }

    #[test]
    fn a_person_certifies_under_a_delegated_key_only_from_a_remote_decision_that_holds() {
        let d = delegation();
        for step in ["plan-approval", crate::FEEDBACK_ROUND_STEP] {
            assert_eq!(
                judge_delegated(&d, st(step, "person", Some(ApprovalSource::Remote))),
                Ok(())
            );
            let mut refused = st(step, "person", Some(ApprovalSource::Remote));
            refused.remote_holds = false;
            assert_eq!(judge_delegated(&d, refused), Err("delegated-signer-remote"));
            for source in [
                None,
                Some(ApprovalSource::Terminal),
                Some(ApprovalSource::Chat),
                Some(ApprovalSource::Prompt),
            ] {
                assert_eq!(
                    judge_delegated(&d, st(step, "person", source)),
                    Err("delegated-signer-person")
                );
            }
        }
        assert_eq!(
            judge_delegated(&d, st("build", "person", Some(ApprovalSource::Remote))),
            Err("delegated-signer-person")
        );
    }

    #[test]
    fn a_delegated_key_certifies_only_inside_its_window() {
        let d = delegation();
        let at = |time: &'static str, now: &'static str| Delegated {
            time,
            now,
            ..st("build", "run", None)
        };
        assert_eq!(judge_delegated(&d, at("2026-12-01T10:00:00Z", NOW)), Ok(()));
        assert_eq!(judge_delegated(&d, at("2026-12-08T09:59:59Z", NOW)), Ok(()));
        assert_eq!(
            judge_delegated(&d, at("2026-12-01T09:59:59Z", NOW)),
            Err("delegated-signer-not-yet")
        );
        // A statement with an earlier time does not certify once the checker's clock is at
        // the expiry: the run writes that time.
        for now in ["2026-12-08T10:00:00Z", "2026-12-20T00:00:00Z", "later", ""] {
            assert_eq!(
                judge_delegated(&d, at("2026-12-02T10:00:00Z", now)),
                Err("delegated-signer-expired")
            );
        }
        for time in ["2026-12-08T10:00:00Z", "2026-12-09T00:00:00Z", "soon", ""] {
            assert_eq!(
                judge_delegated(&d, at(time, NOW)),
                Err("delegated-signer-expired")
            );
        }
    }

    #[test]
    fn a_statement_that_no_delegated_key_signed_names_the_key() {
        let outcome = || crate::Outcome::EvidenceOnly {
            reason: "identity-not-allowed".into(),
        };
        let (judged, by) = delegated_outcome(outcome(), None, true, st("build", "run", None));
        assert_eq!(
            judged,
            crate::Outcome::EvidenceOnly {
                reason: "delegated-signer-key".into()
            }
        );
        assert_eq!(by, None);
        // Without any delegation, the outcome stays.
        let (judged, _) = delegated_outcome(outcome(), None, false, st("build", "run", None));
        assert_eq!(judged, outcome());
        // A certified or unsigned statement never changes.
        let (judged, _) = delegated_outcome(
            crate::Outcome::Unsigned,
            Some(&delegation()),
            true,
            st("build", "run", None),
        );
        assert_eq!(judged, crate::Outcome::Unsigned);
    }

    #[test]
    fn a_newer_delegation_of_the_same_key_judges_after_the_older_one_expires() {
        let old = Delegation {
            id: "signer-000000000001".into(),
            expires: "2026-12-04T00:00:00Z".into(),
            ..delegation()
        };
        let new = Delegation {
            id: "signer-000000000002".into(),
            ..delegation()
        };
        let pick = |verifying: &[&Delegation], now: &'static str| {
            judging_delegation(
                verifying,
                Delegated {
                    now,
                    ..st("build", "run", None)
                },
            )
            .map(|d| d.id.clone())
        };
        assert_eq!(pick(&[&old, &new], NOW), Some(old.id.clone()));
        let later = "2026-12-05T00:00:00Z";
        assert_eq!(pick(&[&old, &new], later), Some(new.id.clone()));
        assert_eq!(pick(&[&new, &old], later), Some(new.id.clone()));
        // When none holds, the first one judges, so the statement stays evidence only.
        let expired = "2026-12-08T10:00:00Z";
        assert_eq!(pick(&[&old, &new], expired), Some(old.id.clone()));
        let at = Delegated {
            now: expired,
            ..st("build", "run", None)
        };
        let (outcome, by) = delegated_outcome(
            crate::Outcome::EvidenceOnly {
                reason: "identity-not-allowed".into(),
            },
            judging_delegation(&[&old, &new], at),
            true,
            at,
        );
        assert_eq!(
            outcome,
            crate::Outcome::EvidenceOnly {
                reason: "delegated-signer-expired".into()
            }
        );
        assert_eq!(by, None);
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
