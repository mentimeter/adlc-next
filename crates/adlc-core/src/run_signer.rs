//! The run key of a delegated run signer (contract §9.3, "Delegated run signers"). On an
//! agent's machine, such as a cloud container, the git signer is often outside the
//! allowed domain. When the run base allows delegated signers, the core makes one key for
//! the run and publishes its public half. The owner's remote plan approval then names that key, and the gate lets it
//! certify this run's statements. The key proves no person.
use crate::{git::Repo, state, state::RunState};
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
