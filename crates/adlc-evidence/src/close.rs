use crate::{
    CloseReport, CloseRun, Error, PREDICATE_TYPE, Predicate, STATEMENT_TYPE, Statement, StepResult,
    Subject, Tool, chain, chain_signals, evidence, git, read_chain, set_reviewed, statement,
    subject, time,
};

/// Closes a run and reports a log event. Publication failures leave local refs intact.
pub fn close_run(req: &CloseRun<'_>) -> CloseReport {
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
    let commit = match close(req, &head) {
        Ok(commit) => commit,
        Err(e) => return failed(e),
    };
    let retry = evidence::refs(req.ticket)
        .map(|refs| {
            format!(
                "git push origin --atomic {}",
                refs.iter()
                    .filter(|r| git::resolve(req.repo, r).ok().flatten().is_some())
                    .map(|r| format!("{r}:{r}"))
                    .collect::<Vec<_>>()
                    .join(" ")
            )
        })
        .unwrap_or_else(|_| "Check the ticket id and retry.".into());
    let publisher = match crate::program::Publisher::new(req.repo) {
        Ok(publisher) => publisher,
        Err(e) => {
            return report(
                "certificate",
                Some(commit),
                false,
                &e.message,
                &format!("{} Then run `{retry}`.", e.next),
            );
        }
    };
    let remotes = match publisher.text(&["remote"]) {
        Ok(s) => s,
        Err(e) => return failed(e),
    };
    if !remotes.lines().any(|s| s == "origin") {
        return report(
            "certificate",
            Some(commit),
            false,
            "Certificate refs are local; origin is not configured.",
            &format!("Configure origin, then run `{retry}`."),
        );
    }
    match evidence::publish_with(req.repo, req.ticket, &publisher) {
        Ok(()) => report(
            "certificate",
            Some(commit),
            true,
            "Certificate refs were pushed.",
            "Continue to the pull request.",
        ),
        Err(e) => report(
            "certificate",
            Some(commit),
            false,
            &e.message,
            &format!("{} Then run `{retry}`.", e.next),
        ),
    }
}

fn close(req: &CloseRun<'_>, head: &str) -> Result<String, Error> {
    let kept = chain_signals(req.repo, req.ticket)?;
    let entries = read_chain(req.repo, req.ticket)?;
    if let Some((commit, bytes)) = entries.last() {
        let st = statement::decode(commit, bytes)?;
        if chain::closing(&st.predicate.step)
            && st.subject.iter().any(|s| s.digest.git_commit == head)
        {
            set_reviewed(req.repo, req.ticket, head)?;
            return Ok(commit.clone());
        }
    }
    let mut signals = req.signals.to_vec();
    for signal in kept {
        if !signals.contains(&signal) {
            signals.push(signal);
        }
    }
    let base = git::resolve(req.repo, "refs/remotes/origin/HEAD")?
        .filter(|base| git::run(req.repo, &["merge-base", base, head], &[]).is_ok());
    let st = Statement {
        _type: STATEMENT_TYPE.into(),
        subject: vec![Subject {
            name: "change".into(),
            digest: subject(req.repo, head, base.as_deref())?,
        }],
        predicate_type: PREDICATE_TYPE.into(),
        predicate: Predicate {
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
            evidence: vec![],
            tool: Tool {
                version: env!("CARGO_PKG_VERSION").into(),
                policy: None,
            },
            previous: None,
            time: time::now(),
        },
    };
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
        pushed,
        message: message.into(),
        next: next.into(),
    }
}
fn failed(e: Error) -> CloseReport {
    report("certificate-failed", None, false, &e.message, &e.next)
}
