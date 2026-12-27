//! The GitHub author's approval of a retroactive run (contract §6, "Who settles
//! `plan-approval`").
//!
//! A retroactive run never asks a person to approve its plan. The author of its pull request on
//! GitHub settles the plan approval automatically, unless the base policy keeps it with a
//! person. The statement carries `Adlc-Actor: policy` and `Adlc-Approver: github`, never
//! `person`. The gate checks the author against the host again.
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

/// Settles the open plan approval of a retroactive run with the author of its pull request on
/// GitHub. Returns whether it did. Real runs only. A failure before the statement leaves the
/// question for a person; a failure after it keeps the answer.
pub(crate) fn settle(engine: &Engine, repo: &Repo, st: &mut RunState) -> Result<bool, Refusal> {
    if st.eval || st.status != RunStatus::Open {
        return Ok(false);
    }
    let Some(author) = author(st) else {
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
    let reason = match &author.login {
        Some(login) => format!(
            "The pull request author {login} approved the plan automatically. No person approved it in the run."
        ),
        None => "The author of the run's pull request approved the plan automatically. No person approved it in the run.".to_string(),
    };
    let logged = json!({
        "source": APPROVER,
        "approver": APPROVER,
        "gates": gates,
        "pullRequest": author.pull_request,
        "author": author.login,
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
                &json!({"ts":at,"event":"policy-decision","gate":RETROACTIVE,"question":question,"answer":"approve","by":"policy","approver":APPROVER,"reason":reason}),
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

/// The GitHub author of a retroactive run's pull request, as the owner read found it.
struct Author {
    /// The pull request number, or `null` when the run has no pull request yet.
    pull_request: Value,
    /// The author's login, or `None` when the run has no pull request yet. The run opens
    /// it, so its author is the person who ran the run. The gate reads the login from the host.
    login: Option<String>,
}

/// The author of the run's pull request. `None` when the owner read cannot name one: the
/// host was not read, several pull requests matched, or the author is a bot.
fn author(st: &RunState) -> Option<Author> {
    let owner = &st.retroactive.as_ref()?["owner"];
    let pull = &owner["pullRequest"];
    if let Some(number) = pull["number"].as_u64() {
        let login = pull["author"].as_str()?;
        return Some(Author {
            pull_request: json!(number),
            login: Some(login.to_owned()),
        });
    }
    // GitHub answered and holds no open pull request for the branch.
    ["no-open-pull-request", "head-not-pushed"]
        .contains(&owner["reason"].as_str().unwrap_or_default())
        .then_some(Author {
            pull_request: Value::Null,
            login: None,
        })
}

/// Whether the run base's policy lets the GitHub author settle the plan approval of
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
