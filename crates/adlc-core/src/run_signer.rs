//! The run key of a delegated run signer (contract §9.3, "Delegated run signers"). On an
//! agent's machine, such as a cloud container, the git signer is often outside the
//! allowed domain. When the run base allows delegated signers, the core makes one key for
//! the run at start and publishes its public half. The owner's remote plan approval, or
//! the owner's remote `delegate` decision for a run without one, then names that key, and
//! the gate lets it certify this run's statements. The key proves no person.
use crate::{git::Repo, refusal::Refusal, state, state::RunState};
use adlc_signals::remote::{self, Action, Decision, Expected, Record};
use serde_json::{Value, json};
use std::path::PathBuf;

/// The run key's file in the run folder. `ssh-keygen` writes the public half next to it.
const KEY_FILE: &str = "signer-key";

fn key_path(repo: &Repo, run: &str) -> PathBuf {
    state::run_dir(&repo.common_dir, run).join(KEY_FILE)
}

/// The signer of a run that holds a run key. `None` for a run without one.
pub(crate) fn signer(repo: &Repo, run: &str) -> Option<adlc_evidence::Signer> {
    let key = key_path(repo, run);
    std::fs::symlink_metadata(&key)
        .is_ok_and(|meta| meta.is_file())
        .then_some(adlc_evidence::Signer::RunKey { key })
}

/// The public half of the run's key. `None` for a run without a readable run key.
pub(crate) fn public_key(repo: &Repo, run: &str) -> Option<String> {
    signer(repo, run)?;
    adlc_evidence::run_public_key(&repo.top, &key_path(repo, run)).ok()
}

/// The allowed email domain of a run base that allows delegated run signers
/// (`signing.delegatedSigners`). The core reads both from the run base commit, never
/// from the working tree. `None` when the base does not allow them.
fn allowed(repo: &Repo, st: &RunState) -> Option<adlc_evidence::Domain> {
    let base = crate::signals::trusted_run_base(repo, st).ok().flatten()?;
    let policy = adlc_gate::policy::BasePolicy::read(&repo.top, &base, None).ok()?;
    (policy.delegated_signers && matches!(policy.signing.signer, adlc_evidence::Signer::Git))
        .then_some(policy.signing.domain)
        .flatten()
}

/// The email of git's committer identity in this repository. `None` when git has none.
fn committer_email(repo: &Repo) -> Option<String> {
    let ident = crate::git::git(&repo.top, &["var", "GIT_COMMITTER_IDENT"]).ok()?;
    let (_, rest) = ident.split_once('<')?;
    let (email, _) = rest.split_once('>')?;
    Some(email.to_string())
}

/// Makes the run key when the run has none, and publishes its public half to origin for
/// the owner's `approve --remote`. It acts only for a real run whose run base allows
/// delegated signers, and whose git committer email is outside the allowed domain: the
/// host and the domain rule can then never certify the run's statements. A run makes its
/// key only before its first statement. Returns the public key, or why the core could
/// not publish it. `None` when the run takes no run key.
///
/// The committer email only chooses the key that signs. It proves nothing: the gate
/// accepts a run key only with the owner's signed delegation.
pub(crate) fn offer(repo: &Repo, st: &RunState) -> Option<Result<String, String>> {
    if st.eval {
        return None;
    }
    let domain = allowed(repo, st)?;
    let key = key_path(repo, &st.run);
    let failure = |error: adlc_evidence::Error| format!("{} {}", error.message, error.next);
    let public = match signer(repo, &st.run) {
        Some(_) => adlc_evidence::run_public_key(&repo.top, &key),
        None if committer_email(repo).is_some_and(|email| domain.matches(&email)) => return None,
        // A chain that the git signer started keeps the git signer.
        None if adlc_evidence::read_chain(&repo.top, &st.run)
            .is_ok_and(|chain| chain.is_empty()) =>
        {
            adlc_evidence::generate_run_key(&repo.top, &key)
        }
        None => return None,
    };
    Some(public.map_err(failure).and_then(|public| {
        adlc_evidence::publish_signer(&repo.top, &st.run, &public)
            .map(|_| public)
            .map_err(failure)
    }))
}

/// The owner's command that delegates the run's signer for run `run`.
pub(crate) fn delegate_command(run: &str) -> String {
    format!("adlc-next delegate --remote --run {run}")
}

/// Makes and publishes the run key at `start` (contract §9.3, "Delegated run signers"),
/// under the conditions of [`offer`] and only with origin. Returns the start reply's
/// `delegateElsewhere`: the key and the owner's command, or why the core could not
/// publish the key. `None` when the run takes no run key.
pub(crate) fn offer_at_start(repo: &Repo, st: &RunState) -> Option<Value> {
    if !crate::publication::has_origin(repo).unwrap_or(false) {
        return None;
    }
    let command = delegate_command(&st.run);
    Some(match offer(repo, st)? {
        Ok(key) => json!({
            "signer": key,
            "command": command,
            "confirm": crate::remote_decision::page(json!({"action": "delegate", "run": st.run})),
            "text": format!("This run signs its statements with its own run key, which the owner can delegate. When the express lane or the human gate policy approves the plan, the run has no person's approval to carry the delegation. Then, before the run signs its plan, the owner delegates on the core's page in an OpenCode chat on their own clone of this repository: that chat calls confirm with kind remote-decision and the params in delegateElsewhere.confirm. Otherwise give the owner this command word for word, for their own clone: `{command}`. It needs an SSH key in humanGates.grantKeys (pass --key <path> when it is not the git signing key). A statement that the run signs before the owner signs stays evidence-only. A person's remote plan approval delegates the key itself."),
        }),
        Err(reason) => json!({
            "command": command,
            "text": format!("The core could not publish the run's signer key, so the owner cannot delegate the run's signer yet: {reason} Statements stay evidence-only without a delegation."),
        }),
    })
}

/// The `signer-delegations` evidence of a closing statement: the owner's `delegate`
/// decisions for this run that hold now (contract §9.3, "Delegated run signers"). The
/// core reads them from origin, newest first, and records at most
/// [`adlc_evidence::MAX_SIGNER_DELEGATIONS`]. Each must verify with a key in
/// `humanGates.grantKeys` of the run base, bind to this repository and run, and name
/// this run's key. Nothing is recorded for a run without a run key, where the run base
/// does not allow delegated signers, without origin, or when origin does not answer: the
/// run's statements then stay evidence-only.
pub(crate) fn evidence(
    repo: &Repo,
    st: &RunState,
) -> Result<Vec<adlc_evidence::EvidenceRef>, Refusal> {
    let records = delegate_records(repo, st);
    if records.is_empty() {
        return Ok(vec![]);
    }
    let bytes = serde_json::to_vec(&records).expect("signer delegations");
    Ok(vec![crate::statements::structured_evidence(
        &repo.top,
        &st.run,
        adlc_evidence::SIGNER_DELEGATIONS_EVIDENCE,
        &bytes,
    )?])
}

fn delegate_records(repo: &Repo, st: &RunState) -> Vec<Record> {
    if st.eval || allowed(repo, st).is_none() {
        return vec![];
    }
    let Some(key) = public_key(repo, &st.run) else {
        return vec![];
    };
    if !crate::publication::has_origin(repo).unwrap_or(false) {
        return vec![];
    }
    let Ok(table) = crate::grant::base_table(repo, st) else {
        return vec![];
    };
    let Some(repository) = crate::grant::repository(repo) else {
        return vec![];
    };
    let Ok(Some(mut listed)) = adlc_evidence::list_remote_decisions(&repo.top, &st.run) else {
        return vec![];
    };
    // Newest first by name; a name sorts by its time.
    listed.sort_by(|a, b| b.name.cmp(&a.name).then_with(|| a.oid.cmp(&b.oid)));
    listed.dedup_by(|a, b| a.name == b.name && a.oid == b.oid);
    listed.truncate(remote::MAX_UNSEEN);
    if !matches!(
        adlc_evidence::fetch_remote_decisions(&repo.top, &st.run, &listed),
        Ok(true)
    ) {
        return vec![];
    }
    let at = adlc_evidence::timestamp();
    let mut records: Vec<Record> = Vec::new();
    for decision in &listed {
        if records.len() >= adlc_evidence::MAX_SIGNER_DELEGATIONS {
            break;
        }
        if let Some(record) = delegate_record(repo, st, decision, &table, &repository, &key, &at)
            && !records.iter().any(|seen| seen.id == record.id)
        {
            records.push(record);
        }
    }
    records
}

/// The record of one fetched decision when it is the owner's `delegate` decision for
/// this run's key that holds at `at`.
fn delegate_record(
    repo: &Repo,
    st: &RunState,
    listed: &adlc_evidence::ListedDecision,
    table: &adlc_signals::gates::Effective,
    repository: &str,
    key: &str,
    at: &str,
) -> Option<Record> {
    if !adlc_evidence::valid_remote_decision_name(&listed.name) {
        return None;
    }
    let local = listed.local_ref(&st.run).ok()?;
    let commit = adlc_evidence::resolve_ref(&repo.top, &local).ok()??;
    let (bytes, signature) = adlc_evidence::read_remote_decision(&repo.top, &commit).ok()?;
    let id = remote::id(&bytes);
    if listed.name.rsplit_once("-remote-").map(|(_, hex)| hex) != id.strip_prefix("remote-") {
        return None;
    }
    let delegate = Delegate {
        keys: &table.grant_key_values,
        repository,
        run: &st.run,
        key,
        at,
    };
    delegate.record(&repo.top, bytes, signature)
}

/// What the owner's `delegate` decision must match for a closing statement to record it.
struct Delegate<'a> {
    /// The run base's `humanGates.grantKeys`.
    keys: &'a [String],
    repository: &'a str,
    run: &'a str,
    /// The public half of the run's key.
    key: &'a str,
    /// The time of the check.
    at: &'a str,
}

impl Delegate<'_> {
    /// The record of the decision file `bytes` and its `signature` when it is a `delegate`
    /// decision that holds and names the run's key. `None` otherwise.
    fn record(&self, top: &std::path::Path, bytes: Vec<u8>, signature: Vec<u8>) -> Option<Record> {
        if Decision::parse(&bytes).ok()?.action != Action::Delegate {
            return None;
        }
        let expected = Expected {
            repository: Some(self.repository),
            run: self.run,
            action: Action::Delegate,
            question: Some(Action::Delegate.as_str()),
            plan: None,
            checks: None,
            signals: None,
            commit: None,
            round: None,
            items: None,
            generation: None,
            answers: None,
            options: None,
            at: self.at,
        };
        let decision = remote::check(top, self.keys, &bytes, &signature, &expected).ok()?;
        if decision.signer.as_deref() != Some(self.key) {
            return None;
        }
        Some(Record {
            schema: remote::RECORD_SCHEMA.into(),
            id: remote::id(&bytes),
            decision: String::from_utf8(bytes).ok()?,
            signature: String::from_utf8(signature).ok()?,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const RUN: &str = "T-01M9ZK3V7Q4X8N2B6D0R5WJ1YH";
    const OTHER_RUN: &str = "T-01M9ZK3V7Q4X8N2B6D0R5WJ1YZ";

    /// An SSH key pair in `dir`: its path and its public line without the comment.
    fn key(dir: &std::path::Path, name: &str) -> Option<(PathBuf, String)> {
        let path = dir.join(name);
        let made = adlc_conformance::test_env::ssh_keygen(
            "the run signer tests",
            std::process::Command::new("ssh-keygen")
                .args(["-q", "-t", "ed25519", "-N", "", "-C", "synthetic", "-f"])
                .arg(&path),
        )?;
        assert!(made.status.success(), "{made:?}");
        let public = std::fs::read_to_string(path.with_extension("pub")).unwrap();
        let public = public.trim().rsplit_once(' ').unwrap().0.to_string();
        Some((path, public))
    }

    /// `decision`, as file bytes, and its signature by `key`.
    fn signed(
        dir: &std::path::Path,
        key: &std::path::Path,
        decision: &Value,
    ) -> (Vec<u8>, Vec<u8>) {
        let bytes = format!("{decision}\n").into_bytes();
        let file = dir.join("decision.json");
        std::fs::write(&file, &bytes).unwrap();
        let _ = std::fs::remove_file(dir.join("decision.json.sig"));
        let status = std::process::Command::new("ssh-keygen")
            .args(["-q", "-Y", "sign", "-n", "adlc-next-remote", "-f"])
            .arg(key)
            .arg(&file)
            .status()
            .unwrap();
        assert!(status.success());
        (bytes, std::fs::read(dir.join("decision.json.sig")).unwrap())
    }

    #[test]
    fn a_closing_statement_records_only_the_owners_delegate_decision_for_the_run_key() {
        let dir = crate::testutil::temp_repo("run-signer-delegate");
        let Some((owner, owner_public)) = key(&dir, "owner") else {
            return;
        };
        let Some((other_owner, _)) = key(&dir, "other-owner") else {
            return;
        };
        let Some((_, run_key)) = key(&dir, "run") else {
            return;
        };
        let Some((_, other_key)) = key(&dir, "other-run") else {
            return;
        };
        let keys = [owner_public];
        let delegate = Delegate {
            keys: &keys,
            repository: "acme/app",
            run: RUN,
            key: &run_key,
            at: "2026-12-02T00:00:00Z",
        };
        let decision = |change: &dyn Fn(&mut Value)| {
            let mut decision = json!({"schema":"adlc.remote/1","repository":"acme/app","run":RUN,
                "action":"delegate","question":"delegate","signer":run_key,
                "signerExpires":"2026-12-08T00:00:00Z","nonce":"0123456789abcdef0123456789abcdef",
                "issued":"2026-12-01T00:00:00Z","expires":"2026-12-08T00:00:00Z"});
            change(&mut decision);
            decision
        };
        let (bytes, signature) = signed(&dir, &owner, &decision(&|_| {}));
        let record = delegate
            .record(&dir, bytes.clone(), signature.clone())
            .expect("the delegation holds");
        assert_eq!(record.id, remote::id(&bytes));
        assert_eq!(record.decision.as_bytes(), bytes.as_slice());
        // Each of these is not recorded.
        let cases: Vec<(&str, PathBuf, Value)> = vec![
            (
                "other key",
                owner.clone(),
                decision(&|d| d["signer"] = json!(other_key)),
            ),
            (
                "other run",
                owner.clone(),
                decision(&|d| d["run"] = json!(OTHER_RUN)),
            ),
            (
                "other repository",
                owner.clone(),
                decision(&|d| d["repository"] = json!("acme/other")),
            ),
            (
                "not yet",
                owner.clone(),
                decision(&|d| d["issued"] = json!("2026-12-03T00:00:00Z")),
            ),
            ("not an owner key", other_owner.clone(), decision(&|_| {})),
            (
                "a stop",
                owner.clone(),
                json!({"schema":"adlc.remote/1","repository":"acme/app","run":RUN,"action":"stop",
                    "question":"stop","nonce":"0123456789abcdef0123456789abcdef",
                    "issued":"2026-12-01T00:00:00Z","expires":"2026-12-02T10:00:00Z"}),
            ),
        ];
        for (name, signer, decision) in cases {
            let (bytes, signature) = signed(&dir, &signer, &decision);
            assert!(delegate.record(&dir, bytes, signature).is_none(), "{name}");
        }
        // The decision expired at the time of the check.
        let late = Delegate {
            at: "2026-12-08T00:00:00Z",
            ..delegate
        };
        assert!(late.record(&dir, bytes, signature).is_none());
    }
}
