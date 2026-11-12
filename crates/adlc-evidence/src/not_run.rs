use crate::*;
use std::path::Path;

pub struct NotRun<'a> {
    pub repo: &'a Path,
    pub ticket: &'a str,
    pub step: &'a str,
    pub reason: &'a str,
    pub signals: &'a [String],
    pub signer: &'a Signer,
}

/// Records a missing step once. It never reports that the step passed.
pub fn not_run(req: &NotRun<'_>) -> Result<(), Error> {
    for (_, bytes) in read_chain(req.repo, req.ticket)? {
        let st: Statement = serde_json::from_slice(&bytes)
            .map_err(|e| Error::new(e.to_string(), "Restore the certificate chain, then retry."))?;
        if st.predicate.step == req.step {
            if crate::git::text(req.repo, &["remote"], &[])?
                .lines()
                .any(|remote| remote == "origin")
            {
                push(req.repo, "origin", req.ticket)?;
            }
            return Ok(());
        }
    }
    let Some(head) = crate::git::resolve(req.repo, "HEAD^{commit}")? else {
        return Ok(());
    };
    let st = Statement {
        _type: STATEMENT_TYPE.into(),
        predicate_type: PREDICATE_TYPE.into(),
        subject: vec![Subject {
            name: "change".into(),
            digest: subject(req.repo, &head, None)?,
        }],
        predicate: Predicate {
            ticket: req.ticket.into(),
            step: req.step.into(),
            result: StepResult::NotRun {
                reason: req.reason.into(),
            },
            signals: req.signals.to_vec(),
            reviewers: vec![],
            missing_capabilities: vec![],
            evidence: vec![],
            tool: Tool {
                version: env!("CARGO_PKG_VERSION").into(),
                policy: None,
            },
            previous: None,
            time: crate::time::now(),
        },
    };
    append(req.repo, req.ticket, st, req.signer)?;
    Ok(())
}
