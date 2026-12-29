use crate::{
    CloseReport, CloseRun, Digest, Error, PREDICATE_TYPE, Predicate, STATEMENT_TYPE, Statement,
    StepResult, Subject, Tool, chain, checked_chain, entry_signals, evidence, git, set_reviewed,
    statement, subject, time,
};
use std::path::Path;

/// The name prefix of rule pack evidence in a closing statement (§9.2).
pub const RULE_PACK_PREFIX: &str = "pack:";
/// The name prefix of the closing statement's evidence for one rule that the run's pack
/// choice turns off (contract §9.2, "Rule pack evidence").
pub const RULE_OFF_PREFIX: &str = "rule-off:";

/// The name of the finding fingerprints entry in a closing statement (§9.2).
pub const FINDINGS: &str = "findings";

/// The closing-evidence names that a normal run keeps: a run that is neither
/// retroactive nor eval. The close drops every other name ADLC passes.
const NORMAL_RUN_EVIDENCE: &[&str] = &[
    "gate-record",
    FINDINGS,
    "run-grant",
    "run-overrides",
    "run-size",
    crate::SIGNER_DELEGATIONS_EVIDENCE,
];

/// Closes a run and reports a log event. A failed push leaves the local refs intact. A
/// refusal that pushes nothing takes back a certificate that this close wrote.
pub fn close_run(req: &CloseRun<'_>) -> CloseReport {
    close_run_with_evidence(req, &[])
}

/// Close a run with ADLC's structured evidence.
pub fn close_run_with_evidence(req: &CloseRun<'_>, evidence: &[crate::EvidenceRef]) -> CloseReport {
    close_run_with_usage(req, evidence, None)
}

/// Close a run with optional usage bytes, stored only when writing a new statement.
pub fn close_run_with_usage(
    req: &CloseRun<'_>,
    evidence: &[crate::EvidenceRef],
    usage: Option<&[u8]>,
) -> CloseReport {
    close_run_with_packs(req, evidence, &[], usage)
}

/// Close a run with rule pack records, each a `pack:<id>` name and its JSON bytes.
///
/// The records, like usage, are stored only when a new statement is written. Every closing
/// statement keeps them, so the certificate names each active pack (§9.2).
pub fn close_run_with_packs(
    req: &CloseRun<'_>,
    evidence: &[crate::EvidenceRef],
    packs: &[(String, Vec<u8>)],
    usage: Option<&[u8]>,
) -> CloseReport {
    let reference = req.branch.map_or_else(
        || "HEAD^{commit}".into(),
        |branch| format!("refs/heads/{branch}^{{commit}}"),
    );
    let head = match git::resolve(req.repo, &reference) {
        Ok(Some(head)) => head,
        Ok(None) => {
            return report(
                "certificate-skipped",
                None,
                false,
                "The run's branch has no commit; no certificate was written.",
                "Make the first commit, then start a new run to certify it.",
            );
        }
        Err(e) => return failed(e),
    };
    // The refs before the close, so that a publication that pushes nothing can take a new
    // certificate back.
    let before = evidence::local_refs_live(req.repo, req.ticket);
    let commit = match close(req, &head, evidence, packs, usage) {
        Ok(commit) => commit,
        Err(e) => return failed(e),
    };
    let issued = |pushed, message: &str, next: &str| {
        let mut report = report("certificate", Some(commit.clone()), pushed, message, next);
        report.subject = Some(head.clone());
        report
    };
    let local_specs = evidence::refs(req.ticket)
        .map(|refs| {
            refs.iter()
                .filter(|r| git::resolve(req.repo, r).ok().flatten().is_some())
                .map(|r| format!("{r}:{r}"))
                .collect::<Vec<_>>()
        })
        .unwrap_or_default();
    let publisher = match crate::program::Publisher::new(req.repo) {
        Ok(publisher) => publisher,
        Err(e) => {
            return issued(
                false,
                &e.message,
                &format!("{} Owner setup: {}", retry(&local_specs), e.next),
            );
        }
    };
    let origin = match publisher.has_origin() {
        Ok(origin) => origin,
        Err(e) => return failed(e),
    };
    if !origin {
        return issued(
            false,
            "Certificate refs are local; origin is not configured.",
            &format!("{} Configure origin first.", retry(&local_specs)),
        );
    }
    match evidence::publish_with(
        req.repo,
        req.ticket,
        req.branch.map(|b| (b, head.as_str())),
        req.namespace,
        &publisher,
    ) {
        Ok((outcome, _)) => issued(
            true,
            &match (req.branch, outcome) {
                (Some(branch), evidence::ClosingBranch::Certified) => {
                    format!("Certificate refs and branch `{branch}` were pushed.")
                }
                (Some(branch), evidence::ClosingBranch::Merged(merge)) => format!(
                    "Certificate refs were pushed. Origin's `{branch}` held an update from the default branch, so ADLC pushed `{merge}`, a merge of the certified commit and that update."
                ),
                (Some(branch), evidence::ClosingBranch::Left) => format!(
                    "Certificate refs were pushed; branch `{branch}` was left out because it is origin's default branch."
                ),
                (None, _) => "Certificate refs were pushed.".into(),
            },
            "Continue to the pull request.",
        ),
        Err(e) => {
            let (e, next) = match e {
                evidence::PublishError::BranchConflict(e)
                | evidence::PublishError::AncestryCheck(e) => {
                    // These refusals push nothing. A certificate that this call wrote goes
                    // back, so that a retry can certify a run branch that the owner changed.
                    if let Ok(before) = &before
                        && let Some(withdrawn) = withdraw(req, before, &commit, &e)
                    {
                        return withdrawn;
                    }
                    let next = e.next.clone();
                    (e, next)
                }
                evidence::PublishError::Push { error, specs } => (error, retry(&specs)),
                evidence::PublishError::Preparation(e) => {
                    let next = format!("{} Owner setup: {}", retry(&local_specs), e.next);
                    (e, next)
                }
            };
            issued(false, &e.message, &next)
        }
    }
}

/// Takes back the certificate `commit` when this close wrote it: the run's refs return to
/// `before`. Returns the `certificate-withdrawn` report, or `None` when the certificate was
/// there before this close or the refs could not go back.
fn withdraw(
    req: &CloseRun<'_>,
    before: &[(String, String)],
    commit: &str,
    refusal: &Error,
) -> Option<CloseReport> {
    let cert = git::reference("cert", req.ticket).ok()?;
    if before
        .iter()
        .any(|(name, oid)| *name == cert && oid == commit)
    {
        return None;
    }
    let seen = evidence::local_refs_live(req.repo, req.ticket).ok()?;
    evidence::restore_refs(req.repo, req.ticket, before, &seen).ok()?;
    Some(report(
        "certificate-withdrawn",
        None,
        false,
        &format!(
            "{} ADLC took back the certificate, so the retry certifies the run's branch as it is then.",
            refusal.message
        ),
        &refusal.next,
    ))
}

fn retry(specs: &[String]) -> String {
    format!(
        "Ask the owner to run `git push origin --atomic {}`, then retry done.",
        specs.join(" ")
    )
}

fn subject_digest(repo: &Path, run: &str, head: &str) -> Result<Digest, Error> {
    let base = match git::default_base(repo)? {
        git::DefaultBase::Found(reference) => git::resolve(repo, reference)?,
        _ => None,
    }
    .filter(|base| git::run(repo, &["merge-base", base, head], &[]).is_ok());
    subject(
        repo,
        head,
        base.as_deref().map(|base| crate::Change { base, run }),
    )
}

fn close(
    req: &CloseRun<'_>,
    head: &str,
    evidence: &[crate::EvidenceRef],
    packs: &[(String, Vec<u8>)],
    usage: Option<&[u8]>,
) -> Result<String, Error> {
    let entries = checked_chain(req.repo, req.ticket)?;
    let kept = entry_signals(&entries)?;
    let mut digest = None;
    if let Some((commit, bytes)) = entries.last() {
        let st = statement::decode(commit, bytes)?;
        if chain::closing(&st.predicate.step) {
            if st.subject.iter().any(|s| s.digest.git_commit == head) {
                set_reviewed(req.repo, req.ticket, head)?;
                return Ok(commit.clone());
            }
            let same_patch = if st.predicate.step == "certificate" {
                let candidate = subject_digest(req.repo, req.ticket, head)?;
                let same = st.predicate.result == StepResult::Pass
                    && matches!(
                        st.subject.as_slice(),
                        [subject]
                            if subject.name == "change"
                                && subject.digest.patch_id.is_some()
                                && subject.digest.patch_id == candidate.patch_id
                    );
                digest = Some(candidate);
                same
            } else {
                false
            };
            if !same_patch {
                return Err(Error::new(
                    format!(
                        "Certificate commit {commit}: the run is already closed; start a new run for another change."
                    ),
                    "Restore the original certificate ref, then check the chain again.",
                ));
            }
        }
    }
    let mut signals = req.signals.to_vec();
    for signal in kept {
        if !signals.contains(&signal) {
            signals.push(signal);
        }
    }
    let digest = match digest {
        Some(digest) => digest,
        None => subject_digest(req.repo, req.ticket, head)?,
    };
    let keep_other = signals.iter().any(|signal| signal == "retroactive")
        || matches!(req.signer, crate::Signer::Eval { .. });
    let evidence = evidence
        .iter()
        .filter(|entry| {
            entry.name != "usage" && (keep_other || NORMAL_RUN_EVIDENCE.contains(&&*entry.name))
        })
        .chain(evidence.iter().filter(|entry| entry.name == "usage"))
        .cloned()
        .collect();
    let mut st = Statement {
        _type: STATEMENT_TYPE.into(),
        subject: vec![Subject {
            name: "change".into(),
            digest,
        }],
        predicate_type: PREDICATE_TYPE.into(),
        predicate: Predicate {
            eval: false,
            ticket: req.ticket.into(),
            step: if signals.is_empty() {
                "minimal"
            } else {
                "certificate"
            }
            .into(),
            result: StepResult::Pass,
            signals,
            reviewers: vec![],
            missing_capabilities: vec![],
            evidence,
            tool: Tool::this_build(),
            previous: None,
            time: time::now(),
        },
    };
    for (name, bytes) in packs {
        if !name.starts_with(RULE_PACK_PREFIX) && !name.starts_with(RULE_OFF_PREFIX) {
            return Err(Error::new(
                format!(
                    "Rule pack evidence `{name}` does not start with `{RULE_PACK_PREFIX}` or `{RULE_OFF_PREFIX}`."
                ),
                "Reinstall ADLC, then retry done.",
            ));
        }
        let mut entry =
            evidence::put_evidence(req.repo, req.ticket, crate::EvidenceKind::TestOutput, bytes)?;
        entry.name = name.clone();
        st.predicate.evidence.push(entry);
    }
    let known = crate::known_from_env();
    let known: Vec<_> = known.iter().map(String::as_str).collect();
    if let Some(bytes) = usage
        && evidence::usage_bytes_safe(bytes, &known)
        && let Ok(mut entry) =
            evidence::put_evidence(req.repo, req.ticket, crate::EvidenceKind::TestOutput, bytes)
    {
        entry.name = "usage".into();
        st.predicate.evidence.push(entry);
    }
    let commit = chain::append_local(req.repo, req.ticket, st, req.signer)?;
    set_reviewed(req.repo, req.ticket, head)?;
    Ok(commit)
}

fn report(
    event: &str,
    commit: Option<String>,
    pushed: bool,
    message: &str,
    next: &str,
) -> CloseReport {
    CloseReport {
        event: event.into(),
        commit,
        subject: None,
        pushed,
        message: message.into(),
        next: next.into(),
    }
}
fn failed(e: Error) -> CloseReport {
    report("certificate-failed", None, false, &e.message, &e.next)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::git::fixtures::{Repo, git};

    #[test]
    fn closing_statement_keeps_rule_pack_records_and_refuses_other_names() {
        let repo = Repo::new();
        let ticket = "T-00000000000000000000000002";
        let req = CloseRun {
            repo: &repo.0,
            ticket,
            branch: None,
            signals: &[],
            signer: &crate::Signer::Unsigned,
            namespace: crate::Namespace::Adlc,
        };
        let head = git(&repo.0, &["rev-parse", "HEAD"]);
        let bad = [("usage".to_owned(), b"{}".to_vec())];
        let error = close(&req, &head, &[], &bad, None).unwrap_err();
        assert!(
            error.message.contains("does not start with `pack:`"),
            "{error:?}"
        );
        let packs = [(
            "pack:synthetic".to_owned(),
            br#"{"pack":"synthetic"}"#.to_vec(),
        )];
        let commit = close(&req, &head, &[], &packs, None).unwrap();
        let st = statement::decode(
            &commit,
            git(&repo.0, &["show", &format!("{commit}:statement.json")]).as_bytes(),
        )
        .unwrap();
        assert_eq!(st.predicate.step, "minimal");
        assert_eq!(st.predicate.evidence.len(), 1);
        assert_eq!(st.predicate.evidence[0].name, "pack:synthetic");
        assert_eq!(
            st.predicate.evidence[0].digest,
            crate::sha::digest(br#"{"pack":"synthetic"}"#)
        );
    }

    #[test]
    fn a_normal_run_keeps_only_the_listed_closing_evidence() {
        let repo = Repo::new();
        let ticket = "T-00000000000000000000000003";
        let head = git(&repo.0, &["rev-parse", "HEAD"]);
        let names = [
            "gate-record",
            FINDINGS,
            "run-grant",
            "run-overrides",
            "run-size",
            crate::SIGNER_DELEGATIONS_EVIDENCE,
            "retroactive-proof",
            "synthetic-unknown",
        ];
        let evidence: Vec<_> = names
            .iter()
            .map(|name| {
                let mut entry = crate::evidence::put_evidence(
                    &repo.0,
                    ticket,
                    crate::EvidenceKind::TestOutput,
                    format!("{{\"name\":\"{name}\"}}").as_bytes(),
                )
                .unwrap();
                entry.name = (*name).into();
                entry
            })
            .collect();
        let kept = |signals: &[String], signer: &crate::Signer, run: &str| {
            let req = CloseRun {
                repo: &repo.0,
                ticket: run,
                branch: None,
                signals,
                signer,
                namespace: crate::Namespace::Adlc,
            };
            let commit = close(&req, &head, &evidence, &[], None).unwrap();
            let st = statement::decode(
                &commit,
                git(&repo.0, &["show", &format!("{commit}:statement.json")]).as_bytes(),
            )
            .unwrap();
            st.predicate
                .evidence
                .into_iter()
                .map(|entry| entry.name)
                .collect::<Vec<_>>()
        };
        // A normal run keeps the listed names and drops every other name.
        assert_eq!(
            kept(
                &["behavior-change".into()],
                &crate::Signer::Unsigned,
                ticket
            ),
            [
                "gate-record",
                FINDINGS,
                "run-grant",
                "run-overrides",
                "run-size",
                crate::SIGNER_DELEGATIONS_EVIDENCE
            ]
        );
        // A retroactive run keeps every name.
        assert_eq!(
            kept(
                &["retroactive".into()],
                &crate::Signer::Unsigned,
                "T-00000000000000000000000004"
            ),
            names
        );
    }

    #[test]
    fn close_reads_one_chain_snapshot() {
        let repo = Repo::new();
        let ticket = "T-00000000000000000000000001";
        let req = CloseRun {
            repo: &repo.0,
            ticket,
            branch: None,
            signals: &[],
            signer: &crate::Signer::Unsigned,
            namespace: crate::Namespace::Adlc,
        };
        assert_eq!(close_run(&req).event, "certificate");
        let head = git(&repo.0, &["rev-parse", "HEAD"]);
        crate::chain::CHAIN_READS.set(0);
        close(&req, &head, &[], &[], None).unwrap();
        assert_eq!(
            crate::chain::CHAIN_READS.get(),
            1,
            "check and reuse one chain snapshot"
        );
    }
}
