use crate::git;
use adlc_evidence::Error;
use adlc_signals::Diff;
use serde_json::Value;
use std::path::Path;

pub(crate) fn find(top: &Path, head: &str, diff: &Diff) -> Result<(String, Value), Error> {
    let paths: Vec<_> = diff
        .files
        .iter()
        .filter_map(|f| {
            let rest = f.path.strip_prefix(".adlc/changes/")?;
            let (id, file) = rest.split_once('/')?;
            (file == "ticket.json").then_some((id, &f.path))
        })
        .collect();
    let [(id, path)] = paths.as_slice() else {
        return Err(Error {
            message: "Expected one changed ticket.json; run adlc-next on this branch and commit its ticket.".into(),
            next: if paths.is_empty() {
                "Make the change through an adlc-next run on this branch and commit its ticket, or ignore this finding in warn mode."
            } else {
                "Keep only one run's ticket.json changed on this branch, then retry verify."
            }.into(),
        });
    };
    let bytes = git::file(top, head, path)?.ok_or_else(|| Error {
        message: "The changed ticket was deleted; restore ticket.json.".into(),
        next: "Restore the run's ticket.json from its commit, then retry verify.".into(),
    })?;
    let ticket = adlc_ticket::ticket::from_bytes(&bytes, id).map_err(|_| Error {
        message: "Invalid ticket.json; fix it against adlc.ticket/1.".into(),
        next: "Fix ticket.json against adlc.ticket/1, commit it, then retry verify.".into(),
    })?;
    Ok(((*id).into(), ticket))
}
