//! The run key of a delegated run signer (contract §9.3, "Delegated run signers"). On an
//! agent's machine, such as a cloud container, the git signer is often outside the
//! allowed domain. When the run base allows delegated signers, the core makes one key for
//! the run and publishes its public half. An owner key then signs a delegation of that
//! key, with `approve --remote` or `delegate --remote`. The core records each delegation
//! in its closing statement, and the gate lets the key certify this run's statements. The
//! key proves no person.
use crate::{git::Repo, refusal::Refusal, state, state::RunState};
use adlc_signals::delegation::{self, Expected, MAX_RECORDS, RECORD_SCHEMA, Record, Signed};
use serde_json::json;
use std::path::PathBuf;

/// The run key's file in the run folder. `ssh-keygen` writes the public half next to it.
const KEY_FILE: &str = "signer-key";

/// The run folder's record of the delegations that the core accepted.
const DELEGATIONS_FILE: &str = "signer-delegations.json";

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

/// The command that the owner runs for a run without a person's plan approval.
pub(crate) fn delegate_command(run: &str) -> String {
    format!("adlc-next delegate --remote --run {run}")
}

/// The `delegateElsewhere` field of the start reply: the run key and the owner's command,
/// for a run that took a run key at start. `None` when the run takes no run key.
pub(crate) fn delegate_elsewhere(repo: &Repo, st: &RunState) -> Option<serde_json::Value> {
    let offered = offer(repo, st)?;
    let delegate = delegate_command(&st.run);
    Some(match offered {
        Ok(key) => json!({
            "delegate": delegate,
            "signer": key,
            "text": format!(
                "This run signs its statements with its own run key, because git's committer email is outside signing.emailDomain. The gate certifies them only under an owner's signed delegation. If the owner approves the plan with adlc-next approve --remote, that approval signs the delegation. Otherwise, such as for the express lane or the human gate policy, give the owner this command word for word, for their own clone of this repository, before the plan is approved: `{delegate}`. It needs an SSH key in humanGates.grantKeys. Statements written before the owner signs stay evidence-only."
            ),
        }),
        Err(reason) => json!({
            "delegate": delegate,
            "text": format!(
                "The core could not publish the run's signer key, so no owner can delegate it, and the run's statements stay evidence-only: {reason}"
            ),
        }),
    })
}

/// The delegations that the run folder records.
fn stored(repo: &Repo, run: &str) -> Vec<Signed> {
    let path = state::run_dir(&repo.common_dir, run).join(DELEGATIONS_FILE);
    std::fs::read(path)
        .ok()
        .and_then(|bytes| serde_json::from_slice::<Record>(&bytes).ok())
        .filter(|record| record.schema == RECORD_SCHEMA)
        .map(|record| record.delegations)
        .unwrap_or_default()
}

/// Reads the signer delegations of the run from origin and keeps each one that holds for
/// this run's own key, against the run base. Origin out of reach keeps what the run
/// folder holds. Each new outcome goes to the run log.
pub(crate) fn pickup(repo: &Repo, st: &RunState) -> Vec<Signed> {
    let mut kept = stored(repo, &st.run);
    let Some(own) = public_key(repo, &st.run) else {
        return kept;
    };
    if !crate::publication::has_origin(repo).unwrap_or(false) {
        return kept;
    }
    let Ok(Some(listed)) = adlc_evidence::list_remote_decisions(&repo.top, &st.run) else {
        return kept;
    };
    // A name holds its delegation's id, so a kept one is not checked again.
    let mut listed: Vec<_> = listed
        .into_iter()
        .filter(|item| adlc_evidence::valid_delegation_name(&item.name))
        .filter(|item| {
            let id = item
                .name
                .rsplit_once("-signer-")
                .map(|(_, hex)| format!("signer-{hex}"));
            !kept.iter().any(|seen| Some(&seen.id) == id.as_ref())
        })
        .collect();
    // Newest first; a name sorts by its time.
    listed.sort_by(|a, b| b.name.cmp(&a.name).then_with(|| a.oid.cmp(&b.oid)));
    listed.dedup_by(|a, b| a.name == b.name && a.oid == b.oid);
    listed.truncate(adlc_signals::remote::MAX_UNSEEN);
    if listed.is_empty()
        || !adlc_evidence::fetch_delegations(&repo.top, &st.run, &listed).unwrap_or(false)
    {
        return kept;
    }
    let base = crate::signals::trusted_run_base(repo, st).ok().flatten();
    let policy =
        base.and_then(|base| adlc_gate::policy::BasePolicy::read(&repo.top, &base, None).ok());
    let keys = policy
        .as_ref()
        .and_then(|policy| policy.human_gates.as_ref())
        .map(|table| table.grant_key_values.clone())
        .unwrap_or_default();
    let repository = crate::grant::repository(repo);
    let expected = Expected {
        allowed: policy
            .as_ref()
            .is_some_and(|policy| policy.delegated_signers),
        repository: repository.as_deref(),
        run: &st.run,
    };
    let dir = state::run_dir(&repo.common_dir, &st.run);
    let before = kept.len();
    for item in listed {
        let files = item
            .local_ref(&st.run)
            .ok()
            .and_then(|reference| {
                adlc_evidence::resolve_ref(&repo.top, &reference)
                    .ok()
                    .flatten()
            })
            .ok_or_else(|| "The delegation was not fetched.".to_string())
            .and_then(|commit| adlc_evidence::read_delegation(&repo.top, &commit));
        let checked = files.map_err(|reason| (delegation::Refused::Invalid, reason)).and_then(
            |(bytes, signature)| {
                let held = delegation::check(&repo.top, &keys, &bytes, &signature, &expected)?;
                if held.delegation.key != own {
                    return Err((
                        delegation::Refused::Signer,
                        "The delegation names another key than this run's signer key. Ask the owner to sign a new one after the agent calls next.".into(),
                    ));
                }
                let name_id = item.name.rsplit_once("-signer-").map(|(_, hex)| hex);
                if name_id != held.id.strip_prefix("signer-") {
                    return Err((
                        delegation::Refused::Invalid,
                        "The delegation ref name does not name its delegation.".into(),
                    ));
                }
                let signature = String::from_utf8(signature).map_err(|_| {
                    (
                        delegation::Refused::Invalid,
                        "The delegation's signature is not text.".to_string(),
                    )
                })?;
                Ok(Signed {
                    id: held.id,
                    delegation: String::from_utf8_lossy(&bytes).into_owned(),
                    signature,
                })
            },
        );
        let (id, outcome, reason) = match checked {
            Ok(signed) => {
                let id = signed.id.clone();
                if !kept.iter().any(|seen| seen.id == signed.id) && kept.len() < MAX_RECORDS {
                    kept.push(signed);
                }
                (Some(id), "accepted", None)
            }
            Err((why, reason)) => (None, why.as_str(), Some(reason)),
        };
        let _ = state::append_log(
            &dir,
            &json!({
                "ts": crate::engine::now_millis(),
                "event": "signer-delegation",
                "name": item.name,
                "delegation": id,
                "outcome": outcome,
                "reason": reason,
            }),
        );
    }
    if kept.len() != before {
        let record = Record {
            schema: RECORD_SCHEMA.into(),
            delegations: kept.clone(),
        };
        let _ = std::fs::write(
            dir.join(DELEGATIONS_FILE),
            serde_json::to_vec(&record).expect("delegation record"),
        );
    }
    kept
}

/// The `signer-delegations` evidence of the closing statement: every delegation of the
/// run key that the core accepted. Empty for a run without a run key or a delegation.
pub(crate) fn evidence(
    repo: &Repo,
    st: &RunState,
) -> Result<Vec<adlc_evidence::EvidenceRef>, Refusal> {
    if st.eval || signer(repo, &st.run).is_none() {
        return Ok(vec![]);
    }
    let delegations = pickup(repo, st);
    if delegations.is_empty() {
        return Ok(vec![]);
    }
    let record = Record {
        schema: RECORD_SCHEMA.into(),
        delegations,
    };
    let bytes = serde_json::to_vec(&record).expect("delegation record");
    Ok(vec![crate::statements::structured_evidence(
        &repo.top,
        &st.run,
        delegation::EVIDENCE,
        &bytes,
    )?])
}
