//! Settings that the owner sets for one run in their own words (contract §12, "Settings for
//! one run").
//!
//! The agent passes each setting that the owner asks for, with the owner's words. ADLC
//! checks the key, the value and the words, applies the change to the run without a question,
//! and gives one line for the chat for each setting that changed.
use crate::git::Repo;
use crate::refusal::Refusal;
use crate::settings::{ArtifactsLevel, DescriptionChoice, QuestionsLevel, Settings};
use crate::state::{self, RunOverride, RunState};
use crate::steps::StepTable;
use serde_json::{Map, Value, json};

/// The adapter field: a list of `{key, value, quote}`.
pub(crate) const FIELD: &str = "overrides";

/// The command-line field: an object from key to value, that a person typed with `--set`.
pub const SET_FIELD: &str = "set";

/// The packet field with one line for each setting that changed.
pub(crate) const NOTICES: &str = "settingsChanged";

/// The value that removes the run's value of a setting.
pub(crate) const NORMAL: &str = "normal";

/// The most changes in one call.
const MAX_CHANGES: usize = 20;

/// The longest quote, in characters.
const MAX_QUOTE: usize = 500;

/// The last moment at which a setting still changes the run.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Until {
    /// Until the plan approval is recorded.
    PlanApproval,
    /// Until `review` opens.
    Review,
    /// Until `pull-request` passes.
    PullRequest,
    /// Until the run ends.
    End,
}

struct Key {
    key: &'static str,
    values: &'static [&'static str],
    until: Until,
}

/// The settings that the owner's words can change for one run.
const KEYS: &[Key] = &[
    Key {
        key: "pullRequest.hold",
        values: &["true", "false"],
        until: Until::PullRequest,
    },
    Key {
        key: "pullRequest.draft",
        values: &["true", "false"],
        until: Until::End,
    },
    Key {
        key: "pullRequest.issueComment",
        values: &["true", "false"],
        until: Until::PullRequest,
    },
    Key {
        key: "pullRequest.description",
        values: &["update", "keep"],
        until: Until::PullRequest,
    },
    Key {
        key: "pullRequest.artifacts",
        values: &["off", "complex", "most", "every"],
        until: Until::PullRequest,
    },
    Key {
        key: "questions.level",
        values: &["default", "close-calls", "every-choice"],
        until: Until::PlanApproval,
    },
    Key {
        key: "planReview.diagram",
        values: &["off", "complex", "most", "every"],
        until: Until::PlanApproval,
    },
    // Only on: the repository's team review stays on, and a run cannot turn it off.
    Key {
        key: "planReview.team",
        values: &["true"],
        until: Until::PlanApproval,
    },
    Key {
        key: "review.autofix",
        values: &["high", "medium", "low"],
        until: Until::Review,
    },
    // Only off: turning mutation on requires a personal or repository setting.
    Key {
        key: "mutation.mode",
        values: &["off"],
        until: Until::PlanApproval,
    },
    // A run base `on` keeps test-first on: the gate refuses `off` there.
    Key {
        key: "testFirst.mode",
        values: &["off", "on"],
        until: Until::PlanApproval,
    },
    Key {
        key: "notify.waiting",
        values: &["true", "false"],
        until: Until::End,
    },
];

fn find(key: &str) -> Option<&'static Key> {
    KEYS.iter().find(|k| k.key == key)
}

/// One change that the agent or a person asks for.
#[derive(Debug, Clone)]
pub(crate) struct Asked {
    pub key: String,
    pub value: String,
    /// The owner's words, from the adapter. `None` for a value that a person typed with
    /// `--set`.
    pub quote: Option<String>,
}

/// The changes that the agent or a person asked for, and the parts of the fields that ADLC
/// could not read. Each part is dropped and logged: a setting never stops a run.
#[derive(Debug, Default)]
pub(crate) struct Parsed {
    pub asked: Vec<Asked>,
    pub unread: Vec<String>,
}

/// Reads `overrides` and `set`. A malformed field or entry is dropped, never refused (contract
/// §12, "Settings for one run").
pub(crate) fn parse(obj: &Map<String, Value>) -> Parsed {
    let mut parsed = Parsed::default();
    match obj.get(FIELD) {
        None | Some(Value::Null) => {}
        Some(Value::Array(list)) => {
            for entry in list {
                let Some(entry) = entry.as_object() else {
                    parsed
                        .unread
                        .push("an entry of overrides is not an object".into());
                    continue;
                };
                let text = |field: &str| {
                    entry
                        .get(field)
                        .and_then(Value::as_str)
                        .map(str::trim)
                        .filter(|text| !text.is_empty())
                        .map(str::to_string)
                };
                let (Some(key), Some(value), Some(quote)) =
                    (text("key"), text("value"), text("quote"))
                else {
                    parsed
                        .unread
                        .push("an entry of overrides lacks key, value or quote as text".into());
                    continue;
                };
                if quote.chars().count() > MAX_QUOTE {
                    parsed.unread.push(format!(
                        "the quote for {key} has more than {MAX_QUOTE} characters"
                    ));
                    continue;
                }
                parsed.asked.push(Asked {
                    key,
                    value,
                    quote: Some(quote),
                });
            }
        }
        Some(_) => parsed.unread.push("overrides is not a list".into()),
    }
    match obj.get(SET_FIELD) {
        None | Some(Value::Null) => {}
        Some(Value::Object(map)) => {
            for (key, value) in map {
                match value.as_str() {
                    Some(value) => parsed.asked.push(Asked {
                        key: key.clone(),
                        value: value.trim().to_string(),
                        quote: None,
                    }),
                    None => parsed.unread.push(format!("set.{key} is not text")),
                }
            }
        }
        Some(_) => parsed.unread.push("set is not an object".into()),
    }
    if parsed.asked.len() > MAX_CHANGES {
        parsed.asked.truncate(MAX_CHANGES);
        parsed.unread.push(format!(
            "only the first {MAX_CHANGES} changes of one call are read"
        ));
    }
    parsed
}

/// Lower-case words separated by single spaces.
fn words(text: &str) -> String {
    text.split_whitespace()
        .map(str::to_lowercase)
        .collect::<Vec<_>>()
        .join(" ")
}

/// Why `asked` cannot change the run, or `None`. At `start`, the quote must be in the request:
/// the owner's own words, never an issue, a comment or the start context.
fn check(asked: &Asked, st: &RunState, at_start: bool) -> Option<&'static str> {
    let Some(key) = find(&asked.key) else {
        return Some("not a setting for one run");
    };
    if asked.value != NORMAL && !key.values.contains(&asked.value.as_str()) {
        return Some("not a value of the setting");
    }
    if at_start && asked.value == NORMAL {
        return Some("no run value to remove");
    }
    if at_start
        && let Some(quote) = &asked.quote
        && !words(&st.request).contains(&words(quote))
    {
        return Some("the quote is not in the request");
    }
    None
}

/// The ids of the run's steps, in order.
fn run_steps(repo: &Repo, st: &RunState) -> Vec<String> {
    let dir = state::run_dir(&repo.common_dir, &st.run);
    state::step_ids(&dir).unwrap_or_default()
}

/// Whether the setting still changes the open run. The step table's order places the point,
/// so a step that the run does not have, such as `pull-request` in a held run, has not passed.
fn changes_run(until: Until, table: &StepTable, steps: &[String], st: &RunState) -> bool {
    if st.status != state::RunStatus::Open {
        return false;
    }
    // The step at the point, and whether the point passes when that step opens.
    let (point, at_open) = match until {
        Until::PlanApproval => ("plan-approval", false),
        Until::Review => ("review", true),
        Until::PullRequest => ("pull-request", false),
        Until::End => return true,
    };
    let Some(point) = table.index_of(point) else {
        return true;
    };
    !steps.iter().enumerate().any(|(i, id)| {
        let Some(at) = table.index_of(id) else {
            return false;
        };
        (i < st.open && at >= point) || (i == st.open && (at > point || (at_open && at == point)))
    })
}

/// The text of the moment after which a setting no longer changes the run.
fn until_text(until: Until) -> &'static str {
    match until {
        Until::PlanApproval => "after the plan approval",
        Until::Review => "once review starts",
        Until::PullRequest => "once the pull request step passes",
        Until::End => "after the run ends",
    }
}

fn bool_text(value: bool) -> String {
    value.to_string()
}

/// The value of `key` that the run uses now.
fn effective(repo: &Repo, st: &RunState, key: &str) -> Result<String, Refusal> {
    let settings = Settings::load_for_run(st.eval)
        .unwrap_or_default()
        .with_run(&st.overrides);
    let dir = state::run_dir(&repo.common_dir, &st.run);
    let base = || {
        serde_json::to_value(st)
            .ok()
            .and_then(|value| {
                crate::pull_request_step::run_base_config(&repo.top, &dir, &value).ok()
            })
            .flatten()
    };
    Ok(match key {
        "pullRequest.hold" => bool_text(settings.pull_request_hold),
        "pullRequest.draft" => bool_text(settings.pull_request_draft),
        "pullRequest.issueComment" => bool_text(settings.pull_request_issue_comment),
        "notify.waiting" => bool_text(settings.notify_waiting),
        "pullRequest.description" => match settings.pull_request_description {
            Some(DescriptionChoice::Update) => "update",
            Some(DescriptionChoice::Keep) | None => "keep",
        }
        .into(),
        "questions.level" => match settings.questions_level {
            QuestionsLevel::Default => "default",
            QuestionsLevel::CloseCalls => "close-calls",
            QuestionsLevel::EveryChoice => "every-choice",
        }
        .into(),
        "planReview.team" => bool_text(settings.team_review(repo, st)?.team),
        "planReview.diagram" => crate::plan_diagram::level(repo, st).as_str().into(),
        "pullRequest.artifacts" => {
            let run = st
                .pull_request_artifacts
                .as_deref()
                .and_then(ArtifactsLevel::parse);
            let personal = settings.pull_request_artifacts;
            let base = (run.is_none() && personal.is_none()).then(base).flatten();
            crate::settings::run_artifacts(&repo.top, run, personal, st.eval, base.as_ref())?
                .as_str()
                .into()
        }
        "review.autofix" => st
            .review_autofix
            .unwrap_or(adlc_review::config::Autofix::Medium)
            .as_str()
            .into(),
        "mutation.mode" => st
            .mutation_mode
            .as_ref()
            .map_or(adlc_packs::config::MutationMode::On, |choice| choice.mode())
            .as_str()
            .into(),
        "testFirst.mode" => st
            .test_first_mode
            .as_ref()
            .map_or(adlc_packs::config::TestFirstMode::On, |choice| {
                choice.mode()
            })
            .as_str()
            .into(),
        _ => String::new(),
    })
}

/// Puts the run's value of `key` into the run state. `None` removes it.
fn store(repo: &Repo, st: &mut RunState, key: &str, value: Option<&str>) -> Result<(), Refusal> {
    match key {
        "pullRequest.artifacts" => st.pull_request_artifacts = value.map(str::to_string),
        "planReview.diagram" => st.plan_diagram = value.map(str::to_string),
        "review.autofix" => {
            st.review_autofix = Some(match value.and_then(adlc_review::config::Autofix::parse) {
                Some(level) => level,
                None => {
                    let personal = Settings::load_for_run(st.eval)
                        .unwrap_or_default()
                        .review_autofix;
                    crate::settings::run_autofix(personal, repo, st, None)?
                }
            });
        }
        "mutation.mode" => {
            st.mutation_mode = Some(
                match value.and_then(adlc_packs::config::MutationMode::parse) {
                    Some(mode) => state::MutationChoice::new(mode, "run"),
                    None => {
                        let personal = Settings::load_for_run(st.eval)
                            .unwrap_or_default()
                            .mutation_mode;
                        crate::settings::run_mutation(personal, repo, st, None)?
                    }
                },
            );
        }
        "testFirst.mode" => {
            use adlc_packs::config::TestFirstMode;
            let asked = value.and_then(TestFirstMode::parse);
            st.test_first_mode = Some(match asked {
                Some(_)
                    if crate::settings::base_test_first(repo, st)? == Some(TestFirstMode::On) =>
                {
                    state::TestFirstChoice::new(TestFirstMode::On, "repository")
                }
                Some(mode) => state::TestFirstChoice::new(mode, "run"),
                None => {
                    let personal = Settings::load_for_run(st.eval)
                        .unwrap_or_default()
                        .test_first_mode;
                    crate::settings::run_test_first(personal, repo, st, None)?
                }
            });
        }
        _ => {}
    }
    Ok(())
}

/// The title and the label of `value` in the settings list, for the chat line.
fn meaning(key: &str, value: &str) -> (String, String) {
    let (title, label) = crate::settings::describe(key, value);
    (
        title.unwrap_or_else(|| key.to_string()),
        label.unwrap_or_else(|| value.to_string()),
    )
}

/// The chat line for one changed setting.
fn notice(key: &str, from: &str, to: &str, normal: bool) -> String {
    let (title, from_label) = meaning(key, from);
    let (_, to_label) = meaning(key, to);
    let how = if normal { "went back" } else { "changed" };
    format!("This run: {key} ({title}) {how} from {from} ({from_label}) to {to} ({to_label}).")
}

/// Why an eval run drops each change: it keeps the owner's settings and the models config.
pub(crate) const EVAL_DROP: &str = "an eval run keeps its settings";

/// Logs each change of an eval run as dropped, with no chat line. `models` holds the
/// `models.<role>` keys and the owner's words of `start`.
pub(crate) fn drop_in_eval(dir: &std::path::Path, parsed: &Parsed, models: &[(String, String)]) {
    let changes = parsed
        .asked
        .iter()
        .map(|change| (change.key.as_str(), change.value.as_str()))
        .chain(
            models
                .iter()
                .map(|(key, words)| (key.as_str(), words.as_str())),
        )
        .chain(parsed.unread.iter().map(|_| ("", "")));
    for (key, value) in changes {
        let _ = state::append_log(
            dir,
            &json!({"ts":crate::engine::now_millis(),"event":"run-override","status":"dropped","key":key,"value":value,"reason":EVAL_DROP}),
        );
    }
}

/// Applies each change in order and returns the chat lines. A change that changes the run
/// gets one line. A change of a setting that no longer changes the run gets one line that says
/// so. Any other change that fails its checks, or that changes nothing, is dropped and logged,
/// without a line. Nothing here refuses: a setting never stops a run.
pub(crate) fn apply(
    repo: &Repo,
    st: &mut RunState,
    parsed: &Parsed,
    table: Option<&StepTable>,
) -> Vec<String> {
    let at_start = table.is_none();
    let dir = state::run_dir(&repo.common_dir, &st.run);
    let log = |status: &str, key: &str, value: &str, reason: Option<&str>| {
        let _ = state::append_log(
            &dir,
            &json!({"ts":crate::engine::now_millis(),"event":"run-override","status":status,"key":key,"value":value,"reason":reason}),
        );
    };
    for reason in &parsed.unread {
        log("dropped", "", "", Some(reason));
    }
    let steps = table.map(|_| run_steps(repo, st)).unwrap_or_default();
    let step = state::step_id(&dir, st.open).unwrap_or_else(|| "start".into());
    let mut lines = Vec::new();
    for change in &parsed.asked {
        let drop = |reason: &str| log("dropped", &change.key, &change.value, Some(reason));
        if let Some(reason) = check(change, st, at_start) {
            drop(reason);
            continue;
        }
        if let (Some(table), Some(key)) = (table, find(&change.key))
            && !changes_run(key.until, table, &steps, st)
        {
            drop("too late");
            lines.push(format!(
                "This run: {} keeps its value: it no longer changes the run {}.",
                change.key,
                until_text(key.until)
            ));
            continue;
        }
        match change_one(repo, st, change, &step) {
            Ok(Some((status, line))) => {
                log(status, &change.key, &change.value, None);
                lines.extend(line);
            }
            Ok(None) => drop(if change.value == NORMAL {
                "no run value to remove"
            } else {
                "unchanged"
            }),
            Err(refusal) => drop(&refusal.message),
        }
    }
    lines
}

/// Applies one checked change: the log status and the chat line, or `None` when it changes
/// nothing.
fn change_one(
    repo: &Repo,
    st: &mut RunState,
    change: &Asked,
    step: &str,
) -> Result<Option<(&'static str, Option<String>)>, Refusal> {
    let from = effective(repo, st, &change.key)?;
    if change.value == NORMAL {
        if !st.overrides.iter().any(|o| o.key == change.key) {
            return Ok(None);
        }
        let mut next = st.clone();
        next.overrides.retain(|o| o.key != change.key);
        store(repo, &mut next, &change.key, None)?;
        let to = effective(repo, &next, &change.key)?;
        *st = next;
        let line = (to != from).then(|| notice(&change.key, &from, &to, true));
        return Ok(Some(("reverted", line)));
    }
    if from == change.value {
        return Ok(None);
    }
    let mut next = st.clone();
    crate::run_models::apply(
        &mut next.overrides,
        vec![RunOverride {
            key: change.key.clone(),
            value: change.value.clone(),
            source: if change.quote.is_some() {
                "owner".into()
            } else {
                "flag".into()
            },
            quote: change.quote.clone(),
            step: step.to_string(),
        }],
    );
    store(repo, &mut next, &change.key, Some(&change.value))?;
    // A run base `testFirst.mode` of `on` keeps test-first on: the change changes nothing.
    if change.key == "testFirst.mode" && effective(repo, &next, &change.key)? == from {
        return Ok(Some((
            "kept",
            Some(format!(
                "This run: testFirst.mode stays {from}: .adlc/config.json at the run base sets it to on."
            )),
        )));
    }
    *st = next;
    Ok(Some((
        "applied",
        Some(notice(&change.key, &from, &change.value, false)),
    )))
}

/// Puts the chat lines in the reply: the `settingsChanged` field, and a first instruction to
/// post them word for word.
pub(crate) fn add_notices(reply: &mut Value, lines: &[String]) {
    if lines.is_empty() {
        return;
    }
    reply[NOTICES] = json!(lines);
    let first = "Before anything else, post each line of settingsChanged to the owner, word for word, one line each.";
    reply["instruction"] = json!(match reply["instruction"].as_str() {
        Some(rest) if !rest.is_empty() => format!("{first} {rest}"),
        _ => first.to_string(),
    });
}

/// The list of settings for one run, for the agent: each key with its values.
pub(crate) fn guide() -> String {
    let keys: Vec<String> = KEYS
        .iter()
        .map(|k| format!("{} ({})", k.key, k.values.join(", ")))
        .collect();
    format!(
        "When the owner's own words ask to change one of these settings for this run, pass overrides: a list of {{key, value, quote}}, with quote their exact words, and do not ask them to confirm. Settings: {}. Value normal returns a setting to the value without the run's change. On a finished run whose pull request is on hold, pullRequest.hold false with next releases the hold: the run reopens at the pull-request step only.",
        keys.join("; ")
    )
}

/// The run's values of the settings that the `Settings` type holds.
impl Settings {
    pub(crate) fn with_run(mut self, overrides: &[RunOverride]) -> Self {
        for o in overrides {
            let on = o.value == "true";
            match o.key.as_str() {
                "pullRequest.hold" => self.pull_request_hold = on,
                "pullRequest.draft" => self.pull_request_draft = on,
                "pullRequest.issueComment" => self.pull_request_issue_comment = on,
                "notify.waiting" => self.notify_waiting = on,
                "planReview.team" => self.plan_review_team |= on,
                "pullRequest.description" => {
                    self.pull_request_description = DescriptionChoice::parse(&o.value);
                }
                "questions.level" => {
                    if let Ok(level) = serde_json::from_value(json!(o.value)) {
                        self.questions_level = level;
                    }
                }
                _ => {}
            }
        }
        self
    }

    /// The personal settings with the run's values of the run in `dir`.
    pub(crate) fn load_for_state(eval: bool, dir: &std::path::Path) -> Result<Self, Refusal> {
        Ok(Self::load_for_run(eval)?.with_run(&state::overrides_at(dir)))
    }
}
