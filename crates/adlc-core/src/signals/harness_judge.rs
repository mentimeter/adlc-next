//! The judge through a harness dispatch, for the signal judge at `start` and `done` and for the
//! retroactive relation at `start` (contract 5).
//!
//! The core writes the typed question to a packet file and refuses the call with a `judge`
//! dispatch. The agent runs the subagent and repeats the call with the reply text. The core
//! then checks the reply itself. Only undecided signals are in the packet, so a reply can
//! never remove a signal that the rules added. Each packet gets one try: a repeat without its
//! reply adds the packet's signals.
use crate::refusal::Refusal;
use crate::session_title::Marks;
use adlc_signals::{Diff, PracticeQuestion, Signal, Source, Undecided, practice::Judged};
use serde_json::Value;
use sha2::{Digest, Sha256};
use std::{
    collections::BTreeMap,
    path::{Path, PathBuf},
};

/// The `start` field that carries harness triage replies, keyed by packet id.
pub(crate) const REPLIES_FIELD: &str = "triageReplies";
/// The old name of [`REPLIES_FIELD`]; ADLC still reads it.
pub(crate) const OLD_REPLIES_FIELD: &str = "judgeReplies";

/// Whether `field` is one of the reply fields.
pub(crate) fn is_replies_field(field: &str) -> bool {
    field == REPLIES_FIELD || field == OLD_REPLIES_FIELD
}
/// Packets larger than this skip the harness and add their signals.
const PACKET_LIMIT: usize = 1024 * 1024;

/// What a harness judge returned for one packet.
pub(crate) enum Answer {
    /// The reply text under the packet's id.
    Reply(String),
    /// The packet's one try went out, and the agent came back without its reply.
    Spent,
    /// The packet is too large for the harness.
    TooLarge,
}

pub(crate) struct HarnessJudge {
    replies: BTreeMap<String, String>,
    folder: PathBuf,
    /// The call that the agent repeats: `start` or `done`.
    verb: &'static str,
    /// The dispatch for a brief, a title key and the title's marks. The title key names what
    /// the subagent judges, such as `judge` or `relation` (contract 7.2, "Packet field:
    /// `dispatch`").
    dispatch: Box<Dispatch>,
}

/// Builds a harness dispatch from the brief, the title key and the marks of its title.
pub(crate) type Dispatch = dyn Fn(&str, &str, Marks) -> Value;

/// The file in the judge folder that maps each dispatched packet id to its title key. Packet
/// files go away when the core reads a reply, so the repeat count cannot come from them.
const TITLES_FILE: &str = "titles.json";

/// Read `triageReplies` (or its old name `judgeReplies`): an object of packet ids to
/// reply text.
pub(crate) fn replies(value: Option<&Value>) -> Result<BTreeMap<String, String>, Refusal> {
    let invalid = || {
        Refusal::new(
            "bad-request",
            format!("`{REPLIES_FIELD}` must be an object of packet ids to reply text."),
            format!(
                "Pass each triage subagent's reply as text under its packet id in `{REPLIES_FIELD}`, or omit the field."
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

/// Read both `triageReplies` and the old `judgeReplies` from a request object. A packet
/// id with two different replies refuses `bad-request`.
pub(crate) fn replies_from(
    object: &serde_json::Map<String, Value>,
) -> Result<BTreeMap<String, String>, Refusal> {
    let mut merged = BTreeMap::new();
    for field in [REPLIES_FIELD, OLD_REPLIES_FIELD] {
        for (id, text) in replies(object.get(field))? {
            if let Some(existing) = merged.get(&id)
                && existing != &text
            {
                return Err(Refusal::new(
                    "bad-request",
                    format!(
                        "`{REPLIES_FIELD}` and `{OLD_REPLIES_FIELD}` give two different replies for `{id}`."
                    ),
                    "Pass one reply text for each packet id, in `triageReplies` or its old name `judgeReplies`.",
                ));
            }
            merged.insert(id, text);
        }
    }
    Ok(merged)
}

/// Whether the adapter reports triage dispatch: `triageDispatch`, or its old name
/// `judgeDispatch` when the first is absent.
pub(crate) fn triage_dispatch(capabilities: &BTreeMap<String, bool>) -> bool {
    capabilities
        .get("triageDispatch")
        .or_else(|| capabilities.get("judgeDispatch"))
        == Some(&true)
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
        dispatch: Box<Dispatch>,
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

    /// Judge the undecided signals and practices with the reply for this exact packet, or ask
    /// for a dispatch.
    pub(crate) fn judge(
        &self,
        undecided: &[Undecided],
        practices: &[PracticeQuestion],
        from: Source,
        request: &str,
        diff: &Diff,
    ) -> Result<(Vec<Signal>, Judged), Refusal> {
        if undecided.is_empty() && practices.is_empty() {
            return Ok((vec![], Judged::default()));
        }
        let text = adlc_signals::judge::harness_packet_with(undecided, practices, request, diff);
        let what = if from == Source::Request {
            "signal judge's request judgment"
        } else {
            "signal judge's diff judgment"
        };
        let checked = match self.reply(&text, "judge", what, "adds the signals")? {
            Answer::Reply(reply) => {
                adlc_signals::judge::checked_with(undecided, practices, from, Some(&reply))
            }
            Answer::Spent => adlc_signals::judge::checked_with(undecided, practices, from, None),
            Answer::TooLarge => {
                const REASON: &str = "judge packet too large; add conservatively";
                return Ok((
                    adlc_signals::judge::add_all(undecided, from, REASON),
                    Judged {
                        raised: adlc_signals::judge::add_all_practices(practices, from, REASON),
                        left_out: vec![],
                    },
                ));
            }
        };
        Ok((checked.signals, checked.practices))
    }

    /// The reply for this exact packet text, or a `judge-dispatch` refusal that asks for it.
    /// `key` is the title key of the dispatch. `what` names the judgment in the refusal, and
    /// `fallback` says what the core does without a reply. The caller checks the reply itself.
    /// Each packet gets one try, as for signals.
    pub(crate) fn reply(
        &self,
        text: &str,
        key: &str,
        what: &str,
        fallback: &str,
    ) -> Result<Answer, Refusal> {
        if text.len() > PACKET_LIMIT {
            return Ok(Answer::TooLarge);
        }
        let id = packet_id(text);
        let path = self.path(&id);
        if let Some(reply) = self.replies.get(&id) {
            let _ = std::fs::remove_file(&path);
            return Ok(Answer::Reply(reply.clone()));
        }
        // One try per packet: the dispatch for this packet already went out, and the agent
        // came back without its reply.
        if path.is_file() {
            let _ = std::fs::remove_file(&path);
            return Ok(Answer::Spent);
        }
        std::fs::create_dir_all(&self.folder)
            .and_then(|()| std::fs::write(&path, text))
            .map_err(|error| {
                Refusal::new(
                    "signals-state",
                    format!("Cannot write the judge packet {}: {error}.", path.display()),
                    format!(
                        "Make the Git common directory writable, then call {} again.",
                        self.verb
                    ),
                )
            })?;
        let stale = if self.replies.is_empty() {
            String::new()
        } else {
            " The judge replies in this call are for other packets.".into()
        };
        let brief = format!(
            "Read the file {} and follow it. Return only the JSON object that it asks for, with no other text. Do not run commands. Do not change any file.",
            path.display()
        );
        Err(Refusal::new(
            "judge-dispatch",
            format!("The {what} goes through a harness judge.{stale}"),
            format!(
                "Dispatch refusal.dispatch to a subagent once. Then call {verb} again{same} with `{REPLIES_FIELD}` set to {{\"{id}\": \"<the subagent's reply text>\"}}. Keep each earlier triage reply of this {verb} in the same object. If the subagent fails, times out or refuses, pass empty text for {id}; the core then {fallback}. The triage subagent gets one try: a repeat without this reply {fallback}.",
                verb = self.verb,
                same = if self.verb == "start" { " with the same request" } else { "" },
            ),
        )
        .with_dispatch(self.dispatch(&brief, key, &id)))
    }

    fn path(&self, id: &str) -> PathBuf {
        self.folder.join(format!("{id}.txt"))
    }

    /// The dispatch of packet `id` under the title key `key`. The title gets a `try N` mark
    /// when this call chain already dispatched the same key: the agent passes the reply of each
    /// earlier dispatch of this `start` or `done` again, so the earlier dispatches are the
    /// replies here whose ids the titles file maps to `key`.
    fn dispatch(&self, brief: &str, key: &str, id: &str) -> Value {
        let file = self.folder.join(TITLES_FILE);
        let mut titles: BTreeMap<String, String> = std::fs::read(&file)
            .ok()
            .and_then(|bytes| serde_json::from_slice(&bytes).ok())
            .unwrap_or_default();
        // Only the ids of this call chain count. Older entries go, so the file stays small.
        titles.retain(|known, _| self.replies.contains_key(known));
        let earlier = titles.values().filter(|known| *known == key).count();
        titles.insert(id.to_owned(), key.to_owned());
        // The file only marks titles. A failed write leaves a later repeat without its mark,
        // and the packet file above already proved that the folder is writable.
        if let Ok(bytes) = serde_json::to_vec(&titles) {
            let _ = std::fs::write(&file, bytes);
        }
        let marks = Marks {
            try_number: u32::try_from(earlier + 1).unwrap_or(u32::MAX),
            round: None,
        };
        (self.dispatch)(brief, key, marks)
    }

    /// Ask another packet-only role through the harness, with the same one try per packet as
    /// the judge: the reply for this exact packet, a spent try, or a `judge-dispatch` refusal
    /// once the packet file is written. `key` is the title key of the dispatch. `what` names
    /// the question for the refusal, and `otherwise` says what the core does without a reply.
    pub(crate) fn ask(
        &self,
        text: &str,
        key: &str,
        what: &str,
        otherwise: &str,
    ) -> Result<Asked, Refusal> {
        let id = packet_id(text);
        let path = self.path(&id);
        if let Some(reply) = self.replies.get(&id) {
            let _ = std::fs::remove_file(&path);
            return Ok(if reply.trim().is_empty() {
                Asked::Missing
            } else {
                Asked::Reply(reply.clone())
            });
        }
        if path.is_file() {
            let _ = std::fs::remove_file(&path);
            return Ok(Asked::Missing);
        }
        std::fs::create_dir_all(&self.folder)
            .and_then(|()| std::fs::write(&path, text))
            .map_err(|error| {
                Refusal::new(
                    "signals-state",
                    format!("Cannot write the packet {}: {error}.", path.display()),
                    format!(
                        "Make the Git common directory writable, then call {} again.",
                        self.verb
                    ),
                )
            })?;
        let brief = format!(
            "Read the file {} and follow it. Return only the JSON object that it asks for, with no other text. Do not run commands. Do not change any file.",
            path.display()
        );
        Err(Refusal::new(
            "judge-dispatch",
            format!("{what} goes through the harness."),
            format!(
                "Dispatch refusal.dispatch to a subagent once. Then call {verb} again with `{REPLIES_FIELD}` set to {{\"{id}\": \"<the subagent's reply text>\"}}. Keep each earlier triage reply of this {verb} in the same object. If the subagent fails, times out or refuses, pass empty text for {id}; {otherwise} The subagent gets one try: a repeat without this reply counts as a failure. On the command line, save the reply to a file and pass `--triage-reply <id>=<file>`.",
                verb = self.verb,
            ),
        )
        .with_dispatch(self.dispatch(&brief, key, &id)))
    }
}

/// What [`HarnessJudge::ask`] found for one packet.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Asked {
    /// The subagent's reply text. The core checks it itself.
    Reply(String),
    /// The try is spent: the reply is empty, or a repeat came without it.
    Missing,
}

/// The harness route of the packet-only roles that settle after `done` (contract 7.2, "The
/// model approver", and 7.5, "Owner-model answers"). One exists for each `done`.
pub(crate) struct AfterDone {
    /// Whether the adapter reports `judgeDispatch`. Without it, no role here gets an answer.
    pub(crate) dispatch: bool,
    replies: BTreeMap<String, String>,
    session: String,
    common_dir: PathBuf,
    /// The open step when the settlement runs, for the dispatch title.
    step: String,
    harness: Option<adlc_models::Harness>,
    model_per_dispatch: bool,
}

impl AfterDone {
    pub(crate) fn new(
        session: &str,
        common_dir: &Path,
        step: &str,
        capabilities: &BTreeMap<String, bool>,
        harness: Option<adlc_models::Harness>,
        replies: BTreeMap<String, String>,
    ) -> Self {
        Self {
            dispatch: triage_dispatch(capabilities),
            replies,
            session: session.to_string(),
            common_dir: common_dir.to_path_buf(),
            step: step.to_string(),
            harness,
            model_per_dispatch: capabilities.get("modelPerDispatch") == Some(&true),
        }
    }

    /// The harness judge of `role`. With `modelPerDispatch`, its dispatch names `model`;
    /// otherwise the harness runs it on a model that it chooses (contract 8).
    pub(crate) fn judge(
        &self,
        role: &'static str,
        model: Option<adlc_models::Resolution>,
    ) -> HarnessJudge {
        let harness = self.harness.clone();
        let model = model.filter(|_| self.model_per_dispatch);
        let step = self.step.clone();
        let dispatch = move |brief: &str, key: &str, marks: Marks| {
            let mut dispatch = match &model {
                Some(model) => model.dispatch(brief, harness.as_ref()),
                None => adlc_models::harness_dispatch(harness.as_ref(), role, None, None, brief),
            };
            dispatch["title"] =
                serde_json::json!(crate::session_title::dispatch_title(&step, key, marks));
            dispatch
        };
        HarnessJudge::new(
            &self.common_dir,
            &self.session,
            "done",
            self.replies.clone(),
            Box::new(dispatch),
        )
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
    if !triage_dispatch(capabilities) {
        return None;
    }
    let (verb, step) = match point {
        Point::Start => ("start", "start".to_string()),
        Point::Done(step) => ("done", step.to_string()),
    };
    let config = (capabilities.get("modelPerDispatch") == Some(&true))
        .then(|| crate::models::load(top).ok())
        .flatten();
    let dispatch = move |brief: &str, key: &str, marks: Marks| {
        let mut dispatch = match &config {
            Some(config) => adlc_models::resolve(config, &adlc_models::Role::Judge)
                .dispatch(brief, harness.as_ref()),
            None => adlc_models::harness_dispatch(harness.as_ref(), "judge", None, None, brief),
        };
        // The judge at start decides before the plan, so its title is in phase `P0 Triage`.
        let titled = if verb == "start" {
            crate::session_title::START_STEP
        } else {
            &step
        };
        dispatch["title"] =
            serde_json::json!(crate::session_title::dispatch_title(titled, key, marks));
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

/// The cheap fallback judge after a judge gave no usable answer: of a long chat at `start`,
/// or of a blocker report at `done` after the named step. It exists only when the harness can
/// choose the model for a dispatch.
pub(crate) fn for_cheap_fallback(
    point: Point<'_>,
    session: &str,
    common_dir: &Path,
    top: &Path,
    capabilities: &BTreeMap<String, bool>,
    harness: Option<adlc_models::Harness>,
    replies: BTreeMap<String, String>,
) -> Option<HarnessJudge> {
    if !triage_dispatch(capabilities) || capabilities.get("modelPerDispatch") != Some(&true) {
        return None;
    }
    let config = crate::models::load(top).ok()?;
    // The judge at start decides before the plan, so its title is in phase `P0 Triage`.
    let (verb, titled) = match point {
        Point::Start => ("start", crate::session_title::START_STEP.to_string()),
        Point::Done(step) => ("done", step.to_string()),
    };
    let dispatch = move |brief: &str, key: &str, marks: Marks| {
        let mut dispatch = adlc_models::resolve_strength(
            &config,
            &adlc_models::Role::Judge,
            adlc_models::Strength::Cheap,
        )
        .dispatch(brief, harness.as_ref());
        dispatch["title"] =
            serde_json::json!(crate::session_title::dispatch_title(&titled, key, marks));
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
    let root = crate::launch_env::plain_root(&repo.top);
    crate::launch_env::writes_guarded_folder(&root, &parent, &folder, tool, args).map(|write| {
        crate::launch_env::guarded_denial(
            write,
            "the signal triage subagent's packet folder",
            "Return the triage subagent's reply as text, and pass it to start or done in `triageReplies`.",
        )
    })
}
