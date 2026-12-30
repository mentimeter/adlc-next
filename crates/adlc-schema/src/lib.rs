//! The shape of each vector file. A vector file with no entry in [`SPECS`]
//! fails the suite, so every file is checked.
//!
//! Unknown fields are errors, so a typo in a field name cannot turn a check
//! off without notice.

pub mod path_fixture;
pub mod vectors;

use path_fixture::check_path_fixture;
use serde_json::{Map, Value};
mod retroactive;

include!(concat!(env!("OUT_DIR"), "/test_repo_packs.rs"));

/// The type a field must have.
#[derive(Debug, Clone, Copy)]
pub enum Ty {
    Str,
    NonEmptyStr,
    Bool,
    /// A whole number, zero or more.
    Count,
    Obj,
    StrList,
    List,
    /// Lint source text, either one string or generated/literal parts.
    LintText,
    /// Null (the whole file) or one-based changed lines.
    Lines,
    /// A string from a fixed set.
    OneOf(&'static [&'static str]),
    /// Only `null`.
    Null,
    /// A whole number, zero or more, or `null`.
    CountOrNull,
    /// A nonempty string, or `null`.
    NonEmptyStrOrNull,
    /// A boolean, or `null`.
    BoolOrNull,
}

/// One field of an object.
#[derive(Debug, Clone, Copy)]
pub struct Field {
    pub name: &'static str,
    pub ty: Ty,
    pub required: bool,
}

const fn req(name: &'static str, ty: Ty) -> Field {
    Field {
        name,
        ty,
        required: true,
    }
}

const fn opt(name: &'static str, ty: Ty) -> Field {
    Field {
        name,
        ty,
        required: false,
    }
}

/// Fields every vector has.
pub const COMMON: &[Field] = &[
    req("id", Ty::NonEmptyStr),
    // The contract section the vector checks, such as "8" or "11.1".
    req("section", Ty::NonEmptyStr),
    // The issue that plans the code under test.
    opt("issue", Ty::Count),
    opt("note", Ty::NonEmptyStr),
];

/// One vector file and its shape.
pub struct Spec {
    /// The file, relative to `conformance/vectors/`.
    pub file: &'static str,
    /// Every id in the file starts with this.
    pub id_prefix: &'static str,
    /// The fields besides [`COMMON`].
    pub fields: &'static [Field],
    /// Checks of nested objects and of rules across fields.
    pub check: fn(&Value) -> Result<(), String>,
}

const DECISION: Ty = Ty::OneOf(&["allow", "deny"]);
const SEVERITY: Ty = Ty::OneOf(&["low", "medium", "high", "critical"]);
const OUTCOME: Ty = Ty::OneOf(&["killed", "survives"]);
const STEP_TABLE: Ty = Ty::OneOf(&[
    "builtin",
    "planning",
    "stubs",
    "signals-fixture",
    "build-steps",
]);
const TEST_REPO_FILE: &str = "mutator/<pack>-test-repo.jsonl";

/// Every vector file of the suite.
pub const SPECS: &[Spec] = &[
    Spec {
        file: "planning/issue-naming.jsonl",
        id_prefix: "issue-naming.",
        fields: &[
            req("request", Ty::NonEmptyStr),
            req("number", Ty::CountOrNull),
        ],
        check: |_| Ok(()),
    },
    Spec {
        file: "planning/run-folder.jsonl",
        id_prefix: "run-folder.",
        fields: &[
            req("files", Ty::List),
            req("expect", Ty::OneOf(&["accept", "plan-extra-files"])),
            req("named", Ty::StrList),
        ],
        check: |v| {
            for file in v["files"].as_array().unwrap() {
                check_fields(
                    file,
                    &[
                        req("path", Ty::NonEmptyStr),
                        req("source", Ty::OneOf(&["committed", "untracked", "ignored"])),
                    ],
                    "files[]",
                )?;
                check_path_fixture(&serde_json::json!({"files": [file["path"]]}))?;
            }
            for path in v["named"].as_array().unwrap() {
                check_type(path, Ty::NonEmptyStr)?;
                if !v["files"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .any(|file| file["path"] == *path)
                {
                    return Err("named paths must appear in files".into());
                }
            }
            if (v["expect"] == "accept") != v["named"].as_array().unwrap().is_empty() {
                return Err("a refusal must name extras; an acceptance names none".into());
            }
            Ok(())
        },
    },
    Spec {
        file: "planning/stage-hygiene.jsonl",
        id_prefix: "stage-hygiene.",
        fields: &[
            req(
                "scenario",
                Ty::OneOf(&["questions-done", "approval-done", "approval-next-team"]),
            ),
            req("path", Ty::NonEmptyStr),
            req("source", Ty::OneOf(&["untracked", "committed"])),
            req("allowed", Ty::StrList),
            req("expect", Ty::Obj),
        ],
        check: |v| {
            check_path_fixture(&serde_json::json!({"files": [v["path"]]}))?;
            if v["allowed"].as_array().unwrap().is_empty() {
                return Err("allowed must name at least one run artifact".into());
            }
            check_path_fixture(&serde_json::json!({"files": v["allowed"]}))?;
            if v["allowed"].as_array().unwrap().contains(&v["path"]) {
                return Err("the extra path cannot also be allowed".into());
            }
            check_fields(
                &v["expect"],
                &[
                    req("code", Ty::NonEmptyStr),
                    req("retryStep", Ty::NonEmptyStr),
                    opt("noFlail", Ty::Bool),
                    opt("noPublication", Ty::Bool),
                ],
                "expect",
            )?;
            let team = v["scenario"] == "approval-next-team";
            if (v["source"] == "untracked") != (v["scenario"] == "questions-done") {
                return Err("questions uses untracked files; approval uses committed files".into());
            }
            if team {
                if v["expect"]["noFlail"] != true || v["expect"]["noPublication"] != true {
                    return Err("team next must check noFlail and noPublication".into());
                }
            } else if v["expect"].get("noFlail").is_some()
                || v["expect"].get("noPublication").is_some()
            {
                return Err("noFlail and noPublication are only checked by team next".into());
            }
            Ok(())
        },
    },
    Spec {
        file: "planning/locked-approval.jsonl",
        id_prefix: "locked-approval.",
        fields: &[
            req(
                "scenario",
                Ty::OneOf(&["active-revision", "signed-dirty", "team-dirty"]),
            ),
            req("expect", Ty::Obj),
        ],
        check: |v| {
            check_fields(
                &v["expect"],
                &[
                    opt("scoped", DECISION),
                    req("folder", DECISION),
                    req("recovery", Ty::OneOf(&["agent", "owner-terminal"])),
                ],
                "expect",
            )?;
            if (v["scenario"] == "team-dirty") == v["expect"].get("scoped").is_some() {
                return Err("scoped is checked for active-revision and signed-dirty only".into());
            }
            Ok(())
        },
    },
    Spec {
        file: "planning/owner-ask.jsonl",
        id_prefix: "owner-ask.",
        fields: &[
            req(
                "scenario",
                Ty::OneOf(&["handover", "not-run", "approval", "confirmation", "prompt"]),
            ),
            opt("question", Ty::Obj),
            opt("confirmation", Ty::Obj),
            // The question belongs to a retroactive run's owner questions.
            opt("retroactive", Ty::Bool),
            req("expect", Ty::Obj),
        ],
        check: |v| {
            if v["scenario"] == "prompt" {
                check_fields(
                    &v["question"],
                    &[
                        req("id", Ty::NonEmptyStr),
                        req("text", Ty::NonEmptyStr),
                        req("options", Ty::StrList),
                        opt("effects", Ty::StrList),
                        opt("recommended", Ty::NonEmptyStr),
                        opt("reason", Ty::NonEmptyStr),
                        opt("multiple", Ty::Bool),
                        opt("ownerRequired", Ty::Bool),
                        opt("askedByAgent", Ty::Bool),
                        opt("inChat", Ty::Bool),
                    ],
                    "question",
                )?;
                check_fields(
                    &v["expect"],
                    &[
                        req("questionPrompt", Ty::Obj),
                        opt("instructionIncludes", Ty::StrList),
                        opt("instructionExcludes", Ty::StrList),
                    ],
                    "expect",
                )?;
                return Ok(());
            }
            if v["scenario"] == "confirmation" {
                check_fields(
                    &v["confirmation"],
                    &[
                        req("kind", Ty::NonEmptyStr),
                        req("params", Ty::Obj),
                        opt("agentQuestion", Ty::Obj),
                    ],
                    "confirmation",
                )?;
                if let Some(question) = v["confirmation"].get("agentQuestion") {
                    if v["confirmation"]["kind"] != "agent-question" {
                        return Err("agentQuestion needs kind agent-question".into());
                    }
                    check_fields(
                        question,
                        &[
                            req("id", Ty::NonEmptyStr),
                            req("text", Ty::NonEmptyStr),
                            req("options", Ty::StrList),
                            opt("effects", Ty::StrList),
                            opt("recommended", Ty::NonEmptyStr),
                            opt("reason", Ty::NonEmptyStr),
                            opt("earlierAnswer", Ty::NonEmptyStr),
                            opt("scopeOnly", Ty::Bool),
                            opt("multiple", Ty::Bool),
                            opt("askedByAgent", Ty::Bool),
                        ],
                        "confirmation.agentQuestion",
                    )?;
                }
                check_fields(
                    &v["expect"],
                    &[
                        req("id", Ty::NonEmptyStr),
                        req("kind", Ty::OneOf(&["confirmation"])),
                        req("confirmKind", Ty::NonEmptyStr),
                        req("text", Ty::NonEmptyStr),
                        req("options", Ty::List),
                        req("freeText", Ty::Bool),
                        req("multiple", Ty::Bool),
                        req("reason", Ty::NonEmptyStrOrNull),
                        req("continuation", Ty::NonEmptyStr),
                        opt("confirmLabel", Ty::NonEmptyStr),
                        opt("leaderPageCall", Ty::Obj),
                        opt("subject", Ty::Obj),
                        req("dataNotice", Ty::NonEmptyStr),
                    ],
                    "expect",
                )?;
                if let Some(subject) = v["expect"].get("subject") {
                    check_fields(
                        subject,
                        &[
                            req("id", Ty::NonEmptyStr),
                            req("text", Ty::NonEmptyStr),
                            req("earlierAnswer", Ty::NonEmptyStrOrNull),
                            req("recommended", Ty::NonEmptyStrOrNull),
                            req("scopeOnly", Ty::Bool),
                            req("pageRun", Ty::NonEmptyStr),
                            req("worktree", Ty::NonEmptyStrOrNull),
                        ],
                        "expect.subject",
                    )?;
                }
                for option in v["expect"]["options"].as_array().unwrap() {
                    check_fields(
                        option,
                        &[
                            req("label", Ty::NonEmptyStr),
                            req("effect", Ty::NonEmptyStrOrNull),
                            req("recommended", Ty::Bool),
                            req("call", Ty::Obj),
                            req("leaderCall", Ty::Obj),
                            opt("reported", Ty::Bool),
                            opt("choiceIndex", Ty::Count),
                            opt("suggestion", Ty::Bool),
                            opt("wait", Ty::Bool),
                        ],
                        "expect.options[]",
                    )?;
                }
                if v.get("question").is_some() {
                    return Err("confirmation cannot have a question".into());
                }
                return Ok(());
            }
            if v.get("confirmation").is_some() {
                return Err("question cannot have a confirmation".into());
            }
            check_fields(
                &v["question"],
                &[
                    req("id", Ty::NonEmptyStr),
                    req("text", Ty::NonEmptyStr),
                    req("options", Ty::StrList),
                ],
                "question",
            )?;
            check_fields(
                &v["expect"],
                &[
                    req("id", Ty::NonEmptyStr),
                    req("kind", Ty::OneOf(&["handover", "not-run", "approval"])),
                    req("text", Ty::NonEmptyStr),
                    req("freeText", Ty::Bool),
                    req("multiple", Ty::Bool),
                    req("reason", Ty::NonEmptyStrOrNull),
                    req("options", Ty::List),
                    req("dataNotice", Ty::NonEmptyStr),
                ],
                "expect",
            )?;
            for option in v["expect"]["options"].as_array().unwrap() {
                check_fields(
                    option,
                    &[
                        req("label", Ty::NonEmptyStr),
                        req("effect", Ty::NonEmptyStrOrNull),
                        req("recommended", Ty::Bool),
                        req("call", Ty::Obj),
                    ],
                    "expect.options[]",
                )?;
                check_fields(
                    &option["call"],
                    &[
                        req("action", Ty::OneOf(&["answer", "approve", "confirm"])),
                        opt("question", Ty::NonEmptyStr),
                        opt("text", Ty::NonEmptyStr),
                        opt("reply", Ty::NonEmptyStr),
                        opt("kind", Ty::NonEmptyStr),
                        opt("params", Ty::Obj),
                    ],
                    "expect.options[].call",
                )?;
            }
            Ok(())
        },
    },
    Spec {
        file: "planning/owner-wait.jsonl",
        id_prefix: "owner-wait.",
        fields: &[
            req(
                "scenario",
                Ty::OneOf(&[
                    "planner-questions",
                    "questions-shown-again",
                    "eval-answered",
                    "planner-running",
                    "planner-and-description",
                    "planner-description-and-own-call",
                ]),
            ),
            req("expect", Ty::Obj),
        ],
        check: |v| {
            check_fields(
                &v["expect"],
                &[
                    req("waitingFor", Ty::OneOf(&["owner", "agent", "subagent"])),
                    // `none` means no planner dispatch; `planner` means one.
                    req("dispatch", Ty::OneOf(&["none", "planner"])),
                    req("instructionIncludes", Ty::StrList),
                    req("instructionExcludes", Ty::StrList),
                    // `true` asks for no owner text; `false` means the field is absent.
                    req("quiet", Ty::Bool),
                    // The packet's one-line question, or null when the packet has none.
                    req("nextStep", Ty::NonEmptyStrOrNull),
                    // `planner-running` only: the wake before `next` has no nudge.
                    opt("silentWake", Ty::Bool),
                    // The ids that the packet says the owner already has. Absent means none.
                    opt("shown", Ty::StrList),
                    // The scenarios that add core questions only: the question ids that one
                    // answer call with `answers`, sent as the packet says, records.
                    opt("records", Ty::StrList),
                    opt("ask", Ty::Obj),
                ],
                "expect",
            )?;
            let expect = &v["expect"];
            if expect["waitingFor"] != "agent" && expect["dispatch"] != "none" {
                return Err("no planner dispatch while the packet waits: use none".into());
            }
            if (expect["waitingFor"] == "owner") != expect["nextStep"].is_string() {
                return Err("nextStep is a string exactly when waitingFor is owner".into());
            }
            if (expect["waitingFor"] == "subagent") != (expect["quiet"] == true) {
                return Err("quiet is true exactly when waitingFor is subagent".into());
            }
            if (v["scenario"] == "planner-running") != expect.get("silentWake").is_some() {
                return Err("silentWake is for planner-running only".into());
            }
            let adds_core_questions = matches!(
                v["scenario"].as_str(),
                Some("planner-and-description" | "planner-description-and-own-call")
            );
            if adds_core_questions != expect.get("records").is_some() {
                return Err("records is for the scenarios that add core questions only".into());
            }
            Ok(())
        },
    },
    Spec {
        file: "planning/marked-question-wait.jsonl",
        id_prefix: "marked-question-wait.",
        fields: &[
            req(
                "scenario",
                Ty::OneOf(&[
                    "question-tool",
                    "page-only",
                    "neither",
                    "native-question",
                    "unmarked",
                    "planner-subagent",
                ]),
            ),
            // Whether the first open question is marked `askedByAgent`.
            req("marked", Ty::Bool),
            // Who holds the run: the main agent or the planner subagent.
            req("holder", Ty::OneOf(&["main", "planner"])),
            // The capabilities that the adapter reported at `start`.
            req("capabilities", Ty::Obj),
            req("expect", Ty::Obj),
        ],
        check: |v| {
            check_fields(
                &v["expect"],
                &[
                    // The packet's one-line question, or null when the packet has none.
                    req("nextStep", Ty::NonEmptyStrOrNull),
                    // What the next action of a refused `done` tells the agent to do.
                    req(
                        "doneNext",
                        Ty::OneOf(&["confirm", "answer", "hand-back", "no-route"]),
                    ),
                ],
                "expect",
            )?;
            let capabilities = v["capabilities"].as_object().expect("an object");
            if capabilities.values().any(|value| !value.is_boolean()) {
                return Err("capabilities hold booleans".into());
            }
            if (v["expect"]["doneNext"] == "hand-back") != (v["holder"] == "planner") {
                return Err("only a subagent gets the hand-back".into());
            }
            Ok(())
        },
    },
    Spec {
        file: "planning/leader-wait.jsonl",
        id_prefix: "leader-wait.",
        fields: &[
            req(
                "scenario",
                Ty::OneOf(&[
                    "status-question",
                    "status-approval",
                    "turn-ended",
                    "resend-idle",
                    "delivery-failed",
                    "no-delivery",
                    "status-ack",
                    "new-wait",
                    "repeat-turn",
                    "claude-code",
                    "planner-handback",
                    "pending-wake",
                    "pending-wake-away-first",
                    "pending-wake-answered",
                ]),
            ),
            req("expect", Ty::Obj),
        ],
        check: |v| {
            let expect = &v["expect"];
            match v["scenario"].as_str() {
                Some("status-question") => check_fields(
                    expect,
                    &[
                        req("ask", Ty::OneOf(&["planner"])),
                        req("present", Ty::StrList),
                        req("absent", Ty::StrList),
                        req("instructionIncludes", Ty::StrList),
                        req("answerBy", Ty::OneOf(&["owner"])),
                        req("answerText", Ty::NonEmptyStr),
                        req("adopts", Ty::Bool),
                        req("logSource", Ty::NonEmptyStr),
                        opt("approvalSource", Ty::NonEmptyStr),
                        opt("actor", Ty::NonEmptyStr),
                    ],
                    "expect",
                ),
                Some("status-approval") => check_fields(
                    expect,
                    &[
                        req("ask", Ty::OneOf(&["approval"])),
                        req("present", Ty::StrList),
                        req("absent", Ty::StrList),
                        req("instructionIncludes", Ty::StrList),
                        req("answerBy", Ty::OneOf(&["owner"])),
                        req("answerText", Ty::NonEmptyStr),
                        req("adopts", Ty::Bool),
                        opt("logSource", Ty::NonEmptyStr),
                        req("approvalSource", Ty::NonEmptyStr),
                        req("actor", Ty::NonEmptyStr),
                    ],
                    "expect",
                ),
                Some("turn-ended") => check_fields(
                    expect,
                    &[
                        req("noticeSession", Ty::NonEmptyStr),
                        req("noticeIncludes", Ty::StrList),
                        req("duplicateNotice", Ty::Bool),
                        req("repeatNotice", Ty::Bool),
                    ],
                    "expect",
                ),
                Some("resend-idle") => check_fields(
                    expect,
                    &[
                        req("wakeMs", Ty::Count),
                        req("notices", Ty::Count),
                        req("exhaustedEvent", Ty::NonEmptyStr),
                    ],
                    "expect",
                ),
                Some("pending-wake") => check_fields(
                    expect,
                    &[
                        req("wakeMs", Ty::Count),
                        req("awayMs", Ty::Count),
                        req("notices", Ty::Count),
                        req("exhaustedEvent", Ty::NonEmptyStr),
                    ],
                    "expect",
                ),
                Some("pending-wake-away-first") => check_fields(
                    expect,
                    &[req("wakeMs", Ty::Count), req("awayMs", Ty::Count)],
                    "expect",
                ),
                Some("pending-wake-answered") => check_fields(
                    expect,
                    &[req("wakeMs", Ty::Count), req("duplicate", Ty::Bool)],
                    "expect",
                ),
                Some("delivery-failed") => check_fields(
                    expect,
                    &[req("wakeMs", Ty::Count), req("notices", Ty::Count)],
                    "expect",
                ),
                Some("no-delivery") => check_fields(
                    expect,
                    &[req("notice", Ty::Bool), req("wake", Ty::Bool)],
                    "expect",
                ),
                Some("status-ack") => check_fields(
                    expect,
                    &[
                        req("wakeMs", Ty::Count),
                        req("ackEvent", Ty::NonEmptyStr),
                        req("noticeAfterAck", Ty::Bool),
                    ],
                    "expect",
                ),
                Some("new-wait") => check_fields(
                    expect,
                    &[
                        req("wakeMs", Ty::Count),
                        req("firstNotices", Ty::Count),
                        req("secondNotices", Ty::Count),
                        req("secondExhaustedEvent", Ty::NonEmptyStr),
                    ],
                    "expect",
                ),
                Some("repeat-turn") => check_fields(
                    expect,
                    &[req("duplicate", Ty::Bool), req("duplicateNotice", Ty::Bool)],
                    "expect",
                ),
                Some("claude-code") => check_fields(expect, &[req("wake", Ty::Bool)], "expect"),
                Some("planner-handback") => check_fields(
                    expect,
                    &[
                        req("noticeSession", Ty::NonEmptyStr),
                        req("noticeIncludes", Ty::StrList),
                    ],
                    "expect",
                ),
                _ => Err("unknown leader-wait scenario".into()),
            }
        },
    },
    Spec {
        file: "planning/start-origin.jsonl",
        id_prefix: "start-origin.",
        fields: &[
            req(
                "scenario",
                Ty::OneOf(&[
                    "notice",
                    "leader-link",
                    "no-origin",
                    "same-session",
                    "empty-origin",
                    "judge-refusal",
                    "triage-retry",
                    "later-next",
                    "bad-type",
                    "too-long",
                ]),
            ),
            req("expect", Ty::Obj),
        ],
        check: |v| {
            let expect = &v["expect"];
            match v["scenario"].as_str() {
                Some("notice") => check_fields(expect, &[req("notice", Ty::NonEmptyStr)], "expect"),
                Some("leader-link" | "no-origin" | "same-session" | "empty-origin") => {
                    check_fields(expect, &[req("notice", Ty::Bool)], "expect")
                }
                Some("judge-refusal" | "triage-retry") => check_fields(
                    expect,
                    &[req("notice", Ty::NonEmptyStr), req("refusal", Ty::Bool)],
                    "expect",
                ),
                Some("later-next") => check_fields(
                    expect,
                    &[req("notice", Ty::NonEmptyStr), req("laterNotice", Ty::Bool)],
                    "expect",
                ),
                Some("bad-type" | "too-long") => {
                    check_fields(expect, &[req("code", Ty::NonEmptyStr)], "expect")
                }
                _ => Err("unknown start-origin scenario".into()),
            }
        },
    },
    Spec {
        file: "planning/settle-question.jsonl",
        id_prefix: "settle-question.",
        fields: &[
            // The run's chain in order: `review`, `plan-approval`, `plan-approval+settle` for an
            // approval that records a settle answer, `base-move`, or another step, which the
            // rule ignores.
            req("chain", Ty::StrList),
            // The owner's recorded answer to the settle question, if any.
            opt("answer", Ty::OneOf(&["Settle first", "Go on"])),
            req("expect", Ty::Obj),
        ],
        check: |v| {
            check_fields(
                &v["expect"],
                &[
                    // Whether the settle question shows before the open approval request.
                    req("ask", Ty::Bool),
                    // The `settle-answer` evidence that the next approval records.
                    req("records", Ty::OneOf(&["settle-first", "go-on", "none"])),
                ],
                "expect",
            )
        },
    },
    Spec {
        file: "planning/practices.jsonl",
        id_prefix: "practices.",
        fields: &[
            // The `files` and `plan` keys of the practice, as the pack writes them.
            req("practice", Ty::Obj),
            // The number of outcomes under `## Done when`.
            req("outcomes", Ty::Count),
            // The records file as an object, or its raw text when the case needs bytes that
            // JSON values cannot hold, such as a repeated key.
            opt("records", Ty::Obj),
            opt("text", Ty::Str),
            // The text of the practice's section in the spec, when the case compares it.
            opt("specSection", Ty::Str),
            // A spec whose planned file paths are checked against the records.
            opt("spec", Ty::Str),
            // The paths that the branch changes since the run base, without deleted paths, for
            // the practice's `plan.requireNew` entries.
            opt("changed", Ty::StrList),
            // The paths that the branch deletes since the run base.
            opt("deleted", Ty::StrList),
            // The `paths` globs of the pack's config entry, `**` when absent.
            opt("configPaths", Ty::StrList),
            req("expect", Ty::Obj),
        ],
        check: |v| {
            check_fields(
                &v["expect"],
                &[
                    // One text for each problem, in order. Each is part of the problem's message.
                    opt("problems", Ty::StrList),
                    // The rendering of the records.
                    opt("section", Ty::Str),
                ],
                "expect",
            )?;
            if v.get("records").is_some() == v.get("text").is_some() {
                return Err("give records or text, not both and not neither".into());
            }
            if v["expect"].get("problems").is_some() == v["expect"].get("section").is_some() {
                return Err("expect problems or section, not both and not neither".into());
            }
            Ok(())
        },
    },
    Spec {
        file: "planning/decision-links.jsonl",
        id_prefix: "decision-links.",
        fields: &[
            req("options", Ty::StrList),
            req("answer", Ty::Str),
            // The `Behavior choices` text when the answer is recorded.
            req("before", Ty::NonEmptyStr),
            // The text the planner leaves after the answer, or `null` for no edit.
            req("after", Ty::NonEmptyStrOrNull),
            req("link", Ty::Obj),
            req("expect", Ty::OneOf(&["accept", "refuse"])),
            opt("refusal", Ty::NonEmptyStr),
            opt(
                "outcome",
                Ty::OneOf(&["changed", "confirmed", "no-change", "unlinked"]),
            ),
            // For an `unlinked` outcome: the sections above the `---` line that changed since
            // the answer, which the approval request names.
            opt("changed", Ty::StrList),
            // The plan warnings for this answer and the spec.
            opt("warnings", Ty::StrList),
            // `first-done`: the baseline is saved only when it is missing, as for an agreed
            // decision that the planner wrote, and a `done` after the edit keeps it. Without
            // the field, the answer resets the baseline.
            opt("baselineAt", Ty::OneOf(&["first-done"])),
        ],
        check: |v| {
            check_fields(
                &v["link"],
                &[
                    req("specSection", Ty::NonEmptyStrOrNull),
                    opt("confirms", Ty::Bool),
                    opt("noChange", Ty::Bool),
                ],
                "link",
            )?;
            let accept = v["expect"] == "accept";
            if accept != v.get("outcome").is_some() || accept == v.get("refusal").is_some() {
                return Err(
                    "an accepted vector names its outcome; a refused one names its refusal".into(),
                );
            }
            Ok(())
        },
    },
    Spec {
        file: "planning/eval-stop-reply.jsonl",
        id_prefix: "eval-stop-reply.",
        fields: &[
            req("scenario", Ty::OneOf(&["error-stop", "policy-stop"])),
            req("expect", Ty::Obj),
        ],
        check: |v| {
            check_fields(
                &v["expect"],
                &[
                    req("ok", Ty::Bool),
                    opt("refusalCode", Ty::NonEmptyStr),
                    req("stoppedPolicy", Ty::OneOf(&["error", "stop"])),
                ],
                "expect",
            )?;
            let refuses = v["expect"]["ok"] == false;
            if refuses != v["expect"].get("refusalCode").is_some() {
                return Err("refusalCode is given exactly when ok is false".into());
            }
            if refuses != (v["expect"]["stoppedPolicy"] == "error") {
                return Err("only an error stop replies with a refusal".into());
            }
            Ok(())
        },
    },
    Spec {
        file: "planning/eval-handover-stop.jsonl",
        id_prefix: "eval-handover-stop.",
        fields: &[
            req(
                "scenario",
                Ty::OneOf(&["budget-exhausted", "stop-only", "invalid-answer"]),
            ),
            req("expect", Ty::Obj),
        ],
        check: |v| {
            check_fields(
                &v["expect"],
                &[
                    req("stoppedPolicy", Ty::OneOf(&["retry", "recommended"])),
                    req(
                        "reason",
                        Ty::OneOf(&[
                            "retry-budget-exhausted",
                            "stop-only-handover",
                            "no-valid-answer",
                        ]),
                    ),
                    req("interventions", Ty::Obj),
                ],
                "expect",
            )
        },
    },
    Spec {
        file: "planning/spec-readability.jsonl",
        id_prefix: "spec-readability.",
        fields: &[
            req("intent", Ty::Str),
            opt(
                "target",
                Ty::OneOf(&["Out of scope", "Behavior choices", "Done when"]),
            ),
            req("retroactive", Ty::Bool),
            opt("checks", Ty::Count),
            opt("message", Ty::Str),
            // The body of a `## Changed tests` section before `---`.
            opt("changedTests", Ty::Str),
            req(
                "expect",
                Ty::OneOf(&[
                    "accept",
                    "sentence",
                    "paragraph",
                    "item",
                    "sub-list",
                    "aim",
                    "list item",
                    "nested",
                    "count",
                ]),
            ),
        ],
        check: |_| Ok(()),
    },
    Spec {
        file: "planning/check-lines.jsonl",
        id_prefix: "check-lines.",
        fields: &[
            // The text under `### Checks` in a spec with two Done-when outcomes.
            req("checks", Ty::Str),
            // The text under `### Changes`. Without it, that part names no file.
            opt("changes", Ty::Str),
            // The `.gitignore` of the repository. Without it, git ignores no planned file.
            opt("ignore", Ty::Str),
            // A planned file that git tracks, so its ignore rule does not count.
            opt("tracked", Ty::NonEmptyStr),
            // The ticket's signal ids. Without it, the ticket names `behavior-change`.
            opt("signals", Ty::StrList),
            // The ticket's scope. Without it, the fixture's scope stays.
            opt("scope", Ty::StrList),
            req(
                "expect",
                Ty::OneOf(&[
                    "accept",
                    "missing",
                    "repeated",
                    "uncovered",
                    "ignored",
                    "evidence-only",
                    "file-only",
                    "evidence-path",
                ]),
            ),
            // The outcome that has no usable check line, or the check that repeats a command.
            opt("outcome", Ty::Count),
            // The file under `### Changes` that no check covers, or that git ignores, or the
            // evidence path that the plan names.
            opt("path", Ty::NonEmptyStr),
            // The inferred Check for each `### Changes` file without a check link: file path to
            // Check number, or `null` when no Check or more than one matches.
            opt("inferred", Ty::Obj),
            // The text under `### Test plan` in place of the fixture sentence.
            opt("testPlan", Ty::Str),
            // Why the line that starts like the missing outcome's check line is prose.
            opt(
                "near",
                Ty::OneOf(&[
                    "text-after-command",
                    "inner-backtick",
                    "no-backticks",
                    "no-record",
                    "evidence-form",
                    "no-practice",
                    "measure-form",
                    "lowercase",
                    "no-colon",
                    "other-marker",
                ]),
            ),
        ],
        check: |v| {
            let expect = v["expect"].as_str().unwrap_or_default();
            let outcome = v.get("outcome").and_then(Value::as_u64);
            let path = v.get("path").is_some();
            if v.get("near").is_some() && expect != "missing" {
                return Err("only a missing check names a near miss".into());
            }
            match (expect, outcome, path) {
                ("missing" | "repeated" | "file-only", Some(1 | 2), false)
                | ("uncovered" | "ignored" | "evidence-path", None, true)
                | ("accept" | "evidence-only", None, false) => Ok(()),
                _ => Err("a missing, repeated or file-only check names outcome 1 or 2; an uncovered, ignored or evidence file names its path; an acceptance or an evidence-only refusal names neither".into()),
            }
        },
    },
    Spec {
        file: "run-state/listeners.jsonl",
        id_prefix: "listeners.",
        fields: &[
            // The run's worktree.
            req("root", Ty::NonEmptyStr),
            // The process id of the calling adlc-next process.
            req("caller", Ty::Count),
            // The TCP listeners of the machine: `{port, pid, command, cwd}`.
            req("listeners", Ty::List),
            // The ports that the run end names, in order.
            req("expect", Ty::List),
        ],
        check: |v| {
            for listener in v["listeners"].as_array().into_iter().flatten() {
                check_fields(
                    listener,
                    &[
                        req("port", Ty::Count),
                        req("pid", Ty::Count),
                        req("command", Ty::NonEmptyStr),
                        req("cwd", Ty::NonEmptyStr),
                    ],
                    "listener",
                )?;
            }
            if v["expect"]
                .as_array()
                .into_iter()
                .flatten()
                .all(Value::is_u64)
            {
                Ok(())
            } else {
                Err("expect lists ports".into())
            }
        },
    },
    Spec {
        file: "run-state/decision-judge.jsonl",
        id_prefix: "decision-judge.",
        fields: &[
            // The question that the judge answers instead of the owner.
            req("question", Ty::OneOf(&["blocker", "long-chat"])),
            // The judge's reply text, word for word.
            req("reply", Ty::Str),
            req("expect", Ty::Obj),
        ],
        check: |v| {
            check_fields(
                &v["expect"],
                &[
                    // The verdict that ADLC reads, or `null` for no answer.
                    req("verdict", Ty::NonEmptyStrOrNull),
                    // Optional owner-message parts of a blocker verdict, cut to 200 chars.
                    opt("headline", Ty::NonEmptyStr),
                    opt("why", Ty::NonEmptyStr),
                    opt("tried", Ty::NonEmptyStr),
                ],
                "expect",
            )
        },
    },
    Spec {
        file: "run-state/blocker-report.jsonl",
        id_prefix: "blocker-report.",
        fields: &[
            // The blocker report that the agent sends in `reason` with `done`.
            req("reason", Ty::NonEmptyStr),
            // A done-when check that failed at the open step before the report.
            opt("failedCheck", Ty::Obj),
            req("expect", Ty::Obj),
        ],
        check: |v| {
            if !v["failedCheck"].is_null() {
                check_fields(
                    &v["failedCheck"],
                    &[
                        // The repository files, by path from the repository root, and their text.
                        req("files", Ty::Obj),
                        // The check command, run from the repository root.
                        req("command", Ty::NonEmptyStr),
                        // The output of the failed check.
                        req("output", Ty::NonEmptyStr),
                        // Whether the failure names the package that holds the program.
                        req("namesPackage", Ty::Bool),
                    ],
                    "failedCheck",
                )?;
            }
            check_fields(
                &v["expect"],
                &[
                    // Whether ADLC accepts the report and asks the owner.
                    req("accepted", Ty::Bool),
                    opt("messageIncludes", Ty::StrList),
                    opt("nextIncludes", Ty::StrList),
                ],
                "expect",
            )
        },
    },
    Spec {
        file: "run-state/handover-text.jsonl",
        id_prefix: "handover-text.",
        fields: &[
            // The open step.
            req("step", Ty::NonEmptyStr),
            // The refusal's trace cause, or `null` for a refusal with no known cause.
            req("cause", Ty::NonEmptyStrOrNull),
            // The refusal's message.
            req("message", Ty::NonEmptyStr),
            // The saved facts of the refusal, as in `state.json`.
            req("facts", Ty::Obj),
            // The time of the handover and its checkout, for a handover after spent reminders.
            opt("now", Ty::Count),
            opt("current", Ty::NonEmptyStr),
            // The refusal's next action, whose owner-safe part the details show as the fix.
            opt("next", Ty::NonEmptyStr),
            // The counted tries at the step, as in `state.json` `tried`, oldest first.
            opt("tried", Ty::List),
            req("expect", Ty::Obj),
        ],
        check: |v| {
            check_fields(
                &v["expect"],
                &[
                    // Whether the refusal opens the handover at once, with no try.
                    req("immediate", Ty::Bool),
                    opt("startsWith", Ty::NonEmptyStr),
                    opt("includes", Ty::StrList),
                    opt("order", Ty::StrList),
                    opt("excludes", Ty::StrList),
                    // The most lines of a text block in the question.
                    opt("maxBlockLines", Ty::Count),
                ],
                "expect",
            )
        },
    },
    Spec {
        file: "run-state/owner-note.jsonl",
        id_prefix: "owner-note.",
        fields: &[
            // ADLC's builder of the owner note.
            req("builder", Ty::NonEmptyStr),
            // The headline line of the note.
            req("headline", Ty::Str),
            // The lines below the headline.
            req("lines", Ty::StrList),
            // The zero-or-one action of the note.
            opt("action", Ty::Obj),
            // The details, which are folded below the chat part.
            opt("details", Ty::Str),
            req("expect", Ty::Obj),
        ],
        check: |v| {
            if let Some(action) = v.get("action").filter(|action| !action.is_null()) {
                check_fields(
                    action,
                    &[
                        req("kind", Ty::OneOf(&["reply", "command", "plain"])),
                        req("value", Ty::NonEmptyStr),
                        req("sentence", Ty::NonEmptyStr),
                    ],
                    "action",
                )?;
            }
            check_fields(
                &v["expect"],
                &[
                    // Whether the note fits the owner-note rules.
                    req("valid", Ty::Bool),
                    // The rule reasons that an invalid note must name.
                    opt("reasons", Ty::StrList),
                ],
                "expect",
            )
        },
    },
    Spec {
        file: "run-state/plan-route.jsonl",
        id_prefix: "plan-route.",
        fields: &[
            // `route` checks the route table; `bounds` checks the bounds function.
            req("kind", Ty::OneOf(&["route", "bounds"])),
            // The open needs of the round, as `test-first-changed:<path>`, `signal:<id>`,
            // `plan-edited` or `appendix-failed`; `route` only.
            opt("needs", Ty::StrList),
            // The picked items of the round; `route` only.
            opt("picked", Ty::List),
            // The picked item id that the builder's report names, or `null`.
            opt("reportItem", Ty::NonEmptyStrOrNull),
            // The judge's verdict, or `null` when no judge answered.
            opt("verdict", Ty::NonEmptyStrOrNull),
            // The round's spent automatic retry rounds and revisions.
            opt("retries", Ty::Count),
            opt("revisions", Ty::Count),
            // Whether the same `done` repeated on an unchanged checkout.
            opt("repeated", Ty::Bool),
            // The bounds inputs: the cause rounds, the run rounds, the limits, the cost limit
            // and the run's cost so far.
            opt("causeRounds", Ty::Count),
            opt("runRounds", Ty::Count),
            opt("limits", Ty::List),
            opt("maxCostUsd", Ty::Count),
            opt("cost", Ty::Obj),
            // The route and row that the decision returns; absent when no bound applies.
            opt("expect", Ty::Obj),
        ],
        check: |v| {
            if let Some(expect) = v.get("expect").filter(|expect| !expect.is_null()) {
                check_fields(
                    expect,
                    &[req("route", Ty::NonEmptyStr), req("row", Ty::NonEmptyStr)],
                    "expect",
                )?;
            }
            if v["kind"] == "route" && v.get("needs").is_none() {
                return Err("a route row needs needs".into());
            }
            Ok(())
        },
    },
    Spec {
        file: "run-state/stop-decision.jsonl",
        id_prefix: "stop-decision.",
        fields: &[
            // The kind of stop.
            req(
                "path",
                Ty::OneOf(&[
                    "report",
                    "unchanged-repeat",
                    "setup",
                    "time-limit",
                    "spent-reminders",
                ]),
            ),
            // What the owner is needed for, or `null` when the agent or ADLC can go on.
            // One of `owner-fix`, `setup`, `decision` and `blocker`.
            req("need", Ty::NonEmptyStrOrNull),
            // The rounds already given for the cause and in the run.
            req("causeRounds", Ty::Count),
            req("runRounds", Ty::Count),
            // `[perCause, perRun]` from the repository config. Absent: the defaults.
            opt("limits", Ty::List),
            req("expect", Ty::OneOf(&["round", "ask", "limit"])),
            // The config key of the reached limit.
            opt(
                "limit",
                Ty::OneOf(&["rounds.perCause", "rounds.perRun", "rounds.maxCostUsd"]),
            ),
            // `rounds.maxCostUsd` from the repository config, in whole US dollars.
            opt("maxCostUsd", Ty::Count),
            // The run's cost so far: `{value, complete}`. Absent: no cost record.
            opt("cost", Ty::Obj),
            // Whether the end message says that ADLC did not check the dollar limit.
            opt("costUnchecked", Ty::Bool),
            // Whether the stop is on the feedback round plan-route path, where a limit asks
            // the owner instead of ending the run.
            opt("planNeed", Ty::Bool),
        ],
        check: |_| Ok(()),
    },
    Spec {
        file: "run-state/post-plan-owner-waits.jsonl",
        id_prefix: "post-plan-owner-waits.",
        fields: &[
            // `question` checks one question id; `state` checks one saved run state.
            req("kind", Ty::OneOf(&["question", "state"])),
            // `question` only: the list entry that the sample matches. Only allowed rows have
            // one, and together they name every entry of the list.
            opt("pattern", Ty::NonEmptyStr),
            // `question` only: the question id.
            opt("sample", Ty::Str),
            // The refusal cause of a handover question, for the check-cause rows.
            opt("cause", Ty::NonEmptyStr),
            // The test.onFailure setting: `flag` (default) or `ask`.
            opt("setting", Ty::OneOf(&["flag", "ask"])),
            // The run's step list.
            req("steps", Ty::StrList),
            // The open step's index. A `question` row without it is at a step after planning
            // that the row does not name.
            opt("open", Ty::Count),
            // `state` only: the run status, the wait state and the ids of the open questions.
            opt("status", Ty::OneOf(&["open", "finished", "stopped"])),
            opt(
                "waitingFor",
                Ty::OneOf(&["agent", "owner", "ci", "engineer"]),
            ),
            opt("questions", Ty::StrList),
            req("expect", Ty::Obj),
        ],
        check: |v| {
            let question = v["kind"] == "question";
            for (field, wanted) in [
                ("sample", question),
                ("status", !question),
                ("waitingFor", !question),
                ("questions", !question),
            ] {
                if v.get(field).is_some() != wanted {
                    return Err(format!("{field} does not fit kind {}", v["kind"]));
                }
            }
            if !question && v.get("open").is_none() {
                return Err("a state row needs open".into());
            }
            if v.get("pattern").is_some() && !(question && v["expect"]["allowed"] == true) {
                return Err("pattern is only for an allowed question".into());
            }
            check_fields(&v["expect"], &[req("allowed", Ty::Bool)], "expect")
        },
    },
    Spec {
        file: "run-state/confirmations.jsonl",
        id_prefix: "confirmations.",
        fields: &[
            req(
                "scenario",
                Ty::OneOf(&[
                    "next-step",
                    "done-marked",
                    "start-run",
                    "short-prompt",
                    "lead-stop",
                    "stale-stop",
                    "child-stop",
                ]),
            ),
            opt("capabilities", Ty::Obj),
            opt("holder", Ty::OneOf(&["main", "subagent"])),
            opt(
                "run",
                Ty::OneOf(&[
                    "session-id",
                    "missing",
                    "none",
                    "existing",
                    "existing-other-branch",
                    "existing-refusal",
                ]),
            ),
            opt(
                "kind",
                Ty::OneOf(&[
                    "stop",
                    "resume-run",
                    "resume",
                    "setting",
                    "archive",
                    "remote-run-stop",
                    "remote-run-retry",
                    "remote-run-answer",
                    "leader-answers",
                    "remove-stopped-run",
                ]),
            ),
            opt("route", Ty::OneOf(&["nested", "direct"])),
            opt(
                "childState",
                Ty::OneOf(&["active-turns", "finished", "stopped"]),
            ),
            req("expect", Ty::Obj),
        ],
        check: |v| {
            let expect = &v["expect"];
            match v["scenario"].as_str().unwrap_or_default() {
                "next-step" => {
                    if v.get("capabilities").is_none() {
                        return Err("next-step needs capabilities".into());
                    }
                    check_fields(expect, &[req("nextStep", Ty::NonEmptyStr)], "expect")
                }
                "done-marked" => {
                    if v.get("holder").is_none() || v.get("capabilities").is_none() {
                        return Err("done-marked needs holder and capabilities".into());
                    }
                    check_fields(
                        expect,
                        &[
                            req("code", Ty::NonEmptyStr),
                            req("nextIncludes", Ty::StrList),
                            req("nextExcludes", Ty::StrList),
                        ],
                        "expect",
                    )
                }
                "start-run" => {
                    if v.get("run").is_none() {
                        return Err("start-run needs run".into());
                    }
                    check_fields(
                        expect,
                        &[req("code", Ty::NonEmptyStr), req("stopRoute", Ty::Bool)],
                        "expect",
                    )
                }
                "short-prompt" => {
                    if v.get("kind").is_none() {
                        return Err("short-prompt needs kind".into());
                    }
                    check_fields(
                        expect,
                        &[
                            req("maxLines", Ty::Count),
                            req("forbidPath", Ty::Bool),
                            req("forbidRunId", Ty::Bool),
                            req("forbidStep", Ty::Bool),
                            req("forbidEscapedNewline", Ty::Bool),
                            req("forbidMarkdown", Ty::Bool),
                        ],
                        "expect",
                    )
                }
                "lead-stop" => {
                    if v.get("route").is_none() || v.get("childState").is_none() {
                        return Err("lead-stop needs route and childState".into());
                    }
                    check_fields(
                        expect,
                        &[
                            req("ok", Ty::Bool),
                            opt("status", Ty::NonEmptyStr),
                            opt("code", Ty::NonEmptyStr),
                        ],
                        "expect",
                    )
                }
                "stale-stop" => {
                    if v.get("route").is_none() {
                        return Err("stale-stop needs route".into());
                    }
                    check_fields(
                        expect,
                        &[
                            req("code", Ty::NonEmptyStr),
                            req("textIncludes", Ty::StrList),
                            req("textExcludes", Ty::StrList),
                        ],
                        "expect",
                    )
                }
                "child-stop" => check_fields(
                    expect,
                    &[
                        req("turns", Ty::Count),
                        req("pendingFiles", Ty::Count),
                        req("sameAsk", Ty::Bool),
                    ],
                    "expect",
                ),
                other => Err(format!("unknown confirmations scenario: {other}")),
            }
        },
    },
    Spec {
        file: "run-state/spend-line.jsonl",
        id_prefix: "spend-line.",
        fields: &[
            // The role that answers: `premortem` is a judgment check that a harness subagent
            // answers, `judge` is a provider call that is not a check.
            req("role", Ty::OneOf(&["judge", "premortem"])),
            // The model's answer.
            req("answer", Ty::Obj),
            req("expect", Ty::Obj),
        ],
        check: |v| {
            check_fields(
                &v["expect"],
                &[
                    // Every key of the spend line, in any order. Empty when the answer writes no
                    // line, such as an unusable harness answer.
                    req("keys", Ty::StrList),
                    // The line's `model`, such as `harness` for a harness answer.
                    opt("model", Ty::NonEmptyStr),
                    opt("check", Ty::NonEmptyStr),
                    // A count, or null for an unusable answer.
                    opt("items", Ty::CountOrNull),
                ],
                "expect",
            )
        },
    },
    Spec {
        file: "run-state/approval-record.jsonl",
        id_prefix: "approval-record.",
        fields: &[
            // The approval's source, as ADLC passes it.
            req("source", Ty::NonEmptyStr),
            // `not-verified`: ADLC could not check relayed words against the owner's
            // own messages.
            opt("ownerCheck", Ty::OneOf(&["not-verified"])),
            // `record`: `current-approval.json` without its `id`. `unknown`: not a source.
            req("expect", Ty::Obj),
        ],
        check: |v| {
            let expect = &v["expect"];
            check_fields(
                expect,
                &[opt("record", Ty::Obj), opt("unknown", Ty::Bool)],
                "expect",
            )?;
            match (expect.get("record"), expect.get("unknown")) {
                (Some(record), None) => check_fields(
                    record,
                    &[
                        req("schema", Ty::OneOf(&["adlc.approval-current/1"])),
                        req("status", Ty::OneOf(&["approved"])),
                        req("source", Ty::NonEmptyStr),
                        req("told", Ty::Bool),
                        opt("ownerCheck", Ty::OneOf(&["not-verified"])),
                    ],
                    "expect.record",
                ),
                (None, Some(Value::Bool(true))) => Ok(()),
                _ => Err("expect has either a record or unknown: true".into()),
            }
        },
    },
    Spec {
        file: "run-state/run-stats.jsonl",
        id_prefix: "run-stats.",
        fields: &[
            // The run's `log.jsonl`, one object for each line.
            req("log", Ty::List),
            // `usage` reports, in order. A dispatch may give `brief` as text instead of
            // `briefSha256`: the test then sets the digest of that text.
            opt("usage", Ty::List),
            // The lines of the run's `spend.jsonl`, one object for each line.
            opt("spend", Ty::List),
            // The lines of the run's `host.jsonl`, one object for each line. Without it, the
            // run has no such file, as an older run.
            opt("host", Ty::List),
            // The lines of the run's `mutation/telemetry.jsonl`, one object for each line.
            opt("telemetry", Ty::List),
            // The time of the finish, in Unix milliseconds. An open step runs to it.
            req("now", Ty::Count),
            // The `retroactive` of run state, for a retroactive run.
            opt("retroactive", Ty::Obj),
            // The saved review states, by step id: `review` or `second-opinion`.
            opt("reviewStates", Ty::Obj),
            // The per-file base-proof evidence saved as `base-proof.json`, when the run has one.
            opt("baseProof", Ty::Obj),
            // The `stats` section that the run record holds from an earlier finish. With it,
            // the case checks a later finish: only `feedbackRounds` follows the log.
            opt("record", Ty::Obj),
            // The adlc-next build that takes the section, as run state's `writer` names it. With
            // it, the section has `adlcBuilds`.
            opt("core", Ty::Obj),
            // The `stats` section, or `{}` when the log holds no step of P1 to P5.
            req("expect", Ty::Obj),
        ],
        check: |v| {
            for field in ["log", "usage", "spend", "host", "telemetry"] {
                if !v[field]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .all(Value::is_object)
                {
                    return Err(format!("each entry of `{field}` is an object"));
                }
            }
            Ok(())
        },
    },
    Spec {
        file: "run-state/run-stats-block.jsonl",
        id_prefix: "run-stats-block.",
        fields: &[
            // A `stats` section, as the record holds it.
            req("stats", Ty::Obj),
            // The folded block for the description, or the empty text when the section has no step.
            req("expect", Ty::Str),
            // The Review section, when the case checks it apart from the run time block.
            opt("review", Ty::Str),
        ],
        check: |_| Ok(()),
    },
    Spec {
        file: "run-state/evidence-table.jsonl",
        id_prefix: "evidence-table.",
        fields: &[
            // The text of a synthetic `spec.md`.
            req("spec", Ty::Str),
            // The chain's statements in order, each `[step, result]`.
            req("steps", Ty::List),
            // `premortem.json` and `premortem-cover.json` of the run folder, when present.
            opt("premortem", Ty::Obj),
            opt("cover", Ty::Obj),
            // `done-when-base.json` of the run folder, when present.
            opt("base", Ty::Obj),
            // `rows`: each `[number, backedBy, record]`; optional `promises`: the promise of each row.
            req("expect", Ty::Obj),
        ],
        check: |v| {
            for step in v["steps"].as_array().into_iter().flatten() {
                if !step
                    .as_array()
                    .is_some_and(|pair| pair.len() == 2 && pair.iter().all(Value::is_string))
                {
                    return Err("each steps entry is [step, result]".into());
                }
            }
            if let Some(base) = v.get("base") {
                check_fields(
                    base,
                    &[
                        req("schema", Ty::NonEmptyStr),
                        opt("base", Ty::Str),
                        req("checks", Ty::List),
                    ],
                    "base",
                )?;
                for entry in base["checks"].as_array().into_iter().flatten() {
                    check_fields(
                        entry,
                        &[
                            req("check", Ty::Count),
                            req("command", Ty::NonEmptyStr),
                            req(
                                "kind",
                                Ty::OneOf(&["passes-ran", "passes-vacuous", "fails", "no-verdict"]),
                            ),
                        ],
                        "base.check",
                    )?;
                }
            }
            check_fields(
                &v["expect"],
                &[
                    req("rows", Ty::List),
                    // The promise of each row, in order, where the vector pins them.
                    opt("promises", Ty::StrList),
                ],
                "expect",
            )?;
            const BACKED_BY: [&str; 5] = ["Check", "Test", "Assumed", "Not checked", ""];
            for row in v["expect"]["rows"].as_array().into_iter().flatten() {
                let ok = row.as_array().is_some_and(|row| {
                    row.len() == 3
                        && row.iter().all(Value::is_string)
                        && BACKED_BY.contains(&row[1].as_str().unwrap_or("?"))
                });
                if !ok {
                    return Err(format!(
                        "each expect.rows entry is [number, backedBy, record], with backedBy one of {BACKED_BY:?}"
                    ));
                }
            }
            Ok(())
        },
    },
    Spec {
        file: "run-state/test-proof.jsonl",
        id_prefix: "test-proof.",
        fields: &[
            // The text of a synthetic `spec.md`.
            req("spec", Ty::Str),
            // The `base-proof` evidence, without a field when the run has no statement.
            opt("baseProof", Ty::Obj),
            // The `baseTests` stats of the run record, when the run has them.
            opt("baseTests", Ty::Obj),
            // The run's `log.jsonl`, one object for each line.
            opt("log", Ty::List),
            // The tests reviewer result, with its `preservedBehaviours` and `testWeakened`.
            opt("review", Ty::Obj),
            // The published run report URL, when the run has a report.
            opt("reportUrl", Ty::NonEmptyStr),
            // The counts line, rows, preserved facts, footer line and footer fallback.
            req("expect", Ty::Obj),
        ],
        check: |v| {
            if !v["log"]
                .as_array()
                .into_iter()
                .flatten()
                .all(Value::is_object)
            {
                return Err("each entry of `log` is an object".into());
            }
            let expect = &v["expect"];
            check_fields(
                expect,
                &[
                    req("section", Ty::Bool),
                    req("counts", Ty::NonEmptyStrOrNull),
                    req("rows", Ty::List),
                    opt("preserved", Ty::Obj),
                    req("footer", Ty::NonEmptyStrOrNull),
                    req("fallback", Ty::NonEmptyStrOrNull),
                ],
                "expect",
            )?;
            for row in expect["rows"].as_array().into_iter().flatten() {
                check_fields(
                    row,
                    &[
                        req("path", Ty::NonEmptyStr),
                        req("base", Ty::OneOf(&["passes", "fails", "unknown"])),
                        req("runB", Ty::NonEmptyStrOrNull),
                        req("doneWhen", Ty::List),
                        req("note", Ty::Str),
                    ],
                    "expect.rows[]",
                )?;
                if row["doneWhen"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .any(|number| number.as_u64().is_none_or(|number| number == 0))
                {
                    return Err("each doneWhen entry is a 1-based line number".into());
                }
            }
            if let Some(preserved) = expect.get("preserved") {
                check_fields(
                    preserved,
                    &[
                        req("route", Ty::NonEmptyStr),
                        req("kept", Ty::StrList),
                        req("review", Ty::NonEmptyStr),
                    ],
                    "expect.preserved",
                )?;
            }
            Ok(())
        },
    },
    Spec {
        file: "run-state/status-cost.jsonl",
        id_prefix: "status-cost.",
        fields: &[
            // The run's `log.jsonl`, one object for each line. The run is open.
            req("log", Ty::List),
            // `usage` reports, in order, as in `run-stats.jsonl`.
            opt("usage", Ty::List),
            // The lines of the run's `spend.jsonl`, one object for each line.
            opt("spend", Ty::List),
            // The time of the `status` call, in Unix milliseconds.
            req("now", Ty::Count),
            // `costUsd` and `costText` of the `usage` that `status` gives.
            req("expect", Ty::Obj),
        ],
        check: |v| {
            for field in ["log", "usage", "spend"] {
                if !v[field]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .all(Value::is_object)
                {
                    return Err(format!("each entry of `{field}` is an object"));
                }
            }
            Ok(())
        },
    },
    Spec {
        file: "run-state/record-totals.jsonl",
        id_prefix: "record-totals.",
        fields: &[
            // The `stats` sections of the runs, as the records hold them.
            req("stats", Ty::List),
            // The `totals` of the `stats --records` reply.
            req("expect", Ty::Obj),
            // The lines of the totals in the text form.
            req("text", Ty::Str),
        ],
        check: |_| Ok(()),
    },
    Spec {
        file: "run-state/stats.jsonl",
        id_prefix: "stats.",
        fields: &[
            // The spend files of the runs, in order: each is a list of lines, as text.
            req("runs", Ty::List),
            // The cover record of each run, in order: its covered items, or null when the run
            // has items without a valid record. Without it, each run has no item.
            opt("covers", Ty::List),
            // The `log.jsonl` of each run with a log: each is a list of lines, as text.
            opt("logs", Ty::List),
            // The `mutation/telemetry.jsonl` of each run with telemetry: each is a list of
            // lines, as text.
            opt("telemetry", Ty::List),
            // The newest committed run record of each run, as JSON objects, for
            // `stats --records`.
            opt("records", Ty::List),
            // `rows` for a tally, or `bad` for a refusal. With `rows`, `steps` and `runTime`
            // for the logs.
            req("expect", Ty::Obj),
        ],
        check: |v| {
            for run in v["runs"].as_array().into_iter().flatten() {
                let lines = run.as_array().ok_or("each run is a list of lines")?;
                if !lines.iter().all(Value::is_string) {
                    return Err("each spend line is a string".into());
                }
            }
            for log in v["logs"].as_array().into_iter().flatten() {
                let lines = log.as_array().ok_or("each log is a list of lines")?;
                if !lines.iter().all(Value::is_string) {
                    return Err("each log line is a string".into());
                }
            }
            for telemetry in v["telemetry"].as_array().into_iter().flatten() {
                let lines = telemetry
                    .as_array()
                    .ok_or("each telemetry run is a list of lines")?;
                if !lines.iter().all(Value::is_string) {
                    return Err("each telemetry line is a string".into());
                }
            }
            if v["expect"].get("steps").is_some() != v["expect"].get("runTime").is_some() {
                return Err("expect holds steps and runTime, or neither".into());
            }
            if v["expect"].get("steps").is_some() && v.get("logs").is_none() {
                return Err("expect.steps needs logs".into());
            }
            if v["records"]
                .as_array()
                .is_some_and(|records| !records.iter().all(Value::is_object))
            {
                return Err("each record is an object".into());
            }
            for (key, source) in [("reviewRaises", "logs"), ("recordReviewRaises", "records")] {
                let Some(raises) = v["expect"].get(key) else {
                    continue;
                };
                if v.get(source).is_none() {
                    return Err(format!("expect.{key} needs {source}"));
                }
                check_fields(
                    raises,
                    &[
                        // Light runs with a review-level line, and those that review raised.
                        req("lightRuns", Ty::Count),
                        req("raised", Ty::Count),
                        // `tighter`, `looser` or null.
                        req("proposal", Ty::NonEmptyStrOrNull),
                    ],
                    &format!("expect.{key}"),
                )?;
                if !matches!(
                    raises["proposal"].as_str(),
                    None | Some("tighter" | "looser")
                ) {
                    return Err(format!("expect.{key}.proposal is tighter, looser or null"));
                }
            }
            if let Some(levels) = v["expect"].get("recordLevels") {
                if v.get("records").is_none() {
                    return Err("expect.recordLevels needs records".into());
                }
                check_fields(
                    levels,
                    &[
                        req("runs", Ty::Count),
                        req("final", Ty::Obj),
                        req("raises", Ty::List),
                        req("lightMisses", Ty::Obj),
                    ],
                    "expect.recordLevels",
                )?;
                for level in ["quick", "light", "full", "deep"] {
                    if levels["final"].get(level).and_then(Value::as_u64).is_none() {
                        return Err(format!("expect.recordLevels.final.{level} must be a count"));
                    }
                }
                for raise in levels["raises"].as_array().into_iter().flatten() {
                    check_fields(
                        raise,
                        &[
                            req("from", Ty::NonEmptyStr),
                            req("to", Ty::NonEmptyStr),
                            req("changes", Ty::Count),
                            req("runs", Ty::Count),
                            opt("cause", Ty::NonEmptyStr),
                            opt("causeChanges", Ty::Count),
                        ],
                        "expect.recordLevels.raises[]",
                    )?;
                }
                check_fields(
                    &levels["lightMisses"],
                    &[
                        req("lightStarts", Ty::Count),
                        req("lines", Ty::Count),
                        req("modules", Ty::Count),
                        req("both", Ty::Count),
                    ],
                    "expect.recordLevels.lightMisses",
                )?;
            }
            for step in v["expect"]["steps"].as_array().into_iter().flatten() {
                check_fields(
                    step,
                    &[
                        // One row per step id, in the order of the built-in step table.
                        req("step", Ty::NonEmptyStr),
                        req("runs", Ty::Count),
                        req("visits", Ty::Count),
                        // Over the runs with a known wall time, or null without one.
                        req("wallP50Ms", Ty::CountOrNull),
                        req("wallP90Ms", Ty::CountOrNull),
                        // Runs of the step with an open visit or an anchor without `ts`.
                        req("wallUnknown", Ty::Count),
                        req("adlcMs", Ty::Count),
                        req("adlcComplete", Ty::Bool),
                        req("buildMs", Ty::Count),
                        req("testMs", Ty::Count),
                        req("refused", Ty::Count),
                        // Each cause and its count.
                        req("causes", Ty::Obj),
                        // Refusals whose line names no cause.
                        req("causesUnknown", Ty::Count),
                    ],
                    "expect.steps[]",
                )?;
                if !step["causes"]
                    .as_object()
                    .is_some_and(|causes| causes.values().all(Value::is_u64))
                {
                    return Err("expect.steps[].causes maps each cause to a count".into());
                }
            }
            if let Some(run_time) = v["expect"].get("runTime") {
                check_fields(
                    run_time,
                    &[
                        // Runs with a log, and those that finished.
                        req("runs", Ty::Count),
                        req("finished", Ty::Count),
                        // Runs that a `stop` stopped, and runs neither finished nor stopped.
                        req("stopped", Ty::Count),
                        req("open", Ty::Count),
                        // Over the finished runs with a known time, or null without one.
                        req("p50Ms", Ty::CountOrNull),
                        req("p90Ms", Ty::CountOrNull),
                        // Finished runs without a known time.
                        req("unknown", Ty::Count),
                        // Core time of the `start` lines that opened a first step.
                        req("startAdlcMs", Ty::Count),
                        req("startAdlcComplete", Ty::Bool),
                    ],
                    "expect.runTime",
                )?;
            }
            if let Some(covers) = v.get("covers") {
                let covers = covers.as_array().ok_or("covers is a list")?;
                if covers.len() != v["runs"].as_array().map_or(0, Vec::len) {
                    return Err("covers has one entry for each run".into());
                }
                if !covers.iter().all(|c| c.is_null() || c.is_u64()) {
                    return Err("each cover is a count or null".into());
                }
            }
            if let Some(classic) = v["expect"].get("classicPath") {
                if v.get("telemetry").is_none() && classic["mutants"].as_u64() != Some(0) {
                    return Err("expect.classicPath needs telemetry".into());
                }
                check_fields(
                    classic,
                    &[
                        req("mutants", Ty::Count),
                        req("classic", Ty::Count),
                        req("reasons", Ty::Obj),
                    ],
                    "expect.classicPath",
                )?;
                if !classic["reasons"]
                    .as_object()
                    .is_some_and(|reasons| reasons.values().all(Value::is_u64))
                {
                    return Err("expect.classicPath.reasons maps each reason to a count".into());
                }
            }
            if let Some(repeats) = v["expect"].get("repeats") {
                if v.get("logs").is_none() {
                    return Err("expect.repeats needs logs".into());
                }
                for repeat in repeats.as_array().into_iter().flatten() {
                    check_fields(
                        repeat,
                        &[
                            req("run", Ty::NonEmptyStr),
                            req("kind", Ty::OneOf(&["static", "check", "syntax", "test"])),
                            req("key", Ty::NonEmptyStr),
                            req("tree", Ty::NonEmptyStr),
                            req("count", Ty::Count),
                            req("steps", Ty::StrList),
                        ],
                        "expect.repeats[]",
                    )?;
                }
            }
            check_fields(
                &v["expect"],
                &[
                    // One row per check id, sorted by id.
                    opt("rows", Ty::List),
                    // The run, from 1, and its line, from 1, that refuses.
                    opt("bad", Ty::Obj),
                    opt("steps", Ty::List),
                    opt("runTime", Ty::Obj),
                    // Commands that ran more than once on the same tree in one run.
                    opt("repeats", Ty::List),
                    // How often review raised a light run, from the logs.
                    opt("reviewRaises", Ty::Obj),
                    // The classic-path counts from the telemetry files.
                    opt("classicPath", Ty::Obj),
                    // The same count from the records.
                    opt("recordReviewRaises", Ty::Obj),
                    // The level shares, raises and light misses from the records.
                    opt("recordLevels", Ty::Obj),
                    // The text form of `recordLevels`.
                    opt("recordLevelsText", Ty::Str),
                ],
                "expect",
            )?;
            match (v["expect"].get("rows"), v["expect"].get("bad")) {
                (Some(rows), None) => {
                    for row in rows.as_array().into_iter().flatten() {
                        // A cost is a number, which no field type holds: check it apart.
                        let mut rest = row.clone();
                        let cost = rest.as_object_mut().and_then(|o| o.remove("costUsd"));
                        if !cost.and_then(|n| n.as_f64()).is_some_and(|n| n >= 0.0) {
                            return Err(
                                "expect.rows[].costUsd must be a number, zero or more".into()
                            );
                        }
                        check_fields(
                            &rest,
                            &[
                                req("check", Ty::NonEmptyStr),
                                req("runs", Ty::Count),
                                req("calls", Ty::Count),
                                req("costComplete", Ty::Bool),
                                req("items", Ty::Count),
                                req("unusable", Ty::Count),
                                // The covered items, or null for no count.
                                opt("actedOn", Ty::CountOrNull),
                                // Runs with items and no valid cover record.
                                opt("unrecorded", Ty::Count),
                            ],
                            "expect.rows[]",
                        )?;
                    }
                    Ok(())
                }
                (None, Some(bad)) => check_fields(
                    bad,
                    &[req("run", Ty::Count), req("line", Ty::Count)],
                    "expect.bad",
                ),
                _ => Err("expect holds rows or bad, not both".into()),
            }
        },
    },
    Spec {
        file: "run-state/spec-examples.jsonl",
        id_prefix: "spec-examples.",
        fields: &[
            // A premortem answer in shadow mode.
            req("answer", Ty::Obj),
            // `examples`: the accepted count, or null without the field, with `undecided`; or
            // `error: true` for unusable examples.
            req("expect", Ty::Obj),
        ],
        check: |v| {
            check_fields(
                &v["expect"],
                &[
                    opt("examples", Ty::CountOrNull),
                    opt("undecided", Ty::Count),
                    opt("error", Ty::Bool),
                ],
                "expect",
            )?;
            let expect = &v["expect"];
            let error = expect["error"] == true;
            if error == expect.get("examples").is_some() {
                return Err("expect holds examples or error: true".into());
            }
            if expect["examples"].is_u64() != expect.get("undecided").is_some() {
                return Err("expect.undecided comes with a count of examples".into());
            }
            Ok(())
        },
    },
    Spec {
        file: "run-state/premortem-cover.jsonl",
        id_prefix: "premortem-cover.",
        fields: &[
            // The number of accepted premortem items.
            req("items", Ty::Count),
            // The builder's cover record.
            req("record", Ty::Obj),
            // `covered` for a valid record, or `error` for a refusal.
            req("expect", Ty::Obj),
        ],
        check: |v| {
            check_fields(
                &v["expect"],
                &[
                    // The covered items, which stats counts as acted on.
                    opt("covered", Ty::Count),
                    // A part of the reason that the record is not valid.
                    opt("error", Ty::NonEmptyStr),
                ],
                "expect",
            )?;
            match (v["expect"].get("covered"), v["expect"].get("error")) {
                (Some(_), None) | (None, Some(_)) => Ok(()),
                _ => Err("expect holds covered or error, not both".into()),
            }
        },
    },
    Spec {
        file: "run-state/run-record.jsonl",
        id_prefix: "run-record.",
        fields: &[
            // Planner questions by id, as run state keeps them.
            opt("planningQuestions", Ty::Obj),
            // First asked times by question id, in Unix milliseconds.
            opt("asked", Ty::Obj),
            // The answers in run state, in order.
            req("answers", Ty::List),
            // The refused typed replies in run state, in order.
            opt("refusedReplies", Ty::List),
            // The run state's `stopped` record. With it the run is stopped.
            opt("stopped", Ty::Obj),
            // When the run stopped, in Unix milliseconds. Older stopped runs have none.
            opt("stoppedAt", Ty::Count),
            // The open step when the run stopped. Older stopped runs have none.
            opt("stoppedStep", Ty::NonEmptyStr),
            // The run state's moves onto a newer base, in order (§7.2, "Move a run onto a newer base").
            opt("rebases", Ty::List),
            // The owner's resumptions of the stopped run, in order (§7.1, "Resume a stopped run").
            opt("resumes", Ty::List),
            // The run state's `runRecord`: the record that ADLC last wrote.
            opt("runRecord", Ty::Obj),
            // The review findings that the run does not fix, as run state keeps them for the record.
            opt("followUps", Ty::List),
            // Related-test checks keyed by step position in run state.
            opt("relatedTests", Ty::Obj),
            // Related-test checks in record order.
            opt("expectRelatedTests", Ty::List),
            // Flaky passes and failures that fail the same way on the run base, keyed by step
            // position in run state (§7.2, "Tests outside the change").
            opt("flakyTests", Ty::Obj),
            opt("unrelatedTests", Ty::Obj),
            // The record's `flakyTests` and `unrelatedTests` lists, in position order.
            opt("expectFlakyTests", Ty::List),
            opt("expectUnrelatedTests", Ty::List),
            // The repaired head failures of a retroactive run, as run state keeps them for
            // the record's `headFailures` (contract §6, "`base-proof`: a red head").
            opt("headFailures", Ty::List),
            opt("expectHeadFailures", Ty::List),
            // The best-effort plan warnings, as run state keeps them for the record's
            // `planWarnings` (contract §7.2, "The run record").
            opt("planWarnings", Ty::StrList),
            // The run's `stats` section, as run state keeps it for the record. The record holds
            // it as it is, and the vector's `sha256` pins the bytes with it.
            opt("stats", Ty::Obj),
            // The level of a light run after its review checks, as run state keeps it for the
            // record's `reviewLevel` (§7.2, "Review level in the record").
            opt("reviewLevel", Ty::Obj),
            // The level that `start` chose, each change and the final facts, as run state keeps
            // them for the record's `level` (§7.2, "Level in the record").
            opt("level", Ty::Obj),
            // The run files that a finish folded, by file name, as run state keeps them for the
            // record (§7.2, "Folded run files"). The record holds them as `runFiles`.
            opt("runFiles", Ty::Obj),
            // The record's `decisions` list.
            req("expect", Ty::List),
            // The record's `followUps` list. Absent when the record has no `followUps` key.
            opt("expectFollowUps", Ty::List),
            // The `sha256:` digest of the record's exact bytes, as `runRecord` keeps it.
            opt("sha256", Ty::NonEmptyStr),
            // The tip of the run branch when the run stops.
            opt("branchTip", Ty::NonEmptyStr),
            // The commits that the run's `certificate` and `minimal` statements name.
            opt("certifiedCommits", Ty::StrList),
            // Whether a stop may commit the record on the run branch. Needs the two fields above.
            opt("stopCommits", Ty::Bool),
            // The step of a passing `done` (§7.2, "Rules for `done`: planning steps").
            opt("doneStep", Ty::NonEmptyStr),
            // Whether that `done` commits the changes in the run folder as plan files. Needs
            // `doneStep`.
            opt("commitsPlanFilesAtDone", Ty::Bool),
        ],
        check: |v| {
            if v.get("doneStep").is_some() != v.get("commitsPlanFilesAtDone").is_some() {
                return Err("`doneStep` and `commitsPlanFilesAtDone` come together.".into());
            }
            let stop_fields = ["branchTip", "certifiedCommits", "stopCommits"]
                .iter()
                .filter(|field| v.get(**field).is_some())
                .count();
            if stop_fields != 0 && stop_fields != 3 {
                return Err(
                    "`branchTip`, `certifiedCommits` and `stopCommits` come together.".into(),
                );
            }
            if let Some(level) = v.get("level") {
                check_fields(
                    level,
                    &[
                        req("start", Ty::NonEmptyStr),
                        req("final", Ty::NonEmptyStr),
                        opt("changes", Ty::List),
                        opt("diff", Ty::Obj),
                        opt("gates", Ty::Obj),
                    ],
                    "level",
                )?;
                for change in level["changes"].as_array().into_iter().flatten() {
                    check_fields(
                        change,
                        &[
                            req("from", Ty::NonEmptyStr),
                            req("to", Ty::NonEmptyStr),
                            req("at", Ty::NonEmptyStr),
                            req("origin", Ty::NonEmptyStr),
                            opt("signal", Ty::NonEmptyStr),
                            opt("tag", Ty::NonEmptyStr),
                            opt("lines", Ty::Count),
                            opt("files", Ty::Count),
                            opt("modules", Ty::Count),
                            opt("lightLines", Ty::Count),
                        ],
                        "level.changes[]",
                    )?;
                }
                if let Some(diff) = level.get("diff") {
                    check_fields(
                        diff,
                        &[
                            req("lines", Ty::Count),
                            req("files", Ty::Count),
                            opt("modules", Ty::Count),
                            req("lightLines", Ty::Count),
                        ],
                        "level.diff",
                    )?;
                }
                if let Some(gates) = level.get("gates") {
                    check_fields(
                        gates,
                        &[req("person", Ty::Count), req("policy", Ty::Count)],
                        "level.gates",
                    )?;
                }
            }
            if let Some(written) = v.get("runRecord") {
                check_fields(
                    written,
                    &[
                        req("commit", Ty::NonEmptyStr),
                        req("sha256", Ty::NonEmptyStr),
                    ],
                    "runRecord",
                )?;
            }
            for digest in [v.get("sha256"), v.get("runRecord").map(|w| &w["sha256"])]
                .into_iter()
                .flatten()
            {
                let hex = digest.as_str().and_then(|d| d.strip_prefix("sha256:"));
                if !hex.is_some_and(|hex| {
                    hex.len() == 64
                        && hex
                            .bytes()
                            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
                }) {
                    return Err("A record digest is `sha256:` and 64 lowercase hex digits.".into());
                }
            }
            if v.get("stopped").is_none()
                && (v.get("stoppedAt").is_some() || v.get("stoppedStep").is_some())
            {
                return Err("stoppedAt and stoppedStep need stopped.".into());
            }
            if let Some(stopped) = v.get("stopped") {
                // The question is a string, or null for a stop that answers no question.
                let mut stopped = stopped.clone();
                if stopped.get("question").is_some_and(Value::is_null) {
                    stopped.as_object_mut().unwrap().remove("question");
                }
                check_fields(
                    &stopped,
                    &[
                        req("by", Ty::OneOf(&["owner", "eval", "policy", "core"])),
                        opt("moment", Ty::NonEmptyStr),
                        opt("policy", Ty::NonEmptyStr),
                        opt("question", Ty::NonEmptyStr),
                        opt("gates", Ty::StrList),
                        req("reason", Ty::Str),
                        opt("report", Ty::NonEmptyStr),
                    ],
                    "stopped",
                )?;
            }
            for refused in v
                .get("refusedReplies")
                .and_then(Value::as_array)
                .into_iter()
                .flatten()
            {
                check_fields(
                    refused,
                    &[
                        req("question", Ty::NonEmptyStr),
                        // A string, or parts with generated text for credential-shaped input.
                        req("reply", Ty::LintText),
                        req("code", Ty::NonEmptyStr),
                        req("at", Ty::Count),
                    ],
                    "refused reply",
                )?;
            }
            for answer in v["answers"].as_array().unwrap() {
                check_fields(
                    answer,
                    &[
                        req("question", Ty::NonEmptyStr),
                        req("text", Ty::Str),
                        opt("reply", Ty::Str),
                        req(
                            "by",
                            Ty::OneOf(&[
                                "owner",
                                "away",
                                "eval",
                                "express",
                                "policy",
                                "recommended",
                            ]),
                        ),
                        req("at", Ty::Count),
                    ],
                    "answer",
                )?;
            }
            for rebase in v
                .get("rebases")
                .and_then(Value::as_array)
                .into_iter()
                .flatten()
            {
                check_fields(
                    rebase,
                    &[
                        req("from", Ty::NonEmptyStr),
                        req("to", Ty::NonEmptyStr),
                        req("step", Ty::NonEmptyStr),
                        req("at", Ty::Count),
                    ],
                    "rebase",
                )?;
            }
            for resume in v
                .get("resumes")
                .and_then(Value::as_array)
                .into_iter()
                .flatten()
            {
                check_fields(
                    resume,
                    &[
                        req("stopped", Ty::Obj),
                        opt("stoppedAt", Ty::Count),
                        opt("step", Ty::NonEmptyStr),
                        req("at", Ty::Count),
                    ],
                    "resume",
                )?;
            }
            for entry in v["expect"].as_array().unwrap() {
                check_fields(
                    entry,
                    &[
                        req("id", Ty::NonEmptyStr),
                        req(
                            "kind",
                            Ty::OneOf(&[
                                "planning", "approval", "handover", "core", "stop", "rebase",
                                "resume",
                            ]),
                        ),
                        req(
                            "source",
                            Ty::OneOf(&[
                                "owner",
                                "away",
                                "express",
                                "policy",
                                "agent",
                                "recommended",
                                "core",
                            ]),
                        ),
                        opt("question", Ty::Str),
                        opt("options", Ty::StrList),
                        opt("step", Ty::NonEmptyStr),
                        req("answer", Ty::Str),
                        opt("reply", Ty::Str),
                        opt("reason", Ty::Str),
                        opt("refused", Ty::List),
                        opt("retries", Ty::Count),
                        opt("askedAt", Ty::Count),
                        // Only a stop entry of an older run has no time.
                        opt("answeredAt", Ty::Count),
                        // Only a rebase entry has the bases before and after the move.
                        opt("from", Ty::NonEmptyStr),
                        opt("to", Ty::NonEmptyStr),
                    ],
                    "decision",
                )?;
                let stop = entry["kind"] == "stop";
                let rebase = entry["kind"] == "rebase";
                if !stop && entry.get("answeredAt").is_none() {
                    return Err("Only a stop entry may leave out answeredAt.".into());
                }
                if !stop && entry.get("reason").is_some() {
                    return Err("Only a stop entry has reason.".into());
                }
                let resume = entry["kind"] == "resume";
                if !stop && !rebase && !resume && entry.get("step").is_some() {
                    return Err("Only a stop, rebase or resume entry has step.".into());
                }
                if rebase
                    != (entry.get("from").is_some()
                        && entry.get("to").is_some()
                        && entry.get("step").is_some())
                    || (!rebase && (entry.get("from").is_some() || entry.get("to").is_some()))
                {
                    return Err(
                        "A rebase entry, and only a rebase entry, has step, from and to.".into(),
                    );
                }
                if rebase != (entry["source"] == "agent") {
                    return Err("A rebase entry, and only a rebase entry, has source agent.".into());
                }
                if entry.get("retries").is_some() && entry["kind"] != "handover" {
                    return Err("Only a handover entry has retries.".into());
                }
                for refused in entry
                    .get("refused")
                    .and_then(Value::as_array)
                    .into_iter()
                    .flatten()
                {
                    check_fields(
                        refused,
                        &[
                            req("reply", Ty::Str),
                            req("code", Ty::NonEmptyStr),
                            req("at", Ty::Count),
                        ],
                        "refused",
                    )?;
                }
            }
            Ok(())
        },
    },
    Spec {
        file: "run-state/step-table.jsonl",
        id_prefix: "step-table.",
        fields: &[
            // The exact bytes of the run's step-table.json.
            opt("saved", Ty::Str),
            // Or: the step-table.json that this table writes at start.
            opt("boundBy", STEP_TABLE),
            // The run's open step index in state.json. Without it the run has no state.json.
            opt("open", Ty::Count),
            // The run's status in state.json, when it is not open.
            opt("status", Ty::OneOf(&["finished", "stopped"])),
            // Remove a step from the table that bound the run.
            opt("without", Ty::NonEmptyStr),
            // Give one saved step a different binding.
            opt("changedBind", Ty::NonEmptyStr),
            // The run's signal-derived steps.
            opt("runSteps", Ty::StrList),
            // The exact bytes of the run's binary.json, the binary that bound the step table.
            // `<sha256>` stands for the SHA-256 of the build that started the run, and `<build>`
            // for the build identity of the binary that reads the run.
            opt("binary", Ty::Str),
            // A kept copy of that build in the folder of kept builds. `other-bytes`: its name is the
            // recorded hash, and its bytes are another program's.
            opt("kept", Ty::OneOf(&["other-bytes"])),
            // The step table of the binary that reads the run.
            req("table", STEP_TABLE),
            req(
                "expect",
                Ty::OneOf(&[
                    "accept",
                    "step-table-went-back",
                    "table-mismatch",
                    "table-unknown",
                    "state-unreadable",
                ]),
            ),
            // After `step-table-went-back`: the open step index and its step id in the run.
            opt("openAfter", Ty::Count),
            opt("stepAfter", Ty::NonEmptyStr),
            // After `step-table-went-back` in a signal-driven run: the run's steps.
            opt("runStepsAfter", Ty::StrList),
            // The exact refusal message.
            opt("message", Ty::NonEmptyStr),
            // The exact next action. `<build>` and `<binary>` stand for the build and the
            // path of the binary that reads the run.
            opt("next", Ty::NonEmptyStr),
            // The exact instruction to relay the refusal to the owner.
            opt("relay", Ty::NonEmptyStr),
        ],
        check: |v| {
            if v.get("saved").is_some() && v.get("boundBy").is_some() {
                return Err("give saved or boundBy, not both".into());
            }
            if v.get("kept").is_some() && v.get("binary").is_none() {
                return Err("kept needs binary, which records the hash of the kept build".into());
            }
            if v["expect"] == "accept"
                && (v.get("message").is_some()
                    || v.get("next").is_some()
                    || v.get("relay").is_some())
            {
                return Err("an acceptance has no message, no next action and no relay".into());
            }
            let back = v["expect"] == "step-table-went-back";
            if back != (v.get("openAfter").is_some() && v.get("stepAfter").is_some()) {
                return Err(
                    "give openAfter and stepAfter exactly when expect is step-table-went-back"
                        .into(),
                );
            }
            if !back && v.get("runStepsAfter").is_some() {
                return Err("runStepsAfter needs expect step-table-went-back".into());
            }
            Ok(())
        },
    },
    Spec {
        file: "run-state/kept-build.jsonl",
        id_prefix: "kept-build.",
        fields: &[
            // A use case: what the run's binary.json records, and what is in the folder of kept builds.
            opt("recorded", Ty::OneOf(&["hash", "none", "not-hex"])),
            opt(
                "copy",
                Ty::OneOf(&[
                    "match",
                    "other-bytes",
                    "missing",
                    "link",
                    "group-writable",
                    "folder-link",
                ]),
            ),
            opt(
                "expect",
                Ty::OneOf(&[
                    "usable",
                    "not-recorded",
                    "missing",
                    "not-private",
                    "hash-differs",
                ]),
            ),
            // A cleanup case: the copies in the folder, and the names that are left after cleanup.
            opt("copies", Ty::List),
            opt("kept", Ty::StrList),
            // What the folder itself is, when it is not a private real folder. Cleanup must leave it alone.
            opt("folder", Ty::OneOf(&["link", "group-writable"])),
        ],
        check: |v| {
            let use_case =
                v.get("recorded").is_some() || v.get("copy").is_some() || v.get("expect").is_some();
            let cleanup = v.get("copies").is_some() || v.get("kept").is_some();
            if use_case == cleanup {
                return Err("give recorded, copy and expect, or give copies and kept".into());
            }
            if use_case
                && (v.get("recorded").is_none()
                    || v.get("copy").is_none()
                    || v.get("expect").is_none())
            {
                return Err("a use case has recorded, copy and expect".into());
            }
            if cleanup && (v.get("copies").is_none() || v.get("kept").is_none()) {
                return Err("a cleanup case has copies and kept".into());
            }
            if use_case && v.get("folder").is_some() {
                return Err("folder belongs to a cleanup case".into());
            }
            for copy in v
                .get("copies")
                .and_then(Value::as_array)
                .into_iter()
                .flatten()
            {
                check_fields(
                    copy,
                    &[
                        req("name", Ty::NonEmptyStr),
                        req("ageDays", Ty::Count),
                        req("runs", Ty::OneOf(&["none", "open", "closed", "gone"])),
                    ],
                    "copies",
                )?;
            }
            Ok(())
        },
    },
    Spec {
        file: "planning/validation-retry.jsonl",
        id_prefix: "validation-retry.",
        fields: &[
            req("stage", Ty::OneOf(&["plan", "questions"])),
            req(
                "file",
                Ty::OneOf(&["ticket.json", "spec.md", "questions.json"]),
            ),
            req("content", Ty::Str),
            // A second bad file, so that one refusal must list the problems of both files.
            opt("also", Ty::Obj),
            req("messageIncludes", Ty::NonEmptyStr),
            opt("messageIncludesAll", Ty::StrList),
            req("nextIncludes", Ty::StrList),
        ],
        check: |v| {
            if let Some(also) = v.get("also") {
                check_fields(
                    also,
                    &[
                        req(
                            "file",
                            Ty::OneOf(&["ticket.json", "spec.md", "questions.json"]),
                        ),
                        req("content", Ty::Str),
                    ],
                    "also",
                )?;
                if also["file"] == v["file"] {
                    return Err("also must name a different file".into());
                }
            }
            for text in v
                .get("messageIncludesAll")
                .and_then(Value::as_array)
                .into_iter()
                .flatten()
            {
                check_type(text, Ty::NonEmptyStr)?;
            }
            if v["nextIncludes"].as_array().unwrap().is_empty() {
                return Err("nextIncludes must not be empty".into());
            }
            for text in v["nextIncludes"].as_array().unwrap() {
                check_type(text, Ty::NonEmptyStr)?;
            }
            Ok(())
        },
    },
    Spec {
        file: "planning/issue-repository.jsonl",
        id_prefix: "issue-repository.",
        fields: &[
            // The URL of the `origin` remote.
            req("origin", Ty::NonEmptyStr),
            req("request", Ty::NonEmptyStr),
            // `refuse`: `start` refuses `issue-other-repository`.
            req("expect", Ty::OneOf(&["refuse", "accept"])),
        ],
        check: |_| Ok(()),
    },
    Spec {
        file: "planning/scope-boundary.jsonl",
        id_prefix: "scope-boundary.",
        fields: &[
            req("request", Ty::NonEmptyStr),
            // The start context that the agent passes with the request.
            opt("context", Ty::NonEmptyStr),
            // The unwrapped body of a named issue saved in `issue.md`.
            opt("issueBody", Ty::NonEmptyStr),
            // The first planner brief holds the first-version boundary rule.
            req("expect", Ty::Bool),
        ],
        check: |_| Ok(()),
    },
    Spec {
        file: "planning/issue-done-when.jsonl",
        id_prefix: "issue-done-when.",
        fields: &[
            // The unwrapped body of the named issue saved in `issue.md`.
            req("issueBody", Ty::NonEmptyStr),
            // The `spec.md` text that the planner commits at `plan`.
            req("spec", Ty::NonEmptyStr),
            // Whether `plan` accepts the mapping or refuses it.
            req("expect", Ty::OneOf(&["accept", "refuse"])),
            // Phrases that the refusal message must contain when `expect` is `refuse`.
            opt("missingIncludes", Ty::StrList),
        ],
        check: |v| {
            let refuse = v["expect"].as_str() == Some("refuse");
            let has_missing = v.get("missingIncludes").is_some();
            if refuse && !has_missing {
                return Err("refuse requires missingIncludes".into());
            }
            if !refuse && has_missing {
                return Err("accept must not carry missingIncludes".into());
            }
            Ok(())
        },
    },
    Spec {
        file: "planning/formatter-ignore.jsonl",
        id_prefix: "formatter-ignore.",
        fields: &[
            // The files at the repository root: path to text.
            req("files", Ty::Obj),
            // The `repositoryChecks` entries of `.adlc/config.json`.
            req("checks", Ty::List),
            req("expect", Ty::Obj),
        ],
        check: |v| {
            check_fields(
                &v["expect"],
                &[
                    // The names of the repository checks that `doctor` and `init` report.
                    req("report", Ty::StrList),
                ],
                "expect",
            )
        },
    },
    Spec {
        file: "planning/repository-check-proposals.jsonl",
        id_prefix: "repository-check-proposals.",
        fields: &[
            // The files of the repository, all tracked: path to text.
            req("files", Ty::Obj),
            // The `.adlc/config.json` before init, besides what init adds.
            opt("config", Ty::Obj),
            // The agent's answer that `init --agent-checks` reads.
            opt("agentChecks", Ty::Obj),
            req("expect", Ty::Obj),
        ],
        check: |v| {
            check_fields(
                &v["expect"],
                &[
                    // The repositoryChecks entries that init proposes, in order.
                    req("proposals", Ty::List),
                    // The number of agent instructions.
                    req("agentLines", Ty::Count),
                    // The number of refused agent entries.
                    req("refused", Ty::Count),
                    // The number of doctor notes before init applies the proposals.
                    req("doctor", Ty::Count),
                ],
                "expect",
            )
        },
    },
    Spec {
        file: "planning/start-context.jsonl",
        id_prefix: "start-context.",
        fields: &[
            req("request", Ty::NonEmptyStr),
            // `{secret}` in the context stands for a secret-shaped value that the test builds.
            opt("context", Ty::NonEmptyStr),
            // A context of this many bytes, built by the test.
            opt("contextBytes", Ty::Count),
            opt("route", Ty::OneOf(&["serve", "cli", "handoff"])),
            // A harness judge answers the start judgment.
            opt("judge", Ty::Bool),
            // The issue `example/widgets#17` that a stand-in gh returns: the author's
            // `association`, and a `body`, or `bodyBytes` bytes and then a last line.
            opt("namedIssue", Ty::Obj),
            // The owner's personal settings file.
            opt("settings", Ty::Obj),
            // The owner's words for the question that a new-run request asks before the
            // run starts (contract §7.2, "The start context").
            opt("goalAnswer", Ty::NonEmptyStr),
            // The agent's reading of the request: `no-change` when it names no change.
            opt("requestKind", Ty::OneOf(&["no-change"])),
            req("expect", Ty::Obj),
        ],
        check: |v| {
            let packet = [
                opt("questions", Ty::StrList),
                opt("dispatch", Ty::OneOf(&["none", "planner"])),
                opt("briefIncludes", Ty::StrList),
            ];
            let mut fields = packet.to_vec();
            fields.extend([
                opt("code", Ty::NonEmptyStr),
                // The start asks what the run should change before any run exists.
                opt("asksGoal", Ty::Bool),
                // No run starts.
                opt("noRun", Ty::Bool),
                opt("contextIncludes", Ty::StrList),
                opt("contextExcludesSecret", Ty::Bool),
                opt("signalsExclude", Ty::StrList),
                opt("judgeIncludes", Ty::StrList),
                opt("judgeExcludes", Ty::StrList),
                // The ids that run state records as answers with `by: context`.
                opt("contextAnswers", Ty::StrList),
                // With valid plan files, `done` reaches plan approval without a refusal, and
                // the ticket keeps each `contextAnswers` id with `by: context`.
                opt("reachesApproval", Ty::Bool),
                // With valid plan files and no plan approval, `done` reaches build without
                // a refusal, and the ticket keeps each `contextAnswers` id with `by: context`.
                opt("reachesBuild", Ty::Bool),
                // The run's level after start and after the plan.
                opt("level", Ty::OneOf(&["quick", "light", "full", "deep"])),
                // Whether a raise notice is shown when the run level rises.
                opt("raiseNotice", Ty::Bool),
                // Decisions with `by: context` that the planner writes into `ticket.json` before
                // the first `done`, by id: their `specSection` and `confirms` link.
                opt("plannerLinks", Ty::Obj),
            ]);
            check_fields(&v["expect"], &fields, "expect")?;
            if v["context"].is_string() && v["contextBytes"].is_u64() {
                return Err("use context or contextBytes, not both".into());
            }
            if let Some(issue) = v.get("namedIssue") {
                check_fields(
                    issue,
                    &[
                        req(
                            "association",
                            Ty::OneOf(&["OWNER", "MEMBER", "COLLABORATOR", "NONE"]),
                        ),
                        opt("body", Ty::NonEmptyStr),
                        opt("bodyBytes", Ty::Count),
                    ],
                    "namedIssue",
                )?;
                if issue["body"].is_string() == issue["bodyBytes"].is_u64() {
                    return Err("namedIssue needs body or bodyBytes".into());
                }
            }
            Ok(())
        },
    },
    Spec {
        file: "planning/start-ignore.jsonl",
        id_prefix: "start-ignore.",
        fields: &[
            req(
                "kind",
                Ty::OneOf(&[
                    "repair",
                    "symlink",
                    "executable",
                    "commit-retry",
                    "dirty-retry",
                    "local-accept",
                    "local-new",
                    "local-changed",
                    "local-run-file",
                    "local-nested-accept",
                    "local-nested-changed",
                    "local-nested-run-file",
                    "local-nested-unexcluded",
                    "ignore-file-new",
                    "tool-owned-new",
                    "tool-owned-before",
                    "tool-owned-tracked",
                ]),
            ),
            req("initial", Ty::Str),
            // `ignore-file-new` and `tool-owned-*`: the bytes of the ignore file (default
            // `*`), a file in its folder that git tracks before start, and the file in the
            // folder that the ignore file hides (default `hook`).
            opt("content", Ty::Str),
            opt("tracked", Ty::NonEmptyStr),
            opt("hidden", Ty::NonEmptyStr),
            // Local kinds: `initial` is `.git/info/exclude`, `before` exists at start
            // and `after` is written after start. `ignore-file-new`: `after` is a
            // self-ignoring ignore file that a tool writes after start.
            opt("before", Ty::NonEmptyStr),
            opt("after", Ty::NonEmptyStr),
            // `ignore-file-new`: the owner's answer to the question that the first `done`
            // opens, and a file that the accepted ignore file hides, written after the answer.
            opt("answer", Ty::OneOf(&["accept"])),
            opt("later", Ty::NonEmptyStr),
            req("expect", Ty::Obj),
        ],
        check: |v| match v["kind"].as_str() {
            Some(kind) if kind.starts_with("local-") && v["before"].is_null() => {
                Err("local vectors need before".into())
            }
            Some("local-new" | "local-changed") if v["after"].is_null() => {
                Err("local-new and local-changed vectors need after".into())
            }
            Some("local-accept" | "local-nested-accept") => check_fields(
                &v["expect"],
                &[req("noticeIncludes", Ty::NonEmptyStr)],
                "expect",
            ),
            Some("tool-owned-new") if v["after"].is_null() => {
                Err("tool-owned-new vectors need after".into())
            }
            Some("tool-owned-before") if v["before"].is_null() || v["after"].is_null() => {
                Err("tool-owned-before vectors need before and after".into())
            }
            Some("tool-owned-new" | "tool-owned-before") => check_fields(
                &v["expect"],
                &[req("noticeIncludes", Ty::NonEmptyStr)],
                "expect",
            ),
            Some("tool-owned-tracked") if v["before"].is_null() => {
                Err("tool-owned-tracked vectors need before".into())
            }
            Some("tool-owned-tracked") => check_fields(
                &v["expect"],
                &[
                    req("code", Ty::NonEmptyStr),
                    req("messageIncludes", Ty::NonEmptyStr),
                ],
                "expect",
            ),
            Some("ignore-file-new") if v["after"].is_null() => {
                Err("ignore-file-new vectors need after".into())
            }
            // A file in a folder where git tracks no file joins the baseline with no question.
            Some("ignore-file-new") if !v["expect"]["noticeIncludes"].is_null() => {
                if !v["answer"].is_null() || !v["later"].is_null() {
                    return Err(
                        "ignore-file-new vectors with expect.noticeIncludes take no answer and no later"
                            .into(),
                    );
                }
                check_fields(
                    &v["expect"],
                    &[req("noticeIncludes", Ty::NonEmptyStr)],
                    "expect",
                )
            }
            Some("ignore-file-new") if v["answer"].is_null() != v["later"].is_null() => {
                Err("ignore-file-new vectors need answer and later together".into())
            }
            Some("ignore-file-new") if !v["answer"].is_null() => check_fields(
                &v["expect"],
                &[
                    req("code", Ty::NonEmptyStr),
                    req("messageIncludes", Ty::NonEmptyStr),
                    req("nextIncludes", Ty::NonEmptyStr),
                    req("laterMessageIncludes", Ty::NonEmptyStr),
                ],
                "expect",
            ),
            Some("local-nested-unexcluded" | "ignore-file-new") => check_fields(
                &v["expect"],
                &[
                    req("code", Ty::NonEmptyStr),
                    req("messageIncludes", Ty::NonEmptyStr),
                    req("nextIncludes", Ty::NonEmptyStr),
                ],
                "expect",
            ),
            Some("repair") => check_fields(
                &v["expect"],
                &[
                    req("contents", Ty::NonEmptyStr),
                    req("noticeIncludes", Ty::NonEmptyStr),
                ],
                "expect",
            ),
            Some("commit-retry" | "dirty-retry") => check_fields(
                &v["expect"],
                &[
                    req("firstCode", Ty::NonEmptyStr),
                    req("retryCode", Ty::NonEmptyStr),
                ],
                "expect",
            ),
            _ => check_fields(
                &v["expect"],
                &[
                    req("code", Ty::NonEmptyStr),
                    req("messageIncludes", Ty::NonEmptyStr),
                ],
                "expect",
            ),
        },
    },
    Spec {
        file: "retroactive/entry.jsonl",
        id_prefix: "entry.",
        fields: &[
            req("facts", Ty::Obj),
            req("expect", Ty::NonEmptyStr),
            opt("message", Ty::NonEmptyStr),
            opt("next", Ty::NonEmptyStr),
        ],
        check: retroactive::entry,
    },
    Spec {
        file: "retroactive/refusal.jsonl",
        id_prefix: "refusal.",
        fields: &[req("case", Ty::OneOf(&["move"])), req("expect", Ty::Obj)],
        check: |v| {
            check_fields(
                &v["expect"],
                &[req("code", Ty::NonEmptyStr), req("next", Ty::NonEmptyStr)],
                "expect",
            )
        },
    },
    Spec {
        file: "retroactive/owner.jsonl",
        id_prefix: "owner.",
        fields: &[
            req("host", Ty::Obj),
            req("head", Ty::NonEmptyStr),
            req("branch", Ty::NonEmptyStr),
            opt("runner", Ty::NonEmptyStr),
            req("expect", Ty::Obj),
        ],
        check: retroactive::owner,
    },
    Spec {
        file: "feedback/items.jsonl",
        id_prefix: "feedback.",
        fields: &[
            req("host", Ty::Obj),
            req("recordedHead", Ty::NonEmptyStr),
            // The run's own finding groups, from its review records, as `status` shows them.
            opt("findings", Ty::Obj),
            req("expect", Ty::Obj),
        ],
        check: |v| {
            let host = &v["host"];
            check_type(&host["repository"], Ty::NonEmptyStr)?;
            check_type(&host["pullRequest"], Ty::Obj)?;
            check_type(&host["incomplete"], Ty::StrList)?;
            // Invalid host lists are vectors too, so a list may hold any JSON value.
            for list in [
                "reviewComments",
                "comments",
                "reviews",
                "checkRuns",
                "statuses",
            ] {
                if host.get(list).is_none() {
                    return Err(format!("host needs {list}"));
                }
            }
            check_fields(
                &v["expect"],
                &[
                    opt("ids", Ty::StrList),
                    opt("counts", Ty::Obj),
                    opt("headMoved", Ty::Bool),
                    opt("state", Ty::NonEmptyStr),
                    opt("merged", Ty::Bool),
                    opt("draft", Ty::Bool),
                    opt("conflict", Ty::BoolOrNull),
                    opt("pending", Ty::Bool),
                    opt("incomplete", Ty::StrList),
                    opt("omitted", Ty::Count),
                    opt("items", Ty::Obj),
                    opt("error", Ty::NonEmptyStr),
                ],
                "expect",
            )?;
            if v["expect"].get("error").is_some() == v["expect"].get("ids").is_some() {
                return Err("expect needs exactly one of ids and error".into());
            }
            Ok(())
        },
    },
    Spec {
        file: "feedback/reopen.jsonl",
        id_prefix: "feedback.reopen.",
        fields: &[
            req("listing", Ty::Obj),
            req("pick", Ty::StrList),
            req("expect", Ty::Obj),
        ],
        check: |v| {
            check_type(&v["listing"]["items"], Ty::List)?;
            check_fields(
                &v["expect"],
                &[
                    opt("ids", Ty::StrList),
                    opt("items", Ty::Obj),
                    opt("error", Ty::NonEmptyStr),
                    opt("messageExcludes", Ty::NonEmptyStr),
                ],
                "expect",
            )?;
            if v["expect"].get("error").is_some() == v["expect"].get("ids").is_some() {
                return Err("expect needs exactly one of ids and error".into());
            }
            Ok(())
        },
    },
    Spec {
        file: "feedback/reopen-recover.jsonl",
        id_prefix: "feedback.reopen-recover.",
        fields: &[
            req("call", Ty::OneOf(&["next", "done", "status", "reopen"])),
            req("expect", Ty::Obj),
        ],
        check: |v| {
            check_fields(
                &v["expect"],
                &[
                    req("opened", Ty::Bool),
                    opt("refusal", Ty::NonEmptyStr),
                    opt("nextIncludes", Ty::NonEmptyStr),
                ],
                "expect",
            )?;
            if v["expect"].get("nextIncludes").is_some() && v["expect"].get("refusal").is_none() {
                return Err("expect.nextIncludes needs expect.refusal".into());
            }
            Ok(())
        },
    },
    Spec {
        file: "signing/owner-page.jsonl",
        id_prefix: "owner-page.",
        fields: &[
            req("kind", Ty::NonEmptyStr),
            req("params", Ty::Obj),
            req("expect", Ty::Obj),
        ],
        check: |v| {
            check_fields(
                &v["expect"],
                &[opt("params", Ty::Obj), opt("error", Ty::NonEmptyStr)],
                "expect",
            )?;
            if v["expect"].get("error").is_some() == v["expect"].get("params").is_some() {
                return Err("expect needs exactly one of params and error".into());
            }
            Ok(())
        },
    },
    Spec {
        file: "feedback/reopen-page.jsonl",
        id_prefix: "feedback.reopen-page.",
        fields: &[req("params", Ty::Obj), req("expect", Ty::Obj)],
        check: |v| {
            check_fields(
                &v["expect"],
                &[
                    opt("run", Ty::NonEmptyStr),
                    opt("items", Ty::StrList),
                    opt("error", Ty::NonEmptyStr),
                ],
                "expect",
            )?;
            if v["expect"].get("error").is_some() == v["expect"].get("items").is_some() {
                return Err("expect needs exactly one of items and error".into());
            }
            Ok(())
        },
    },
    Spec {
        file: "retroactive/intent.jsonl",
        id_prefix: "intent.",
        fields: &[
            req("title", Ty::Str),
            req("body", Ty::Str),
            req("commits", Ty::List),
            req("expect", Ty::Obj),
        ],
        check: retroactive::intent,
    },
    Spec {
        file: "retroactive/config-only.jsonl",
        id_prefix: "config-only.",
        fields: &[
            req("run", Ty::Str),
            req("files", Ty::List),
            req("expect", Ty::Bool),
        ],
        check: retroactive::config_only,
    },
    Spec {
        file: "retroactive/quality-repairs.jsonl",
        id_prefix: "quality-repairs.",
        fields: &[
            req("step", Ty::OneOf(&["plan", "base-proof", "practice"])),
            opt("practice", Ty::Obj),
            opt("behaviorChange", Ty::Bool),
            opt("liveChangedTests", Ty::StrList),
            opt("changedFiles", Ty::StrList),
            opt("configOnlyReason", Ty::NonEmptyStr),
            opt("configOnlyDiff", Ty::Bool),
            opt("keptBehaviours", Ty::StrList),
            opt("testPaths", Ty::StrList),
            opt("changedTestPaths", Ty::StrList),
            opt("repairTests", Ty::StrList),
            opt("repairEdits", Ty::StrList),
            opt("headRegularFiles", Ty::StrList),
            opt("changedInRange", Ty::StrList),
            opt("changedAfterHead", Ty::StrList),
            opt("runC", Ty::Bool),
            opt("headFailed", Ty::Bool),
            req("expect", Ty::Obj),
        ],
        check: retroactive::quality_repairs,
    },
    Spec {
        file: "retroactive/base-proof.jsonl",
        id_prefix: "proof.",
        fields: &[
            req("runA", Ty::Obj),
            req("runB", Ty::Obj),
            opt("runC", Ty::Obj),
            opt("redNew", Ty::StrList),
            opt("runATests", Ty::Bool),
            opt("buildDiffers", Ty::Bool),
            req("testsRequired", Ty::Bool),
            req("testFileCount", Ty::Count),
            req("expect", Ty::Obj),
        ],
        check: retroactive::proof,
    },
    Spec {
        file: "gate/stack.jsonl",
        id_prefix: "stack.",
        fields: &[req("tickets", Ty::List), req("expect", Ty::Obj)],
        check: stack,
    },
    Spec {
        file: "gate/stacked-base.jsonl",
        id_prefix: "stacked-base.",
        fields: &[
            req("parent", Ty::OneOf(&["run", "plain"])),
            req("ticketOnBase", Ty::Bool),
            req("tipOnBase", Ty::Bool),
            req("changesOnBase", Ty::Bool),
            req("tipOnHead", Ty::Bool),
            req("conflict", Ty::Bool),
            req("expect", Ty::Obj),
        ],
        check: stacked_base,
    },
    Spec {
        file: "gate/publication.jsonl",
        id_prefix: "publication.",
        fields: &[
            opt("canonical", Ty::NonEmptyStr),
            opt("mirror", Ty::NonEmptyStr),
            req(
                "expect",
                Ty::OneOf(&["canonical", "mirror", "missing", "publication-split"]),
            ),
        ],
        check: publication,
    },
    Spec {
        file: "gate/review-eval.jsonl",
        id_prefix: "review-eval.",
        fields: &[
            req("review", REVIEW_EVAL),
            req("secondOpinion", REVIEW_EVAL),
            req("expect", Ty::Obj),
        ],
        check: |v| gate_verdict(&v["expect"]),
    },
    Spec {
        file: "gate/feedback-round.jsonl",
        id_prefix: "feedback-round.",
        fields: &[
            req("rounds", Ty::Count),
            req("lastRound", Ty::OneOf(&["certified", "checked", "signed"])),
            opt("confirmedPaths", Ty::StrList),
            opt("roundScoped", Ty::Bool),
            opt("planRevisions", Ty::Count),
            opt("roundApprovals", Ty::Count),
            opt("builds", Ty::Count),
            opt(
                "planCase",
                Ty::OneOf(&["deleted-at-build", "unchanged-old-approval"]),
            ),
            req("expect", Ty::Obj),
        ],
        check: |v| {
            if v["rounds"].as_u64() == Some(0) {
                return Err("rounds needs one or more feedback rounds".into());
            }
            if v.get("builds").and_then(Value::as_u64) == Some(0) {
                return Err("builds needs one or more builds".into());
            }
            if v.get("planRevisions").is_some() && v["rounds"].as_u64() != Some(1) {
                return Err("planRevisions applies to a single feedback round".into());
            }
            gate_verdict(&v["expect"])
        },
    },
    Spec {
        file: "gate/countersign.jsonl",
        id_prefix: "countersign.",
        fields: &[
            // Keys that the vector adds to the base config's humanGates section.
            opt("baseConfig", Ty::Obj),
            // The organisation policy file of the trusted base, as a JSON object.
            opt("policy", Ty::Obj),
            // The source of the person's plan approval. Absent: remote.
            opt("approval", Ty::OneOf(&["remote", "terminal"])),
            // A feedback round and its source. Absent: none.
            opt("round", Ty::OneOf(&["none", "remote", "terminal"])),
            // The gate mode. Absent: enforce.
            opt("mode", Ty::OneOf(&["warn", "enforce"])),
            // The owner's countersignature on origin. Absent: none.
            opt("countersign", Ty::Obj),
            req("expect", Ty::Obj),
        ],
        check: countersign,
    },
    Spec {
        file: "gate/base-move.jsonl",
        id_prefix: "base-move.",
        fields: &[
            // The statements before the move, oldest first.
            req("before", Ty::List),
            // The record's testFirst. Absent: the record names none.
            opt("testFirst", Ty::NonEmptyStr),
            // The record's noTestProof. Absent: false.
            opt("noTestProof", Ty::Bool),
            req("expect", Ty::Bool),
        ],
        check: base_move,
    },
    Spec {
        file: "gate/test-first-off.jsonl",
        id_prefix: "test-first-off.",
        fields: &[
            // The facts of a `test-first` statement whose no-test-proof kind is `off`.
            req("signed", Ty::Bool),
            req("actorRun", Ty::Bool),
            req("eval", Ty::Bool),
            // The record's `source`. Absent: the record names none.
            opt("source", Ty::NonEmptyStr),
            // Where the trusted base forces test-first on.
            req(
                "base",
                Ty::OneOf(&["not-forced", "off", "config", "policy", "invalid"]),
            ),
            req("behaviorChange", Ty::Bool),
            req("changedTest", Ty::Bool),
            // The finding: `invalid`, `base-error`, `forced-on`, `not-off-at-base`,
            // `no-changed-test`, or `none`.
            req(
                "expect",
                Ty::OneOf(&[
                    "none",
                    "invalid",
                    "base-error",
                    "forced-on",
                    "not-off-at-base",
                    "no-changed-test",
                ]),
            ),
        ],
        check: |_| Ok(()),
    },
    Spec {
        file: "gate/practices.jsonl",
        id_prefix: "gate-practices.",
        fields: &[
            req("gate", Ty::OneOf(&["advisory", "require"])),
            // Whether the certificate records the practice's signal or the diff matches its
            // `when` rules.
            req("applies", Ty::Bool),
            // What the gate found about the measurement of the practice.
            req(
                "coverage",
                Ty::OneOf(&[
                    "covered",
                    "no-statement",
                    "not-passed",
                    "older-tree",
                    "stale-pack",
                    "unreadable",
                    "integrity",
                ]),
            ),
            req("expect", Ty::OneOf(&["nothing", "notice", "finding"])),
        ],
        check: |_| Ok(()),
    },
    Spec {
        file: "gate/test-growth.jsonl",
        id_prefix: "growth.",
        fields: &[
            req("old", Ty::Str),
            req("new", Ty::Str),
            // The one-based lines that `new` adds. Present exactly when it is growth.
            opt("added", Ty::Lines),
            req("expect", Ty::Bool),
        ],
        check: |v| {
            if v["old"] == v["new"] && v["expect"] == true {
                return Err("an unchanged file is never growth".into());
            }
            if v["added"].is_array() != (v["expect"] == true) {
                return Err("growth names its added lines, and only growth does".into());
            }
            Ok(())
        },
    },
    Spec {
        file: "evidence/patch-id.jsonl",
        id_prefix: "patch-id.",
        fields: &[
            req("run", Ty::Str),
            req("path", Ty::NonEmptyStr),
            req("oldMode", Ty::NonEmptyStr),
            req("newMode", Ty::NonEmptyStr),
            req("otherPaths", Ty::StrList),
            req("exempt", Ty::Bool),
            opt("nonUtf8", Ty::Bool),
            opt("headGitlink", Ty::NonEmptyStr),
        ],
        check: |_| Ok(()),
    },
    Spec {
        file: "evidence/patch-id-whitespace.jsonl",
        id_prefix: "patch-id-whitespace.",
        fields: &[
            req("file", Ty::NonEmptyStr),
            req("base", Ty::Str),
            req("change", Ty::Str),
            req("rewrite", Ty::Str),
            opt("moved", Ty::Bool),
            req("same", Ty::Bool),
        ],
        check: |v| {
            if (v["change"] == v["rewrite"]) != (v["same"] == true) {
                return Err("same must be true exactly when change and rewrite are equal".into());
            }
            Ok(())
        },
    },
    Spec {
        file: "evidence/resolution.jsonl",
        id_prefix: "resolution.",
        fields: &[
            req("kind", Ty::OneOf(&["merge", "rebase"])),
            req("file", Ty::NonEmptyStr),
            req("base", Ty::Str),
            req("change", Ty::Str),
            req("main", Ty::Str),
            opt("resolved", Ty::Str),
            opt("changeFiles", Ty::Obj),
            opt("edits", Ty::Obj),
            req(
                "expect",
                Ty::OneOf(&["mechanical", "edited", "outside", "none"]),
            ),
        ],
        check: |v| {
            if (v["expect"] == "none") != v.get("resolved").is_none() {
                return Err("only a clean case (expect none) leaves out resolved".into());
            }
            Ok(())
        },
    },
    Spec {
        file: "lint/*.jsonl",
        id_prefix: "",
        fields: &[
            req("for", Ty::NonEmptyStr),
            req("file", Ty::NonEmptyStr),
            req("text", Ty::LintText),
            req("changed", Ty::Lines),
            req("expect", Ty::List),
            opt("config", Ty::Obj),
            opt("refused", Ty::Bool),
            opt("fixContains", Ty::StrList),
        ],
        check: check_lint,
    },
    Spec {
        file: "adapter/dispatch.jsonl",
        id_prefix: "dispatch.",
        fields: &[
            req("models", Ty::Obj),
            opt("harness", Ty::Obj),
            req("modelPerDispatch", Ty::Bool),
            // More `start` fields, such as `models` for one run (§7.2, "Models for one run").
            opt("start", Ty::Obj),
            // The refusal code of `start`. Such a vector has no `expect`.
            opt("refusal", Ty::NonEmptyStr),
            // The model question that `start` asks, and the owner's answer to it.
            opt("question", Ty::Obj),
            opt("expect", Ty::Obj),
        ],
        check: |v| {
            if v.get("refusal").is_some() == v.get("expect").is_some() {
                return Err("give exactly one of refusal and expect".into());
            }
            if let Some(question) = v.get("question") {
                check_fields(
                    question,
                    &[req("options", Ty::StrList), req("answer", Ty::NonEmptyStr)],
                    "question",
                )?;
            }
            if let Some(harness) = v.get("harness") {
                check_fields(
                    harness,
                    &[
                        opt("modelProvider", Ty::NonEmptyStr),
                        // The adapter reports only the origin and path.
                        opt("modelBaseURL", Ty::Str),
                        req("modelNaming", Ty::OneOf(&["provider-prefix", "gateway"])),
                        req("agents", Ty::StrList),
                        opt("defaultAgent", Ty::NonEmptyStr),
                        opt("sessionModel", Ty::NonEmptyStr),
                        opt("models", Ty::StrList),
                    ],
                    "harness",
                )?;
            }
            let Some(expected) = v.get("expect") else {
                return Ok(());
            };
            let nullable = |name| {
                if expected[name].is_null() {
                    Ty::Null
                } else {
                    Ty::NonEmptyStr
                }
            };
            check_fields(
                expected,
                &[
                    req("gatewayModel", nullable("gatewayModel")),
                    req("role", Ty::NonEmptyStr),
                    req("title", Ty::NonEmptyStr),
                    req("model", nullable("model")),
                    req("agent", nullable("agent")),
                    req("effort", nullable("effort")),
                    req("rolePrompt", Ty::Bool),
                    req("unmappedFields", Ty::StrList),
                    // Text that the reason of the `model` entry of `unmapped` contains.
                    opt("modelReasonContains", Ty::NonEmptyStr),
                    // The run's `overrides`, as key to value.
                    opt("overrides", Ty::Obj),
                    opt("settingsChanged", Ty::StrList),
                ],
                "expect",
            )?;
            for field in expected["unmappedFields"].as_array().into_iter().flatten() {
                check_type(field, Ty::OneOf(&["model", "agent"]))?;
            }
            Ok(())
        },
    },
    Spec {
        file: "review/team-lint.jsonl",
        id_prefix: "team-lint.",
        fields: &[
            req("guides", Ty::Obj),
            opt("governedBy", Ty::Obj),
            req("path", Ty::NonEmptyStr),
            req("text", Ty::Str),
            req("expect", Ty::Obj),
        ],
        check: |v| {
            for key in ["guides", "governedBy"] {
                for text in v[key].as_object().into_iter().flatten() {
                    check_type(text.1, Ty::Str)?;
                }
            }
            check_fields(
                &v["expect"],
                &[req("findings", Ty::StrList), req("notices", Ty::StrList)],
                "expect",
            )
        },
    },
    Spec {
        file: "review/rule-controls.jsonl",
        id_prefix: "rule-controls.",
        fields: &[
            req("guides", Ty::Obj),
            req("findings", Ty::List),
            req("expect", Ty::Obj),
        ],
        check: |v| {
            for text in v["guides"].as_object().into_iter().flatten() {
                check_type(text.1, Ty::Str)?;
            }
            for finding in v["findings"].as_array().into_iter().flatten() {
                check_fields(
                    finding,
                    &[
                        req("id", Ty::NonEmptyStr),
                        req("reviewer", Ty::NonEmptyStr),
                        req("severity", SEVERITY),
                        req("path", Ty::NonEmptyStr),
                        opt("merged", Ty::StrList),
                    ],
                    "finding",
                )?;
            }
            check_fields(
                &v["expect"],
                &[
                    req("findings", Ty::List),
                    req("actions", Ty::StrList),
                    req("notices", Ty::StrList),
                ],
                "expect",
            )?;
            for finding in v["expect"]["findings"].as_array().into_iter().flatten() {
                check_fields(
                    finding,
                    &[req("id", Ty::NonEmptyStr), req("severity", SEVERITY)],
                    "expect.findings",
                )?;
            }
            Ok(())
        },
    },
    Spec {
        file: "review/team-rules.jsonl",
        id_prefix: "team-rules.",
        fields: &[
            req("base", Ty::Obj),
            opt("baseSymlinks", Ty::Obj),
            opt("branch", Ty::Obj),
            opt("worktree", Ty::Obj),
            req("changed", Ty::StrList),
            req("expect", Ty::Obj),
        ],
        check: |v| {
            for key in ["base", "baseSymlinks", "branch", "worktree"] {
                for text in v[key].as_object().into_iter().flatten().map(|(_, t)| t) {
                    check_type(text, Ty::Str)?;
                }
            }
            check_fields(
                &v["expect"],
                &[req("guides", Ty::Obj), req("notices", Ty::StrList)],
                "expect",
            )?;
            for text in v["expect"]["guides"].as_object().into_iter().flatten() {
                check_type(text.1, Ty::Str)?;
            }
            Ok(())
        },
    },
    Spec {
        file: "review/harness-answers.jsonl",
        id_prefix: "harness-answers.",
        fields: &[req("answer", Ty::Str), req("expect", Ty::Obj)],
        check: |v| {
            check_fields(
                &v["expect"],
                &[req("taken", Ty::Bool), opt("error", Ty::NonEmptyStr)],
                "expect",
            )?;
            if v["expect"]["taken"] == v["expect"].get("error").is_some() {
                return Err("expect: give error exactly when taken is false".into());
            }
            Ok(())
        },
    },
    Spec {
        file: "review/fixer-replies.jsonl",
        id_prefix: "fixer-replies.",
        fields: &[
            opt("fix", Ty::NonEmptyStr),
            opt("reply", Ty::Obj),
            opt("staleReply", Ty::Obj),
            opt("findings", Ty::StrList),
            opt("rerun", Ty::OneOf(&["failed"])),
            req("expect", Ty::Obj),
        ],
        check: |v| {
            check_fields(
                &v["expect"],
                &[
                    opt("pass", Ty::Bool),
                    opt("notFixed", Ty::StrList),
                    opt("marked", Ty::Bool),
                    opt("error", Ty::NonEmptyStr),
                    opt("stepError", Ty::NonEmptyStr),
                ],
                "expect",
            )?;
            let error =
                v["expect"].get("error").is_some() || v["expect"].get("stepError").is_some();
            let pass = ["pass", "notFixed", "marked"]
                .iter()
                .all(|key| v["expect"].get(*key).is_some());
            if error == pass || (pass && v["expect"]["pass"] != true) {
                return Err(
                    "expect: give error, or pass true with notFixed and marked, never both".into(),
                );
            }
            Ok(())
        },
    },
    Spec {
        file: "review/design-changes.jsonl",
        id_prefix: "design-changes.",
        fields: &[
            req("spec", Ty::NonEmptyStr),
            req("decisions", Ty::Obj),
            req("verdicts", Ty::List),
            opt("roundItems", Ty::List),
            opt("plan", Ty::Bool),
            opt("planError", Ty::Bool),
            req("expect", Ty::Obj),
        ],
        check: |v| {
            if let Some(items) = v.get("roundItems").and_then(|items| items.as_array()) {
                for item in items {
                    check_fields(
                        item,
                        &[req("id", Ty::NonEmptyStr), req("text", Ty::NonEmptyStr)],
                        "roundItems[]",
                    )?;
                }
            }
            for verdict in v["verdicts"].as_array().unwrap() {
                check_fields(
                    verdict,
                    &[
                        req(
                            "verdict",
                            Ty::OneOf(&["confirmed", "dismissed", "design-change"]),
                        ),
                        opt("witness", Ty::Obj),
                    ],
                    "verdicts[]",
                )?;
            }
            check_fields(
                &v["expect"],
                &[
                    opt("fixer", Ty::Count),
                    opt("decisions", Ty::Count),
                    opt("needsPerson", Ty::Count),
                    opt("notFixed", Ty::StrList),
                    opt("ownerDecisions", Ty::Count),
                    opt("owner", Ty::Bool),
                    opt("error", Ty::NonEmptyStr),
                ],
                "expect",
            )?;
            let error = v["expect"].get("error").is_some();
            let pass = [
                "fixer",
                "decisions",
                "needsPerson",
                "notFixed",
                "ownerDecisions",
            ]
            .iter()
            .all(|key| v["expect"].get(*key).is_some());
            if error == pass {
                return Err(
                    "expect: give error, or fixer, decisions, needsPerson, notFixed and ownerDecisions, never both"
                        .into(),
                );
            }
            Ok(())
        },
    },
    Spec {
        file: "review/tag-verdicts.jsonl",
        id_prefix: "tag-verdicts.",
        fields: &[
            req("path", Ty::NonEmptyStr),
            opt("tag", Ty::OneOf(&["sensitive", "contract", "hard-to-undo"])),
            req("verdict", Ty::OneOf(&["confirmed", "dismissed"])),
            opt("upheld", Ty::Bool),
            // Some rows hold a malformed tag verdict on purpose, to pin that it records no tag.
            opt("tagVerdict", Ty::Obj),
            req("expect", Ty::Obj),
        ],
        check: |v| {
            check_fields(
                &v["expect"],
                &[
                    req("fixer", Ty::Count),
                    req("recorded", Ty::NonEmptyStrOrNull),
                    req("saved", Ty::OneOf(&["confirmed", "not-confirmed", "none"])),
                    opt("tagReasonChars", Ty::Count),
                ],
                "expect",
            )
        },
    },
    Spec {
        file: "review/calibration.jsonl",
        id_prefix: "calibration.",
        fields: &[req("cases", Ty::List), req("expect", Ty::Obj)],
        check: |v| {
            let finding = |finding: &Value, what: &str| -> Result<(), String> {
                check_fields(
                    finding,
                    &[
                        req("reviewer", Ty::NonEmptyStr),
                        req("severity", SEVERITY),
                        req("path", Ty::NonEmptyStr),
                        req("line", Ty::Count),
                        req("text", Ty::NonEmptyStr),
                        req("label", Ty::NonEmptyStrOrNull),
                    ],
                    what,
                )?;
                if finding["line"].as_u64() == Some(0) {
                    return Err(format!("{what}.line counts from 1"));
                }
                Ok(())
            };
            let score = |score: &Value, what: &str| -> Result<(), String> {
                check_fields(
                    score,
                    &[
                        req("raw", Ty::Count),
                        req("delivered", Ty::Count),
                        req("severity", Ty::List),
                        req("defectClass", Ty::List),
                        req("inflated", Ty::Count),
                        req("duplicates", Ty::List),
                        req("falsePositives", Ty::List),
                        req("found", Ty::List),
                    ],
                    what,
                )?;
                for key in [
                    "severity",
                    "defectClass",
                    "duplicates",
                    "falsePositives",
                    "found",
                ] {
                    let pair = score[key].as_array().unwrap();
                    if pair.len() != 2 || pair.iter().any(|n| n.as_u64().is_none()) {
                        return Err(format!("{what}.{key} must be two counts"));
                    }
                }
                Ok(())
            };
            for (i, case) in v["cases"].as_array().unwrap().iter().enumerate() {
                let what = format!("cases[{i}]");
                check_fields(
                    case,
                    &[
                        req("id", Ty::NonEmptyStr),
                        req("issues", Ty::Obj),
                        opt("lintAdvice", Ty::List),
                        req("before", Ty::List),
                        req("after", Ty::List),
                    ],
                    &what,
                )?;
                for (issue, tier) in case["issues"].as_object().unwrap() {
                    if issue.is_empty() {
                        return Err(format!("{what}.issues: an issue key is empty"));
                    }
                    check_type(tier, SEVERITY)
                        .map_err(|e| format!("{what}.issues.{issue}: {e}"))?;
                }
                for (j, advice) in case
                    .get("lintAdvice")
                    .and_then(Value::as_array)
                    .into_iter()
                    .flatten()
                    .enumerate()
                {
                    let what = format!("{what}.lintAdvice[{j}]");
                    check_fields(
                        advice,
                        &[
                            req("path", Ty::NonEmptyStr),
                            req("line", Ty::Count),
                            req("rule", Ty::NonEmptyStr),
                        ],
                        &what,
                    )?;
                    if advice["line"].as_u64() == Some(0) {
                        return Err(format!("{what}.line counts from 1"));
                    }
                }
                for side in ["before", "after"] {
                    for (j, item) in case[side].as_array().unwrap().iter().enumerate() {
                        finding(item, &format!("{what}.{side}[{j}]"))?;
                    }
                }
            }
            let error = v["expect"].get("error").is_some();
            let scores = ["before", "after", "line"]
                .iter()
                .all(|key| v["expect"].get(*key).is_some());
            if error == scores {
                return Err("expect: give error, or before, after and line, never both".into());
            }
            if error {
                return check_fields(&v["expect"], &[req("error", Ty::NonEmptyStr)], "expect");
            }
            check_fields(
                &v["expect"],
                &[
                    req("before", Ty::Obj),
                    req("after", Ty::Obj),
                    req("line", Ty::NonEmptyStr),
                ],
                "expect",
            )?;
            score(&v["expect"]["before"], "expect.before")?;
            score(&v["expect"]["after"], "expect.after")?;
            Ok(())
        },
    },
    Spec {
        file: "review/large-files.jsonl",
        id_prefix: "large-files.",
        fields: &[
            req("path", Ty::NonEmptyStr),
            req("old", Ty::Obj),
            req("new", Ty::Obj),
            req("marked", Ty::Bool),
            opt("limit", Ty::Count),
            req("expect", Ty::Obj),
        ],
        check: |v| {
            for side in ["old", "new"] {
                check_fields(
                    &v[side],
                    &[
                        opt("text", Ty::Str),
                        opt("times", Ty::Count),
                        opt("blank", Ty::Count),
                        opt("lfsPointer", Ty::Bool),
                    ],
                    side,
                )?;
                let given = ["text", "times", "lfsPointer"]
                    .iter()
                    .filter(|key| v[side].get(**key).is_some())
                    .count();
                if given != 1 {
                    return Err(format!(
                        "{side}: give exactly one of text, times or lfsPointer"
                    ));
                }
            }
            check_fields(
                &v["expect"],
                &[
                    req("advisory", Ty::Bool),
                    opt("before", Ty::Count),
                    opt("after", Ty::Count),
                ],
                "expect",
            )?;
            let counts = v["expect"].get("before").is_some() && v["expect"].get("after").is_some();
            if (v["expect"]["advisory"] == true) != counts {
                return Err("expect: give before and after exactly when advisory is true".into());
            }
            Ok(())
        },
    },
    Spec {
        file: "review/reopen.jsonl",
        id_prefix: "reopen.",
        fields: &[
            req(
                "scenario",
                Ty::OneOf(&[
                    "reopened-reviewers",
                    "reopened-packet",
                    "reopen-cap",
                    "fallback",
                    "fallback-limit",
                ]),
            ),
            opt("maxReopens", Ty::Count),
            opt("timeoutSeconds", Ty::Count),
            opt("fallback", Ty::Bool),
            req("expect", Ty::Obj),
        ],
        check: |v| {
            check_fields(
                &v["expect"],
                &[
                    opt("reviewers", Ty::StrList),
                    opt("runDataInDiff", Ty::Bool),
                    opt("livingSpecInDiff", Ty::Bool),
                    opt("earlierDiffForUnchanged", Ty::Bool),
                    opt("verifierGetsFinding", Ty::Bool),
                    opt("dismissalGetsReason", Ty::Bool),
                    opt("finalRound", Ty::Count),
                    opt("finalFollowUps", Ty::StrList),
                    opt("foundInFinalRound", Ty::Bool),
                    opt("capStopsReopen", Ty::Bool),
                    opt("prListsFollowUp", Ty::Bool),
                    opt("roleTimesOut", Ty::Bool),
                    opt("fallbackAnswers", Ty::Bool),
                    opt("fallbackTimesOut", Ty::Bool),
                ],
                "expect",
            )?;
            if v["scenario"] == "reopen-cap" && v["maxReopens"].as_u64().is_none() {
                return Err("reopen-cap needs maxReopens".into());
            }
            for key in ["timeoutSeconds", "fallback"] {
                if v["scenario"]
                    .as_str()
                    .is_some_and(|s| s.starts_with("fallback"))
                    && v.get(key).is_none()
                {
                    return Err(format!("{} needs {}", v["id"], key));
                }
            }
            Ok(())
        },
    },
    Spec {
        file: "review/reviewers.jsonl",
        id_prefix: "reviewers.",
        fields: &[
            req("signals", Ty::StrList),
            req("paths", Ty::StrList),
            opt("listed", Ty::StrList),
            opt("config", Ty::Obj),
            opt("baseConfig", Ty::Obj),
            opt("mainModel", Ty::NonEmptyStr),
            req("expect", Ty::Obj),
        ],
        check: |v| {
            check_signal_ids(&v["signals"])?;
            check_fields(
                &v["expect"],
                &[
                    opt("reviewers", Ty::StrList),
                    opt("error", Ty::NonEmptyStr),
                    opt("reasons", Ty::Obj),
                    opt("models", Ty::Obj),
                ],
                "expect",
            )?;
            if v["expect"].get("reviewers").is_none() && v["expect"].get("error").is_none() {
                return Err("expect needs reviewers or error".into());
            }
            for model in v["expect"]["models"]
                .as_object()
                .into_iter()
                .flat_map(|models| models.values())
            {
                check_fields(
                    model,
                    &[
                        req("model", Ty::NonEmptyStr),
                        req(
                            "note",
                            if model["note"].is_null() {
                                Ty::Null
                            } else {
                                Ty::NonEmptyStr
                            },
                        ),
                        req("sameFamily", Ty::Bool),
                    ],
                    "expect.models[]",
                )?;
            }
            for reasons in v["expect"]["reasons"]
                .as_object()
                .into_iter()
                .flat_map(|r| r.values())
            {
                check_type(reasons, Ty::List)?;
                for reason in reasons.as_array().unwrap() {
                    let mut fields =
                        vec![req("by", Ty::OneOf(&["signal", "listed", "path", "size"]))];
                    match reason["by"].as_str() {
                        Some("signal") => fields.push(req("signal", Ty::OneOf(SIGNAL_IDS))),
                        Some("path") => fields.extend([
                            req("rule", Ty::NonEmptyStr),
                            req("source", Ty::OneOf(&["built-in", "base", "working"])),
                            req("path", Ty::NonEmptyStr),
                        ]),
                        Some("size") => fields.extend([
                            req("rule", Ty::OneOf(&["files", "modules"])),
                            req("count", Ty::Count),
                            req("source", Ty::OneOf(&["built-in", "base", "working"])),
                        ]),
                        _ => {}
                    }
                    check_fields(reason, &fields, "expect.reasons[]")?;
                }
            }
            Ok(())
        },
    },
    Spec {
        file: "evidence/mirror-branch.jsonl",
        id_prefix: "mirror-branch.",
        fields: &[req("branch", Ty::NonEmptyStr), req("expect", Ty::Bool)],
        check: |_| Ok(()),
    },
    Spec {
        file: "test-first/fixture-marker.jsonl",
        id_prefix: "fixture-marker.",
        fields: &[
            req("output", Ty::StrList),
            req("expect", Ty::OneOf(&["refuse", "pass"])),
        ],
        check: |_| Ok(()),
    },
    Spec {
        file: "packs/test-results-reuse.jsonl",
        id_prefix: "test-results-reuse.",
        fields: &[
            // Whether CI runs the broad tests, so results carry across trees.
            req("ci", Ty::Bool),
            // The change since the first passing build: one path and its new text.
            opt("change", Ty::Obj),
            req("expect", Ty::Obj),
        ],
        check: |v| {
            if let Some(change) = v.get("change") {
                check_fields(
                    change,
                    &[req("path", Ty::NonEmptyStr), req("text", Ty::Str)],
                    "change",
                )?;
            }
            check_fields(
                &v["expect"],
                &[req("packages", Ty::StrList), req("reusedBeta", Ty::Bool)],
                "expect",
            )?;
            for package in v["expect"]["packages"].as_array().unwrap() {
                check_type(package, Ty::OneOf(&["alpha", "beta", "gamma"]))?;
            }
            if v["ci"] == false
                && v["expect"]["packages"]
                    .as_array()
                    .is_none_or(|packages| packages.len() != 2)
            {
                return Err("a local moved-tree vector runs every selected package".into());
            }
            Ok(())
        },
    },
    Spec {
        file: "packs/static-base.jsonl",
        id_prefix: "static-base.",
        fields: &[
            // The output of the failed static check on the branch and on the run base.
            req("branch", Ty::StrList),
            req("base", Ty::StrList),
            // The folders that each command ran from, as the output names them.
            opt("branchRoot", Ty::NonEmptyStr),
            opt("baseRoot", Ty::NonEmptyStr),
            // `base`: the branch fails only as the base does; `new`: the change can cause it.
            req("expect", Ty::OneOf(&["base", "new"])),
        ],
        check: |_| Ok(()),
    },
    Spec {
        file: "packs/failed-first.jsonl",
        id_prefix: "failed-first.",
        fields: &[
            // The command of a failed-test record and the failed tests it names.
            req("command", Ty::NonEmptyStr),
            req("tests", Ty::StrList),
            // The failed tests by Cargo target, when the pack names them with a target.
            opt("targets", Ty::List),
            // The step of the record; `build` when absent.
            opt("step", Ty::NonEmptyStr),
            // The tests that failed at test-first.
            opt("before", Ty::StrList),
            // `retry`: a rerun command runs only the named tests first; `none`: no rerun.
            req("expect", Ty::OneOf(&["retry", "none"])),
            opt("rerun", Ty::NonEmptyStr),
        ],
        check: |v| {
            if (v["expect"] == "retry") != v.get("rerun").is_some() {
                return Err("a retry vector names `rerun` and a none vector does not".into());
            }
            if let Some(targets) = v.get("targets") {
                let Some(items) = targets.as_array() else {
                    return Err("targets must be a list".into());
                };
                for item in items {
                    if item.get("target").and_then(|v| v.as_str()).is_none()
                        || item.get("name").and_then(|v| v.as_str()).is_none()
                        || item.as_object().is_some_and(|object| object.len() != 2)
                    {
                        return Err(
                            "each target entry names exactly `target` and `name` strings".into(),
                        );
                    }
                }
            }
            Ok(())
        },
    },
    Spec {
        file: "test-first/test-timeout.jsonl",
        id_prefix: "test-timeout.",
        fields: &[
            req("output", Ty::StrList),
            // The failed tests that count as timed out, in output order.
            req("timedOut", Ty::StrList),
            // The function names in the run's changed test files. With them the case
            // also pins the `test-first` judgment of the output.
            opt("runTests", Ty::StrList),
            // The `test-first` judgment: proof, or the cause of the refusal.
            opt(
                "expect",
                Ty::OneOf(&["pass", "test-timed-out", "environment-timed-out"]),
            ),
            // Text that the refusal message and next action include, or do not include.
            opt("messageIncludes", Ty::StrList),
            opt("nextIncludes", Ty::StrList),
            opt("nextExcludes", Ty::StrList),
        ],
        check: |v| {
            let judged = v.get("runTests").is_some();
            let refusal = matches!(
                v["expect"].as_str(),
                Some("test-timed-out" | "environment-timed-out")
            );
            let texts = ["messageIncludes", "nextIncludes", "nextExcludes"]
                .iter()
                .any(|field| v.get(field).is_some());
            if judged != v.get("expect").is_some() {
                Err("runTests and expect go together".into())
            } else if texts && !refusal {
                Err("refusal text needs an expect that refuses".into())
            } else {
                Ok(())
            }
        },
    },
    Spec {
        file: "test-first/pytest-outcome.jsonl",
        id_prefix: "pytest-outcome.",
        fields: &[
            // The output of the failed pytest command.
            req("output", Ty::StrList),
            // Its exit code.
            req("exit", Ty::Count),
            // The run's changed test files.
            req("runFiles", Ty::StrList),
            // The `test-first` judgment: proof, or the cause of the refusal.
            req(
                "expect",
                Ty::OneOf(&[
                    "pass",
                    "test-failed",
                    "test-failed-outside-run",
                    "test-timed-out",
                ]),
            ),
            // Text that the refusal message and next action include.
            opt("messageIncludes", Ty::StrList),
            opt("nextIncludes", Ty::StrList),
        ],
        check: |v| {
            let texts = ["messageIncludes", "nextIncludes"]
                .iter()
                .any(|field| v.get(field).is_some());
            if texts && v["expect"] == "pass" {
                Err("refusal text needs an expect that refuses".into())
            } else {
                Ok(())
            }
        },
    },
    Spec {
        file: "test-first/test-outside-run.jsonl",
        id_prefix: "test-outside-run.",
        fields: &[
            req("output", Ty::StrList),
            // The function names in the run's changed test files.
            req("runTests", Ty::StrList),
            // The names of the run's standalone test modules.
            opt("modules", Ty::StrList),
            // The `test-first` judgment: proof, or the cause of the refusal.
            req("expect", Ty::OneOf(&["pass", "test-failed-outside-run"])),
            // Text that the refusal message and next action include.
            opt("messageIncludes", Ty::StrList),
            opt("nextIncludes", Ty::StrList),
        ],
        check: |v| {
            let texts = ["messageIncludes", "nextIncludes"]
                .iter()
                .any(|field| v.get(field).is_some());
            if texts && v["expect"] == "pass" {
                Err("refusal text needs an expect that refuses".into())
            } else {
                Ok(())
            }
        },
    },
    Spec {
        file: "test-first/test-data.jsonl",
        id_prefix: "test-data.",
        fields: &[
            // The whole `.adlc/config.json` at the run base.
            req("config", Ty::Obj),
            req("expect", Ty::OneOf(&["valid", "invalid"])),
            // Paths that are test data under a valid config.
            opt("covered", Ty::StrList),
            // Paths that are not test data under a valid config.
            opt("notCovered", Ty::StrList),
            // Paths that a glob matches but that are not test data, such as a protected
            // schema. `test-first` refuses a change to one, and the change lands at `build`.
            opt("atBuild", Ty::StrList),
            // Paths that are test files by `test.files` under a valid config.
            opt("tests", Ty::StrList),
            // Paths that are not test files by `test.files` under a valid config.
            opt("notTests", Ty::StrList),
        ],
        check: |v| {
            let lists = ["covered", "notCovered", "atBuild", "tests", "notTests"]
                .iter()
                .any(|field| v.get(field).is_some());
            match (v["expect"].as_str(), lists) {
                (Some("invalid"), true) => Err(
                    "an invalid config lists no covered, notCovered, atBuild, tests or notTests paths"
                        .into(),
                ),
                (Some("valid"), false) => Err(
                    "a valid config lists covered, notCovered, atBuild, tests or notTests paths"
                        .into(),
                ),
                _ => Ok(()),
            }
        },
    },
    Spec {
        file: "packs/test-results.jsonl",
        id_prefix: "test-results.",
        fields: &[
            req("format", Ty::OneOf(&["junit", "tap", "libtest-json"])),
            req("frozen", Ty::StrList),
            // The lines of the results file. Absent: the command wrote no file.
            opt("results", Ty::StrList),
            // `pre-existing`: the file exists before the command runs.
            // `symlink`: the results path is a symlink to the results.
            opt("setup", Ty::OneOf(&["pre-existing", "symlink"])),
            req("expect", Ty::OneOf(&["pass", "refuse"])),
            // Text that the refusal must contain.
            opt("reason", Ty::NonEmptyStr),
        ],
        check: |v| {
            if v.get("setup").is_some() && v.get("results").is_none() {
                return Err("a setup vector needs results".into());
            }
            if (v["expect"] == "refuse") != v.get("reason").is_some() {
                return Err("a refuse vector names its reason, and only a refuse vector".into());
            }
            Ok(())
        },
    },
    Spec {
        file: "packs/runner-results.jsonl",
        id_prefix: "runner-results.",
        fields: &[
            req("format", Ty::OneOf(&["jest-json", "junit-file", "go-json"])),
            // The text of each file of the repository, by path. A `go-json` vector needs the
            // `go.mod` file and the test files that declare the tests of its results.
            opt("files", Ty::Obj),
            // The folder where the runner ran, from the `folderOption` of its form, such as
            // `backend` for `go -C backend test`. Absent: the repository root.
            opt("dir", Ty::NonEmptyStr),
            // The frozen test files that the one test command covers.
            req("frozen", Ty::StrList),
            // The frozen test files that hold a skip or focus marker themselves.
            opt("marked", Ty::StrList),
            // The frozen text of each marked file, by path.
            opt("texts", Ty::Obj),
            // The lines of the results file. Absent: the runner wrote no file.
            opt("results", Ty::StrList),
            // `older`: the time of the file is before the start of the command.
            // `symlink`: the results path is a symlink to the results.
            opt("setup", Ty::OneOf(&["older", "symlink"])),
            req("expect", Ty::OneOf(&["pass", "refuse"])),
            // Text that the refusal must contain.
            opt("reason", Ty::NonEmptyStr),
        ],
        check: |v| {
            if v.get("setup").is_some() && v.get("results").is_none() {
                return Err("a setup vector needs results".into());
            }
            if (v["expect"] == "refuse") != v.get("reason").is_some() {
                return Err("a refuse vector names its reason, and only a refuse vector".into());
            }
            let texts = v.get("texts").and_then(|texts| texts.as_object());
            for text in texts.into_iter().flat_map(|texts| texts.values()) {
                check_type(text, Ty::NonEmptyStr)?;
            }
            for path in v["marked"].as_array().into_iter().flatten() {
                let path = path.as_str().unwrap_or_default();
                if !texts.is_some_and(|texts| texts.contains_key(path)) {
                    return Err(format!(
                        "`texts` holds no frozen text of the marked file {path}"
                    ));
                }
            }
            Ok(())
        },
    },
    Spec {
        file: "evidence/scrub.jsonl",
        id_prefix: "scrub.",
        fields: &[
            req("input", Ty::StrList),
            req("output", Ty::StrList),
            opt("known", Ty::List),
        ],
        check: |v| {
            for parts in v["known"].as_array().into_iter().flatten() {
                check_type(parts, Ty::StrList)?;
            }
            Ok(())
        },
    },
    Spec {
        file: "evidence/findings.jsonl",
        id_prefix: "findings.",
        fields: &[
            // A fingerprint's id and bucket.
            opt("fingerprint", Ty::Obj),
            opt("expectBucket", Ty::NonEmptyStr),
            opt("expectId", Ty::NonEmptyStr),
            // The record rules of the `findings` evidence entry.
            opt("record", Ty::Obj),
            opt("valid", Ty::Bool),
            // The clusters of `learn report` over a window of runs.
            opt("runs", Ty::List),
            opt("clusters", Ty::StrList),
            opt("noisy", Ty::StrList),
            opt("belowThreshold", Ty::Count),
            // The check of a review finding from the advice findings of the lint report.
            opt("finding", Ty::Obj),
            opt("advice", Ty::List),
            opt("expectCheck", Ty::NonEmptyStrOrNull),
        ],
        check: |v| {
            let has = |names: &[&str]| names.iter().all(|name| v.get(*name).is_some());
            let none = |names: &[&str]| names.iter().all(|name| v.get(*name).is_none());
            let id = ["fingerprint", "expectBucket", "expectId"];
            let record = ["record", "valid"];
            let runs = ["runs", "clusters", "noisy", "belowThreshold"];
            let check = ["finding", "advice", "expectCheck"];
            let groups = [&id[..], &record[..], &runs[..], &check[..]];
            let shapes = groups.iter().enumerate().filter(|(at, group)| {
                has(group)
                    && groups
                        .iter()
                        .enumerate()
                        .all(|(other, names)| other == *at || none(names))
            });
            if shapes.count() != 1 {
                return Err("a vector has exactly one of: fingerprint with expectBucket and expectId; record with valid; runs with clusters, noisy and belowThreshold; finding with advice and expectCheck".into());
            }
            if let Some(finding) = v.get("finding") {
                check_fields(
                    finding,
                    &[req("path", Ty::NonEmptyStr), req("line", Ty::Count)],
                    "finding",
                )?;
            }
            for advice in v["advice"].as_array().into_iter().flatten() {
                check_fields(
                    advice,
                    &[
                        req("rule", Ty::NonEmptyStr),
                        req("path", Ty::NonEmptyStr),
                        req("line", Ty::Count),
                    ],
                    "advice[]",
                )?;
            }
            if let Some(fingerprint) = v.get("fingerprint") {
                check_fields(
                    fingerprint,
                    &[
                        req("kind", Ty::OneOf(&["review", "mutation-survivor"])),
                        req("category", Ty::NonEmptyStr),
                        req("path", Ty::NonEmptyStr),
                        // A built-in advice rule `<pack>/<rule>`, or `null`.
                        req("check", Ty::NonEmptyStrOrNull),
                        // Folders that hold a package manifest.
                        opt("packages", Ty::StrList),
                    ],
                    "fingerprint",
                )?;
            }
            for run in v["runs"].as_array().into_iter().flatten() {
                check_fields(
                    run,
                    &[
                        req("ticket", Ty::NonEmptyStr),
                        req("issue", Ty::NonEmptyStr),
                        req("fingerprints", Ty::List),
                    ],
                    "runs[]",
                )?;
            }
            Ok(())
        },
    },
    Spec {
        file: "learn/learned.jsonl",
        id_prefix: "learned.",
        fields: &[
            // Shown clusters and the ledger of the default branch, as `form:category:scope`.
            opt("clusters", Ty::List),
            opt("ledger", Ty::StrList),
            // The clusters without a learning, and those the opt-in gate holds, as
            // `category:bucket`.
            opt("unlearned", Ty::StrList),
            opt("gated", Ty::StrList),
            // The text of a base `.adlc/config.json` and the gate it sets.
            opt("config", Ty::Str),
            opt("gate", Ty::OneOf(&["off", "high", "refuse"])),
            // A window of runs. With `recurrence`, the rate of the window. With `learning`
            // and `expect`, the rate of one learning before and after.
            opt("runs", Ty::List),
            opt("recurrence", Ty::Obj),
            opt("learning", Ty::Obj),
            opt("expect", Ty::Obj),
        ],
        check: |v| {
            let has = |names: &[&str]| names.iter().all(|name| v.get(*name).is_some());
            let none = |names: &[&str]| names.iter().all(|name| v.get(*name).is_none());
            let groups: [&[&str]; 4] = [
                &["clusters", "ledger", "unlearned", "gated"],
                &["config", "gate"],
                &["runs", "recurrence"],
                &["runs", "learning", "expect"],
            ];
            let all = [
                "clusters",
                "ledger",
                "unlearned",
                "gated",
                "config",
                "gate",
                "runs",
                "recurrence",
                "learning",
                "expect",
            ];
            let shapes = groups.iter().filter(|group| {
                has(group)
                    && none(
                        &all.iter()
                            .copied()
                            .filter(|name| !group.contains(name))
                            .collect::<Vec<_>>(),
                    )
            });
            if shapes.count() != 1 {
                return Err("a vector has exactly one of: clusters with ledger, unlearned and gated; config with gate; runs with recurrence; runs with learning and expect".into());
            }
            for cluster in v["clusters"].as_array().into_iter().flatten() {
                check_fields(
                    cluster,
                    &[
                        req("kind", Ty::OneOf(&["review", "mutation-survivor"])),
                        req("category", Ty::NonEmptyStr),
                        req("bucket", Ty::NonEmptyStr),
                        // The fingerprint check, when the cluster has one.
                        opt("check", Ty::NonEmptyStr),
                        opt(
                            "severity",
                            Ty::OneOf(&["low", "medium", "high", "critical"]),
                        ),
                    ],
                    "clusters[]",
                )?;
            }
            for run in v["runs"].as_array().into_iter().flatten() {
                check_fields(
                    run,
                    &[
                        req("issue", Ty::NonEmptyStr),
                        req("fingerprints", Ty::List),
                        // Whether the certified commit held the learning.
                        opt("learned", Ty::Bool),
                        // The same run this many times, each with its own ticket.
                        opt("times", Ty::Count),
                    ],
                    "runs[]",
                )?;
                for fp in run["fingerprints"].as_array().into_iter().flatten() {
                    check_fields(
                        fp,
                        &[
                            req("category", Ty::NonEmptyStr),
                            req("bucket", Ty::NonEmptyStr),
                            req("outcome", Ty::OneOf(&["confirmed", "refuted", "survived"])),
                            opt(
                                "severity",
                                Ty::OneOf(&["low", "medium", "high", "critical"]),
                            ),
                        ],
                        "fingerprints[]",
                    )?;
                }
            }
            if let Some(learning) = v.get("learning") {
                check_fields(
                    learning,
                    &[
                        req(
                            "form",
                            Ty::OneOf(&["review-rule", "agents-note", "lint-rule", "skill"]),
                        ),
                        req("category", Ty::NonEmptyStr),
                        req("scope", Ty::NonEmptyStr),
                        req("recurringRuns", Ty::Count),
                        req("windowRuns", Ty::Count),
                    ],
                    "learning",
                )?;
            }
            Ok(())
        },
    },
    Spec {
        file: "learn/retire.jsonl",
        id_prefix: "retire.",
        fields: &[
            // A base config text and the `learn.retire` settings it sets, or `refuse`.
            opt("config", Ty::Str),
            opt("settings", Ty::Obj),
            opt("refuse", Ty::Bool),
            // Newest first, whether each run that held a learning recurred, and the verdict.
            opt("recurred", Ty::List),
            opt("quietRuns", Ty::Count),
            opt("decayed", Ty::Bool),
            // Ledger lines, and the active learnings as `category:scope`, or `refuse`.
            opt("ledger", Ty::List),
            opt("active", Ty::StrList),
            // A learning, the text of its target file (absent: no file) and where it stands.
            opt(
                "form",
                Ty::OneOf(&["review-rule", "lint-rule", "agents-note", "skill"]),
            ),
            opt("category", Ty::NonEmptyStr),
            opt("scope", Ty::NonEmptyStr),
            // The check of a lint rule.
            opt("check", Ty::NonEmptyStr),
            // `{id}`, `{start}`, `{end}`, `{lint}` (the lint rule section) and `{skill}` (the skill
            // file) are filled in, then the first `replace` pair is swapped once.
            opt("target", Ty::Str),
            opt("replace", Ty::StrList),
            opt("located", Ty::OneOf(&["intact", "edited", "gone"])),
        ],
        check: |v| {
            let has = |name: &str| v.get(name).is_some();
            let shapes = [
                has("config") && (has("settings") != (v["refuse"] == true)),
                has("recurred") && has("quietRuns") && has("decayed"),
                has("ledger") && (has("active") != (v["refuse"] == true)),
                has("form") && has("category") && has("scope") && has("located"),
            ];
            if shapes.iter().filter(|shape| **shape).count() != 1 {
                return Err("a vector has exactly one of: config with settings or refuse; recurred with quietRuns and decayed; ledger with active or refuse; form, category, scope and located".into());
            }
            if v.get("refuse").is_some_and(|refuse| refuse != true) {
                return Err("refuse is true when present".into());
            }
            if v["recurred"]
                .as_array()
                .into_iter()
                .flatten()
                .any(|r| !r.is_boolean())
            {
                return Err("recurred holds booleans".into());
            }
            for line in v["ledger"].as_array().into_iter().flatten() {
                match (line.get("learn"), line.get("retire")) {
                    (Some(learn), None) => check_fields(
                        learn,
                        &[
                            req("form", Ty::OneOf(&["review-rule", "agents-note", "skill"])),
                            req("category", Ty::NonEmptyStr),
                            req("scope", Ty::NonEmptyStr),
                        ],
                        "ledger[].learn",
                    )?,
                    (None, Some(retire)) => check_fields(
                        retire,
                        &[
                            req("category", Ty::NonEmptyStr),
                            req("scope", Ty::NonEmptyStr),
                            req("reason", Ty::NonEmptyStr),
                            req("heldRuns", Ty::Count),
                            req("quietRuns", Ty::Count),
                        ],
                        "ledger[].retire",
                    )?,
                    _ => return Err("a ledger line has exactly one of learn and retire".into()),
                }
            }
            Ok(())
        },
    },
    Spec {
        file: "learn/export.jsonl",
        id_prefix: "export.",
        fields: &[
            // Ledger lines, each learning with where its target stands, and the export:
            // `form:category:scope:text` for each exported learning, the counts, `retired` and
            // `notHeld`.
            opt("ledger", Ty::List),
            opt("exported", Ty::StrList),
            opt("counts", Ty::Obj),
            opt("retired", Ty::Count),
            opt("notHeld", Ty::Count),
            // A one-learning document that ADLC builds, one change to it, and the answer
            // of the schema check. `set` is a JSON pointer and a value; `remove` is a JSON
            // pointer; `duplicate` repeats the learning.
            opt("learning", Ty::Obj),
            opt("set", Ty::List),
            opt("remove", Ty::NonEmptyStr),
            opt("duplicate", Ty::Bool),
            opt("expect", Ty::OneOf(&["pass", "reject"])),
            opt(
                "reason",
                Ty::OneOf(&[
                    "shape",
                    "schema",
                    "base",
                    "tool",
                    "category",
                    "scope",
                    "check",
                    "fingerprint",
                    "id",
                    "target",
                    "baseline",
                    "order",
                    "counts",
                ]),
            ),
        ],
        check: |v| {
            let has = |name: &str| v.get(name).is_some();
            let build = ["ledger", "exported", "counts", "retired", "notHeld"];
            let schema = ["learning", "expect"];
            let shapes = [
                build.iter().all(|name| has(name)) && !schema.iter().any(|name| has(name)),
                schema.iter().all(|name| has(name)) && !build.iter().any(|name| has(name)),
            ];
            if shapes.iter().filter(|shape| **shape).count() != 1 {
                return Err("a vector has exactly one of: ledger with exported, counts, retired and notHeld; learning with expect".into());
            }
            if has("ledger") && (has("set") || has("remove") || has("duplicate")) {
                return Err("set, remove and duplicate go with learning".into());
            }
            if has("reason") != (v["expect"] == "reject") {
                return Err("a reject vector names its reason, and only a reject vector".into());
            }
            if [has("set"), has("remove"), v["duplicate"] == true]
                .iter()
                .filter(|change| **change)
                .count()
                > 1
            {
                return Err("a vector makes at most one change".into());
            }
            if v["set"]
                .as_array()
                .is_some_and(|set| set.len() != 2 || !set[0].is_string())
            {
                return Err("set is a JSON pointer and a value".into());
            }
            for line in v["ledger"].as_array().into_iter().flatten() {
                match (line.get("learn"), line.get("retire")) {
                    (Some(learn), None) => check_fields(
                        learn,
                        &[
                            req(
                                "form",
                                Ty::OneOf(&["review-rule", "lint-rule", "agents-note", "skill"]),
                            ),
                            req("category", Ty::NonEmptyStr),
                            req("scope", Ty::NonEmptyStr),
                            opt("check", Ty::NonEmptyStr),
                            req("located", Ty::OneOf(&["intact", "edited", "gone"])),
                        ],
                        "ledger[].learn",
                    )?,
                    (None, Some(retire)) => check_fields(
                        retire,
                        &[
                            req("category", Ty::NonEmptyStr),
                            req("scope", Ty::NonEmptyStr),
                        ],
                        "ledger[].retire",
                    )?,
                    _ => return Err("a ledger line has exactly one of learn and retire".into()),
                }
            }
            if let Some(learning) = v.get("learning") {
                check_fields(
                    learning,
                    &[
                        req(
                            "form",
                            Ty::OneOf(&["review-rule", "lint-rule", "agents-note", "skill"]),
                        ),
                        req("category", Ty::NonEmptyStr),
                        req("scope", Ty::NonEmptyStr),
                        opt("check", Ty::NonEmptyStr),
                    ],
                    "learning",
                )?;
            }
            Ok(())
        },
    },
    Spec {
        file: "learn/ci.jsonl",
        id_prefix: "ci.",
        fields: &[
            // A learn workflow and the answer of its safety check.
            req("workflow", Ty::NonEmptyStr),
            req("expect", Ty::OneOf(&["pass", "reject"])),
            opt(
                "reason",
                Ty::OneOf(&[
                    "trigger",
                    "permissions",
                    "unpinned",
                    "run-interpolation",
                    "token",
                    "credentials",
                    "bounds",
                    "signing",
                    "structure",
                    "unsigned",
                ]),
            ),
        ],
        check: |v| {
            if v.get("reason").is_some() != (v["expect"] == "reject") {
                return Err("a reject vector names its reason, and only a reject vector".into());
            }
            Ok(())
        },
    },
    Spec {
        file: "learn/propose.jsonl",
        id_prefix: "propose.",
        fields: &[
            // A field of a learning and whether its schema admits it.
            opt("field", Ty::OneOf(&["category", "bucket", "check"])),
            opt("value", Ty::Str),
            opt("valid", Ty::Bool),
            // A generated text and the sanitizer's answer.
            opt("profile", Ty::OneOf(&["prose", "diff", "lint"])),
            opt("text", Ty::Str),
            opt("expect", Ty::OneOf(&["pass", "reject"])),
            opt(
                "reason",
                Ty::OneOf(&[
                    "length",
                    "control",
                    "url",
                    "command",
                    "markup",
                    "agent-instruction",
                    "secret",
                ]),
            ),
            // The candidates of a window of approved runs, as `form:category:scope`.
            opt("runs", Ty::List),
            opt("candidates", Ty::StrList), // The approvers that the host counts from a pull request's reviews.
            opt("author", Ty::NonEmptyStr),
            opt("reviews", Ty::List),
            opt("expectApprovers", Ty::Count),
        ],
        check: |v| {
            let has = |names: &[&str]| names.iter().all(|name| v.get(*name).is_some());
            let none = |names: &[&str]| names.iter().all(|name| v.get(*name).is_none());
            let field = ["field", "value", "valid"];
            let text = ["profile", "text", "expect"];
            let runs = ["runs", "candidates"];
            let approvals = ["author", "reviews", "expectApprovers"];
            let groups = [&field[..], &text[..], &runs[..], &approvals[..]];
            let shapes = groups.iter().enumerate().filter(|(at, group)| {
                has(group)
                    && groups
                        .iter()
                        .enumerate()
                        .all(|(other, names)| other == *at || none(names))
            });
            if shapes.count() != 1 {
                return Err("a vector has exactly one of: field with value and valid; profile with text and expect; runs with candidates; author with reviews and expectApprovers".into());
            }
            for review in v["reviews"].as_array().into_iter().flatten() {
                check_fields(
                    review,
                    &[
                        req("login", Ty::NonEmptyStr),
                        req("type", Ty::OneOf(&["User", "Bot", "Organization"])),
                        req(
                            "state",
                            Ty::OneOf(&[
                                "APPROVED",
                                "CHANGES_REQUESTED",
                                "DISMISSED",
                                "COMMENTED",
                                "PENDING",
                            ]),
                        ),
                    ],
                    "reviews[]",
                )?;
            }
            if v.get("reason").is_some() != (v["expect"] == "reject") {
                return Err("a reject vector names its reason, and only a reject vector".into());
            }
            for run in v["runs"].as_array().into_iter().flatten() {
                check_fields(
                    run,
                    &[
                        req("ticket", Ty::NonEmptyStr),
                        req("issue", Ty::NonEmptyStr),
                        req("approvers", Ty::Count),
                        req("fingerprints", Ty::List),
                    ],
                    "runs[]",
                )?;
                for fp in run["fingerprints"].as_array().into_iter().flatten() {
                    // A fingerprint without a kind is a review fingerprint. A mutation survivor
                    // has no check and no severity.
                    if fp["kind"] == "mutation-survivor" {
                        check_fields(
                            fp,
                            &[
                                req("kind", Ty::OneOf(&["mutation-survivor"])),
                                req("category", Ty::NonEmptyStr),
                                req("bucket", Ty::NonEmptyStr),
                                req("outcome", Ty::OneOf(&["survived"])),
                            ],
                            "runs[].fingerprints[]",
                        )?;
                        continue;
                    }
                    check_fields(
                        fp,
                        &[
                            opt("kind", Ty::OneOf(&["review"])),
                            req("category", Ty::NonEmptyStr),
                            req("bucket", Ty::NonEmptyStr),
                            // The fingerprint check, when the fingerprint has one.
                            opt("check", Ty::NonEmptyStr),
                            req("outcome", Ty::OneOf(&["confirmed", "refuted"])),
                            req(
                                "severity",
                                Ty::OneOf(&["low", "medium", "high", "critical"]),
                            ),
                        ],
                        "runs[].fingerprints[]",
                    )?;
                }
            }
            Ok(())
        },
    },
    Spec {
        file: "evidence/statements.jsonl",
        id_prefix: "statements.",
        fields: &[
            req("ticket", Ty::NonEmptyStr),
            req("statements", Ty::StrList),
            opt("head", Ty::Obj),
            opt("usageFixture", Ty::Obj),
            opt("chainTip", Ty::OneOf(&["closed", "incomplete"])),
            req(
                "expect",
                Ty::OneOf(&[
                    "valid",
                    "not-canonical",
                    "wrong-type",
                    "wrong-ticket",
                    "broken-chain",
                    "closing-not-last",
                    "bad-subject",
                    "wrong-subject",
                    "bad-result",
                    "mixed-eval-chain",
                    "bad-waiver",
                    "bad-feedback-round",
                    "bad-resolution",
                    "bad-base-move",
                    "newer-writer",
                ]),
            ),
        ],
        check: |v| {
            if let Some(head) = v.get("head") {
                check_fields(
                    head,
                    &[
                        req("gitCommit", Ty::NonEmptyStr),
                        req("gitTree", Ty::NonEmptyStr),
                        opt("patchId", Ty::NonEmptyStr),
                    ],
                    "head",
                )?;
            }
            if let Some(fixture) = v.get("usageFixture") {
                check_fields(
                    fixture,
                    &[
                        req("ref", Ty::OneOf(&["present-empty"])),
                        req(
                            "expect",
                            Ty::OneOf(&["usage-missing", "usage-mismatch", "error"]),
                        ),
                    ],
                    "usageFixture",
                )?;
                if v["statements"].as_array().is_none_or(|s| s.len() != 1) {
                    return Err("usageFixture needs exactly one statement".into());
                }
            }
            Ok(())
        },
    },
    Spec {
        file: "signing/approval-digest.jsonl",
        id_prefix: "signing.approval-digest.",
        fields: &[
            req("schema", Ty::OneOf(&["adlc.approval/2", "adlc.approval/3"])),
            opt("tests", Ty::Obj),
            // What the description records for each evidence check, for outcomes 1, 2 and on.
            opt("evidence", Ty::StrList),
            // The practice sections of the spec, as `[heading, text]` pairs in the order of the
            // spec (contract §4, "Practice sections").
            opt("practices", Ty::List),
            // The `## Quality repairs` section of a retroactive spec, when present.
            opt("qualityRepairs", Ty::NonEmptyStr),
            req("expect", Ty::NonEmptyStr),
        ],
        check: |v| {
            if v["practices"].as_array().is_some_and(|list| {
                list.iter().any(|pair| {
                    !pair
                        .as_array()
                        .is_some_and(|pair| pair.len() == 2 && pair.iter().all(Value::is_string))
                })
            }) {
                return Err("practices holds [heading, text] pairs of strings".into());
            }
            let tests = &v["tests"];
            if !tests.is_null()
                && (!tests["required"].is_boolean()
                    || !(tests["skipReason"].is_null() || tests["skipReason"].is_string()))
            {
                return Err("tests needs a bool required and a null or string skipReason".into());
            }
            if !v["expect"]
                .as_str()
                .is_some_and(|d| d.starts_with("sha256:"))
            {
                return Err("expect must be a sha256: digest".into());
            }
            Ok(())
        },
    },
    Spec {
        file: "signing/approval-evidence.jsonl",
        id_prefix: "signing.approval-evidence.",
        fields: &[
            // Entries of `{name, digest}`. A digest of `$v3`, `$v2` or `$checks`
            // stands for the sample plan's schema 3 or schema 2 digest, or its
            // checks digest.
            req("evidence", Ty::List),
            // Whether the approval time is before the schema 3 cutoff.
            req("beforeCutoff", Ty::Bool),
            req(
                "expect",
                Ty::OneOf(&["covers", "not-covered", "newer-schema", "not-an-approval"]),
            ),
        ],
        check: |v| {
            for entry in v["evidence"].as_array().into_iter().flatten() {
                check_fields(
                    entry,
                    &[req("name", Ty::NonEmptyStr), req("digest", Ty::NonEmptyStr)],
                    "evidence[]",
                )?;
            }
            Ok(())
        },
    },
    Spec {
        file: "signing/remote-decision.jsonl",
        id_prefix: "signing.remote-decision.",
        fields: &[
            req("decision", Ty::Obj),
            req("expected", Ty::Obj),
            opt("seen", Ty::StrList),
            opt("signature", Ty::Str),
            req("expect", Ty::Obj),
        ],
        check: |v| {
            check_fields(
                &v["expected"],
                &[
                    opt("repository", Ty::Str),
                    req("run", Ty::NonEmptyStr),
                    req(
                        "action",
                        Ty::OneOf(&[
                            "approve",
                            "stop",
                            "archive",
                            "reopen",
                            "answer",
                            "update-core",
                            "delegate",
                            "countersign",
                        ]),
                    ),
                    opt("question", Ty::Str),
                    opt("plan", Ty::Str),
                    opt("checks", Ty::Str),
                    // The signal ids that the plan approval records.
                    opt("signals", Ty::StrList),
                    opt("commit", Ty::Str),
                    opt("round", Ty::Count),
                    opt("items", Ty::StrList),
                    opt("generation", Ty::Str),
                    opt("answers", Ty::Count),
                    opt("options", Ty::StrList),
                    // The Rust target of the machine that would install an update-core.
                    opt("target", Ty::NonEmptyStr),
                    req("at", Ty::NonEmptyStr),
                ],
                "expected",
            )?;
            check_fields(
                &v["expect"],
                &[
                    opt("bound", Ty::Bool),
                    opt(
                        "error",
                        Ty::OneOf(&[
                            "remote-invalid",
                            "remote-key",
                            "remote-repository",
                            "remote-run",
                            "remote-action",
                            "remote-question",
                            "remote-plan",
                            "remote-checks",
                            "remote-signals",
                            "remote-commit",
                            "remote-round",
                            "remote-item",
                            "remote-generation",
                            "remote-answer",
                            "remote-target",
                            "remote-binary",
                            "remote-expired",
                            "remote-not-yet",
                            "remote-used",
                        ]),
                    ),
                ],
                "expect",
            )?;
            if v["expect"].get("bound").is_some() == v["expect"].get("error").is_some() {
                return Err("expect exactly one of bound or error".into());
            }
            Ok(())
        },
    },
    Spec {
        file: "signing/local-signature.jsonl",
        id_prefix: "signing.local.",
        fields: &[
            req("format", Ty::OneOf(&["sha1", "sha256"])),
            req("headers", Ty::Str),
            req("expect", Ty::OneOf(&["signature-shaped", "no-signature"])),
        ],
        check: |_| Ok(()),
    },
    Spec {
        file: "signing/delegated-signer.jsonl",
        id_prefix: "signing.delegated.",
        fields: &[
            req("domain", Ty::Str),
            req("verification", Ty::Obj),
            req("step", Ty::NonEmptyStr),
            req("actor", Ty::Str),
            opt(
                "source",
                Ty::OneOf(&["terminal", "chat", "remote", "prompt"]),
            ),
            req("time", Ty::Str),
            // The checker's own clock.
            req("now", Ty::Str),
            // The run's delegation. Absent: there is none.
            opt("delegation", Ty::Obj),
            // The public key that signed the statement. Absent: the delegated key.
            opt("signedBy", Ty::NonEmptyStr),
            // The trusted base's config and organisation policy, as JSON objects. A file
            // that sets `signing.delegatedSigners` to `off` turns the delegation off.
            opt("baseConfig", Ty::Obj),
            opt("policy", Ty::Obj),
            opt("allowExpress", Ty::Bool),
            opt("allowPolicy", Ty::Bool),
            opt("allowPolicyWaiver", Ty::Bool),
            opt("allowLeader", Ty::Bool),
            req(
                "expect",
                Ty::OneOf(&[
                    "certified",
                    "evidence-only",
                    "unsigned",
                    "eval",
                    "config-error",
                ]),
            ),
            opt("reason", Ty::NonEmptyStr),
        ],
        check: |v| {
            if v.get("delegation").is_some() {
                check_fields(
                    &v["delegation"],
                    &[
                        req("key", Ty::NonEmptyStr),
                        req("expires", Ty::NonEmptyStr),
                        // The issue time of the owner's `delegate` decision. Absent for a
                        // delegation in a remote plan approval.
                        opt("from", Ty::NonEmptyStr),
                    ],
                    "delegation",
                )?;
            }
            check_fields(
                &v["verification"],
                &[
                    req("sha", Ty::NonEmptyStr),
                    req("verified", Ty::Bool),
                    req("reason", Ty::NonEmptyStr),
                    req("committer_email", Ty::Str),
                ],
                "verification",
            )
        },
    },
    Spec {
        file: "signing/identity.jsonl",
        id_prefix: "signing.",
        fields: &[
            req("domain", Ty::Str),
            req("verification", Ty::Obj),
            req("step", Ty::NonEmptyStr),
            req("actor", Ty::Str),
            opt("allowExpress", Ty::Bool),
            opt("allowPolicy", Ty::Bool),
            opt("allowPolicyWaiver", Ty::Bool),
            opt("allowLeader", Ty::Bool),
            req(
                "expect",
                Ty::OneOf(&[
                    "certified",
                    "evidence-only",
                    "unsigned",
                    "eval",
                    "config-error",
                ]),
            ),
        ],
        check: |v| {
            check_fields(
                &v["verification"],
                &[
                    req("sha", Ty::NonEmptyStr),
                    req("verified", Ty::Bool),
                    req("reason", Ty::NonEmptyStr),
                    req("committer_email", Ty::Str),
                ],
                "verification",
            )
        },
    },
    Spec {
        file: "signals/retract.jsonl",
        id_prefix: "retract.",
        fields: &[
            req("kind", Ty::OneOf(&["retract"])),
            opt("step", Ty::NonEmptyStr),
            req("signals", Ty::List),
            req("retractions", Ty::List),
            opt("earlier", Ty::List),
            opt("raised", Ty::StrList),
            opt("chainSignals", Ty::StrList),
            req("expect", Ty::Obj),
        ],
        check: check_retractions,
    },
    Spec {
        file: "signals/why.jsonl",
        id_prefix: "why.",
        fields: &[
            req("kind", Ty::OneOf(&["why"])),
            req("signal", Ty::OneOf(SIGNAL_IDS)),
            req("present", Ty::Bool),
            req("steps", Ty::StrList),
            req("notRun", Ty::List),
            req("available", Ty::StrList),
            req("expect", Ty::Obj),
        ],
        check: |v| {
            for item in v["notRun"].as_array().unwrap() {
                check_fields(
                    item,
                    &[req("step", Ty::NonEmptyStr), req("reason", Ty::NonEmptyStr)],
                    "notRun[]",
                )?;
            }
            check_fields(
                &v["expect"],
                &[req("steps", Ty::List), opt("reviewers", Ty::StrList)],
                "expect",
            )?;
            for item in v["expect"]["steps"].as_array().unwrap() {
                check_fields(
                    item,
                    &[
                        req("step", Ty::NonEmptyStr),
                        req("state", Ty::OneOf(&["in-run", "not-run", "would-add"])),
                        opt("reason", Ty::NonEmptyStr),
                    ],
                    "steps[]",
                )?;
                if (item["state"] == "not-run") != item.get("reason").is_some() {
                    return Err("only not-run steps need a reason".into());
                }
            }
            Ok(())
        },
    },
    Spec {
        file: "signals/rules.jsonl",
        id_prefix: "signals.",
        fields: &[
            req(
                "phase",
                Ty::OneOf(&["request", "plan", "diff", "wide", "scope", "spec", "scan"]),
            ),
            opt("request", Ty::Str),
            // The whole text of a plan's `spec.md`, for the `spec` phase.
            opt("spec", Ty::Str),
            opt("scope", Ty::StrList),
            opt("tracked", Ty::StrList),
            // For the `scan` phase: the diff from the run base to the recorded head of a retroactive
            // run, as a list of files like `files`. A `scan` without it is a run with new work.
            opt("recorded", Ty::List),
            opt("config", Ty::Obj),
            opt("baseConfig", Ty::Obj),
            opt("baseConfigUnreadable", Ty::Bool),
            // The `files.paths` and `files.registries` globs of the packs' practices, one list for
            // each read of the packs: the run base, then the head.
            opt("proofGlobs", Ty::List),
            opt("questions", Ty::StrList),
            opt("plannerSignals", Ty::StrList),
            opt("chainSignals", Ty::StrList),
            opt("files", Ty::List),
            opt("baseLinks", Ty::List),
            opt("baseRuleImports", Ty::StrList),
            opt("basePaths", Ty::StrList),
            opt("judge", Ty::Obj),
            opt("judgeRoute", Ty::OneOf(&["harness", "none"])),
            opt("harnessReply", Ty::Str),
            opt("scopeFiles", Ty::Obj),
            opt("scopeUnreadable", Ty::Str),
            opt("tests", Ty::StrList),
            opt("manifests", Ty::StrList),
            opt("manifestsUnreadable", Ty::Bool),
            req("expect", Ty::Obj),
        ],
        check: check_signal_rules,
    },
    Spec {
        file: "signals/practices.jsonl",
        id_prefix: "practices.",
        fields: &[
            req(
                "phase",
                Ty::OneOf(&["request", "scope", "spec", "diff", "signals"]),
            ),
            req("rules", Ty::List),
            opt("request", Ty::Str),
            opt("spec", Ty::Str),
            opt("scope", Ty::StrList),
            opt("tracked", Ty::StrList),
            opt("files", Ty::List),
            // Built-in signal ids that the run holds, for the `signals` phase.
            opt("present", Ty::StrList),
            opt("judgeRoute", Ty::OneOf(&["harness", "none"])),
            opt("harnessReply", Ty::Str),
            req("expect", Ty::Obj),
        ],
        check: check_practices,
    },
    Spec {
        file: "signals/gates.jsonl",
        id_prefix: "gates.",
        fields: &[
            opt("repository", Ty::Obj),
            opt("organisation", Ty::Obj),
            // The changed paths that `githubApproval` is read for.
            opt("changed", Ty::StrList),
            req("expect", Ty::Obj),
        ],
        check: |v| {
            check_fields(
                &v["expect"],
                &[
                    opt("configured", Ty::Bool),
                    opt("level", Ty::OneOf(&["strict", "standard", "autonomous"])),
                    opt("values", Ty::Obj),
                    opt("remoteApprovalRequired", Ty::Bool),
                    opt("ownerCountersignRequired", Ty::Bool),
                    opt("promptApprovalAllowed", Ty::Bool),
                    opt("proxyAnswersAllowed", Ty::Bool),
                    opt("chatApprovalAllowed", Ty::Bool),
                    opt("leaderAnswersAllowed", Ty::Bool),
                    opt("githubApproval", Ty::Bool),
                    opt("error", Ty::OneOf(&["config-invalid"])),
                ],
                "expect",
            )?;
            let table =
                v["expect"].get("values").is_some() || v["expect"].get("githubApproval").is_some();
            if v["expect"].get("error").is_some() == table {
                return Err("expect either error, or values or githubApproval".into());
            }
            Ok(())
        },
    },
    Spec {
        file: "signals/grants.jsonl",
        id_prefix: "grants.",
        fields: &[
            opt("repository", Ty::Obj),
            opt("organisation", Ty::Obj),
            opt("policyFile", Ty::Str),
            opt("grant", Ty::Obj),
            opt("gate", Ty::Str),
            opt("changed", Ty::StrList),
            opt("binding", Ty::Obj),
            opt("signature", Ty::Str),
            opt("question", Ty::Str),
            opt("answer", Ty::Str),
            opt("signals", Ty::StrList),
            opt("notRun", Ty::Obj),
            req("expect", Ty::Obj),
        ],
        check: |v| {
            if let Some(not_run) = v.get("notRun") {
                check_fields(
                    not_run,
                    &[req("step", Ty::Str), req("reason", Ty::Str)],
                    "notRun",
                )?;
            }
            if (v.get("answer").is_some() || v.get("signals").is_some())
                && v.get("question").is_none()
            {
                return Err("answer and signals need question".into());
            }
            check_fields(
                &v["expect"],
                &[
                    opt("waiverGate", Ty::OneOf(&["waiver", "waiverNotBuilt"])),
                    opt("settles", Ty::OneOf(&["rules", "grant", "person"])),
                    opt("approver", Ty::OneOf(&["rules", "model", "person"])),
                    opt("bound", Ty::Bool),
                    opt(
                        "error",
                        Ty::OneOf(&[
                            "config-invalid",
                            "grant-invalid",
                            "grant-request",
                            "grant-expired",
                            "grant-not-yet",
                            "grant-lifetime",
                            "grant-unknown-repository",
                            "grant-repository",
                            "grant-key",
                        ]),
                    ),
                ],
                "expect",
            )?;
            let answers = ["error", "settles", "bound", "waiverGate"]
                .iter()
                .filter(|key| v["expect"].get(**key).is_some())
                .count();
            if answers != 1 {
                return Err("expect exactly one of error, settles, bound or waiverGate".into());
            }
            if v["expect"].get("waiverGate").is_some() != v.get("notRun").is_some() {
                return Err("a waiverGate vector needs notRun, and notRun needs waiverGate".into());
            }
            if v["expect"].get("approver").is_some() && v["expect"].get("settles").is_none() {
                return Err("an approver vector also needs settles".into());
            }
            if v["expect"].get("settles").is_some() && v.get("gate").is_none() {
                return Err("a settles vector needs gate".into());
            }
            Ok(())
        },
    },
    Spec {
        file: "packs/test-modules.jsonl",
        id_prefix: "test-modules.",
        fields: &[
            req("path", Ty::NonEmptyStr),
            opt("before", Ty::StrList),
            req("source", Ty::StrList),
            req(
                "expect",
                Ty::OneOf(&["modules", "unparsed", "no-rule", "change", "frozen"]),
            ),
            opt("modules", Ty::StrList),
            opt("digest", Ty::NonEmptyStr),
            opt("frozen", Ty::OneOf(&["kept", "changed"])),
            // Other files of the tree at the freeze and now, by path, as lists of lines.
            // `null` is a file that cannot be read.
            opt("beforeFiles", Ty::Obj),
            opt("files", Ty::Obj),
            opt(
                "change",
                Ty::OneOf(&["tests", "code", "unchanged", "none", "unparsed"]),
            ),
            // Whether the inline test modules changed, code around them or not: what
            // `build` counts as a changed test when test-first is off.
            opt("modulesChanged", Ty::Bool),
        ],
        check: |v| {
            let expect = v["expect"].as_str().unwrap();
            let has = |name: &str| v.get(name).is_some();
            if (expect == "modules") != (has("modules") && has("digest")) {
                return Err("modules and digest belong to expect `modules` only".into());
            }
            if (expect == "change") != has("change") {
                return Err("change belongs to expect `change` only".into());
            }
            if (expect == "frozen") != has("frozen") {
                return Err("frozen belongs to expect `frozen` only".into());
            }
            if expect == "frozen" && !has("before") {
                return Err("expect `frozen` needs before".into());
            }
            if has("before") && expect != "change" && expect != "frozen" {
                return Err("before belongs to expect `change` and `frozen` only".into());
            }
            if (has("beforeFiles") || has("files")) && expect != "frozen" {
                return Err("beforeFiles and files belong to expect `frozen` only".into());
            }
            for key in ["beforeFiles", "files"] {
                for (path, lines) in v.get(key).and_then(Value::as_object).into_iter().flatten() {
                    // `null` is a file that cannot be read.
                    let lines = lines.is_null()
                        || lines
                            .as_array()
                            .is_some_and(|lines| lines.iter().all(Value::is_string));
                    if path.is_empty() || !lines {
                        return Err(format!("{key} maps each path to a list of lines or null"));
                    }
                }
            }
            Ok(())
        },
    },
    Spec {
        file: "packs/manual-checks.jsonl",
        id_prefix: "manual-checks.",
        fields: &[
            // The `packs.external` entries of the base config.
            req("external", Ty::List),
            // Files of the base commit, by path.
            req("base", Ty::Obj),
            // The `scope` entries of the run's ticket.
            req("planned", Ty::StrList),
            // Paths that the run changed since its base.
            req("changed", Ty::StrList),
            req("phase", Ty::OneOf(&["plan-approval", "after-plan"])),
            req("expect", Ty::Obj),
        ],
        check: |v| {
            for text in v["base"].as_object().into_iter().flatten().map(|(_, t)| t) {
                check_type(text, Ty::Str)?;
            }
            if v["phase"] == "plan-approval" && !v["changed"].as_array().is_some_and(Vec::is_empty)
            {
                return Err(
                    "a plan-approval vector changes no path: the run has only its plan".into(),
                );
            }
            check_fields(&v["expect"], &[req("checks", Ty::List)], "expect")?;
            for check in v["expect"]["checks"].as_array().into_iter().flatten() {
                check_fields(
                    check,
                    &[req("rule", Ty::NonEmptyStr), req("check", Ty::NonEmptyStr)],
                    "expect.checks[]",
                )?;
            }
            Ok(())
        },
    },
    Spec {
        file: "packs/external-packs.jsonl",
        id_prefix: "external-packs.",
        fields: &[
            req("config", Ty::Obj),
            req("base", Ty::Obj),
            opt("basePadTo", Ty::Obj),
            opt("baseSymlinks", Ty::Obj),
            opt("branch", Ty::Obj),
            opt("worktree", Ty::Obj),
            req("expect", Ty::Obj),
        ],
        check: |v| {
            for key in ["base", "baseSymlinks", "branch", "worktree"] {
                for text in v[key].as_object().into_iter().flatten().map(|(_, t)| t) {
                    check_type(text, Ty::Str)?;
                }
            }
            for size in v["basePadTo"]
                .as_object()
                .into_iter()
                .flatten()
                .map(|(_, n)| n)
            {
                check_type(size, Ty::Count)?;
            }
            let expect = &v["expect"];
            check_fields(
                expect,
                &[
                    opt("packs", Ty::List),
                    opt("evidence", Ty::List),
                    opt("refused", Ty::NonEmptyStr),
                ],
                "expect",
            )?;
            if expect.get("refused").is_some() == expect.get("packs").is_some() {
                return Err("expect needs either refused or packs".into());
            }
            for pack in expect["packs"].as_array().into_iter().flatten() {
                check_fields(
                    pack,
                    &[
                        req("id", Ty::NonEmptyStr),
                        req("state", Ty::OneOf(&["active", "refused"])),
                        opt("version", Ty::NonEmptyStr),
                        opt("digest", Ty::NonEmptyStr),
                        opt("reason", Ty::NonEmptyStr),
                    ],
                    "expect.packs[]",
                )?;
                let active = pack["state"] == "active";
                if active != (pack.get("digest").is_some() && pack.get("version").is_some())
                    || active == pack.get("reason").is_some()
                {
                    return Err(
                        "an active pack needs version and digest; a refused pack needs reason"
                            .into(),
                    );
                }
            }
            for record in expect["evidence"].as_array().into_iter().flatten() {
                if record["schema"] != "adlc.rule-pack/1" || record["source"] != "external" {
                    return Err(
                        "evidence records need schema adlc.rule-pack/1 and source external".into(),
                    );
                }
            }
            Ok(())
        },
    },
    Spec {
        file: "packs/done-when.jsonl",
        id_prefix: "done-when.",
        fields: &[
            req("command", Ty::NonEmptyStr),
            opt("exit", Ty::Count),
            opt("stop", Ty::OneOf(&["timeout", "signal"])),
            req("output", Ty::Str),
            opt("complete", Ty::Bool),
            req(
                "expect",
                Ty::OneOf(&["passes-ran", "passes-vacuous", "fails", "no-verdict"]),
            ),
            opt("messageIncludes", Ty::StrList),
            opt("nextIncludes", Ty::StrList),
        ],
        check: |v| {
            if v.get("exit").is_some() && v.get("stop").is_some() {
                return Err("a vector names either exit or stop, not both".into());
            }
            if (v.get("messageIncludes").is_some() || v.get("nextIncludes").is_some())
                && v["expect"] != "passes-vacuous"
            {
                return Err("only a passes-vacuous vector pins the refusal text".into());
            }
            Ok(())
        },
    },
    Spec {
        file: "packs/pack-policy.jsonl",
        id_prefix: "pack-policy.",
        fields: &[
            // The root .adlc/config.json of the run base. Without it, the base has none.
            opt("config", Ty::Obj),
            // Other files of the run base, by path: the policy file, nested configs, packs.
            req("base", Ty::Obj),
            opt("baseSymlinks", Ty::Obj),
            req("expect", Ty::Obj),
        ],
        check: |v| {
            for key in ["base", "baseSymlinks"] {
                for text in v[key].as_object().into_iter().flatten().map(|(_, t)| t) {
                    check_type(text, Ty::Str)?;
                }
            }
            let expect = &v["expect"];
            check_fields(
                expect,
                &[
                    opt("packs", Ty::StrList),
                    opt("external", Ty::List),
                    opt("refused", Ty::NonEmptyStr),
                ],
                "expect",
            )?;
            if expect.get("refused").is_some() == expect.get("packs").is_some()
                || (expect.get("refused").is_some() && expect.get("external").is_some())
            {
                return Err(
                    "expect needs either refused, or packs and an optional external".into(),
                );
            }
            for pack in expect["external"].as_array().into_iter().flatten() {
                check_fields(
                    pack,
                    &[
                        req("id", Ty::NonEmptyStr),
                        req("path", Ty::NonEmptyStr),
                        req("paths", Ty::StrList),
                        req("state", Ty::OneOf(&["active", "refused"])),
                    ],
                    "expect.external[]",
                )?;
            }
            Ok(())
        },
    },
    Spec {
        file: "packs/rule-packs.jsonl",
        id_prefix: "rule-packs.",
        fields: &[
            opt("config", Ty::Obj),
            opt("configText", Ty::Str),
            opt("shape", Ty::Obj),
            req("expect", Ty::Obj),
        ],
        check: |v| {
            if v.get("config").is_some() && v.get("configText").is_some() {
                return Err("set at most one of config and configText".into());
            }
            check_rule_pack_result(&v["expect"], "expect")?;
            match v.get("shape") {
                Some(shape) => check_rule_pack_result(shape, "shape"),
                None => Ok(()),
            }
        },
    },
    Spec {
        file: "packs/lint-core.jsonl",
        id_prefix: "lint-core.",
        fields: &[
            // The `.adlc/config.json` whose `packs` the run uses. Without it, the recommended set.
            opt("config", Ty::Obj),
            // The changed files, every line changed: `{path, text}`.
            req("files", Ty::List),
            // Every finding, sorted by path, line and rule.
            req("expect", Ty::List),
            // Text that the `static-checks` refusal of these findings holds, and text it lacks.
            opt("refusalIncludes", Ty::StrList),
            opt("refusalExcludes", Ty::StrList),
        ],
        check: |v| {
            let refusal = v.get("refusalIncludes").is_some() || v.get("refusalExcludes").is_some();
            if v["section"] != "11.3" || !(v["issue"] == 218 || (refusal && v["issue"] == 2419)) {
                return Err(
                    "lint core vectors name section 11.3 and issue 218, or issue 2419 with a refusal"
                        .into(),
                );
            }
            if refusal && v["expect"].as_array().is_none_or(Vec::is_empty) {
                return Err("a refusal needs at least one expected finding".into());
            }
            let files = v["files"].as_array().unwrap();
            if files.is_empty() {
                return Err("files needs at least one file".into());
            }
            for file in files {
                check_fields(
                    file,
                    &[req("path", Ty::NonEmptyStr), req("text", Ty::LintText)],
                    "files[]",
                )?;
            }
            for expected in v["expect"].as_array().unwrap() {
                check_fields(
                    expected,
                    &[
                        req("path", Ty::NonEmptyStr),
                        req("line", Ty::Count),
                        req("rule", Ty::NonEmptyStr),
                    ],
                    "expect[]",
                )?;
                if expected["line"].as_u64() == Some(0) {
                    return Err("line counts from 1".into());
                }
            }
            Ok(())
        },
    },
    Spec {
        file: "packs/visual-check.jsonl",
        id_prefix: "visual-check.",
        fields: &[
            req("kind", Ty::OneOf(&["compare", "ladder"])),
            // compare: the synthetic images of each side, one per retake.
            opt("base", Ty::List),
            opt("head", Ty::List),
            opt("tolerance", Ty::Obj),
            opt("masks", Ty::List),
            // compare: retakes of each side; the default is the longer side.
            opt("retakes", Ty::Count),
            // ladder: packs.visual-check and the tree.
            opt("settings", Ty::Obj),
            opt("files", Ty::StrList),
            opt("changed", Ty::StrList),
            // ladder: packs.visual-check that only the branch holds. It never applies.
            opt("working", Ty::Obj),
            req("expect", Ty::Obj),
        ],
        check: check_visual_check_vector,
    },
    Spec {
        file: "packs/file-reconcile.jsonl",
        id_prefix: "file-reconcile.",
        fields: &[
            // `files.paths` and `files.registries` of the practice.
            opt("files", Ty::Obj),
            // The records of the plan: `{id, action, target, path?}`.
            opt("records", Ty::List),
            // The changed files as `A <path>`, `M <path>` or `D <path>`.
            opt("changed", Ty::StrList),
            // The inventories of the run base and the head, as `[id, path, digit]`. ADLC
            // turns the digit into `sha256:` and 64 of that digit.
            opt("inventory", Ty::Obj),
            // The text of an inventory file, for a case that reads it.
            opt("inventoryText", Ty::Str),
            req("expect", Ty::Obj),
        ],
        check: |v| {
            if v.get("inventoryText").is_some() {
                if ["files", "records", "changed", "inventory"]
                    .iter()
                    .any(|key| v.get(key).is_some())
                {
                    return Err("an inventoryText case has no other input".into());
                }
                // `invalid` is a part of the reason of the one item that the parse sets aside.
                check_fields(
                    &v["expect"],
                    &[
                        opt("items", Ty::Count),
                        opt("invalid", Ty::NonEmptyStr),
                        opt("error", Ty::NonEmptyStr),
                    ],
                    "expect",
                )?;
                if v["expect"].get("items").is_some() == v["expect"].get("error").is_some() {
                    return Err("expect items or error, not both and not neither".into());
                }
                if v["expect"].get("invalid").is_some() && v["expect"].get("items").is_none() {
                    return Err("expect invalid goes with items".into());
                }
                return Ok(());
            }
            for key in ["files", "records", "changed"] {
                if v.get(key).is_none() {
                    return Err(format!("a case without inventoryText needs {key}"));
                }
            }
            // `stops`: the errors of invalid items that a record names. `warnings`: the warnings
            // of the invalid items that no record names. Both are empty when left out.
            check_fields(
                &v["expect"],
                &[
                    req("problems", Ty::StrList),
                    opt("stops", Ty::StrList),
                    opt("warnings", Ty::StrList),
                ],
                "expect",
            )?;
            check_fields(
                &v["files"],
                &[opt("paths", Ty::StrList), opt("registries", Ty::StrList)],
                "files",
            )?;
            for record in v["records"].as_array().unwrap() {
                check_fields(
                    record,
                    &[
                        req("id", Ty::NonEmptyStr),
                        req("action", Ty::NonEmptyStr),
                        opt("target", Ty::NonEmptyStr),
                        opt("path", Ty::NonEmptyStr),
                    ],
                    "record",
                )?;
                if record.get("target").is_none() && record.get("path").is_none() {
                    return Err("record needs a target or a path".into());
                }
            }
            for change in v["changed"].as_array().unwrap() {
                let text = change.as_str().unwrap();
                if !(text.starts_with("A ") || text.starts_with("M ") || text.starts_with("D ")) {
                    return Err(format!("changed {text:?} starts with `A `, `M ` or `D `"));
                }
            }
            if let Some(inventory) = v.get("inventory") {
                // A side is a list of items, or the text of an inventory file whose items the
                // parse reads, invalid ones included.
                let keys: Vec<&str> = inventory
                    .as_object()
                    .map(|object| object.keys().map(String::as_str).collect())
                    .unwrap_or_default();
                if keys != ["base", "head"] {
                    return Err("inventory has exactly the keys base and head".into());
                }
                for side in ["base", "head"] {
                    let list = match &inventory[side] {
                        Value::String(_) => continue,
                        Value::Array(list) => list,
                        _ => {
                            return Err(format!(
                                "inventory {side} is a list of items or the text of a file"
                            ));
                        }
                    };
                    for item in list {
                        let ok = item.as_array().is_some_and(|item| {
                            item.len() == 3
                                && item.iter().all(Value::is_string)
                                && item[2].as_str().is_some_and(|d| {
                                    d.len() == 1
                                        && d.bytes().all(|b| {
                                            b.is_ascii_hexdigit() && !b.is_ascii_uppercase()
                                        })
                                })
                        });
                        if !ok {
                            return Err("an item is [id, path, one lower-case hex digit]".into());
                        }
                    }
                }
            }
            Ok(())
        },
    },
    Spec {
        file: "packs/practice-records.jsonl",
        id_prefix: "practice-records.",
        fields: &[req("practiceRecords", Ty::Obj), req("expect", Ty::Obj)],
        check: |v| {
            let expect = &v["expect"];
            check_fields(
                expect,
                &[
                    opt("error", Ty::NonEmptyStr),
                    opt("section", Ty::Str),
                    opt("added", Ty::StrList),
                    opt("extra", Ty::StrList),
                ],
                "expect",
            )?;
            if expect.get("error").is_some() {
                if ["section", "added", "extra"]
                    .iter()
                    .any(|key| expect.get(key).is_some())
                {
                    return Err("expect error or section and targets, not both".into());
                }
            } else if ["section", "added", "extra"]
                .iter()
                .any(|key| expect.get(key).is_none())
            {
                return Err("expect needs section, added and extra, or an error".into());
            }
            Ok(())
        },
    },
    Spec {
        file: "packs/measure-verdict.jsonl",
        id_prefix: "measure-verdict.",
        fields: &[
            // The `measure` object of a practice. Only its rule keys are read.
            req("rules", Ty::Obj),
            // Targets that the run named, so that coverage can miss one.
            opt("targets", Ty::StrList),
            // Targets that records create.
            opt("added", Ty::StrList),
            // `--set key=value` entries, applied in order.
            opt("set", Ty::StrList),
            // Each trial: `base` and `head`, as a list of observations, `{"file": text}` or
            // `{"missing": reason}`.
            req("trials", Ty::List),
            req("expect", Ty::Obj),
        ],
        check: check_measure_verdict_vector,
    },
    Spec {
        file: "packs/measure-judgment.jsonl",
        id_prefix: "measure-judgment.",
        fields: &[
            // `decide`: apply a reply to candidates. `holds`: whether a stored judgment still
            // answers. `candidates`: which targets of an entry may be judged.
            req("kind", Ty::NonEmptyStr),
            opt("candidates", Ty::StrList),
            opt("reply", Ty::Str),
            // `holds`: the stored judgment, `{status, candidates, dropped: [{target, blob}],
            // base, criterion}`, and the run base and the criterion text of now.
            opt("stored", Ty::Obj),
            opt("base", Ty::NonEmptyStr),
            opt("criterion", Ty::NonEmptyStr),
            opt("blobs", Ty::Obj),
            // `candidates`: the `measure.targets` entries, and the change.
            opt("entries", Ty::List),
            opt("changed", Ty::StrList),
            opt("deleted", Ty::StrList),
            opt("addedFiles", Ty::StrList),
            opt("added", Ty::StrList),
            opt("extra", Ty::StrList),
            req("expect", Ty::Obj),
        ],
        check: |v| {
            if !matches!(v["kind"].as_str(), Some("decide" | "holds" | "candidates")) {
                return Err("kind is `decide`, `holds` or `candidates`".into());
            }
            Ok(())
        },
    },
    Spec {
        file: "packs/measure-check.jsonl",
        id_prefix: "measure-check.",
        fields: &[
            // The `measure` object of the base pack's practice. Only its rule keys are read.
            req("rules", Ty::Obj),
            // The `measure.targets` entries: `{paths, exclude, run}`.
            opt("entries", Ty::List),
            // The paths that differ between the record's base and head.
            opt("changed", Ty::StrList),
            // The changed paths that the later commit deletes. They are in `changed` too.
            opt("deleted", Ty::StrList),
            // The changed paths that the change adds (a rename that changed the file included).
            opt("addedFiles", Ty::StrList),
            // The targets of `create` records, and of `reuse` and `update` records.
            opt("added", Ty::StrList),
            opt("extra", Ty::StrList),
            // The stored replies of the judgments, by entry index, as text.
            opt("replies", Ty::Obj),
            // The Git object id of each path at the record's tree.
            opt("blobs", Ty::Obj),
            // The record `adlc.measure/1`: only `targets` and `verdict` are read.
            req("record", Ty::Obj),
            // The result files by `<side>-<trial>`: a list of observations.
            req("results", Ty::Obj),
            req("expect", Ty::Obj),
        ],
        check: |v| {
            check_fields(
                &v["expect"],
                &[opt("ok", Ty::Bool), opt("mismatch", Ty::NonEmptyStr)],
                "expect",
            )?;
            if v["expect"].as_object().unwrap().len() != 1 {
                return Err("expect has `ok` or `mismatch`".into());
            }
            Ok(())
        },
    },
    Spec {
        file: "signals/approval.jsonl",
        id_prefix: "approval.",
        fields: &[
            req("signals", Ty::StrList),
            req("approved", Ty::StrList),
            // The run's schedule when the signals arrive, its open step and the step table.
            opt("schedule", Ty::StrList),
            opt("open", Ty::Count),
            opt("available", Ty::StrList),
            // The number of practices with a `plan` section whose signal arrives with these
            // signals, after a passing approval (contract §5, "A late practice"). One or more
            // amend the schedule once.
            opt("latePractices", Ty::Count),
            req("expect", Ty::Obj),
        ],
        check: |v| {
            check_signal_ids(&v["signals"])?;
            check_signal_ids(&v["approved"])?;
            if v.get("latePractices").is_some() && v.get("schedule").is_none() {
                return Err("latePractices comes with a schedule".into());
            }
            let scheduled = ["schedule", "open", "available"].map(|key| v.get(key).is_some());
            if scheduled.iter().any(|&set| set) != scheduled.iter().all(|&set| set) {
                return Err("schedule, open and available come together".into());
            }
            check_fields(
                &v["expect"],
                &[req("notApproved", Ty::StrList), opt("steps", Ty::StrList)],
                "expect",
            )?;
            if v["expect"].get("steps").is_some() != scheduled[0] {
                return Err("expect.steps comes with a schedule".into());
            }
            check_signal_ids(&v["expect"]["notApproved"])
        },
    },
    Spec {
        file: "signals/steps.jsonl",
        id_prefix: "steps.",
        fields: &[
            req("signals", Ty::StrList),
            req("available", Ty::StrList),
            opt("bounded", Ty::Bool),
            opt("afterBuild", Ty::Bool),
            opt(
                "previousSize",
                Ty::OneOf(&[
                    "quick", "light", "full", "deep", "small", "minimal", "bounded", "standard",
                ]),
            ),
            opt("diffFacts", Ty::Obj),
            opt("round", Ty::Obj),
            req("expect", Ty::Obj),
        ],
        check: |v| {
            check_signal_ids(&v["signals"])?;
            if let Some(round) = v.get("round") {
                check_fields(
                    round,
                    &[
                        req("held", Ty::StrList),
                        opt("signals", Ty::StrList),
                        opt("carriedSignals", Ty::StrList),
                        opt("carriedReviewers", Ty::StrList),
                        opt("prSignals", Ty::StrList),
                        opt("priorReviewers", Ty::StrList),
                        opt("priorRealSecondOpinion", Ty::Bool),
                        opt("fixReviewers", Ty::StrList),
                        opt("bounded", Ty::Bool),
                    ],
                    "round",
                )?;
                for key in ["signals", "carriedSignals", "prSignals"] {
                    if round.get(key).is_some() {
                        check_signal_ids(&round[key])?;
                    }
                }
                if v.get("bounded").is_some() && round.get("bounded").is_some() {
                    return Err("round.bounded and bounded cannot both be set".into());
                }
            }
            if let Some(facts) = v.get("diffFacts") {
                if v.get("bounded").is_some() {
                    return Err("diffFacts and bounded cannot both be set".into());
                }
                check_fields(
                    facts,
                    &[
                        req("files", Ty::List),
                        req("tests", Ty::StrList),
                        req("manifests", Ty::StrList),
                        opt("basePaths", Ty::StrList),
                        opt("config", Ty::Obj),
                        opt("baseConfig", Ty::Obj),
                        // The organisation policy that the base config names, for its
                        // `signals.levels.cap` (§12, "Organisation cap").
                        opt("policyConfig", Ty::Obj),
                    ],
                    "diffFacts",
                )?;
                for file in facts["files"].as_array().unwrap() {
                    check_fields(
                        file,
                        &[
                            req("path", Ty::NonEmptyStr),
                            req("status", Ty::OneOf(&["A", "M", "D"])),
                            opt("old", Ty::Str),
                            opt("new", Ty::Str),
                        ],
                        "diffFacts.files[]",
                    )?;
                    if (file["status"] != "A" && !file["old"].is_string())
                        || (file["status"] != "D" && !file["new"].is_string())
                    {
                        return Err("diffFacts file needs the text on each present side".into());
                    }
                }
            }
            check_fields(
                &v["expect"],
                &[
                    req("steps", Ty::StrList),
                    req("notRun", Ty::List),
                    req("size", Ty::OneOf(&["quick", "light", "full", "deep"])),
                    opt("reviewers", Ty::StrList),
                    opt("diffCounts", Ty::Obj),
                    // The level with the repository floor that raised it, or null.
                    opt("levelRule", Ty::NonEmptyStrOrNull),
                    opt("roundWork", Ty::Obj),
                ],
                "expect",
            )?;
            if let Some(work) = v["expect"].get("roundWork") {
                if v.get("round").is_none() {
                    return Err("expect.roundWork needs round".into());
                }
                check_fields(
                    work,
                    &[
                        req("size", Ty::OneOf(&["quick", "light", "full", "deep"])),
                        req("reviewers", Ty::StrList),
                        req("second_opinion", Ty::OneOf(&["run", "round-scoped"])),
                        req("steps", Ty::List),
                        req("unexplained", Ty::StrList),
                    ],
                    "expect.roundWork",
                )?;
                for step in work["steps"].as_array().unwrap() {
                    check_fields(
                        step,
                        &[
                            req("id", Ty::NonEmptyStr),
                            req("work", Ty::OneOf(&["round", "record"])),
                            req(
                                "reason",
                                Ty::OneOf(&["round-scope", "carried", "pr-level", "unexplained"]),
                            ),
                        ],
                        "expect.roundWork.steps[]",
                    )?;
                }
            }
            if v["expect"].get("levelRule").is_some() && v.get("diffFacts").is_none() {
                return Err("expect.levelRule needs diffFacts".into());
            }
            if let Some(counts) = v["expect"].get("diffCounts") {
                if v.get("diffFacts").is_none() {
                    return Err("expect.diffCounts needs diffFacts".into());
                }
                check_fields(
                    counts,
                    &[
                        req("lines", Ty::Count),
                        req("files", Ty::Count),
                        req("modules", Ty::Count),
                    ],
                    "expect.diffCounts",
                )?;
            }
            for item in v["expect"]["notRun"].as_array().unwrap() {
                check_fields(
                    item,
                    &[req("step", Ty::NonEmptyStr), req("reason", Ty::NonEmptyStr)],
                    "notRun[]",
                )?;
            }
            Ok(())
        },
    },
    Spec {
        file: "signals/levels-exhaustive.jsonl",
        id_prefix: "levels-exhaustive.",
        fields: &[
            req(
                "rule",
                Ty::OneOf(&[
                    "not-below-previous",
                    "monotone-in-previous",
                    "bounded-never-raises",
                    "add-signal-level",
                    "add-signal-steps",
                    "add-signal-reviewers",
                ]),
            ),
            opt("bounded", Ty::Bool),
            opt("maxSignals", Ty::Count),
            req("expect", Ty::Obj),
            req("smallMaxSignals", Ty::Count),
            req("expectSmall", Ty::Obj),
        ],
        check: check_levels_exhaustive,
    },
    Spec {
        file: "path-rules/glob.jsonl",
        id_prefix: "glob.",
        fields: &[
            req("pattern", Ty::Str),
            req("path", Ty::Str),
            req("match", Ty::Bool),
        ],
        check: |_| Ok(()),
    },
    Spec {
        file: "path-rules/glob-exhaustive.jsonl",
        id_prefix: "glob-exhaustive.",
        fields: &[
            req("alphabet", Ty::NonEmptyStr),
            req("maxPattern", Ty::Count),
            req("maxPath", Ty::Count),
            req("expect", Ty::Obj),
            req("smallMaxPattern", Ty::Count),
            req("smallMaxPath", Ty::Count),
            req("expectSmall", Ty::Obj),
        ],
        check: check_glob_exhaustive,
    },
    Spec {
        file: "path-rules/tool-before.jsonl",
        id_prefix: "tool-before.",
        fields: &[
            opt("evalFolders", Ty::StrList),
            req("context", Ty::Obj),
            req("request", Ty::Obj),
            req("expect", Ty::Obj),
            opt("fixture", Ty::Obj),
        ],
        check: check_tool_before,
    },
    Spec {
        file: "mutator/substitute.jsonl",
        id_prefix: "substitute.",
        fields: &[
            req("text", Ty::Str),
            req("substitute", Ty::Obj),
            req("expect", Ty::StrList),
        ],
        check: |v| {
            check_fields(
                &v["substitute"],
                &[
                    req("pattern", Ty::NonEmptyStr),
                    req("replacement", Ty::Str),
                    opt("all", Ty::Bool),
                ],
                "substitute",
            )
        },
    },
    Spec {
        file: "mutator/select.jsonl",
        id_prefix: "select.",
        fields: &[
            req("source", Ty::Str),
            opt("lines", Ty::Lines),
            opt("select", Ty::Obj),
            req("expect", Ty::StrList),
        ],
        check: |v| {
            if v["select"].is_null() {
                return Ok(());
            }
            // `null` removes a field of the pack's own select.
            let mut select = v["select"].clone();
            if let Some(fields) = select.as_object_mut() {
                fields.retain(|_, value| !value.is_null());
            }
            check_fields(
                &select,
                &[
                    opt("drop", Ty::StrList),
                    opt("twins", Ty::Obj),
                    opt("perLine", Ty::Bool),
                    opt("cap", Ty::Count),
                    opt("shadow", Ty::Bool),
                ],
                "select",
            )
        },
    },
    Spec {
        file: "mutator/switch-verdict.jsonl",
        id_prefix: "switch-verdict.",
        fields: &[req("observed", Ty::Obj), req("expect", Ty::Obj)],
        check: |v| {
            check_fields(
                &v["observed"],
                &[
                    req("complete", Ty::Bool),
                    req("units", Ty::Count),
                    opt(
                        "run",
                        Ty::OneOf(&["passed", "failed-baseline-test", "failed-other", "timeout"]),
                    ),
                    opt("failsAloneOn", Ty::Bool),
                    opt("passesAloneOff", Ty::Bool),
                    opt("cut", Ty::Bool),
                ],
                "observed",
            )?;
            check_fields(
                &v["expect"],
                &[
                    req(
                        "outcome",
                        Ty::OneOf(&["killed", "survived", "classic", "pending", "needs-run"]),
                    ),
                    opt("path", Ty::OneOf(&["switch", "switch-whole", "classic"])),
                    req("runs", Ty::StrList),
                ],
                "expect",
            )?;
            // Only a decided mutant has a path.
            let decided = !matches!(
                v["expect"]["outcome"].as_str(),
                Some("pending" | "needs-run")
            );
            if decided != v["expect"]["path"].is_string() {
                return Err("expect.path is present exactly for a decided mutant".into());
            }
            Ok(())
        },
    },
    Spec {
        file: TEST_REPO_FILE,
        id_prefix: "<pack>-test-repo.",
        fields: &[
            req("repo", Ty::NonEmptyStr),
            req("op", Ty::OneOf(&["run-tests", "mutate"])),
            req("testCommand", Ty::NonEmptyStr),
            opt("changed", Ty::List),
            req("expect", Ty::Obj),
        ],
        check: check_test_repo,
    },
    Spec {
        file: "mutator/related-unavailable.jsonl",
        id_prefix: "related-unavailable.",
        fields: &[
            // The scripts of each `package.json`, by folder. The empty folder is the top.
            req("packages", Ty::Obj),
            req("selected", Ty::NonEmptyStr),
            req("file", Ty::NonEmptyStr),
            // The reason that the summary prints, or `null` when the file has a related plan.
            req("expect", Ty::NonEmptyStrOrNull),
        ],
        check: |_| Ok(()),
    },
    Spec {
        file: "mutator/related-python.jsonl",
        id_prefix: "related-python.",
        fields: &[
            // The text of each file of the repository's run base, by path.
            req("files", Ty::Obj),
            req("selected", Ty::NonEmptyStr),
            req("file", Ty::NonEmptyStr),
            // The related command of the file, or `null` when its mutants run the selected command.
            req("command", Ty::NonEmptyStrOrNull),
            // The reason that the summary prints, or `null` when the file has a related command.
            req("reason", Ty::NonEmptyStrOrNull),
        ],
        check: |v| {
            if v["command"].is_null() == v["reason"].is_null() {
                return Err("a related-python vector has exactly one of command and reason".into());
            }
            Ok(())
        },
    },
    Spec {
        file: "packs/left-out-build.jsonl",
        id_prefix: "left-out-build.",
        fields: &[
            // The text of each file of the repository's run base, by path.
            req("files", Ty::Obj),
            req("selected", Ty::NonEmptyStr),
            // The changed files that the selected command covers.
            req("changed", Ty::StrList),
            // The command that `build` selects, or `null` when it asks an agent.
            req("command", Ty::NonEmptyStrOrNull),
            // The reason of the command, or a part of why `build` asks an agent.
            req("reason", Ty::NonEmptyStr),
        ],
        check: |_| Ok(()),
    },
    Spec {
        file: "packs/go-build-selection.jsonl",
        id_prefix: "go-build-selection.",
        fields: &[
            // The text of each file of the repository's run base, by path.
            req("files", Ty::Obj),
            req("selected", Ty::NonEmptyStr),
            // The changed files that the selected command covers.
            req("changed", Ty::StrList),
            // The command that `build` selects, or `null` when it asks an agent.
            req("command", Ty::NonEmptyStrOrNull),
            // The reason of the command, or a part of why `build` asks an agent.
            req("reason", Ty::NonEmptyStr),
        ],
        check: |_| Ok(()),
    },
    Spec {
        file: "packs/rust-build-selection.jsonl",
        id_prefix: "rust-build-selection.",
        fields: &[
            // The text of each file of the repository, by path.
            req("files", Ty::Obj),
            // The changed files.
            req("changed", Ty::StrList),
            // The command that `build` selects, or `null` when it asks an agent.
            req("command", Ty::NonEmptyStrOrNull),
            // Why the command runs every tested package, or `null`.
            req("everyPackage", Ty::NonEmptyStrOrNull),
            // A part of why `build` asks an agent, exactly when `command` is null.
            opt("why", Ty::NonEmptyStr),
        ],
        check: |v| {
            if v["command"].is_null() != v.get("why").is_some_and(|why| !why.is_null()) {
                return Err(
                    "a rust-build-selection vector has `why` exactly when `command` is null".into(),
                );
            }
            if v["command"].is_null() && !v["everyPackage"].is_null() {
                return Err(
                    "a rust-build-selection vector with no command has no everyPackage".into(),
                );
            }
            Ok(())
        },
    },
    Spec {
        file: "packs/auto-selection.jsonl",
        id_prefix: "auto-selection.",
        fields: &[
            // The text of each file of the repository's run base, by path.
            req("files", Ty::Obj),
            req("command", Ty::NonEmptyStr),
            req("runner", Ty::NonEmptyStrOrNull),
            // Whether the command already limits itself to the change (rule 7 of
            // "Scoped test commands"), by the same resolved form.
            req("limits", Ty::Bool),
        ],
        check: |v| {
            if let Some(runner) = v["runner"].as_str()
                && ![
                    "turbo",
                    "nx",
                    "lerna",
                    "changed-packages",
                    "vitest-changed",
                    "jest-changed",
                ]
                .contains(&runner)
            {
                return Err(format!(
                    "auto-selection runner {runner:?} is not an affected-style runner"
                ));
            }
            Ok(())
        },
    },
    Spec {
        file: "mutator/kill-evidence.jsonl",
        id_prefix: "kill-evidence.",
        fields: &[
            // The captured output of a failed mutant test run, one line per entry.
            req("report", Ty::StrList),
            // `killed`: the output is a reported test failure, so no syntaxCheck runs.
            // `no-report`: the outcome falls back to syntaxCheck.
            // `load-failure`: the tests did not load, so the run proves no kill.
            req(
                "expect",
                Ty::OneOf(&["killed", "no-report", "load-failure"]),
            ),
        ],
        check: |_| Ok(()),
    },
    Spec {
        file: "mutator/rust-fixture-mutants.jsonl",
        id_prefix: "rust-fixture-mutant.",
        fields: &[
            req("file", Ty::NonEmptyStr),
            req("line", Ty::Count),
            req("from", Ty::NonEmptyStr),
            req("to", Ty::Str),
            req("hollow", OUTCOME),
            req("strong", OUTCOME),
        ],
        check: |v| {
            if v["line"].as_u64() == Some(0) {
                return Err("line counts from 1".into());
            }
            Ok(())
        },
    },
    Spec {
        file: "adapter/serve.jsonl",
        id_prefix: "serve.",
        fields: &[
            req("exchange", Ty::List),
            opt("providerFixture", Ty::Bool),
            // ADLC runs under OpenChamber, which opens a fresh session without the owner.
            opt("openChamber", Ty::Bool),
        ],
        check: check_serve,
    },
    Spec {
        file: "adapter/worktree-direction.jsonl",
        id_prefix: "worktree-direction.",
        fields: &[
            req("request", Ty::Str),
            req("expect", Ty::OneOf(&["this-branch", "new", "unclear"])),
        ],
        check: |_| Ok(()),
    },
    Spec {
        file: "adapter/claude-code.jsonl",
        id_prefix: "claude-code.",
        fields: &[
            opt("binary", Ty::OneOf(&["missing"])),
            opt("setup", Ty::OneOf(&["open-run", "no-run"])),
            opt("files", Ty::Obj),
            req("steps", Ty::List),
        ],
        check: check_claude_code,
    },
    Spec {
        file: "adapter/claude-code-cwd.jsonl",
        id_prefix: "claude-code-cwd.",
        fields: &[
            opt("evalFolders", Ty::StrList),
            req("context", Ty::Obj),
            req("hook", Ty::Obj),
            req("expect", Ty::Obj),
        ],
        check: check_claude_code_cwd,
    },
    Spec {
        file: "adapter/claude-code-tools.jsonl",
        id_prefix: "claude-code-tools.",
        fields: &[
            opt("evalFolders", Ty::StrList),
            req("context", Ty::Obj),
            req("hook", Ty::Obj),
            req("expect", Ty::Obj),
        ],
        check: check_claude_code_cwd,
    },
    Spec {
        file: "adapter/session-learnings.jsonl",
        id_prefix: "session-learnings.",
        fields: &[
            // A default branch commit other than the fixed synthetic one.
            opt("base", Ty::Str),
            // Ledger lines as `{form, category, scope}`, or `{raw}` for a literal line.
            req("ledger", Ty::List),
            // Target files of the base. `{N}` stands for the id of ledger line N.
            req("files", Ty::Obj),
            req("expect", Ty::Obj),
        ],
        check: |v| {
            for line in v["ledger"].as_array().into_iter().flatten() {
                if line.get("raw").is_some() {
                    check_fields(line, &[req("raw", Ty::Str)], "ledger[]")?;
                } else {
                    check_fields(
                        line,
                        &[
                            req("form", Ty::OneOf(&["review-rule", "agents-note"])),
                            req("category", Ty::NonEmptyStr),
                            req("scope", Ty::NonEmptyStr),
                        ],
                        "ledger[]",
                    )?;
                }
            }
            if v["files"]
                .as_object()
                .is_some_and(|files| files.values().any(|text| !text.is_string()))
            {
                return Err("each file text is a string".into());
            }
            let expect = &v["expect"];
            if expect["summary"] == true {
                check_fields(
                    expect,
                    &[
                        req("summary", Ty::Bool),
                        req("shown", Ty::List),
                        req("more", Ty::Count),
                    ],
                    "expect",
                )?;
                if !expect["shown"]
                    .as_array()
                    .is_some_and(|shown| shown.iter().all(|n| n.as_u64().is_some()))
                {
                    return Err("expect.shown lists ledger line numbers".into());
                }
            } else {
                check_fields(expect, &[req("summary", Ty::Bool)], "expect")?;
            }
            Ok(())
        },
    },
    Spec {
        file: "adapter/binary-missing.jsonl",
        id_prefix: "binary-missing.",
        fields: &[
            req("target", Ty::OneOf(&["shim"])),
            opt(
                "setup",
                Ty::OneOf(&["open-run", "no-run", "unreadable-run", "no-repo"]),
            ),
            req("request", Ty::Obj),
            req("expect", Ty::Obj),
        ],
        check: |v| {
            check_request(&v["request"])?;
            check_fields(
                &v["expect"],
                &[
                    req("decision", DECISION),
                    opt("messageIncludes", Ty::StrList),
                ],
                "expect",
            )
        },
    },
];

fn check_signal_rules(v: &Value) -> Result<(), String> {
    if v.get("judgeRoute").is_some() && v.get("judge").is_some() {
        return Err("a judge route takes no judge".into());
    }
    if v.get("harnessReply").is_some() && v["judgeRoute"] != "harness" {
        return Err("harnessReply needs judgeRoute harness".into());
    }
    if (v.get("scopeFiles").is_some() || v.get("scopeUnreadable").is_some())
        && v["judgeRoute"] != "none"
    {
        return Err("scopeFiles and scopeUnreadable need judgeRoute none".into());
    }
    if v.get("scopeFiles").is_some() && v.get("scopeUnreadable").is_some() {
        return Err("scopeFiles and scopeUnreadable cannot both be set".into());
    }
    if let Some(files) = v.get("scopeFiles").and_then(Value::as_object)
        && files.values().any(|text| !text.is_string())
    {
        return Err("scopeFiles maps each path to its text".into());
    }
    if let Some(ids) = v.get("plannerSignals") {
        check_signal_ids(ids)?;
    }
    if v.get("recorded").is_some() && v["phase"] != "scan" {
        return Err("recorded needs phase scan".into());
    }
    for f in v["files"]
        .as_array()
        .into_iter()
        .flatten()
        .chain(v["recorded"].as_array().into_iter().flatten())
    {
        check_fields(
            f,
            &[
                req("path", Ty::NonEmptyStr),
                req("status", Ty::OneOf(&["A", "M", "D", "R", "T"])),
                opt("from", Ty::Str),
                opt("old", Ty::Str),
                opt("new", Ty::Str),
                opt("binary", Ty::Bool),
                opt("mode", Ty::Bool),
                opt("generated", Ty::Bool),
                opt("generatedFrom", Ty::Bool),
                opt("link", Ty::OneOf(&["old", "new", "both"])),
            ],
            "files[]",
        )?;
        if f["status"] == "R" && !f["from"].is_string() {
            return Err("rename needs from".into());
        }
        if f.get("generatedFrom").is_some() && f["status"] != "R" {
            return Err("generatedFrom needs a rename".into());
        }
    }
    for link in v["baseLinks"].as_array().into_iter().flatten() {
        check_fields(
            link,
            &[req("path", Ty::NonEmptyStr), req("target", Ty::Str)],
            "baseLinks[]",
        )?;
    }
    if let Some(judge) = v.get("judge") {
        check_fields(
            judge,
            &[
                opt("verdicts", Ty::List),
                opt("error", Ty::OneOf(&["no-key", "http", "bad-reply"])),
            ],
            "judge",
        )?;
        if judge.get("verdicts").is_some() == judge.get("error").is_some() {
            return Err("judge needs verdicts or error".into());
        }
        for verdict in judge["verdicts"].as_array().into_iter().flatten() {
            check_fields(
                verdict,
                &[
                    req("signal", Ty::OneOf(SIGNAL_IDS)),
                    req("verdict", Ty::OneOf(&["add", "none", "unsure"])),
                    req("reason", Ty::Str),
                ],
                "verdict",
            )?;
        }
    }
    check_fields(
        &v["expect"],
        &[
            req("signals", Ty::List),
            req("judgeAsked", Ty::StrList),
            opt("judgeQuestions", Ty::Obj),
            opt("reasonHas", Ty::Obj),
            // The whole reason of the first signal with each id.
            opt("reasonIs", Ty::Obj),
            opt("outsideFacts", Ty::NonEmptyStr),
            opt("judgeModel", Ty::NonEmptyStr),
            opt("judgeCalls", Ty::Count),
            opt(
                "error",
                Ty::OneOf(&["config-invalid", "base-config-unreadable"]),
            ),
        ],
        "expect",
    )?;
    check_signal_ids(&v["expect"]["judgeAsked"])?;
    if let Some(questions) = v["expect"]["judgeQuestions"].as_object() {
        for (id, question) in questions {
            if !SIGNAL_IDS.contains(&id.as_str()) || !question.is_string() {
                return Err("judgeQuestions needs signal ids and strings".into());
            }
        }
    }
    for signal in v["expect"]["signals"].as_array().unwrap() {
        check_fields(
            signal,
            &[
                req("id", Ty::OneOf(SIGNAL_IDS)),
                req(
                    "from",
                    Ty::OneOf(&["request", "diff", "repo-config", "ci", "chain", "branch"]),
                ),
            ],
            "signal",
        )?;
    }
    if let Some(reasons) = v["expect"]["reasonHas"].as_object() {
        for (id, reason) in reasons {
            if !SIGNAL_IDS.contains(&id.as_str()) || !reason.is_string() {
                return Err("reasonHas needs signal ids and strings".into());
            }
        }
    }
    Ok(())
}
/// The ref the gate reads: the canonical ref, its branch mirror, or neither (§10).
/// An absent field means that origin has no such ref.
fn publication(v: &Value) -> Result<(), String> {
    for name in ["canonical", "mirror"] {
        if let Some(oid) = v.get(name).and_then(Value::as_str)
            && !(oid.len() == 40 && oid.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f')))
        {
            return Err(format!("{name} must be a 40-character lowercase object id"));
        }
    }
    Ok(())
}

/// A review eval outcome on a statement, or `none` for no `review-eval` evidence.
const REVIEW_EVAL: Ty = Ty::OneOf(&["pass", "warn", "block", "needs-owner", "partial", "none"]);

/// The gate's verdict. A failing verdict names a text that its findings hold (§10).
fn gate_verdict(expect: &Value) -> Result<(), String> {
    check_fields(
        expect,
        &[
            req("verdict", Ty::OneOf(&["pass", "fail"])),
            opt("finding", Ty::NonEmptyStr),
        ],
        "expect",
    )?;
    if (expect["verdict"] == "fail") != expect.get("finding").is_some() {
        return Err("expect.finding is required with verdict fail, and only then".into());
    }
    Ok(())
}

/// The owner's countersignature of a `gate/countersign.jsonl` vector (§10, "Owner
/// countersignature"). Each key changes one part of a countersignature that holds.
fn countersign(v: &Value) -> Result<(), String> {
    if let Some(countersign) = v.get("countersign") {
        check_fields(
            countersign,
            &[
                // The signing key: the listed owner key, or another key.
                opt("key", Ty::OneOf(&["owner", "other"])),
                // The SSH namespace of the signature.
                opt("namespace", Ty::OneOf(&["remote", "grant"])),
                opt("action", Ty::OneOf(&["countersign", "stop"])),
                opt("run", Ty::OneOf(&["this", "other"])),
                opt("repository", Ty::NonEmptyStr),
                // The commit that the decision names, and the commit whose ref holds it.
                opt(
                    "commit",
                    Ty::OneOf(&["tip", "parent", "previous-certificate"]),
                ),
                opt("ref", Ty::OneOf(&["tip", "previous-certificate"])),
                opt("publication", Ty::OneOf(&["canonical", "mirror", "split"])),
                opt("shape", Ty::OneOf(&["valid", "extra-file", "parent"])),
                // A decision file with an unknown key.
                opt("invalid", Ty::Bool),
                opt("issued", Ty::NonEmptyStr),
                opt("expires", Ty::NonEmptyStr),
            ],
            "countersign",
        )?;
        let previous = |key: &str| countersign[key] == "previous-certificate";
        if (previous("commit") || previous("ref"))
            && v["round"] != "remote"
            && v["round"] != "terminal"
        {
            return Err("a previous certificate needs a feedback round".into());
        }
    }
    gate_verdict(&v["expect"])
}

/// Changed tickets of a stacked pull request and the run the gate chooses (§10).
fn base_move(v: &Value) -> Result<(), String> {
    for statement in v["before"].as_array().unwrap() {
        check_fields(
            statement,
            &[
                req("step", Ty::NonEmptyStr),
                req("pass", Ty::Bool),
                req("commit", Ty::NonEmptyStr),
                // The kind of the statement's no-test proof. Absent: none.
                opt(
                    "proof",
                    Ty::OneOf(&["approved", "no-production-change", "off"]),
                ),
            ],
            "before[]",
        )?;
    }
    Ok(())
}

fn stacked_base(v: &Value) -> Result<(), String> {
    if v["parent"] == "plain" && v["ticketOnBase"] == true {
        return Err("a plain parent branch has no ticket on the base".into());
    }
    check_fields(
        &v["expect"],
        &[
            req("gate", Ty::OneOf(&["pass", "parent-open", "restack"])),
            req(
                "restack",
                Ty::OneOf(&["up-to-date", "parent-open", "new-round", "restacked"]),
            ),
        ],
        "expect",
    )
}

fn stack(v: &Value) -> Result<(), String> {
    let tickets = v["tickets"].as_array().unwrap();
    if tickets.len() < 2 {
        return Err("tickets needs two or more changed tickets".into());
    }
    let mut ids = std::collections::BTreeSet::new();
    for ticket in tickets {
        check_fields(
            ticket,
            &[
                req("id", Ty::NonEmptyStr),
                req("parent", Ty::Str),
                req("merged", Ty::Bool),
            ],
            "tickets[]",
        )
        .or_else(|_| {
            check_fields(
                ticket,
                &[
                    req("id", Ty::NonEmptyStr),
                    req("parent", Ty::Null),
                    req("merged", Ty::Bool),
                ],
                "tickets[]",
            )
        })?;
        if !ids.insert(ticket["id"].as_str().unwrap()) {
            return Err("tickets[].id must be unique".into());
        }
    }
    let expect = &v["expect"];
    if expect.get("refusal").is_some() {
        check_fields(
            expect,
            &[req(
                "refusal",
                Ty::OneOf(&[
                    "no-child",
                    "several-children",
                    "missing-parent",
                    "wrong-parent",
                ]),
            )],
            "expect",
        )
    } else {
        check_fields(
            expect,
            &[req("child", Ty::NonEmptyStr), req("merged", Ty::StrList)],
            "expect",
        )
    }
}

const SIGNAL_IDS: &[&str] = &[
    "behavior-change",
    "sensitive-code",
    "trust-root-change",
    "instruction-change",
    "team-rule-change",
    "ownership-change",
    "unclear-request",
    "owner-decision",
    "retroactive",
    "existing-test-change",
    "outside-dependency",
    "dependency-change",
    "wide-change",
    "wide-change-deep",
    "lint-ignore",
    "test-lint-ignore",
    "gate-policy-change",
    "removal",
    "test-setup-change",
];

/// A rule pack choice: either the active packs or a refusal.
fn check_rule_pack_result(value: &Value, what: &str) -> Result<(), String> {
    check_fields(
        value,
        &[
            opt("source", Ty::OneOf(&["recommended", "config"])),
            opt("packs", Ty::StrList),
            opt("off", Ty::StrList),
            opt("evidence", Ty::StrList),
            opt("refused", Ty::NonEmptyStr),
        ],
        what,
    )?;
    let refused = value.get("refused").is_some();
    let chosen = ["source", "packs", "off"]
        .iter()
        .all(|key| value.get(*key).is_some());
    if refused == chosen || (refused && value.get("evidence").is_some()) {
        return Err(format!(
            "{what} needs either refused or source, packs and off"
        ));
    }
    Ok(())
}

/// Planner retractions of judgment signals (contract §5, "Retracting a judgment signal").
fn check_retractions(v: &Value) -> Result<(), String> {
    const SOURCES: &[&str] = &["request", "diff", "repo-config", "ci", "chain", "branch"];
    for signal in v["signals"].as_array().unwrap() {
        check_fields(
            signal,
            &[
                req("id", Ty::NonEmptyStr),
                req("from", Ty::OneOf(SOURCES)),
                req("reason", Ty::NonEmptyStr),
            ],
            "signals[]",
        )?;
        check_signal_ids(&serde_json::json!([signal["id"]]))?;
    }
    for entry in v["retractions"].as_array().unwrap() {
        check_fields(
            entry,
            &[req("id", Ty::NonEmptyStr), req("reason", Ty::Str)],
            "retractions[]",
        )?;
        check_signal_ids(&serde_json::json!([entry["id"]]))?;
    }
    for entry in v["earlier"].as_array().into_iter().flatten() {
        check_fields(
            entry,
            &[
                req("id", Ty::OneOf(SIGNAL_IDS)),
                req("reason", Ty::NonEmptyStr),
                req("was", Ty::NonEmptyStr),
            ],
            "earlier[]",
        )?;
    }
    for key in ["raised", "chainSignals"] {
        if let Some(ids) = v.get(key) {
            check_signal_ids(ids)?;
        }
    }
    check_fields(
        &v["expect"],
        &[
            req("signals", Ty::List),
            req("retracted", Ty::StrList),
            opt("error", Ty::OneOf(&["retraction-refused"])),
        ],
        "expect",
    )?;
    check_signal_ids(&v["expect"]["retracted"])?;
    for signal in v["expect"]["signals"].as_array().unwrap() {
        check_fields(
            signal,
            &[req("id", Ty::NonEmptyStr), req("from", Ty::OneOf(SOURCES))],
            "signal",
        )?;
        check_signal_ids(&serde_json::json!([signal["id"]]))?;
    }
    if v["expect"].get("error").is_some() && v["expect"]["retracted"] != serde_json::json!([]) {
        return Err("a refused retraction retracts nothing".into());
    }
    Ok(())
}
/// The space of one exhaustive glob vector, and the counts that it pins for the full and small
/// bounds. The length limit stops a vector that would run for hours.
fn check_glob_exhaustive(v: &Value) -> Result<(), String> {
    for key in ["maxPattern", "maxPath", "smallMaxPattern", "smallMaxPath"] {
        if v[key].as_u64().is_some_and(|n| n > 8) {
            return Err(format!("{key} must be at most 8"));
        }
    }
    if v["smallMaxPattern"].as_u64().unwrap_or(0) > v["maxPattern"].as_u64().unwrap_or(0)
        || v["smallMaxPath"].as_u64().unwrap_or(0) > v["maxPath"].as_u64().unwrap_or(0)
    {
        return Err("the small bound must not exceed the full bound".into());
    }
    for (expect, what) in [(&v["expect"], "expect"), (&v["expectSmall"], "expectSmall")] {
        check_fields(
            expect,
            &[req("pairs", Ty::Count), req("matches", Ty::Count)],
            what,
        )?;
    }
    Ok(())
}

/// Checks one `expect` or `expectSmall` object of an exhaustive level vector.
fn check_levels_expect(v: &Value, expect: &Value, what: &str) -> Result<(), String> {
    const LEVELS: Ty = Ty::OneOf(&["quick", "light", "full", "deep"]);
    check_fields(
        expect,
        &[
            opt("cases", Ty::Count),
            opt("pairs", Ty::Count),
            opt("violations", Ty::Count),
            opt("only", Ty::List),
        ],
        what,
    )?;
    let pairs = v["rule"]
        .as_str()
        .is_some_and(|rule| rule.starts_with("add-signal-"));
    let (needed, other) = if pairs {
        ("pairs", "cases")
    } else {
        ("cases", "pairs")
    };
    if expect.get(needed).is_none() || expect.get(other).is_some() {
        return Err(format!("{what} has {needed} and not {other} for this rule"));
    }
    if expect.get("violations").is_none() && expect.get("only").is_none() {
        return Err(format!("{what} needs violations or only"));
    }
    for entry in expect["only"].as_array().into_iter().flatten() {
        check_fields(
            entry,
            &[
                opt("add", Ty::NonEmptyStr),
                opt("step", Ty::NonEmptyStr),
                opt("bounded", Ty::Bool),
                opt("previous", LEVELS),
                opt("from", LEVELS),
                opt("to", LEVELS),
                req("count", Ty::Count),
            ],
            &format!("{what}.only[]"),
        )?;
        if let Some(add) = entry.get("add") {
            check_signal_ids(&Value::Array(vec![add.clone()]))?;
        }
    }
    Ok(())
}

/// The expected result of one exhaustive level rule: the number of cases or pairs, the number of
/// violations, and the exception families in `only`, for the full and small bounds.
fn check_levels_exhaustive(v: &Value) -> Result<(), String> {
    let signals = SIGNAL_IDS.len() as u64;
    if !v["smallMaxSignals"]
        .as_u64()
        .is_some_and(|n| (1..=signals).contains(&n))
    {
        return Err(format!("smallMaxSignals must be from 1 to {signals}"));
    }
    if (v["rule"] == "add-signal-level") != v.get("bounded").is_some() {
        return Err("bounded comes with the rule add-signal-level, and only with it".into());
    }
    check_levels_expect(v, &v["expect"], "expect")?;
    check_levels_expect(v, &v["expectSmall"], "expectSmall")
}

fn check_signal_ids(value: &Value) -> Result<(), String> {
    let ids = value.as_array().ok_or("signal ids must be a list")?;
    if ids.iter().any(|id| {
        !id.as_str()
            .is_some_and(|id| SIGNAL_IDS.contains(&id) || practice_signal_id(id))
    }) {
        return Err("use only known signal ids".into());
    }
    Ok(())
}

/// Whether `id` is `repository/<pack id>/<practice id>`, the id of a practice signal (contract
/// §5, "Practice signals"). Each part is 1 to 32 characters of a-z, 0-9 and -, from a letter.
fn practice_signal_id(id: &str) -> bool {
    let part = |part: &str| {
        let mut chars = part.chars();
        (1..=32).contains(&part.len())
            && chars.next().is_some_and(|c| c.is_ascii_lowercase())
            && chars.all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-')
    };
    id.strip_prefix("repository/")
        .and_then(|rest| rest.split_once('/'))
        .is_some_and(|(pack, practice)| part(pack) && part(practice))
}

/// The checks of a practice vector: one point of the run, the rules, and what comes out.
fn check_practices(v: &Value) -> Result<(), String> {
    if v.get("harnessReply").is_some() && v["judgeRoute"] != "harness" {
        return Err("harnessReply needs judgeRoute harness".into());
    }
    let rules = v["rules"].as_array().ok_or("rules must be a list")?;
    for rule in rules {
        check_fields(
            rule,
            &[
                req("id", Ty::NonEmptyStr),
                opt("scope", Ty::StrList),
                opt("paths", Ty::StrList),
                opt("exclude", Ty::StrList),
                opt("changedLines", Ty::StrList),
                opt("signals", Ty::StrList),
                opt("criterion", Ty::NonEmptyStr),
            ],
            "rules[]",
        )?;
        check_signal_ids(&serde_json::json!([rule["id"]]))?;
        if !rule["signals"]
            .as_array()
            .into_iter()
            .flatten()
            .all(|id| id.as_str().is_some_and(|id| SIGNAL_IDS.contains(&id)))
        {
            return Err("rules[].signals names built-in signal ids".into());
        }
    }
    if v.get("present").is_some() {
        check_signal_ids(&v["present"])?;
    }
    for file in v["files"].as_array().into_iter().flatten() {
        check_fields(
            file,
            &[
                req("path", Ty::NonEmptyStr),
                req("status", Ty::OneOf(&["A", "M", "D", "R"])),
                opt("from", Ty::Str),
                opt("old", Ty::Str),
                opt("new", Ty::Str),
                opt("binary", Ty::Bool),
            ],
            "files[]",
        )?;
        if file["status"] == "R" && !file["from"].is_string() {
            return Err("rename needs from".into());
        }
    }
    check_fields(
        &v["expect"],
        &[
            req("signals", Ty::List),
            req("judgeAsked", Ty::StrList),
            opt("reasonHas", Ty::Obj),
            opt("leftOut", Ty::List),
            opt("judgeCriteria", Ty::Obj),
        ],
        "expect",
    )?;
    for signal in v["expect"]["signals"].as_array().into_iter().flatten() {
        check_fields(
            signal,
            &[
                req("id", Ty::NonEmptyStr),
                req("from", Ty::OneOf(&["request", "diff"])),
            ],
            "expect.signals[]",
        )?;
        check_signal_ids(&serde_json::json!([signal["id"]]))?;
    }
    check_signal_ids(&v["expect"]["judgeAsked"])?;
    for judgment in v["expect"]["leftOut"].as_array().into_iter().flatten() {
        check_fields(
            judgment,
            &[req("id", Ty::NonEmptyStr), req("reason", Ty::NonEmptyStr)],
            "expect.leftOut[]",
        )?;
    }
    Ok(())
}

/// The spec of a vector file, if it has one.
pub fn spec_for(file: &str) -> Option<&'static Spec> {
    SPECS.iter().find(|spec| spec.matches_file(file))
}

impl Spec {
    pub fn matches_file(&self, file: &str) -> bool {
        if self.file == "lint/*.jsonl" {
            file.strip_prefix("lint/")
                .and_then(|f| f.strip_suffix(".jsonl"))
                .is_some_and(|f| !f.is_empty() && !f.contains('/'))
        } else if self.file == TEST_REPO_FILE {
            test_repo_stem(file).is_some()
        } else {
            self.file == file
        }
    }
}

fn test_repo_stem(file: &str) -> Option<&str> {
    let stem = file.strip_prefix("mutator/")?.strip_suffix(".jsonl")?;
    let pack = stem.strip_suffix("-test-repo")?;
    crate::TEST_REPO_PACKS.contains(&pack).then_some(stem)
}

/// Checks one vector against its file's spec.
pub fn check_vector(file: &str, value: &Value) -> Result<(), String> {
    let spec = spec_for(file).ok_or_else(|| format!("No vector spec matches {file:?}."))?;
    let mut fields = COMMON.to_vec();
    fields.extend_from_slice(spec.fields);
    check_fields(value, &fields, "vector")?;
    let id = value["id"].as_str().unwrap_or("");
    let prefix = if spec.file == TEST_REPO_FILE {
        format!("{}.", test_repo_stem(file).expect("matched file"))
    } else {
        spec.id_prefix.to_owned()
    };
    if !id.starts_with(&prefix) || id.len() == prefix.len() {
        return Err(format!(
            "id {id:?} must start with {:?} and name the case",
            prefix
        ));
    }
    if !id
        .bytes()
        .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'.' || b == b'-')
    {
        return Err(format!("id {id:?} may hold only a-z, 0-9, '.' and '-'"));
    }
    let section = value["section"].as_str().unwrap_or("");
    if !crate::vectors::is_section_number(section) {
        return Err(format!(
            "section {section:?} must be a contract section number, such as \"8\" or \"11.1\""
        ));
    }
    (spec.check)(value)
}

fn check_lint(v: &Value) -> Result<(), String> {
    if v["section"] != "11.3" || v["issue"] != 182 {
        return Err("lint vectors name section 11.3 and issue 182".into());
    }
    if v["refused"] == true && (v.get("config").is_none() || v["expect"] != serde_json::json!([])) {
        return Err("a refused lint vector has a config and expects no findings".into());
    }
    for expected in v["expect"].as_array().unwrap() {
        check_fields(
            expected,
            &[req("rule", Ty::NonEmptyStr), req("line", Ty::Count)],
            "expect[]",
        )?;
        if expected["line"].as_u64() == Some(0) {
            return Err("line counts from 1".into());
        }
    }
    Ok(())
}

/// Checks that `value` is an object with exactly the given fields.
pub fn check_fields(value: &Value, fields: &[Field], what: &str) -> Result<(), String> {
    let Some(object) = value.as_object() else {
        return Err(format!("{what} must be an object"));
    };
    for key in object.keys() {
        if !fields.iter().any(|f| f.name == key) {
            let known: Vec<_> = fields.iter().map(|f| f.name).collect();
            return Err(format!(
                "{what}: unknown field {key:?}; known fields: {}",
                known.join(", ")
            ));
        }
    }
    for field in fields {
        match object.get(field.name) {
            None if field.required => {
                return Err(format!("{what}: missing field {:?}", field.name));
            }
            None => {}
            Some(v) => {
                check_type(v, field.ty).map_err(|e| format!("{what}.{}: {e}", field.name))?
            }
        }
    }
    Ok(())
}

fn check_type(value: &Value, ty: Ty) -> Result<(), String> {
    let ok = match ty {
        Ty::Str => value.is_string(),
        Ty::NonEmptyStr => value.as_str().is_some_and(|s| !s.is_empty()),
        Ty::Bool => value.is_boolean(),
        Ty::Count => value.as_u64().is_some(),
        Ty::CountOrNull => value.is_null() || value.as_u64().is_some(),
        Ty::Obj => value.is_object(),
        Ty::List => value.is_array(),
        Ty::LintText => {
            value.is_string()
                || value.as_array().is_some_and(|parts| {
                    parts.iter().all(|part| {
                        part.is_string()
                            || check_fields(
                                part,
                                &[req("gen", Ty::Count), opt("alphabet", Ty::NonEmptyStr)],
                                "text[]",
                            )
                            .is_ok()
                    })
                })
        }
        Ty::Lines => {
            value.is_null()
                || value.as_array().is_some_and(|lines| {
                    lines
                        .iter()
                        .all(|line| line.as_u64().is_some_and(|n| n > 0))
                })
        }
        Ty::StrList => value
            .as_array()
            .is_some_and(|a| a.iter().all(Value::is_string)),
        Ty::Null => value.is_null(),
        Ty::NonEmptyStrOrNull => value.is_null() || value.as_str().is_some_and(|s| !s.is_empty()),
        Ty::BoolOrNull => value.is_null() || value.is_boolean(),
        Ty::OneOf(options) => {
            return match value.as_str() {
                Some(s) if options.contains(&s) => Ok(()),
                _ => Err(format!("must be one of {options:?}, not {value}")),
            };
        }
    };
    if ok {
        Ok(())
    } else {
        Err(format!("must be {ty:?}, not {value}"))
    }
}

/// True for a non-empty string.
fn is_text(value: Option<&Value>) -> bool {
    value.and_then(Value::as_str).is_some_and(|s| !s.is_empty())
}

fn check_request(request: &Value) -> Result<(), String> {
    check_fields(
        request,
        &[req("tool", Ty::NonEmptyStr), req("args", Ty::Obj)],
        "request",
    )
}

fn check_tool_before(v: &Value) -> Result<(), String> {
    if let Some(fixture) = v.get("fixture") {
        check_path_fixture(fixture)?;
    }
    check_fields(
        &v["context"],
        &[
            req("harness", Ty::NonEmptyStr),
            opt("eval", Ty::Bool),
            opt("testConfigRepair", Ty::Bool),
            opt("baseSyncDefault", Ty::NonEmptyStr),
            opt("restore", Ty::Obj),
            req("step", Ty::NonEmptyStr),
            req("root", Ty::NonEmptyStr),
            req("mayWrite", Ty::StrList),
            req("protected", Ty::StrList),
            req("harnessOwned", Ty::StrList),
            opt("scratchpad", Ty::NonEmptyStr),
        ],
        "context",
    )?;
    if let Some(restore) = v["context"].get("restore") {
        check_fields(
            restore,
            &[
                req("source", Ty::NonEmptyStr),
                req("paths", Ty::StrList),
                req("add", Ty::StrList),
                req("commit", Ty::StrList),
            ],
            "context.restore",
        )?;
    }
    check_request(&v["request"])?;
    check_fields(
        &v["expect"],
        &[
            req("decision", DECISION),
            opt("reasonContains", Ty::Str),
            opt("nextContains", Ty::Str),
            opt("windows", Ty::Obj),
        ],
        "expect",
    )?;
    check_windows_expectation(&v["expect"])
}

/// `expect.windows` replaces the expectation on Windows. It must say why, and it can only
/// be equal or stricter: a vector that expects `deny` expects `deny` on Windows too.
fn check_windows_expectation(expect: &Value) -> Result<(), String> {
    let windows = &expect["windows"];
    if windows.is_null() {
        return Ok(());
    }
    check_fields(
        windows,
        &[
            req("decision", DECISION),
            opt("reasonContains", Ty::Str),
            opt("nextContains", Ty::Str),
            req("because", Ty::NonEmptyStr),
        ],
        "expect.windows",
    )?;
    if expect["decision"] == "deny" && windows["decision"] != "deny" {
        return Err(
            "expect.windows.decision must be \"deny\" when expect.decision is \"deny\"; a Windows expectation can only be equal or stricter".into(),
        );
    }
    Ok(())
}

fn check_test_repo(v: &Value) -> Result<(), String> {
    match v["op"].as_str() {
        Some("run-tests") => {
            if v.get("changed").is_some() {
                return Err("changed is only for op \"mutate\"".into());
            }
            check_fields(&v["expect"], &[req("passed", Ty::Bool)], "expect")
        }
        _ => {
            let Some(changed) = v.get("changed").and_then(Value::as_array) else {
                return Err("op \"mutate\" needs changed: a list of { file, lines }".into());
            };
            if changed.is_empty() {
                return Err("changed must name at least one file".into());
            }
            for entry in changed {
                check_changed_lines(entry)?;
            }
            let expect = &v["expect"];
            check_fields(
                expect,
                &[
                    opt("mutantsMin", Ty::Count),
                    opt("mutantsMax", Ty::Count),
                    opt("survivorsMin", Ty::Count),
                    opt("survivorsMax", Ty::Count),
                    opt("unviableMin", Ty::Count),
                    opt("syntaxCheckRecorded", Ty::Bool),
                    opt("killedMin", Ty::Count),
                    opt("killedMax", Ty::Count),
                    opt("invalidBelowPercent", Ty::Count),
                    opt("linesWithinChanged", Ty::Bool),
                ],
                "expect",
            )?;
            if expect.as_object().is_some_and(Map::is_empty) {
                return Err("expect must hold at least one check".into());
            }
            Ok(())
        }
    }
}

/// `lines` is `null` (the whole file) or a list of line numbers from 1.
fn check_changed_lines(entry: &Value) -> Result<(), String> {
    let Some(object) = entry.as_object() else {
        return Err("changed[] must be an object".into());
    };
    if object.keys().any(|k| k != "file" && k != "lines") {
        return Err("changed[] holds only file and lines".into());
    }
    if !is_text(object.get("file")) {
        return Err("changed[].file must be a path".into());
    }
    match object.get("lines") {
        Some(Value::Null) => Ok(()),
        Some(Value::Array(lines)) if lines.iter().all(|l| l.as_u64().is_some_and(|n| n > 0)) => {
            Ok(())
        }
        _ => Err(
            "changed[].lines must be null (the whole file) or a list of line numbers from 1".into(),
        ),
    }
}

fn check_claude_code(v: &Value) -> Result<(), String> {
    if v.get("setup").is_some() != v.get("binary").is_some() {
        return Err("setup goes with binary: missing, and only with it".into());
    }
    for (path, text) in v["files"].as_object().into_iter().flatten() {
        if !text.is_string()
            || path.is_empty()
            || path.starts_with('/')
            || path.split('/').any(|part| part == "..")
        {
            return Err(format!(
                "files: {path:?} must be a relative path inside the scratch folder, with text"
            ));
        }
    }
    let steps = v["steps"].as_array().map(Vec::as_slice).unwrap_or_default();
    if steps.is_empty() {
        return Err("steps must hold at least one step".into());
    }
    for (index, step) in steps.iter().enumerate() {
        let what = format!("steps[{index}]");
        if step["env"]
            .as_object()
            .is_some_and(|env| env.values().any(|value| !value.is_string()))
        {
            return Err(format!("{what}.env: every value must be text"));
        }
        if step.get("hook").is_some() {
            check_fields(
                step,
                &[
                    req(
                        "hook",
                        Ty::OneOf(&["session-start", "pre-tool-use", "post-tool-use", "stop"]),
                    ),
                    req("input", Ty::Obj),
                    opt("env", Ty::Obj),
                    req("expect", Ty::Obj),
                ],
                &what,
            )?;
            check_fields(
                &step["expect"],
                &[
                    req(
                        "output",
                        Ty::OneOf(&["silent", "deny", "block", "message", "context"]),
                    ),
                    opt("includes", Ty::StrList),
                    opt("excludes", Ty::StrList),
                    opt("envIncludes", Ty::StrList),
                ],
                &format!("{what}.expect"),
            )?;
        } else if step.get("mcp").is_some() {
            // Calls the `adlc_next` tool of `adlc-next mcp`.
            if v.get("binary").is_some() {
                return Err(format!("{what}: a missing binary runs only hook steps"));
            }
            check_fields(
                step,
                &[
                    req("mcp", Ty::Obj),
                    opt("env", Ty::Obj),
                    req("expect", Ty::Obj),
                ],
                &what,
            )?;
            if step["expect"].get("exitIncludes").is_some() {
                // The server refuses to start: no tool result to check.
                check_fields(
                    &step["expect"],
                    &[req("exitIncludes", Ty::StrList)],
                    &format!("{what}.expect"),
                )?;
            } else {
                check_fields(
                    &step["expect"],
                    &[
                        req("ok", Ty::Bool),
                        opt("isError", Ty::Bool),
                        opt("includes", Ty::StrList),
                    ],
                    &format!("{what}.expect"),
                )?;
            }
        } else if step.get("doctor").is_some() {
            // Runs `adlc-next doctor` and reads one of its lines.
            if v.get("binary").is_some() {
                return Err(format!("{what}: a missing binary runs only hook steps"));
            }
            check_fields(
                step,
                &[
                    req("doctor", Ty::Bool),
                    opt("env", Ty::Obj),
                    req("expect", Ty::Obj),
                ],
                &what,
            )?;
            check_fields(
                &step["expect"],
                &[
                    req("line", Ty::NonEmptyStr),
                    opt("includes", Ty::StrList),
                    opt("excludes", Ty::StrList),
                ],
                &format!("{what}.expect"),
            )?;
        } else if step.get("git").is_some() {
            // Sets up the repository, such as a detached HEAD. Git must succeed.
            if v.get("binary").is_some() {
                return Err(format!("{what}: a missing binary runs only hook steps"));
            }
            check_fields(step, &[req("git", Ty::StrList)], &what)?;
        } else {
            if v.get("binary").is_some() {
                return Err(format!("{what}: a missing binary runs only hook steps"));
            }
            check_fields(
                step,
                &[
                    req("cli", Ty::StrList),
                    req("session", Ty::NonEmptyStr),
                    opt("claude", Ty::Bool),
                    opt("cwd", Ty::NonEmptyStr),
                    opt("env", Ty::Obj),
                    req("expect", Ty::Obj),
                ],
                &what,
            )?;
            check_fields(
                &step["expect"],
                &[
                    req("ok", Ty::Bool),
                    opt("includes", Ty::StrList),
                    opt("excludes", Ty::StrList),
                ],
                &format!("{what}.expect"),
            )?;
        }
    }
    Ok(())
}

/// A `tool-before` vector whose call is a Claude Code `PreToolUse` hook input.
fn check_claude_code_cwd(v: &Value) -> Result<(), String> {
    // `cwd` may hold any value: the vectors pin how ADLC treats each kind.
    let mut hook = v["hook"].clone();
    if let Some(object) = hook.as_object_mut() {
        object.remove("cwd");
    }
    check_fields(
        &hook,
        &[
            req("session_id", Ty::NonEmptyStr),
            req("hook_event_name", Ty::OneOf(&["PreToolUse"])),
            req("tool_name", Ty::NonEmptyStr),
            req("tool_input", Ty::Obj),
        ],
        "hook",
    )?;
    let mut as_request = v.clone();
    as_request["request"] = serde_json::json!({"tool": "hook", "args": {}});
    check_tool_before(&as_request)
}

fn check_serve(v: &Value) -> Result<(), String> {
    let exchange = v["exchange"]
        .as_array()
        .map(Vec::as_slice)
        .unwrap_or_default();
    if exchange.is_empty() {
        return Err("exchange must hold at least one step".into());
    }
    for (index, step) in exchange.iter().enumerate() {
        let what = format!("exchange[{index}]");
        check_fields(
            step,
            &[
                opt("send", Ty::Obj),
                opt("raw", Ty::Str),
                // The harness judge's reply text to a `judge-dispatch` refusal of this send. The
                // runner repeats the send with the reply, and `expect` checks the repeat.
                opt("judgeReply", Ty::Str),
                req("expect", Ty::Obj),
            ],
            &what,
        )?;
        if step.get("judgeReply").is_some() && step.get("send").is_none() {
            return Err(format!("{what}.judgeReply needs send"));
        }
        match (step.get("send"), step.get("raw")) {
            (Some(send), None) => {
                let Some(object) = send.as_object() else {
                    return Err(format!("{what}.send must be an object"));
                };
                for key in ["id", "session", "op"] {
                    if !is_text(object.get(key)) {
                        return Err(format!("{what}.send needs a string {key:?}"));
                    }
                }
            }
            (None, Some(_)) => {}
            _ => return Err(format!("{what} needs exactly one of send and raw")),
        }
        check_fields(
            &step["expect"],
            &[
                req("ok", Ty::Bool),
                opt("decision", DECISION),
                // `"nudge": null` means the reply must hold no nudge.
                opt("nudge", Ty::Null),
                opt("nudgeIncludes", Ty::StrList),
                opt(
                    "sessionTitle",
                    if step["expect"]["sessionTitle"].is_null() {
                        Ty::Null
                    } else {
                        Ty::NonEmptyStr
                    },
                ),
                opt("textNonEmpty", Ty::Bool),
                opt("textIncludes", Ty::StrList),
                opt("absent", Ty::StrList),
                // JSON pointers that must hold a value.
                opt("present", Ty::StrList),
                opt("code", Ty::NonEmptyStr),
                // Names of reply values, by JSON pointer, that later lines use as `${name}`.
                opt("capture", Ty::Obj),
                opt("refusal", Ty::Bool),
                opt("nextIncludes", Ty::StrList),
                opt("idNull", Ty::Bool),
                opt("replyTimeoutMs", Ty::Count),
                opt("replyStage", Ty::NonEmptyStr),
            ],
            &format!("{what}.expect"),
        )?;
        if let Some(needles) = step["expect"].get("nudgeIncludes") {
            if step["expect"].get("nudge").is_some() {
                return Err(format!(
                    "{what}.expect cannot have both nudge and nudgeIncludes"
                ));
            }
            if needles.as_array().is_some_and(Vec::is_empty) {
                return Err(format!("{what}.expect.nudgeIncludes must not be empty"));
            }
        }
    }
    Ok(())
}

fn check_visual_image(image: &Value) -> Result<(), String> {
    check_fields(
        image,
        &[
            req("size", Ty::List),
            req("fill", Ty::List),
            opt("set", Ty::List),
            opt(
                "encoding",
                Ty::OneOf(&["rgba", "rgb", "gray", "palette", "rgba16"]),
            ),
        ],
        "image",
    )?;
    let bytes = |value: &Value, len: usize, max: u64| {
        value.as_array().is_some_and(|list| {
            list.len() == len && list.iter().all(|n| n.as_u64().is_some_and(|n| n <= max))
        })
    };
    if !bytes(&image["size"], 2, 64) || !bytes(&image["fill"], 4, 255) {
        return Err("an image has size [width, height] up to 64 and fill [r, g, b, a]".into());
    }
    let set = image.get("set").and_then(Value::as_array);
    if set.is_some_and(|set| set.iter().any(|pixel| !bytes(pixel, 6, 255))) {
        return Err("each set entry is [x, y, r, g, b, a]".into());
    }
    Ok(())
}

fn check_measure_verdict_side(side: &Value) -> Result<(), String> {
    if side.is_array() {
        return Ok(());
    }
    check_fields(
        side,
        &[opt("file", Ty::Str), opt("missing", Ty::NonEmptyStr)],
        "trial side",
    )?;
    if side.as_object().unwrap().len() != 1 {
        return Err("a trial side is a list of observations, a file or a missing reason".into());
    }
    Ok(())
}

fn check_measure_verdict_vector(v: &Value) -> Result<(), String> {
    for trial in v["trials"].as_array().unwrap() {
        let object = trial.as_object().ok_or("a trial is an object")?;
        if object.len() != 2 {
            return Err("a trial has base and head".into());
        }
        for side in ["base", "head"] {
            check_measure_verdict_side(object.get(side).ok_or("a trial has base and head")?)?;
        }
    }
    let expect = &v["expect"];
    if expect.get("refused").is_some() {
        check_fields(expect, &[req("refused", Ty::NonEmptyStr)], "expect")?;
        if !v["trials"].as_array().unwrap().is_empty() {
            return Err("a refusal vector has no trials".into());
        }
        return Ok(());
    }
    check_fields(
        expect,
        &[
            req("outcome", Ty::OneOf(&["pass", "fail", "inconclusive"])),
            req("reasons", Ty::List),
            // Groups with too few decided checks: reported, never a reason.
            opt("reported", Ty::List),
            opt("trials", Ty::Count),
        ],
        "expect",
    )?;
    for reported in expect["reported"].as_array().into_iter().flatten() {
        check_fields(
            reported,
            &[req("subject", Ty::NonEmptyStr), opt("has", Ty::NonEmptyStr)],
            "reported[]",
        )?;
    }
    for reason in expect["reasons"].as_array().unwrap() {
        check_fields(
            reason,
            &[req("subject", Ty::NonEmptyStr), opt("has", Ty::NonEmptyStr)],
            "reasons[]",
        )?;
    }
    if (expect["outcome"] == "pass") != expect["reasons"].as_array().unwrap().is_empty() {
        return Err("a pass has no reasons; any other outcome names at least one".into());
    }
    Ok(())
}

fn check_visual_check_vector(v: &Value) -> Result<(), String> {
    let has = |name: &str| v.get(name).is_some();
    let compare: &[&str] = &["base", "head", "tolerance", "masks", "retakes"];
    let ladder: &[&str] = &["settings", "files", "changed", "working"];
    let (own, other) = if v["kind"] == "compare" {
        (compare, ladder)
    } else {
        (ladder, compare)
    };
    if let Some(field) = other.iter().find(|field| has(field)) {
        return Err(format!("{field} does not belong to kind {}", v["kind"]));
    }
    if v["kind"] == "compare" {
        if !has("base") || !has("head") {
            return Err("a compare vector needs base and head".into());
        }
        for image in ["base", "head"]
            .iter()
            .flat_map(|side| v[*side].as_array().unwrap())
        {
            check_visual_image(image)?;
        }
        if let Some(tolerance) = v.get("tolerance") {
            check_fields(
                tolerance,
                &[req("pixels", Ty::Count), req("channel", Ty::Count)],
                "tolerance",
            )?;
        }
        for mask in v
            .get("masks")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
        {
            check_fields(
                mask,
                &[
                    req("x", Ty::Count),
                    req("y", Ty::Count),
                    req("width", Ty::Count),
                    req("height", Ty::Count),
                ],
                "mask",
            )?;
        }
        check_fields(
            &v["expect"],
            &[
                req(
                    "outcome",
                    Ty::OneOf(&["same", "changed", "added", "removed", "flaky"]),
                ),
                req("changedPixels", Ty::CountOrNull),
            ],
            "expect",
        )
    } else {
        if let Some(field) = own.iter().find(|field| **field != "working" && !has(field)) {
            return Err(format!("a ladder vector needs {field}"));
        }
        check_fields(
            &v["expect"],
            &[
                req("rung", Ty::OneOf(&["stories", "preview", "none"])),
                opt("targets", Ty::StrList),
                opt("reason", Ty::NonEmptyStr),
                // The capture command of the rung, when the vector pins it.
                opt("command", Ty::NonEmptyStr),
            ],
            "expect",
        )?;
        if (v["expect"]["rung"] == "none") != v["expect"].get("reason").is_some()
            || v["expect"].get("reason").is_some() == v["expect"].get("targets").is_some()
        {
            return Err("rung none names a reason; the other rungs name targets".into());
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn a_windows_expectation_says_why_and_never_allows_a_denial() {
        let file = "path-rules/tool-before.jsonl";
        let vector = |expect: serde_json::Value| serde_json::json!({"id":"tool-before.schema","section":"8","context":{"harness":"opencode","step":"build","root":"/work/repo","mayWrite":["**"],"protected":[],"harnessOwned":[]},"request":{"tool":"bash","args":{"command":"ls"}},"expect":expect});
        for expect in [
            serde_json::json!({"decision":"allow","windows":{"decision":"deny","reasonContains":"x","because":"why"}}),
            serde_json::json!({"decision":"allow","windows":{"decision":"allow","because":"why"}}),
            serde_json::json!({"decision":"deny","windows":{"decision":"deny","nextContains":"y","because":"why"}}),
        ] {
            super::check_vector(file, &vector(expect.clone()))
                .unwrap_or_else(|e| panic!("{expect}: {e}"));
        }
        for (expect, error) in [
            (
                serde_json::json!({"decision":"deny","windows":{"decision":"allow","because":"why"}}),
                "equal or stricter",
            ),
            (
                serde_json::json!({"decision":"allow","windows":{"decision":"deny"}}),
                "missing field \"because\"",
            ),
            (
                serde_json::json!({"decision":"allow","windows":{"decision":"deny","because":""}}),
                "because",
            ),
            (
                serde_json::json!({"decision":"allow","windows":{"decision":"deny","because":"why","note":"x"}}),
                "unknown field",
            ),
            (
                serde_json::json!({"decision":"allow","windows":"deny"}),
                "must be Obj",
            ),
        ] {
            let got = super::check_vector(file, &vector(expect.clone())).unwrap_err();
            assert!(got.contains(error), "{expect}: {got}");
        }
    }

    #[test]
    fn lint_vector_unions_reject_malformed_parts_and_locations() {
        let file = "lint/synthetic.jsonl";
        let base = serde_json::json!({"id":"lint.schema","section":"11.3","issue":182,"for":"sample-call","file":"src/x.txt","text":["prefix",{"gen":32,"alphabet":"abc123"}],"changed":null,"expect":[{"rule":"sample-call","line":1}]});
        super::check_vector(file, &base).unwrap();
        for (field, bad) in [
            ("text", serde_json::json!([{"gen":"32"}])),
            ("text", serde_json::json!([{"gen":32,"unknown":true}])),
            ("text", serde_json::json!([{"gen":32,"alphabet":""}])),
            ("text", serde_json::json!({"gen":32})),
            ("changed", serde_json::json!([0])),
            ("changed", serde_json::json!(["1"])),
            (
                "expect",
                serde_json::json!([{"rule":"sample-call","line":0}]),
            ),
            (
                "expect",
                serde_json::json!([{"rule":"sample-call","line":1,"unknown":true}]),
            ),
        ] {
            let mut value = base.clone();
            value[field] = bad;
            assert!(super::check_vector(file, &value).is_err(), "{value}");
        }
    }

    #[test]
    fn signal_rule_vectors_accept_every_contract_source() {
        let file = "signals/rules.jsonl";
        let base = serde_json::json!({"id":"signals.synthetic","section":"5","issue":5,"phase":"diff","files":[{"path":"src/x.rs","status":"M","old":"a","new":"b"}],"expect":{"signals":[{"id":"sensitive-code","from":"repo-config"}],"judgeAsked":[]}});
        for from in ["request", "diff", "repo-config", "ci", "chain", "branch"] {
            let mut value = base.clone();
            value["expect"]["signals"][0]["from"] = serde_json::json!(from);
            super::check_vector(file, &value).unwrap();
        }
        let mut unknown = base;
        unknown["expect"]["signals"][0]["from"] = serde_json::json!("future-source");
        assert!(super::check_vector(file, &unknown).is_err());
        let file = "signals/steps.jsonl";
        let base = serde_json::json!({"id":"steps.schema","section":"5","signals":[],"available":[],"diffFacts":{"files":[{"path":"src/a.ts","status":"M","old":"","new":"a"}],"tests":[],"manifests":[],"basePaths":[]},"expect":{"steps":[],"notRun":[],"size":"quick"}});
        super::check_vector(file, &base).unwrap();
        for size in [
            "quick", "light", "full", "deep", "small", "minimal", "bounded", "standard",
        ] {
            let mut vector = base.clone();
            vector["previousSize"] = serde_json::json!(size);
            super::check_vector(file, &vector).unwrap();
        }
        let mut vector = base.clone();
        vector["afterBuild"] = serde_json::json!(true);
        super::check_vector(file, &vector).unwrap();
        for size in ["quick", "light", "full", "deep"] {
            let mut vector = base.clone();
            vector["expect"]["size"] = serde_json::json!(size);
            super::check_vector(file, &vector).unwrap();
        }
        for size in ["small", "minimal", "bounded", "standard", "unknown"] {
            let mut vector = base.clone();
            vector["expect"]["size"] = serde_json::json!(size);
            assert!(super::check_vector(file, &vector).is_err(), "{vector}");
        }
        for (field, bad) in [
            ("files", serde_json::json!("not files")),
            ("tests", serde_json::json!([1])),
            ("basePaths", serde_json::json!("src")),
            (
                "files",
                serde_json::json!([{"path":"a","status":"M","new":"a"}]),
            ),
            (
                "files",
                serde_json::json!([{"path":"a","status":"A","new":"a","extra":true}]),
            ),
        ] {
            let mut vector = base.clone();
            vector["diffFacts"][field] = bad;
            assert!(super::check_vector(file, &vector).is_err(), "{vector}");
        }
        let mut conflicting = base;
        conflicting["bounded"] = serde_json::json!(true);
        assert!(super::check_vector(file, &conflicting).is_err());
    }

    #[test]
    fn refused_lint_vectors_need_a_config_and_no_findings() {
        let file = "lint/synthetic.jsonl";
        let config = serde_json::json!({"lint":{"ignore":[]}});
        let base = serde_json::json!({"id":"lint.refused","section":"11.3","issue":182,"for":"sample-call","file":"src/x.txt","text":"BAD","changed":null,"config":config,"refused":true,"expect":[]});
        super::check_vector(file, &base).unwrap();
        let mut finding = base.clone();
        finding["expect"] = serde_json::json!([{"rule":"sample-call","line":1}]);
        assert!(super::check_vector(file, &finding).is_err());
        let mut no_config = base.clone();
        no_config.as_object_mut().unwrap().remove("config");
        assert!(super::check_vector(file, &no_config).is_err());
        let mut bad_config = base;
        bad_config["config"] = serde_json::json!("not an object");
        assert!(super::check_vector(file, &bad_config).is_err());
    }

    #[test]
    fn lint_vectors_accept_a_fix_text_list_only() {
        let file = "lint/synthetic.jsonl";
        let mut vector = serde_json::json!({"id":"lint.fix","section":"11.3","issue":182,"for":"sample-call","file":"src/x.txt","text":"BAD","changed":null,"expect":[{"rule":"sample-call","line":1}],"fixContains":["Use checked input."]});
        super::check_vector(file, &vector).unwrap();
        vector["fixContains"] = serde_json::json!("Use checked input.");
        assert!(super::check_vector(file, &vector).is_err());
    }

    #[test]
    fn lint_vectors_are_typed_and_pin_the_contract_section() {
        let root =
            std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../conformance/vectors/lint");
        let files: Vec<_> = crate::vectors::list_vector_files()
            .into_iter()
            .filter(|f| f.starts_with("lint/"))
            .collect();
        assert_eq!(files.len(), 4);
        for file in files {
            let source =
                std::fs::read_to_string(root.join(file.strip_prefix("lint/").unwrap())).unwrap();
            assert!(!source.is_empty());
            for line in source.lines() {
                let value: serde_json::Value = serde_json::from_str(line).unwrap();
                super::check_vector(&file, &value).unwrap();
                assert_eq!(value["section"], "11.3");
                assert_eq!(value["issue"], 182);
            }
        }
    }
    #[test]
    fn dispatch_vectors_require_model_settings() {
        let mut vector: serde_json::Value = serde_json::from_str(
            include_str!("../../../conformance/vectors/adapter/dispatch.jsonl")
                .lines()
                .next()
                .unwrap(),
        )
        .unwrap();
        vector["models"] =
            serde_json::json!({"roles":{"planner":{"model":"acme/planner","effort":"high"}}});
        super::check_vector("adapter/dispatch.jsonl", &vector).unwrap();
        for bad in [serde_json::Value::Null, serde_json::json!("not settings")] {
            vector["models"] = bad;
            assert!(super::check_vector("adapter/dispatch.jsonl", &vector).is_err());
        }
        vector.as_object_mut().unwrap().remove("models");
        assert!(
            super::check_vector("adapter/dispatch.jsonl", &vector)
                .unwrap_err()
                .contains("models")
        );
    }

    use super::*;
    use serde_json::json;

    #[test]
    fn reviewer_vectors_require_an_outcome_and_typed_reasons() {
        let spec = "review/reviewers.jsonl";
        let mut vector =
            json!({"id":"reviewers.schema", "section":"5", "signals":[], "paths":[], "expect":{}});
        assert!(
            check_vector(spec, &vector)
                .unwrap_err()
                .contains("reviewers or error")
        );
        vector["expect"] = json!({"reviewers":[]});
        check_vector(spec, &vector).unwrap();
        for (listed, valid) in [
            (json!([]), true),
            (json!(["security", "unknown"]), true),
            (json!("security"), false),
            (json!(["security", 1]), false),
            (json!(null), false),
        ] {
            vector["listed"] = listed;
            assert_eq!(check_vector(spec, &vector).is_ok(), valid, "{vector}");
        }
        vector.as_object_mut().unwrap().remove("listed");
        vector["expect"]["reasons"] = json!({"contract":[{"by":"path","rule":"**/*.proto","source":"built-in","path":"schema.proto"}]});
        check_vector(spec, &vector).unwrap();
        vector["expect"]["reasons"]["contract"][0]["source"] = json!("unknown");
        assert!(check_vector(spec, &vector).is_err());
        vector["expect"] = json!({"error":"config-invalid"});
        check_vector(spec, &vector).unwrap();
        vector["baseConfigUnreadable"] = json!(true);
        assert!(check_vector(spec, &vector).is_err());
    }

    fn glob_spec() -> &'static str {
        "path-rules/glob.jsonl"
    }

    #[test]
    fn accepts_a_good_vector() {
        let v = json!({"id":"glob.a","section":"8","pattern":"*","path":"a","match":true});
        check_vector(glob_spec(), &v).unwrap();
    }

    #[test]
    fn rejects_bad_vectors() {
        let cases = [
            (
                json!({"id":"glob.a","section":"8","pattern":"*","path":"a"}),
                "missing field",
            ),
            (
                json!({"id":"glob.a","section":"8","pattern":"*","path":"a","match":true,"mach":1}),
                "unknown field",
            ),
            (
                json!({"id":"glob.a","section":"8","pattern":"*","path":"a","match":"yes"}),
                "match",
            ),
            (
                json!({"id":"other.a","section":"8","pattern":"*","path":"a","match":true}),
                "must start with",
            ),
            (
                json!({"id":"glob.","section":"8","pattern":"*","path":"a","match":true}),
                "must start with",
            ),
            (
                json!({"id":"glob.A b","section":"8","pattern":"*","path":"a","match":true}),
                "may hold only",
            ),
            (
                json!({"id":"glob.a","section":"eight","pattern":"*","path":"a","match":true}),
                "section",
            ),
        ];
        for (v, want) in cases {
            let err = check_vector(glob_spec(), &v).unwrap_err();
            assert!(err.contains(want), "{v}: {err}");
        }
    }

    #[test]
    fn mutate_vectors_need_changed_lines() {
        let spec = "mutator/rust-test-repo.jsonl";
        let base = json!({"id":"rust-test-repo.a","section":"11.1","repo":"r","op":"mutate","testCommand":"t","expect":{"survivorsMax":0}});
        assert!(check_vector(spec, &base).unwrap_err().contains("changed"));
        let mut good = base.clone();
        good["changed"] = json!([{"file":"src/lib.rs","lines":null}]);
        check_vector(spec, &good).unwrap();
        let mut bad = base.clone();
        bad["changed"] = json!([{"file":"src/lib.rs","lines":[0]}]);
        assert!(check_vector(spec, &bad).is_err());
    }

    #[test]
    fn test_repo_specs_share_validation_and_derive_each_file_prefix() {
        let first = format!("mutator/{}-test-repo.jsonl", crate::TEST_REPO_PACKS[0]);
        let shared = spec_for(&first).unwrap();
        for pack in crate::TEST_REPO_PACKS {
            let file = format!("mutator/{pack}-test-repo.jsonl");
            assert!(std::ptr::eq(shared, spec_for(&file).unwrap()));
            let prefix = format!("{}.", test_repo_stem(&file).unwrap());
            let mut vector = json!({"id":format!("{prefix}passing"),"section":"11.1","repo":"fixture","op":"run-tests","testCommand":"runner test","expect":{"passed":true}});
            check_vector(&file, &vector).unwrap();
            vector["id"] = json!("other-test-repo.passing");
            assert!(
                check_vector(&file, &vector)
                    .unwrap_err()
                    .contains("must start with")
            );
            vector["id"] = json!(prefix);
            assert!(check_vector(&file, &vector).is_err());
        }
        for file in [
            "mutator/-test-repo.jsonl",
            "mutator/nested/pack-test-repo.jsonl",
            TEST_REPO_FILE,
        ] {
            assert!(spec_for(file).is_none());
            assert!(check_vector(file, &json!({})).is_err());
        }
    }

    #[test]
    fn test_repo_matching_rejects_unlisted_packs() {
        let listed = format!("mutator/{}-test-repo.jsonl", crate::TEST_REPO_PACKS[0]);
        let spec = spec_for(&listed).unwrap();
        let unknown = "mutator/unknown-pack-test-repo.jsonl";
        assert!(!crate::TEST_REPO_PACKS.contains(&"unknown-pack"));
        assert!(!spec.matches_file(unknown));
        assert!(spec_for(unknown).is_none());
        assert!(check_vector(unknown, &json!({})).is_err());
    }

    #[test]
    fn run_folder_vectors_validate_files_and_named_refusals() {
        let file = "planning/run-folder.jsonl";
        let base = json!({"id":"run-folder.schema","section":"7.2","files":[{"path":"notes.md","source":"ignored"}],"expect":"plan-extra-files","named":["notes.md"]});
        check_vector(file, &base).unwrap();
        for (field, bad) in [
            ("files", json!([{"path":"../outside","source":"ignored"}])),
            ("files", json!([{"path":"notes.md","source":"other"}])),
            (
                "files",
                json!([{"path":"notes.md","source":"ignored","extra":true}]),
            ),
            ("named", json!([])),
            ("named", json!(["other.md"])),
            ("expect", json!("accept")),
        ] {
            let mut vector = base.clone();
            vector[field] = bad;
            assert!(check_vector(file, &vector).is_err(), "{vector}");
        }
    }

    #[test]
    fn stage_hygiene_vectors_validate_scenarios_and_expectations() {
        let file = "planning/stage-hygiene.jsonl";
        let base = json!({"id":"stage-hygiene.schema","section":"7.2","scenario":"approval-next-team","path":"extra.txt","source":"committed","allowed":["mutation.json"],"expect":{"code":"plan-extra-files","retryStep":"plan-approval","noFlail":true,"noPublication":true}});
        check_vector(file, &base).unwrap();
        for (field, bad) in [
            ("path", json!("../outside")),
            ("source", json!("untracked")),
            ("allowed", json!([])),
            ("allowed", json!(["../outside"])),
            ("allowed", json!(["extra.txt"])),
            ("scenario", json!("other")),
            (
                "expect",
                json!({"code":"plan-extra-files","retryStep":"plan-approval","noFlail":false,"noPublication":true}),
            ),
            (
                "expect",
                json!({"code":"plan-extra-files","retryStep":"plan-approval","noFlail":true}),
            ),
            (
                "expect",
                json!({"code":"plan-extra-files","retryStep":"plan-approval","noFlail":true,"noPublication":true,"extra":true}),
            ),
        ] {
            let mut vector = base.clone();
            vector[field] = bad;
            assert!(check_vector(file, &vector).is_err(), "{vector}");
        }
    }

    #[test]
    fn locked_approval_vectors_require_scenario_specific_expectations() {
        let file = "planning/locked-approval.jsonl";
        let mut vector = json!({"id":"locked-approval.schema","section":"7.2","scenario":"active-revision","expect":{"scoped":"allow","folder":"deny","recovery":"agent"}});
        check_vector(file, &vector).unwrap();
        vector["expect"].as_object_mut().unwrap().remove("scoped");
        assert!(check_vector(file, &vector).is_err());
        vector["scenario"] = json!("team-dirty");
        check_vector(file, &vector).unwrap();
        vector["expect"]["scoped"] = json!("deny");
        assert!(check_vector(file, &vector).is_err());
        vector["expect"].as_object_mut().unwrap().remove("scoped");
        vector["expect"]["folder"] = json!("other");
        assert!(check_vector(file, &vector).is_err());
    }

    #[test]
    fn start_ignore_vectors_require_the_matching_expectation() {
        let file = "planning/start-ignore.jsonl";
        let mut vector = json!({"id":"start-ignore.schema","section":"7.2","kind":"repair","initial":"x","expect":{"contents":"x","noticeIncludes":"repair"}});
        check_vector(file, &vector).unwrap();
        vector["kind"] = json!("symlink");
        assert!(check_vector(file, &vector).is_err());
        vector["expect"] = json!({"code":"run-documents-check","messageIncludes":"symlink"});
        check_vector(file, &vector).unwrap();
        vector["kind"] = json!("executable");
        check_vector(file, &vector).unwrap();
        for kind in ["commit-retry", "dirty-retry"] {
            vector["kind"] = json!(kind);
            assert!(check_vector(file, &vector).is_err());
            vector["expect"] =
                json!({"firstCode":"run-documents-write","retryCode":"uncommitted-changes"});
            check_vector(file, &vector).unwrap();
            vector["expect"]["retryCode"] = json!("");
            assert!(check_vector(file, &vector).is_err());
        }
    }

    #[test]
    fn serve_nudge_may_only_be_null() {
        let spec = "adapter/serve.jsonl";
        let mut v = json!({"id":"serve.a","section":"8","exchange":[{"send":{"id":"1","session":"s","op":"turn-ended"},"expect":{"ok":true,"nudge":null}}]});
        check_vector(spec, &v).unwrap();
        v["exchange"][0]["expect"]["nudge"] = json!("go on");
        assert!(check_vector(spec, &v).is_err());
        v["exchange"][0]["expect"]["nudge"] = json!(null);
        v["exchange"][0]["raw"] = json!("x");
        assert!(check_vector(spec, &v).unwrap_err().contains("exactly one"));
    }

    #[test]
    fn serve_nudge_includes_needs_a_string_list() {
        let spec = "adapter/serve.jsonl";
        let mut v = json!({"id":"serve.a","section":"8","exchange":[{"send":{"id":"1","session":"s","op":"turn-ended"},"expect":{"ok":true,"nudgeIncludes":["`plan`"]}}]});
        check_vector(spec, &v).unwrap();
        for bad in [json!("`plan`"), json!([false]), json!(null), json!([])] {
            v["exchange"][0]["expect"]["nudgeIncludes"] = bad;
            assert!(check_vector(spec, &v).is_err());
        }
        v["exchange"][0]["expect"]["nudgeIncludes"] = json!(["`plan`"]);
        v["exchange"][0]["expect"]["nudge"] = json!(null);
        assert!(
            check_vector(spec, &v)
                .unwrap_err()
                .contains("both nudge and nudgeIncludes")
        );
    }
}
