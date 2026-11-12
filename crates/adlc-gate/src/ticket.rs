use crate::git::{self, error};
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
        return Err(error(
            "Expected one changed ticket.json; run adlc-next on this branch and commit its ticket.",
        ));
    };
    let bytes = git::file(top, head, path)?
        .ok_or_else(|| error("The changed ticket was deleted; restore ticket.json."))?;
    let ticket = adlc_ticket::ticket::from_bytes(&bytes, id)
        .map_err(|_| error("Invalid ticket.json; fix it against adlc.ticket/1."))?;
    Ok(((*id).into(), ticket))
}
