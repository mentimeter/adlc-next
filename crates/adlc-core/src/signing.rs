//! Repository signing settings. Missing config uses normal git signing.
use crate::{git::Repo, refusal::Refusal, state};
pub use adlc_evidence::Settings;
use adlc_evidence::{ChainReport, Signer, Statement, Verify};
use std::path::Path;

pub fn load(top: &Path) -> Result<Settings, Refusal> {
    load_config(top, false)
}
pub(crate) fn load_for_approval(top: &Path) -> Result<Settings, Refusal> {
    load_config(top, true)
}
/// The immutable run marker, not repository settings, selects eval signing.
pub(crate) fn for_run(
    repo: &crate::git::Repo,
    st: &crate::state::RunState,
    mode: Option<&crate::eval::EvalMode>,
) -> Result<Settings, Refusal> {
    crate::eval::check_process(mode, repo, st)?;
    if !st.eval {
        return for_person(repo, st);
    }
    Ok(Settings {
        signer: mode.expect("checked process").signer(repo)?,
        domain: None,
        delegated_signers: None,
    })
}
/// The settings that sign a statement of a real run. A run that holds a run key signs
/// with it in place of the git signer (contract §9.3, "Delegated run signers").
pub(crate) fn for_person(
    repo: &crate::git::Repo,
    st: &crate::state::RunState,
) -> Result<Settings, Refusal> {
    let mut settings = load_for_approval(&repo.top)?;
    if !st.eval
        && matches!(settings.signer, Signer::Git)
        && let Some(signer) = crate::run_signer::signer(repo, &st.run)
    {
        settings.signer = signer;
    }
    Ok(settings)
}
fn load_config(top: &Path, allow_unparsable: bool) -> Result<Settings, Refusal> {
    let text = match adlc_paths::config::read_regular_to_string(&top.join(".adlc/config.json")) {
        Ok(text) => text,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => "{}".into(),
        Err(_) => {
            return Err(Refusal::new(
                "signing-config",
                "Cannot read signing settings.",
                "Restore .adlc/config.json and retry.",
            ));
        }
    };
    if allow_unparsable && let Err(error) = serde_json::from_str::<serde_json::Value>(&text) {
        eprintln!(
            "adlc-next: warning: .adlc/config.json cannot be parsed ({error}); treating signing as git mode. Fix .adlc/config.json before verification."
        );
        return Ok(Settings {
            signer: Signer::Git,
            domain: None,
            delegated_signers: None,
        });
    }
    adlc_evidence::signing_settings(&text)
        .map_err(|e| Refusal::new("signing-config", e.message, e.next))
}
/// The `start` notice for a run whose statements git signs when git has no supported signing
/// key (contract §12, "Signing").
pub(crate) const NO_KEY_NOTICE: &str = "Git has no signing key here, so this run will not be certified: the core writes its statements unsigned. Tell the owner now: to get a certified run, they run adlc-next doctor, fix git signing as it says, and start the run again after the fix.";

/// Whether git names a signing key in a format that adlc-next supports, as doctor checks it.
pub(crate) fn git_has_signing_key(top: &Path) -> bool {
    let get = |key: &str| {
        crate::git::git(top, &["config", "--get", key])
            .ok()
            .map(|value| value.trim().to_owned())
    };
    get("user.signingkey").is_some_and(|key| !key.is_empty())
        && matches!(get("gpg.format").as_deref(), None | Some("openpgp" | "ssh"))
}

/// The notice for a new run of a real person whose statements git would sign without a key.
/// `None` when the run signs another way or git can sign.
pub(crate) fn no_key_notice(repo: &Repo, run: &str) -> Option<&'static str> {
    let settings = load(&repo.top).ok()?;
    (matches!(settings.signer, Signer::Git)
        && crate::run_signer::signer(repo, run).is_none()
        && !git_has_signing_key(&repo.top))
    .then_some(NO_KEY_NOTICE)
}

pub(crate) fn evidence_error(e: adlc_evidence::Error) -> Refusal {
    Refusal::new("signing", e.message, e.next)
}

/// A chain without a local run record has no trusted base that can allow express.
pub fn chain_report(repo: &Repo, run: &str, verify: &Verify<'_>) -> Result<ChainReport, Refusal> {
    adlc_evidence::reuse_object_reads(|| {
        let failure = |e: adlc_evidence::Error| Refusal::new("evidence", e.message, e.next);
        let entries = adlc_evidence::read_chain(&repo.top, run).map_err(failure)?;
        chain_report_entries(repo, run, verify, &entries)
    })
}

/// Reports on captured chain bytes, including the trusted express and human gate policies.
pub fn chain_report_entries(
    repo: &Repo,
    run: &str,
    verify: &Verify<'_>,
    entries: &[(String, Vec<u8>)],
) -> Result<ChainReport, Refusal> {
    adlc_evidence::reuse_object_reads(|| {
        let failure = |e: adlc_evidence::Error| Refusal::new("evidence", e.message, e.next);
        let mut allow_express = false;
        let mut allow_policy = false;
        let mut allow_leader = false;
        let mut signals: Vec<adlc_signals::SignalId> = Vec::new();
        let mut approvals = Vec::new();
        let mut approved_at = None;
        let mut by_github = false;
        for (commit, bytes) in entries {
            let Ok(statement) = serde_json::from_slice::<Statement>(bytes) else {
                continue;
            };
            for id in statement
                .predicate
                .signals
                .iter()
                .filter_map(|id| adlc_signals::SignalId::parse(id))
            {
                if !signals.contains(&id) {
                    signals.push(id);
                }
            }
            if !statement.predicate.eval && statement.predicate.step == "plan-approval" {
                let actor = adlc_evidence::actor(&repo.top, commit).map_err(failure)?;
                if actor == "policy" {
                    by_github |= adlc_evidence::approver(&repo.top, commit).map_err(failure)?
                        == Some(adlc_evidence::Approver::Github);
                }
                approvals.push(actor);
                approved_at = Some(statement.predicate.time.clone());
            }
        }
        if approvals
            .iter()
            .any(|actor| matches!(actor.as_str(), "express" | "policy" | "leader"))
        {
            let (changed_tests, outside_states, linked_agreed) = crate::planning::covered_plan(
                &repo.top, run,
            )
            .map_or((false, false, false), |covered| {
                (
                    covered.changed_tests.is_some(),
                    covered.outside_states.is_some(),
                    covered.linked_agreed,
                )
            });
            match state::load(&repo.common_dir, run) {
                Ok(st) => {
                    if let Some(base) = crate::signals::trusted_run_base(repo, &st)? {
                        let policy = adlc_gate::policy::BasePolicy::read(&repo.top, &base, None)
                            .map_err(|e| Refusal::new("config", e.message, e.next))?;
                        allow_express = policy.allow_express;
                        // A leader approval holds where the base allows leader answers and no
                        // gate keeps the approval with a person (contract §12, "Leader
                        // answers").
                        allow_leader = !st.eval
                            && adlc_signals::gates::leader_may_approve(
                                &adlc_signals::gates::approval_gates(
                                    &signals,
                                    changed_tests,
                                    outside_states,
                                    linked_agreed,
                                ),
                            )
                            && policy.human_gates.as_ref().is_some_and(|table| {
                                table.leader_answers_allowed
                                    && !table.remote_approval_required
                                    && !table.owner_countersign_required
                            });
                        // Without a readable diff, the `paths` caps are unknown: fail closed.
                        let changed = adlc_signals::diff_between(&repo.top, &base, "HEAD")
                            .ok()
                            .map(|diff| {
                                diff.files
                                    .into_iter()
                                    .map(|f| f.path)
                                    .collect::<Vec<String>>()
                            });
                        // The GitHub author's approval of a retroactive run holds only as the
                        // plan's one approval gate. The gate also checks the author on the host.
                        if by_github && let Some(changed) = &changed {
                            allow_policy = adlc_signals::gates::approval_gates(
                                &signals,
                                false,
                                false,
                                linked_agreed,
                            ) == [adlc_signals::gates::RETROACTIVE]
                                && adlc_signals::gates::github_approval(
                                    policy.human_gates.as_ref(),
                                    changed,
                                );
                        } else if let Some(table) = &policy.human_gates
                            && let Some(changed) = &changed
                        {
                            // A grant that held at the approval opens its `grant` gates.
                            let grant = approved_at
                                .as_deref()
                                .and_then(|at| crate::grant::held_at(repo, &st, at));
                            allow_policy = table.allows_approval_with(
                                &adlc_signals::gates::approval_gates(
                                    &signals,
                                    changed_tests,
                                    outside_states,
                                    linked_agreed,
                                ),
                                changed,
                                grant.as_ref().map(|held| &held.grant),
                            );
                        }
                    }
                }
                Err(e) if e.code == "unknown-run" => {}
                Err(e) => return Err(e),
            }
        }
        let mut report = adlc_evidence::check_chain_entries_allowed(
            &repo.top,
            run,
            verify,
            entries,
            adlc_evidence::Allowed {
                express: allow_express,
                policy: allow_policy,
                policy_waiver: false,
                leader: allow_leader,
            },
        )
        .map_err(failure)?;
        // A chain without a closing tip may have lost statements (§7.3).
        let statements: Vec<_> = entries.iter().map(|(_, bytes)| bytes).collect();
        if !adlc_evidence::closed_tip(&statements) {
            report.signatures.summary = INCOMPLETE.into();
        }
        Ok(report)
    })
}

/// The chain report summary when the last statement is not `certificate` or `minimal`.
pub const INCOMPLETE: &str = "incomplete";
