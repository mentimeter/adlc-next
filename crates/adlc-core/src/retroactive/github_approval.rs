//! The GitHub approval of a retroactive run (contract §6, "Who settles `plan-approval`").
//!
//! When reviewers approved the head of a retroactive run on GitHub, their approval settles the
//! plan approval, unless the base policy keeps it with a person. The statement carries
//! `Adlc-Actor: policy` and `Adlc-Approver: github`. The gate checks the approvers against
//! the host again.
use crate::{
    engine::Engine,
    git::Repo,
    refusal::Refusal,
    state::{self, RunState, RunStatus},
};
use adlc_signals::gates::RETROACTIVE;
use serde_json::{Value, json};

/// The approver of a GitHub approval, as the run log and the `gate-record` name it.
pub(crate) const APPROVER: &str = "github";

/// Settles the open plan approval of a retroactive run with the reviewers' approval of the
/// head on GitHub. Returns whether it did. Real runs only. A failure before the statement
/// leaves the question for a person; a failure after it keeps the answer.
pub(crate) fn settle(engine: &Engine, repo: &Repo, st: &mut RunState) -> Result<bool, Refusal> {
    if st.eval || st.status != RunStatus::Open {
        return Ok(false);
    }
    let Some(owner) = approving_owner(st) else {
        return Ok(false);
    };
    if !base_allows(repo, st) {
        return Ok(false);
    }
    let Ok(Some(covered)) = crate::approve::github_approvable(repo, st, &engine.table) else {
        return Ok(false);
    };
    let dir = state::run_dir(&repo.common_dir, &st.run);
    let before = st.clone();
    let at = crate::engine::now_millis();
    let question = format!("approval-{}", &covered.hash()[7..19]);
    let gates = vec![RETROACTIVE.to_string()];
    let logged = json!({
        "source": APPROVER,
        "approver": APPROVER,
        "gates": gates,
        "pullRequest": owner.pull_request,
        "approvers": owner.logins,
    });
    let mut intent = false;
    let mut signed = false;
    let result = crate::approve::sign_for_policy(
        repo,
        st,
        &covered,
        &gates,
        adlc_evidence::Approver::Github,
        adlc_ticket::approval::Origin::Github,
        logged,
        at,
        &mut |st, _| {
            // The decision's log line comes first: a signed statement always has it.
            state::append_log(
                &state::run_dir(&repo.common_dir, &st.run),
                &json!({"ts":at,"event":"policy-decision","gate":RETROACTIVE,"question":question,"answer":"approve","by":"policy","approver":APPROVER}),
            )
            .map_err(|_| {
                Refusal::new(
                    "state-io",
                    "Cannot log the GitHub approval.",
                    "Make the run log writable, then retry.",
                )
            })?;
            intent = true;
            Ok(())
        },
        &mut signed,
    );
    match result {
        Ok(()) => {
            st.waiting_for = state::WaitingFor::Agent;
            Ok(true)
        }
        // The statement is in the chain: keep the answer, so the state matches it.
        Err(refusal) if signed => {
            let _ = state::append_log(
                &dir,
                &json!({"ts":crate::engine::now_millis(),"event":"policy-incomplete","question":question,"code":refusal.code,"message":refusal.message}),
            );
            Err(refusal)
        }
        // Nothing is signed: the question stays for a person, and a logged line is void.
        Err(refusal) => {
            *st = before;
            let mut skipped = json!({"ts":crate::engine::now_millis(),"event":"policy-skipped","question":question,"code":refusal.code,"message":refusal.message});
            if intent {
                skipped["void"] = json!(true);
            }
            let _ = state::append_log(&dir, &skipped);
            Ok(false)
        }
    }
}

/// The owner record's approval, when reviewers approved the head and nobody's latest
/// review requests changes.
struct Approving {
    pull_request: Value,
    logins: Vec<Value>,
}

fn approving_owner(st: &RunState) -> Option<Approving> {
    let owner = &st.retroactive.as_ref()?["owner"];
    if owner["kind"] != "pr-approvers" || owner["changesRequestedCount"].as_u64().unwrap_or(0) > 0 {
        return None;
    }
    let number = owner["pullRequest"]["number"].as_u64()?;
    let logins: Vec<Value> = owner["approvers"]
        .as_array()?
        .iter()
        .filter_map(|approver| approver["login"].as_str())
        .map(|login| json!(login))
        .collect();
    (!logins.is_empty()).then(|| Approving {
        pull_request: json!(number),
        logins,
    })
}

/// Whether the run base's policy lets a GitHub approval settle the plan approval of
/// a retroactive run for the paths that the run changed. Any doubt leaves it with a person.
fn base_allows(repo: &Repo, st: &RunState) -> bool {
    let Ok(Some(base)) = crate::signals::trusted_run_base(repo, st) else {
        return false;
    };
    let Ok(policy) = adlc_gate::policy::BasePolicy::read(&repo.top, &base, None) else {
        return false;
    };
    let Ok(diff) = adlc_signals::diff_between(&repo.top, &base, "HEAD") else {
        return false;
    };
    let changed: Vec<String> = diff.files.into_iter().map(|file| file.path).collect();
    adlc_signals::gates::github_approval(policy.human_gates.as_ref(), &changed)
}
