//! The signal judge through a harness dispatch, for `start` and `done` without a provider
//! (contract 5).
//!
//! The core writes the typed question to a packet file and refuses the call with a `judge`
//! dispatch. The agent runs the subagent and repeats the call with the reply text. The core
//! then checks the reply itself. Only undecided signals are in the packet, so a reply can
//! never remove a signal that the rules added. Each packet gets one try: a repeat without its
//! reply adds the packet's signals.
use crate::refusal::Refusal;
use adlc_signals::{Diff, Signal, Source, Undecided};
use serde_json::Value;
use sha2::{Digest, Sha256};
use std::{
    collections::BTreeMap,
    path::{Path, PathBuf},
};

/// The `start` field that carries harness judge replies, keyed by packet id.
pub(crate) const REPLIES_FIELD: &str = "judgeReplies";
/// Packets larger than this skip the harness and add their signals.
const PACKET_LIMIT: usize = 1024 * 1024;

pub(crate) struct HarnessJudge {
    replies: BTreeMap<String, String>,
    folder: PathBuf,
    /// The call that the agent repeats: `start` or `done`.
    verb: &'static str,
    dispatch: Box<dyn Fn(&str) -> Value>,
}

/// Read `judgeReplies`: an object of packet ids to reply text.
pub(crate) fn replies(value: Option<&Value>) -> Result<BTreeMap<String, String>, Refusal> {
    let invalid = || {
        Refusal::new(
            "bad-request",
            format!("`{REPLIES_FIELD}` must be an object of packet ids to reply text."),
            format!(
                "Pass each judge subagent's reply as text under its packet id in `{REPLIES_FIELD}`, or omit the field."
            ),
        )
    };
    let Some(value) = value.filter(|value| !value.is_null()) else {
        return Ok(BTreeMap::new());
    };
    value
        .as_object()
        .ok_or_else(invalid)?
        .iter()
        .map(|(id, text)| Ok((id.clone(), text.as_str().ok_or_else(invalid)?.to_string())))
        .collect()
}

pub(crate) fn packet_id(text: &str) -> String {
    adlc_evidence::lower_hex(&Sha256::digest(text.as_bytes()))[..16].to_string()
}

impl HarnessJudge {
    /// `scope` keeps the tries of one session and call apart from other sessions.
    pub(crate) fn new(
        common_dir: &Path,
        scope: &str,
        verb: &'static str,
        replies: BTreeMap<String, String>,
        dispatch: Box<dyn Fn(&str) -> Value>,
    ) -> Self {
        Self {
            replies,
            folder: common_dir
                .join("adlc-next")
                .join("judge")
                .join(packet_id(&format!("{verb}\0{scope}"))),
            verb,
            dispatch,
        }
    }

    /// Judge the undecided signals with the reply for this exact packet, or ask for a dispatch.
    pub(crate) fn judge(
        &self,
        undecided: &[Undecided],
        from: Source,
        request: &str,
        diff: &Diff,
    ) -> Result<Vec<Signal>, Refusal> {
        if undecided.is_empty() {
            return Ok(vec![]);
        }
        let text = adlc_signals::judge::harness_packet(undecided, request, diff);
        if text.len() > PACKET_LIMIT {
            return Ok(adlc_signals::judge::add_all(
                undecided,
                from,
                "judge packet too large; add conservatively",
            ));
        }
        let id = packet_id(&text);
        let path = self.path(&id);
        if let Some(reply) = self.replies.get(&id) {
            let _ = std::fs::remove_file(&path);
            return Ok(adlc_signals::judge::checked(undecided, from, Some(reply)));
        }
        // One try per packet: the dispatch for this packet already went out, and the agent
        // came back without its reply.
        if path.is_file() {
            let _ = std::fs::remove_file(&path);
            return Ok(adlc_signals::judge::checked(undecided, from, None));
        }
        std::fs::create_dir_all(&self.folder)
            .and_then(|()| std::fs::write(&path, &text))
            .map_err(|error| {
                Refusal::new(
                    "signals-state",
                    format!("Cannot write the judge packet {}: {error}.", path.display()),
                    "Make the Git common directory writable, then call start again.",
                )
            })?;
        let stale = if self.replies.is_empty() {
            String::new()
        } else {
            " The judge replies in this start are for other packets.".into()
        };
        let brief = format!(
            "Read the file {} and follow it. Return only the JSON object that it asks for, with no other text. Do not run commands. Do not change any file.",
            path.display()
        );
        Err(Refusal::new(
            "judge-dispatch",
            format!(
                "No provider is set for the signal judge, so the {} judgment goes through the harness.{stale}",
                if from == Source::Request { "request" } else { "diff" }
            ),
            format!(
                "Dispatch refusal.dispatch to a subagent once. Then call {verb} again{same} with `{REPLIES_FIELD}` set to {{\"{id}\": \"<the subagent's reply text>\"}}. Keep each earlier judge reply of this {verb} in the same object. If the subagent fails, times out or refuses, pass empty text for {id}; the core then adds the signals. The judge gets one try: a repeat without this reply adds the signals.",
                verb = self.verb,
                same = if self.verb == "start" { " with the same request" } else { "" },
            ),
        )
        .with_dispatch((self.dispatch)(&brief)))
    }

    fn path(&self, id: &str) -> PathBuf {
        self.folder.join(format!("{id}.txt"))
    }
}

/// Where a harness judge answers: the `start` judgments, or the diff judgment at `done` after
/// the named step.
pub(crate) enum Point<'a> {
    Start,
    Done(&'a str),
}

/// The harness judge for a `start` or `done`, when the adapter reports `judgeDispatch`.
pub(crate) fn for_point(
    point: Point<'_>,
    session: &str,
    common_dir: &Path,
    top: &Path,
    capabilities: &BTreeMap<String, bool>,
    harness: Option<adlc_models::Harness>,
    replies: BTreeMap<String, String>,
) -> Option<HarnessJudge> {
    if capabilities.get("judgeDispatch") != Some(&true) {
        return None;
    }
    let (verb, step) = match point {
        Point::Start => ("start", "start".to_string()),
        Point::Done(step) => ("done", step.to_string()),
    };
    let config = (capabilities.get("modelPerDispatch") == Some(&true))
        .then(|| crate::models::load(top).ok())
        .flatten();
    let dispatch = move |brief: &str| {
        let mut dispatch = match &config {
            Some(config) => adlc_models::resolve(config, &adlc_models::Role::Judge)
                .dispatch(brief, harness.as_ref()),
            None => adlc_models::harness_dispatch(harness.as_ref(), "judge", None, None, brief),
        };
        dispatch["title"] = serde_json::json!(crate::session_title::dispatch_title(&step, "judge"));
        dispatch
    };
    Some(HarnessJudge::new(
        common_dir,
        session,
        verb,
        replies,
        Box::new(dispatch),
    ))
}

/// Deny a tool call that writes to the judge packet folder, also when no run is open. No agent
/// writes there: replies reach the core through `start`, never through a file.
pub(crate) fn guard_denial(
    repo: &crate::git::Repo,
    tool: &str,
    args: &Value,
) -> Option<adlc_paths::decide::Decision> {
    use adlc_paths::decide::{Decision, StepContext, decide};
    let common = repo
        .common_dir
        .canonicalize()
        .unwrap_or_else(|_| repo.common_dir.clone());
    let top = repo.top.canonicalize().unwrap_or_else(|_| repo.top.clone());
    let parent = common.join("adlc-next");
    let parent = parent
        .strip_prefix(&top)
        .ok()?
        .to_string_lossy()
        .replace('\\', "/");
    let folder = format!("{parent}/judge");
    let context = StepContext {
        harness: "opencode".into(),
        root: repo.top.to_string_lossy().into_owned(),
        step: "start".into(),
        may_write: vec!["**".into()],
        frozen: vec![format!("{folder}/**"), folder.clone(), parent.clone()],
        harness_owned: vec![],
        scratchpad: None,
    };
    // The step guard names the protected path it would change. Act only on the judge folder,
    // or on a Windows short name that the guard cannot place (it may name the folder).
    let Decision::Deny { reason, .. } = decide(&context, tool, args) else {
        return None;
    };
    (reason.contains(&format!("`{folder}"))
        || reason.contains(&format!("`{parent}`"))
        || reason.contains(adlc_paths::normalise::SHORT_NAME_UNPROVEN))
    .then(|| Decision::Deny {
        reason: "Agents must not write the signal judge's packet folder.".into(),
        next: "Return the judge's reply as text, and pass it to start or done in `judgeReplies`."
            .into(),
    })
}
