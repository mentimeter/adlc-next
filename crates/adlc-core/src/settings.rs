//! Personal choices and advisory working-tree defaults. Worktree behaviour lives in `worktree`.
use crate::refusal::Refusal;
pub(crate) use adlc_paths::config::ArtifactsLevel;
pub use adlc_paths::config::PlanReview;
use adlc_review::config::Autofix;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json, value::RawValue};
use std::{
    ffi::OsString,
    fs,
    io::Write,
    path::{Component, Path, PathBuf},
};

const DEFAULT_SESSION_TITLE_RULE: &str = "{label}";
const DEFAULT_TASK_NAME_RULE: &str = "{label}";

#[derive(Debug, Default, Clone, Copy, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum WorktreeMode {
    #[default]
    Reuse,
    New,
    Ask,
    Off,
}

#[derive(Debug, Default, Clone, Copy, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "kebab-case")]
pub enum QuestionsLevel {
    #[default]
    Default,
    CloseCalls,
    EveryChoice,
}

/// What a run does with the description of a pull request that the branch had before the run.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DescriptionChoice {
    /// The run rewrites the description by the guide.
    Update,
    /// The run keeps the authors' text. The core still writes its footer block.
    Keep,
}

impl DescriptionChoice {
    /// The choice that an owner answer or a setting value names, ignoring case.
    pub fn parse(text: &str) -> Option<Self> {
        match text.trim().to_ascii_lowercase().as_str() {
            "update" => Some(Self::Update),
            "keep" => Some(Self::Keep),
            _ => None,
        }
    }
}

#[derive(Debug, Clone)]
pub struct Settings {
    pub pull_request_hold: bool,
    pub worktree_mode: WorktreeMode,
    pub owner_away: String,
    pub plan_review_team: bool,
    pub approval_express: bool,
    pub pull_request_draft: bool,
    /// Comment on the named issue where the build differs from it, after the pull request opens.
    pub pull_request_issue_comment: bool,
    /// The personal `pullRequest.artifacts`, or `None` when the personal file does not set
    /// it. It wins over the run base's `pullRequest.artifacts`.
    pub pull_request_artifacts: Option<ArtifactsLevel>,
    /// The personal `planReview.diagram`, or `None` when the personal file does not set it. It
    /// wins over the run base's `planReview.diagram`.
    pub plan_review_diagram: Option<ArtifactsLevel>,
    /// The personal `pullRequest.description`: whether a run keeps the description of a pull
    /// request that the branch had before the run. `None` asks the owner in planning.
    pub pull_request_description: Option<DescriptionChoice>,
    pub pull_request_title_rule: String,
    pub pull_request_description_rule: String,
    /// The personal `commit.subjectRule`: a sentence that the builder applies to commit subjects.
    pub commit_subject_rule: String,
    pub branch_name_rule: String,
    /// The personal `branch.prefix`: `github`, `computer` or the owner's own text.
    pub branch_prefix: String,
    pub session_title_rule: String,
    pub task_name_rule: String,
    pub questions_level: QuestionsLevel,
    /// The personal `questions.agentAnswers`: whether an answer that the run's agent reports
    /// for a question it asked counts without the owner's confirmation.
    pub agent_answers: bool,
    pub notify_waiting: bool,
    /// The personal human gate level. Only a standing grant carries it into a run
    /// (contract §12, "Run grants"): on its own it loosens no gate.
    pub human_gates_level: Option<adlc_signals::gates::Level>,
    /// The personal `review.autofix` level, or `None` when the personal file does not set
    /// it. It wins over the repository default when a run starts.
    pub review_autofix: Option<Autofix>,
    /// The personal `mutation.mode`, or `None` for `inherit`: the repository's value applies.
    pub mutation_mode: Option<adlc_packs::config::MutationMode>,
}
impl Default for Settings {
    fn default() -> Self {
        Self {
            pull_request_hold: false,
            worktree_mode: WorktreeMode::default(),
            owner_away: "off".into(),
            plan_review_team: false,
            approval_express: false,
            pull_request_draft: false,
            pull_request_issue_comment: false,
            pull_request_artifacts: None,
            plan_review_diagram: None,
            pull_request_description: None,
            pull_request_title_rule: String::new(),
            pull_request_description_rule: String::new(),
            commit_subject_rule: String::new(),
            branch_name_rule: String::new(),
            branch_prefix: crate::branch_prefix::GITHUB.into(),
            session_title_rule: DEFAULT_SESSION_TITLE_RULE.into(),
            task_name_rule: DEFAULT_TASK_NAME_RULE.into(),
            questions_level: QuestionsLevel::default(),
            agent_answers: true,
            notify_waiting: false,
            human_gates_level: None,
            review_autofix: None,
            mutation_mode: None,
        }
    }
}

#[derive(Serialize)]
struct OptionValue {
    value: Value,
    label: &'static str,
    description: &'static str,
}
#[derive(Serialize)]
struct Definition {
    key: &'static str,
    title: &'static str,
    meaning: &'static str,
    options: Vec<OptionValue>,
    default: Value,
}
impl Definition {
    fn is_text(&self) -> bool {
        self.options.is_empty()
    }
}
/// The title of the setting `key`, without its leading symbol, and the label of its option
/// `value`, for a chat line about a setting that changed for one run.
pub(crate) fn describe(key: &str, value: &str) -> (Option<String>, Option<String>) {
    let Some(definition) = definitions().into_iter().find(|d| d.key == key) else {
        return (None, None);
    };
    let title = definition
        .title
        .trim_start_matches(|c: char| !c.is_ascii_alphanumeric())
        .to_string();
    let label = definition
        .options
        .iter()
        .find(|option| match &option.value {
            Value::String(text) => text == value,
            other => *other == value,
        })
        .map(|option| option.label.to_string());
    (Some(title), label)
}

fn definitions() -> Vec<Definition> {
    let option = |value, label, description| OptionValue {
        value,
        label,
        description,
    };
    let text = |key, title, meaning| Definition {
        key,
        title,
        meaning,
        default: json!(""),
        options: vec![],
    };
    vec![
        Definition {
            key: "pullRequest.hold",
            title: "🚀 Open the pull request",
            meaning: "When the change passes certification, should the run open the pull request, or stop and leave that to you?",
            default: json!(false),
            options: vec![
                option(
                    json!(false),
                    "Open pull request",
                    "The run opens the pull request as soon as certification passes.",
                ),
                option(
                    json!(true),
                    "Hold pull request",
                    "The run stops after certification. You open the pull request yourself.",
                ),
            ],
        },
        Definition {
            key: "worktree.mode",
            title: "🌳 Where new runs work",
            meaning: "Where should a new run make its changes: in a worktree that adlc-next manages, or in this folder?",
            default: json!("reuse"),
            options: vec![
                option(
                    json!("reuse"),
                    "Reuse",
                    "Use an idle managed worktree, or make one when none is free. This folder stays clean.",
                ),
                option(
                    json!("new"),
                    "New",
                    "Make a fresh worktree for each run. Each run starts clean, but setup takes longer.",
                ),
                option(
                    json!("ask"),
                    "Ask",
                    "Ask me at the start of each run: a worktree, or this folder.",
                ),
                option(
                    json!("off"),
                    "Off",
                    "Work right here, in the current folder.",
                ),
            ],
        },
        Definition {
            key: "owner.away",
            title: "⏰ When you step away",
            meaning: "When a planning question waits for you, how long until the run takes the recommended answer by itself? It never approves a plan or answers a handover for you.",
            default: json!("off"),
            options: vec![
                option(json!("off"), "Off", "Wait for me, however long it takes."),
                option(
                    json!("5m"),
                    "5 minutes",
                    "Take the recommended answer after 5 minutes.",
                ),
                option(
                    json!("10m"),
                    "10 minutes",
                    "Take the recommended answer after 10 minutes.",
                ),
                option(
                    json!("30m"),
                    "30 minutes",
                    "Take the recommended answer after 30 minutes.",
                ),
                option(
                    json!("1h"),
                    "1 hour",
                    "Take the recommended answer after 1 hour.",
                ),
            ],
        },
        Definition {
            key: "planReview.team",
            title: "👥 Team review of the plan",
            meaning: "Should your team review the plan before you approve it?",
            default: json!(false),
            options: vec![
                option(
                    json!(false),
                    "Off",
                    "No team review, unless the repository turns it on.",
                ),
                option(
                    json!(true),
                    "Team review",
                    "Open the plan for your team to review each time it needs approval.",
                ),
            ],
        },
        Definition {
            key: "approval.express",
            title: "⚡ Express plan approval",
            meaning: "May the core approve a low-risk plan by itself, without asking you?",
            default: json!(false),
            options: vec![
                option(json!(false), "Off", "Always ask me to approve the plan."),
                option(
                    json!(true),
                    "Express",
                    "Approve each plan that passes every risk check, without asking me.",
                ),
            ],
        },
        Definition {
            key: "review.autofix",
            title: "🔧 Review fixes",
            meaning: "Which confirmed review findings should the fixer fix during the run? The others become follow-ups. A run keeps the level it started with.",
            default: json!("medium"),
            options: vec![
                option(
                    json!("high"),
                    "High",
                    "Fix critical and high findings. Medium and low findings become follow-ups.",
                ),
                option(
                    json!("medium"),
                    "Medium",
                    "Also fix medium findings. Low findings become follow-ups.",
                ),
                option(
                    json!("low"),
                    "Low",
                    "Fix every confirmed finding, low ones too.",
                ),
            ],
        },
        Definition {
            key: "mutation.mode",
            title: "🧬 Mutation testing",
            meaning: "Should the mutation step run mutants on the changed lines, or only write a preview of what it would run? A run keeps the mode it has at plan approval.",
            default: json!("inherit"),
            options: vec![
                option(
                    json!("inherit"),
                    "Inherit",
                    "Use the repository's mutation.mode. Without one, mutation is off.",
                ),
                option(
                    json!("off"),
                    "Off",
                    "Run no mutants. The step writes a preview and the run goes on.",
                ),
                option(
                    json!("on"),
                    "On",
                    "Run mutants on the changed lines. A survivor needs a test or a reason.",
                ),
            ],
        },
        Definition {
            key: "pullRequest.draft",
            title: "📝 Draft or ready",
            meaning: "The pull request opens as a draft before review. When the run ends, should it be ready for review, or stay a draft?",
            default: json!(false),
            options: vec![
                option(
                    json!(false),
                    "Ready",
                    "Mark the pull request ready for review, so that the reviewers get a notification.",
                ),
                option(
                    json!(true),
                    "Draft",
                    "Keep the pull request a draft. You mark it ready yourself.",
                ),
            ],
        },
        Definition {
            key: "pullRequest.issueComment",
            title: "💬 Comment on the issue",
            meaning: "After the pull request opens, should the run comment on the named GitHub or Linear issue where the build differs from what the issue asked for?",
            default: json!(false),
            options: vec![
                option(json!(false), "Off", "Post no comment on the issue."),
                option(
                    json!(true),
                    "Comment",
                    "List on the issue each thing that the build does differently from it.",
                ),
            ],
        },
        Definition {
            key: "pullRequest.artifacts",
            title: "📦 Run report and tour",
            meaning: "How often should a run publish the run report and the architecture tour on the pull request's Artifacts tab? Unset, the repository's setting applies, then complex with a GitHub origin or off without one.",
            default: json!("off"),
            options: vec![
                option(json!("off"), "○○○ Off", "Publish no pull request artifact."),
                option(
                    json!("complex"),
                    "●○○ Complex changes",
                    "Publish the run report only when something is unusual, and the tour only when the judge rates the change complex.",
                ),
                option(
                    json!("most"),
                    "●●○ Most changes",
                    "Publish the run report only when something is unusual, and the tour when the judge rates the change medium complexity or more.",
                ),
                option(
                    json!("every"),
                    "●●● Every change",
                    "Publish the run report on every run, and the tour on every code change.",
                ),
            ],
        },
        Definition {
            key: "planReview.diagram",
            title: "🗺️ Plan diagram",
            meaning: "How often should the agent draw an architecture diagram of the planned change in the chat, before you approve the plan? Unset, the repository's setting applies.",
            default: json!("off"),
            options: vec![
                option(json!("off"), "○○○ Off", "Draw no plan diagram."),
                option(
                    json!("complex"),
                    "●○○ Complex changes",
                    "Draw the diagram only when the agent rates the planned change complex.",
                ),
                option(
                    json!("most"),
                    "●●○ Most changes",
                    "Draw the diagram when the agent rates the planned change medium complexity or more.",
                ),
                option(
                    json!("every"),
                    "●●● Every change",
                    "Draw the diagram for every plan.",
                ),
            ],
        },
        Definition {
            key: "pullRequest.description",
            title: "📄 Existing PR description",
            meaning: "When the branch already has a pull request, what should the run do with its description? The run always adds its own footer block.",
            default: json!("keep"),
            options: vec![
                option(
                    json!("update"),
                    "Update",
                    "Let the run rewrite the description by the guide.",
                ),
                option(
                    json!("keep"),
                    "Keep",
                    "Keep the description as its authors wrote it.",
                ),
            ],
        },
        text(
            "pullRequest.titleRule",
            "✏️ PR title rule",
            "Type a rule for pull request titles, for example \"Start the summary with a verb\". The repository's own title rule wins over it. Commit subjects keep the conventional commit form. An empty answer clears it.",
        ),
        text(
            "pullRequest.descriptionRule",
            "🧾 PR description rule",
            "Type a rule for pull request descriptions, for example \"Lead with the user\". It never removes a heading of the repository's template. An empty answer clears it.",
        ),
        text(
            "commit.subjectRule",
            "🧷 Commit subject rule",
            "Type a rule for commit subjects, for example \"Name the ticket in the scope\". Subjects keep the conventional commit form, and the repository's commit pattern wins over it. An empty answer clears it.",
        ),
        text(
            "branch.nameRule",
            "🌿 Branch name rule",
            "Type a rule for branch names. It is saved but does not name branches yet. An empty answer clears it.",
        ),
        Definition {
            key: "branch.prefix",
            title: "🌿 Branch prefix",
            meaning: "What should a new branch name start with? Choose your GitHub login or your computer's user name, or type your own prefix, such as team/rafael.",
            default: json!(crate::branch_prefix::GITHUB),
            options: vec![
                option(
                    json!(crate::branch_prefix::GITHUB),
                    "GitHub login",
                    "Start with your GitHub login, as `gh` reads it, such as rafael/add-csv-export.",
                ),
                option(
                    json!(crate::branch_prefix::COMPUTER),
                    "Computer user",
                    "Start with the user name of this computer, as `whoami` prints it.",
                ),
            ],
        },
        Definition {
            default: json!(DEFAULT_SESSION_TITLE_RULE),
            ..text(
                "session.titleRule",
                "🏷️ Session title",
                "Type a label template for the session title, using {label}, {request}, {repo} or {run}, for example \"{repo}: {label}\". An empty answer turns off automatic session titles.",
            )
        },
        Definition {
            default: json!(DEFAULT_TASK_NAME_RULE),
            ..text(
                "task.nameRule",
                "📌 Worktree task name",
                "Type a label template for the OpenChamber worktree task, using {label}, {request}, {repo} or {run}. An empty answer turns automatic task names off.",
            )
        },
        Definition {
            key: "questions.level",
            title: "🙋 Planning questions",
            meaning: "Which choices should the planner ask you about before it writes the spec?",
            default: json!("default"),
            options: vec![
                option(
                    json!("default"),
                    "Default",
                    "Ask the usual planning questions.",
                ),
                option(
                    json!("close-calls"),
                    "Close calls",
                    "Ask only when there is no clear recommended answer. The spec records the other choices.",
                ),
                option(
                    json!("every-choice"),
                    "Every choice",
                    "Ask about each choice that the spec makes.",
                ),
            ],
        },
        Definition {
            key: "questions.agentAnswers",
            title: "🤝 Answers your agent reports",
            meaning: "When your agent reports that you already answered a planning question, should that answer count without asking you again?",
            default: json!(true),
            options: vec![
                option(
                    json!(true),
                    "On",
                    "Record the reported answer as the agent's. The plan approval lists it.",
                ),
                option(
                    json!(false),
                    "Off",
                    "Ask me to confirm each reported answer.",
                ),
            ],
        },
        Definition {
            key: "notify.waiting",
            title: "🔔 Waiting notifications",
            meaning: "Should you get a notification when the run starts waiting for you, and one when it finishes?",
            default: json!(false),
            options: vec![
                option(json!(false), "Off", "Send no notifications."),
                option(
                    json!(true),
                    "On",
                    "Notify me once when the run starts waiting for me, and once when it finishes.",
                ),
            ],
        },
        Definition {
            key: "humanGates.level",
            title: "🛂 Standing grant level",
            meaning: "Which gate level should your standing grants carry? Without a standing grant, this opens no gate.",
            default: json!("off"),
            options: vec![
                option(
                    json!("off"),
                    "Off",
                    "Standing grants carry no level of their own. The repository level applies.",
                ),
                option(
                    json!("strict"),
                    "Strict",
                    "Standing grants carry the strict level.",
                ),
                option(
                    json!("standard"),
                    "Standard",
                    "Standing grants open the low-risk gates that they name.",
                ),
                option(
                    json!("autonomous"),
                    "Autonomous",
                    "Standing grants also open the risky gates that they name.",
                ),
            ],
        },
    ]
}

/// The setting keys, for shell completion.
pub(crate) fn keys() -> Vec<String> {
    definitions().iter().map(|d| d.key.to_string()).collect()
}

/// The values that `settings set <key>` accepts for a key with fixed options, for shell
/// completion. A text setting has none.
pub(crate) fn values_of(key: &str) -> Vec<String> {
    definitions()
        .iter()
        .find(|d| d.key == key)
        .map(|d| d.options.iter().map(option_text).collect())
        .unwrap_or_default()
}

fn known_keys() -> String {
    definitions()
        .iter()
        .map(|d| d.key)
        .collect::<Vec<_>>()
        .join(", ")
}

fn valid_text(key: &str, text: &str) -> bool {
    if text.chars().count() > 200
        || text
            .chars()
            .any(|c| c.is_control() || matches!(c, '\u{2028}' | '\u{2029}'))
    {
        return false;
    }
    !matches!(key, "session.titleRule" | "task.nameRule")
        || fill_session_rule(text, "", "", "", "").is_some()
}

/// Fills a title rule. An empty rule turns the title off.
fn fill_label_rule(
    rule: &str,
    request: &str,
    repo: &Path,
    run: &str,
    ticket_title: impl FnOnce() -> std::io::Result<Option<String>>,
) -> Option<String> {
    if rule.is_empty() {
        return None;
    }
    let repo = repo
        .file_name()
        .map(|name| name.to_string_lossy())
        .unwrap_or_default();
    let label = if rule.contains("{label}") {
        crate::session_title::request_label(request, ticket_title)
    } else {
        String::new()
    };
    let request = if rule.contains("{request}") {
        scrub_title(first_title_line(request))
    } else {
        String::new()
    };
    let title = fill_session_rule(rule, &label, &request, &repo, run)?;
    Some(short_title(&title))
}

fn fill_session_rule(
    mut rule: &str,
    label: &str,
    request: &str,
    repo: &str,
    run: &str,
) -> Option<String> {
    let mut title = String::new();
    while let Some(index) = rule.find(['{', '}']) {
        title.push_str(&rule[..index]);
        let (placeholder, rest) = rule[index..].split_once('}')?;
        title.push_str(match placeholder {
            "{label" => label,
            "{request" => request,
            "{repo" => repo,
            "{run" => run,
            _ => return None,
        });
        rule = rest;
    }
    title.push_str(rule);
    Some(title)
}

fn invalid(path: &Path, key: &str) -> Refusal {
    Refusal::new(
        "settings-invalid",
        format!("Cannot read settings at {} ({key}).", path.display()),
        format!(
            "Fix {} as a JSON object; use booleans for pullRequest.hold, pullRequest.draft, pullRequest.issueComment, planReview.team, approval.express and notify.waiting, reuse, new, ask or off for worktree.mode, off, complex, most or every for pullRequest.artifacts and planReview.diagram, update or keep for pullRequest.description, off, 5m, 10m, 30m or 1h for owner.away, high, medium or low for review.autofix, inherit, off or on for mutation.mode, default, close-calls or every-choice for questions.level, and off, strict, standard or autonomous for humanGates.level. Rules take one line of at most 200 characters with no control characters; the session title rule accepts only {{label}}, {{request}}, {{repo}} and {{run}} placeholders. Check {key}, then retry.",
            path.display()
        ),
    )
}
fn read_object(path: &Path, optional: bool) -> Result<Value, Refusal> {
    read_sections(
        path,
        optional,
        &[
            "pullRequest",
            "worktree",
            "owner",
            "planReview",
            "approval",
            "review",
            "branch",
            "session",
            "task",
            "questions",
            "notify",
            "mutation",
        ],
    )
}
fn read_sections(path: &Path, optional: bool, sections: &[&str]) -> Result<Value, Refusal> {
    let text = match fs::read_to_string(path) {
        Ok(text) => text,
        Err(error) if optional && error.kind() == std::io::ErrorKind::NotFound => {
            return Ok(json!({}));
        }
        Err(_) => return Err(invalid(path, &known_keys())),
    };
    let object: Ordered = serde_json::from_str(&text)
        .map_err(|error| invalid(path, &format!("{}: {error}", known_keys())))?;
    for (key, raw) in &object.0 {
        if sections.contains(&key.as_str()) {
            let _: Ordered = serde_json::from_str(raw.get())
                .map_err(|error| invalid(path, &format!("{key}: {error}")))?;
        }
    }
    let value: Value = serde_json::from_str(&text).map_err(|_| invalid(path, &known_keys()))?;
    if !value.is_object() {
        return Err(invalid(path, &known_keys()));
    }
    Ok(value)
}
fn selected(value: &Value, definition: &Definition, path: &Path) -> Result<Option<Value>, Refusal> {
    let (section, field) = definition
        .key
        .split_once('.')
        .expect("setting has a section");
    let Some(section) = value.get(section) else {
        return Ok(None);
    };
    // A personal file from before the core stopped asking may hold `ask`. It reads as unset,
    // so the run keeps the description (contract §12).
    if definition.key == "pullRequest.description" && section.get(field) == Some(&json!("ask")) {
        return Ok(None);
    }
    if !section.is_object() {
        return Err(invalid(path, definition.key));
    }
    section
        .get(field)
        .map(|value| validate(value, definition, path))
        .transpose()
}
fn validate(value: &Value, definition: &Definition, path: &Path) -> Result<Value, Refusal> {
    let valid = if definition.is_text() {
        value
            .as_str()
            .is_some_and(|text| valid_text(definition.key, text))
    } else {
        definition
            .options
            .iter()
            .any(|option| option.value == *value)
            || (takes_own_text(definition.key)
                && value
                    .as_str()
                    .is_some_and(crate::branch_prefix::valid_prefix))
    };
    if valid {
        Ok(value.clone())
    } else {
        Err(invalid(path, definition.key))
    }
}
/// Whether the owner can type a value of their own besides the options of the setting `key`.
fn takes_own_text(key: &str) -> bool {
    key == "branch.prefix"
}
fn personal_path(override_path: Option<OsString>, home: Option<OsString>) -> Option<PathBuf> {
    match override_path {
        Some(path) if path.is_empty() => None,
        Some(path) => Some(PathBuf::from(path)),
        None => home.map(|home| PathBuf::from(home).join(".config/adlc/settings.json")),
    }
}
#[cfg(test)]
thread_local! {
    static TEST_PATH: std::cell::RefCell<Option<PathBuf>> = const { std::cell::RefCell::new(None) };
    // Each test thread gets its own folder; it is removed when the thread ends.
    static TEST_DEFAULT_DIR: crate::testutil::Scratch = crate::testutil::temp_dir("personal-settings");
}

#[cfg(test)]
pub(crate) struct TestSettingsGuard {
    previous: Option<PathBuf>,
    _not_send: std::marker::PhantomData<std::rc::Rc<()>>,
}

#[cfg(test)]
impl Drop for TestSettingsGuard {
    fn drop(&mut self) {
        TEST_PATH.with(|slot| *slot.borrow_mut() = self.previous.take());
    }
}

#[cfg(test)]
pub(crate) fn test_settings(path: &Path) -> TestSettingsGuard {
    let previous = TEST_PATH.with(|slot| slot.replace(Some(path.to_owned())));
    TestSettingsGuard {
        previous,
        _not_send: std::marker::PhantomData,
    }
}

thread_local! {
    /// The personal settings file of the engine call on this thread, when one runs: `Some(None)`
    /// means that the engine reads no personal file. See [`with_file`].
    static ENGINE_FILE: std::cell::RefCell<Option<Option<PathBuf>>> = const { std::cell::RefCell::new(None) };
}

/// Runs `f` with `file` as the personal settings file of this thread. `None` means no personal
/// file, so every setting has its default. The engine sets it for each call, from
/// [`Engine::with_settings`](crate::engine::Engine::with_settings). A call nested in another
/// restores the outer file when it returns.
pub(crate) fn with_file<R>(file: Option<&Path>, f: impl FnOnce() -> R) -> R {
    struct Restore(Option<Option<PathBuf>>);
    impl Drop for Restore {
        fn drop(&mut self) {
            ENGINE_FILE.with(|slot| *slot.borrow_mut() = self.0.take());
        }
    }
    let previous = ENGINE_FILE.with(|slot| slot.replace(Some(file.map(Path::to_owned))));
    let _restore = Restore(previous);
    f()
}

static ALLOW_PERSONAL_FILE: std::sync::atomic::AtomicBool =
    std::sync::atomic::AtomicBool::new(false);

/// Lets calls outside an [`Engine`](crate::engine::Engine) read the person's settings file from
/// `ADLC_NEXT_SETTINGS` or the home folder. Only the `adlc-next` binary calls this, so
/// integration tests and embedded callers never read the machine's personal settings.
pub fn allow_personal_file() {
    ALLOW_PERSONAL_FILE.store(true, std::sync::atomic::Ordering::Relaxed);
}

/// The person's settings file, from `ADLC_NEXT_SETTINGS` or the home folder. Only the process
/// that a person starts reads it; it gives the path to the engine.
pub(crate) fn personal_file() -> Option<PathBuf> {
    personal_path(
        std::env::var_os("ADLC_NEXT_SETTINGS"),
        std::env::var_os(if cfg!(unix) { "HOME" } else { "USERPROFILE" }),
    )
}

pub(crate) fn configured_path() -> Option<PathBuf> {
    let engine = ENGINE_FILE.with(|slot| slot.borrow().clone());
    #[cfg(test)]
    {
        // A file that the unit test chose wins. An engine without a file reads the thread's own
        // folder, which a unit test can fill.
        Some(TEST_PATH.with(|slot| {
            slot.borrow()
                .clone()
                .or(engine.flatten())
                .unwrap_or_else(|| TEST_DEFAULT_DIR.with(|dir| dir.join("settings.json")))
        }))
    }
    #[cfg(not(test))]
    {
        engine.unwrap_or_else(|| {
            ALLOW_PERSONAL_FILE
                .load(std::sync::atomic::Ordering::Relaxed)
                .then(personal_file)
                .flatten()
        })
    }
}

#[cfg(test)]
mod test_path_tests {
    use super::*;

    #[test]
    fn configured_path_never_defaults_to_personal_home_settings() {
        let home = std::env::var_os(if cfg!(unix) { "HOME" } else { "USERPROFILE" });
        let personal = home.map(|home| PathBuf::from(home).join(".config/adlc/settings.json"));
        assert!(configured_path().is_some());
        assert_ne!(configured_path(), personal);
    }

    #[test]
    fn test_settings_paths_are_isolated_across_threads() {
        let dir = crate::testutil::temp_dir("settings-thread-isolation");
        let first = dir.join("first.json");
        let second = dir.join("second.json");
        let barrier = std::sync::Barrier::new(2);
        std::thread::scope(|scope| {
            for path in [&first, &second] {
                let barrier = &barrier;
                let dir = &dir;
                scope.spawn(move || {
                    let _guard = test_settings(path);
                    barrier.wait();
                    assert_eq!(configured_path().as_deref(), Some(path.as_path()));
                    set(dir, "approval.express", "true").unwrap();
                });
            }
        });
        assert!(Settings::read(&first).unwrap().approval_express);
        assert!(Settings::read(&second).unwrap().approval_express);
    }
}
pub(crate) fn first_title_line(text: &str) -> &str {
    text.split(['\n', '\r', '\u{2028}', '\u{2029}'])
        .next()
        .unwrap_or_default()
}

pub(crate) fn scrub_title(text: &str) -> String {
    let known = adlc_evidence::known_from_env();
    let known: Vec<_> = known.iter().map(String::as_str).collect();
    adlc_evidence::scrub(text, &known)
}

pub(crate) fn title_chars(text: &str) -> impl Iterator<Item = char> + '_ {
    text.chars().filter(|c| *c != '`').map(|c| {
        if c.is_control() || matches!(c, '\u{2028}' | '\u{2029}') {
            ' '
        } else {
            c
        }
    })
}

pub(crate) fn short_title(text: &str) -> String {
    let mut chars = title_chars(text);
    let mut short: String = chars.by_ref().take(80).collect();
    if chars.next().is_some() {
        short.pop();
        short.push('…');
    }
    short
}

impl Settings {
    pub fn load() -> Result<Self, Refusal> {
        Self::load_for_run(false)
    }
    /// Choices that already controlled run steps before packet preferences.
    pub(crate) fn load_legacy() -> Result<Self, Refusal> {
        Self::load_for_run(true)
    }
    pub(crate) fn load_for_run(eval: bool) -> Result<Self, Refusal> {
        configured_path().map_or(Ok(Self::default()), |path| Self::read_for_run(&path, eval))
    }
    pub fn from_paths(
        override_path: Option<OsString>,
        home: Option<OsString>,
    ) -> Result<Self, Refusal> {
        personal_path(override_path, home).map_or(Ok(Self::default()), |path| Self::read(&path))
    }
    pub fn read(path: &Path) -> Result<Self, Refusal> {
        Self::read_for_run(path, false)
    }

    pub(crate) fn session_title(
        &self,
        request: &str,
        repo: &Path,
        run: &str,
        ticket_title: impl FnOnce() -> std::io::Result<Option<String>>,
    ) -> Option<String> {
        fill_label_rule(&self.session_title_rule, request, repo, run, ticket_title)
    }

    /// The label of the OpenChamber worktree task, by `task.nameRule`. `None` turns naming off.
    pub(crate) fn task_name(
        &self,
        request: &str,
        repo: &Path,
        run: &str,
        ticket_title: impl FnOnce() -> std::io::Result<Option<String>>,
    ) -> Option<String> {
        fill_label_rule(&self.task_name_rule, request, repo, run, ticket_title)
    }
    fn read_for_run(path: &Path, legacy_only: bool) -> Result<Self, Refusal> {
        let value = if legacy_only {
            read_sections(path, true, &["pullRequest", "worktree", "owner"])?
        } else {
            read_object(path, true)?
        };
        let definitions = definitions();
        let get = |key| -> Result<Value, Refusal> {
            let definition = definitions
                .iter()
                .find(|d| d.key == key)
                .expect("known setting");
            Ok(selected(&value, definition, path)?.unwrap_or_else(|| definition.default.clone()))
        };
        let boolean =
            |key| -> Result<bool, Refusal> { Ok(get(key)?.as_bool().expect("validated boolean")) };
        let text = |key| -> Result<String, Refusal> {
            Ok(get(key)?.as_str().expect("validated text").to_owned())
        };
        Ok(Self {
            pull_request_hold: boolean("pullRequest.hold")?,
            worktree_mode: serde_json::from_value(get("worktree.mode")?).expect("validated mode"),
            owner_away: text("owner.away")?,
            ..if legacy_only {
                Self::default()
            } else {
                Self {
                    plan_review_team: boolean("planReview.team")?,
                    approval_express: boolean("approval.express")?,
                    pull_request_draft: boolean("pullRequest.draft")?,
                    pull_request_issue_comment: boolean("pullRequest.issueComment")?,
                    pull_request_artifacts: {
                        let definition = definitions
                            .iter()
                            .find(|d| d.key == "pullRequest.artifacts")
                            .expect("known setting");
                        selected(&value, definition, path)?
                            .and_then(|value| value.as_str().and_then(ArtifactsLevel::parse))
                    },
                    plan_review_diagram: {
                        let definition = definitions
                            .iter()
                            .find(|d| d.key == "planReview.diagram")
                            .expect("known setting");
                        selected(&value, definition, path)?
                            .and_then(|value| value.as_str().and_then(ArtifactsLevel::parse))
                    },
                    // Unset stays `None`, so an answer that a run already holds still decides.
                    pull_request_description: {
                        let definition = definitions
                            .iter()
                            .find(|d| d.key == "pullRequest.description")
                            .expect("known setting");
                        selected(&value, definition, path)?
                            .and_then(|value| value.as_str().and_then(DescriptionChoice::parse))
                    },
                    pull_request_title_rule: text("pullRequest.titleRule")?,
                    pull_request_description_rule: text("pullRequest.descriptionRule")?,
                    commit_subject_rule: text("commit.subjectRule")?,
                    branch_name_rule: text("branch.nameRule")?,
                    branch_prefix: text("branch.prefix")?,
                    session_title_rule: text("session.titleRule")?,
                    task_name_rule: text("task.nameRule")?,
                    questions_level: serde_json::from_value(get("questions.level")?)
                        .expect("validated questions level"),
                    agent_answers: boolean("questions.agentAnswers")?,
                    notify_waiting: boolean("notify.waiting")?,
                    human_gates_level: adlc_signals::gates::Level::parse(&text(
                        "humanGates.level",
                    )?),
                    review_autofix: {
                        let definition = definitions
                            .iter()
                            .find(|d| d.key == "review.autofix")
                            .expect("known setting");
                        selected(&value, definition, path)?
                            .and_then(|value| value.as_str().and_then(Autofix::parse))
                    },
                    mutation_mode: adlc_packs::config::MutationMode::parse(&text("mutation.mode")?),
                    ..Self::default()
                }
            }
        })
    }

    /// Resolve team review against the run's base, never the working tree.
    pub fn team_review(
        &self,
        repo: &crate::git::Repo,
        st: &crate::state::RunState,
    ) -> Result<PlanReview, Refusal> {
        if st.eval {
            return Ok(PlanReview::default());
        }
        let mut review = crate::signals::run_base_config(repo, st)?
            .as_ref()
            .map(repository_plan_review)
            .transpose()?
            .unwrap_or_default();
        review.team |= self.plan_review_team;
        Ok(review)
    }
}

/// The `review.autofix` level that a new run fixes (contract §6, "Review: rounds"). An eval
/// run takes its `review` policy. Otherwise the personal value wins over the run base's
/// `review.autofix`, and the default is `medium`. The working tree never changes it.
pub(crate) fn run_autofix(
    personal: Option<Autofix>,
    repo: &crate::git::Repo,
    st: &crate::state::RunState,
    eval: Option<&crate::eval::EvalMode>,
) -> Result<Autofix, Refusal> {
    if let Some(mode) = eval {
        return Ok(mode.review_autofix());
    }
    if let Some(level) = personal {
        return Ok(level);
    }
    Ok(crate::signals::run_base_config(repo, st)?
        .as_ref()
        .map(repository_autofix)
        .transpose()?
        .flatten()
        .unwrap_or_default())
}

/// The mutation mode that a new run fixes (contract §6, "Mutation: off"). An eval run takes
/// its `mutation` policy. Otherwise a personal `off` or `on` wins over the run base's
/// `mutation.mode`, and the default is `off`. The working tree never changes it.
pub(crate) fn run_mutation(
    personal: Option<adlc_packs::config::MutationMode>,
    repo: &crate::git::Repo,
    st: &crate::state::RunState,
    eval: Option<&crate::eval::EvalMode>,
) -> Result<crate::state::MutationChoice, Refusal> {
    use crate::state::MutationChoice;
    if let Some(mode) = eval {
        return Ok(MutationChoice::new(mode.mutation_mode(), "eval"));
    }
    if let Some(mode) = personal {
        return Ok(MutationChoice::new(mode, "personal"));
    }
    let repository = crate::signals::run_base_config(repo, st)?
        .as_ref()
        .map(repository_mutation)
        .transpose()?
        .flatten();
    Ok(match repository {
        Some(mode) => MutationChoice::new(mode, "repository"),
        None => MutationChoice::new(adlc_packs::config::MutationMode::Off, "default"),
    })
}

/// Fixes the mutation mode of an open run that has none, such as a run that an older core
/// started (contract §6, "Mutation: off"). The mode is the one that [`run_mutation`] gives
/// now. The run state in `dir` keeps it, so it does not change for the rest of the run.
/// Returns the notice that tells the owner the mode and its source, or `None` when the run
/// already has a mode.
pub(crate) fn fix_missing_mutation(
    repo: &crate::git::Repo,
    dir: &Path,
    st: &mut crate::state::RunState,
    eval: Option<&crate::eval::EvalMode>,
) -> Result<Option<String>, Refusal> {
    if st.mutation_mode.is_some() || st.status != crate::state::RunStatus::Open {
        return Ok(None);
    }
    let personal = Settings::load_for_run(st.eval)
        .unwrap_or_default()
        .mutation_mode;
    let choice = run_mutation(personal, repo, st, eval)?;
    let notice = missing_mutation_notice(&choice);
    st.mutation_mode = Some(choice);
    crate::state::save_atomic(dir, st).map_err(|error| {
        Refusal::new(
            "state-io",
            format!("Cannot save the run's mutation mode: {error}."),
            "Make the run folder writable, then call next.",
        )
    })?;
    Ok(Some(notice))
}

/// The one-time notice for a mutation mode that the core fixed after `start`.
fn missing_mutation_notice(choice: &crate::state::MutationChoice) -> String {
    let from = match choice.source.as_str() {
        "eval" => "the eval policy",
        "personal" => "your personal mutation.mode",
        "repository" => "mutation.mode in .adlc/config.json at the run base",
        _ => "the default",
    };
    format!(
        "Mutation testing is {} for this run ({}: {from}). An older core started the run without a mutation mode, so the core chose it now. It stays the same for the rest of the run.",
        choice.mode().as_str(),
        choice.source
    )
}

/// The `mutation.mode` value of a repository config.
pub(crate) fn repository_mutation(
    value: &Value,
) -> Result<Option<adlc_packs::config::MutationMode>, Refusal> {
    adlc_packs::config::mutation_mode(value)
        .map_err(|message| Refusal::new("config", message, "Fix .adlc/config.json, then retry."))
}

/// The `review.autofix` value of a repository config.
pub(crate) fn repository_autofix(value: &Value) -> Result<Option<Autofix>, Refusal> {
    adlc_review::config::autofix(value)
        .map_err(|message| Refusal::new("config", message, "Fix .adlc/config.json, then retry."))
}

/// The `pullRequest.artifacts` value of a repository config.
pub(crate) fn repository_artifacts(value: &Value) -> Result<Option<ArtifactsLevel>, Refusal> {
    adlc_paths::config::pull_request_artifacts(value).map_err(|error| {
        Refusal::new(
            "config",
            error.message,
            "Fix .adlc/config.json, then retry.",
        )
    })
}

/// The default artifacts level depends on origin, not on the shared level type's default.
fn artifacts_default(top: &Path) -> ArtifactsLevel {
    if crate::pull_request_step::has_github_origin(top) {
        ArtifactsLevel::Complex
    } else {
        ArtifactsLevel::Off
    }
}

/// The pull request artifacts level of a run (contract §6, "`pull-request`: artifacts"). An
/// eval run is always `off`. Otherwise the level that `start` set for the run wins, then the
/// personal value, then the run base's `pullRequest.artifacts`. Without a value, a GitHub origin
/// defaults to `complex`, and other origins to `off`. The working tree never changes it.
pub(crate) fn run_artifacts(
    top: &Path,
    run: Option<ArtifactsLevel>,
    personal: Option<ArtifactsLevel>,
    eval: bool,
    base: Option<&Value>,
) -> Result<ArtifactsLevel, Refusal> {
    if eval {
        return Ok(ArtifactsLevel::Off);
    }
    if let Some(level) = run.or(personal) {
        return Ok(level);
    }
    Ok(base
        .map(repository_artifacts)
        .transpose()?
        .flatten()
        .unwrap_or_else(|| artifacts_default(top)))
}

/// The plan diagram level of a run (contract §7.2, "Packet field: `planDiagram`"). An eval run
/// is always `off`. Otherwise the level that `start` set for the run wins, then the personal
/// value, then the run base's `planReview.diagram`, and the default is `off`.
pub(crate) fn run_diagram(
    run: Option<ArtifactsLevel>,
    personal: Option<ArtifactsLevel>,
    eval: bool,
    base: Option<&Value>,
) -> Result<ArtifactsLevel, Refusal> {
    if eval {
        return Ok(ArtifactsLevel::Off);
    }
    if let Some(level) = run.or(personal) {
        return Ok(level);
    }
    Ok(base
        .map(repository_plan_review)
        .transpose()?
        .and_then(|review| review.diagram)
        .unwrap_or_default())
}

pub(crate) fn repository_plan_review(value: &Value) -> Result<PlanReview, Refusal> {
    PlanReview::from_config(value).map_err(|error| {
        Refusal::new(
            "config",
            error.message,
            "Fix .adlc/config.json, then retry.",
        )
    })
}

/// The `humanGates` section of a config or policy object (contract §12).
pub(crate) fn repository_human_gates(
    value: &Value,
) -> Result<Option<adlc_signals::gates::HumanGates>, Refusal> {
    adlc_signals::gates::HumanGates::from_config(value)
        .map_err(|error| Refusal::new("config", error.message, "Fix humanGates, then retry."))
}

/// The effective human gate table of the working tree at `top`, for `doctor`.
/// `None` when neither `.adlc/config.json` nor its policy file holds the section.
pub(crate) fn human_gate_table(
    top: &Path,
) -> Result<Option<adlc_signals::gates::Effective>, Refusal> {
    let config_path = top.join(".adlc/config.json");
    let config = read_sections(&config_path, true, &[adlc_signals::gates::KEY])?;
    let repository = repository_human_gates(&config)?;
    let organisation = match config.get("policy").and_then(Value::as_str) {
        Some(path)
            if !path.is_empty()
                && !path.contains(['\\', ':'])
                && Path::new(path)
                    .components()
                    .all(|component| matches!(component, Component::Normal(_))) =>
        {
            let path = top.join(path);
            if fs::symlink_metadata(&path).is_ok_and(|meta| meta.is_file()) {
                repository_human_gates(&read_sections(&path, false, &[adlc_signals::gates::KEY])?)?
            } else {
                None
            }
        }
        _ => None,
    };
    Ok((repository.is_some() || organisation.is_some())
        .then(|| adlc_signals::gates::effective(repository.as_ref(), organisation.as_ref())))
}

fn approval_lock_value(key: &str) -> Option<bool> {
    match key {
        "approval.express" => Some(false),
        "planReview.team" => Some(true),
        _ => None,
    }
}

struct Resolved {
    definition: Definition,
    current: Value,
    source: &'static str,
    locked_by: Option<PathBuf>,
    lock_conflict: bool,
    note: Option<String>,
}
struct Context {
    file: Option<PathBuf>,
    values: Vec<Resolved>,
    human_gates: adlc_signals::gates::Effective,
}
impl Context {
    fn load(cwd: &Path) -> Result<Self, Refusal> {
        let file = configured_path();
        let personal = file
            .as_deref()
            .map(|path| read_object(path, true))
            .transpose()?
            .unwrap_or(json!({}));
        let repo = crate::git::discover(cwd).ok();
        let config_path = repo.as_ref().map(|repo| repo.top.join(".adlc/config.json"));
        let config = config_path
            .as_deref()
            .map(|path| {
                read_sections(
                    path,
                    true,
                    &[
                        "pullRequest",
                        "worktree",
                        "owner",
                        "review",
                        "mutation",
                        adlc_signals::gates::KEY,
                    ],
                )
            })
            .transpose()?
            .unwrap_or(json!({}));
        let review = repository_plan_review(&config)?;
        let autofix = repository_autofix(&config)?;
        let mutation = repository_mutation(&config)?;
        let artifacts = repository_artifacts(&config)?;
        let repository_gates = repository_human_gates(&config)?;
        // Mirror BasePolicy's repository-relative data-path rules, but read the working tree.
        // This is advice, not the gate's trusted-base policy enforcement.
        let policy_path = config
            .get("policy")
            .map(|value| {
                let path = value
                    .as_str()
                    .filter(|path| !path.is_empty())
                    .ok_or_else(|| invalid(config_path.as_deref().unwrap(), "policy"))?;
                if path.contains(['\\', ':'])
                    || Path::new(path)
                        .components()
                        .any(|component| !matches!(component, Component::Normal(_)))
                {
                    return Err(invalid(config_path.as_deref().unwrap(), "policy"));
                }
                Ok(repo
                    .as_ref()
                    .expect("config belongs to repository")
                    .top
                    .join(path))
            })
            .transpose()?;
        let policy = policy_path
            .as_deref()
            .map(|path| {
                let metadata = fs::symlink_metadata(path).map_err(|error| {
                    if error.kind() == std::io::ErrorKind::NotFound {
                        Refusal::new("settings-invalid", format!("The policy file named in .adlc/config.json does not exist: {}.", path.display()),
                            "Create the policy file or remove `policy` from .adlc/config.json, then retry.")
                    } else {
                        invalid(path, "policy")
                    }
                })?;
                let top = repo.as_ref().expect("policy belongs to repository").top.canonicalize()
                    .map_err(|_| invalid(path, "policy"))?;
                let real = path.canonicalize().map_err(|_| invalid(path, "policy"))?;
                if metadata.is_symlink() || !metadata.is_file() || !real.starts_with(top) {
                    return Err(Refusal::new("settings-invalid", format!("Cannot read policy at {}.", path.display()),
                        "Replace the policy path with a regular, non-symlink file inside the repository, then retry."));
                }
                read_sections(path, false, &["lock", adlc_signals::gates::KEY])
            })
            .transpose()?
            .unwrap_or(json!({}));
        if policy.get("lock").is_some_and(|lock| !lock.is_object()) {
            return Err(invalid(policy_path.as_deref().unwrap(), "lock"));
        }
        let organisation_gates = repository_human_gates(&policy)?;
        let human_gates =
            adlc_signals::gates::effective(repository_gates.as_ref(), organisation_gates.as_ref());
        let mut values = Vec::new();
        for mut definition in definitions() {
            if definition.key == "pullRequest.artifacts"
                && let Some(repo) = &repo
            {
                definition.default = json!(artifacts_default(&repo.top).as_str());
            }
            let mut current = definition.default.clone();
            let mut source = "default";
            if definition.key == "worktree.mode"
                && let Some(path) = &config_path
                && let Some(value) = selected(&config, &definition, path)?
            {
                current = value;
                source = "repository";
            }
            if definition.key == "planReview.team" && review.team {
                current = json!(true);
                source = "repository";
            }
            if definition.key == "planReview.diagram"
                && let Some(level) = review.diagram
            {
                current = json!(level.as_str());
                source = "repository";
            }
            if definition.key == "review.autofix"
                && let Some(level) = autofix
            {
                current = json!(level.as_str());
                source = "repository";
            }
            if definition.key == "pullRequest.artifacts"
                && let Some(level) = artifacts
            {
                current = json!(level.as_str());
                source = "repository";
            }
            if let Some(path) = &file
                && let Some(value) = selected(&personal, &definition, path)?
            {
                current = value;
                source = "personal";
            }
            let mut note = None;
            if definition.key == "mutation.mode"
                && current == "inherit"
                && let Some(mode) = mutation
            {
                note = Some(format!(
                    "Inherit uses mutation.mode {} from .adlc/config.json.",
                    mode.as_str()
                ));
            }
            let mut lock_conflict = false;
            let key = definition.key;
            let locked_by = if let Some(value) = policy.get("lock").and_then(|lock| lock.get(key)) {
                let path = policy_path.as_ref().expect("lock belongs to policy");
                let value = validate(value, &definition, path)?;
                if let Some(allowed) = approval_lock_value(key)
                    && value != allowed
                {
                    note = Some(format!(
                        "Organisation policy at {} locks {key} to {value}, which is ignored because a policy can lock this setting only to {allowed}.",
                        path.display()
                    ));
                    None
                } else {
                    // Unlike the listing's precedence, either team setting can enable it for a run.
                    lock_conflict = match key {
                        "approval.express" => current == true,
                        "planReview.team" => current == false && !review.team,
                        _ => false,
                    };
                    if lock_conflict {
                        let personal = file.as_ref().map_or_else(
                            || "your personal settings".into(),
                            |file| format!("your personal settings at {}", file.display()),
                        );
                        note = Some(if key == "approval.express" {
                            format!(
                                "Runs read approval.express from {personal}, which say true; set it to false to match the organisation policy at {}.",
                                path.display()
                            )
                        } else {
                            format!(
                                "Runs read planReview.team from {personal} and from .adlc/config.json, which leave it off; set it to true to match the organisation policy at {}.",
                                path.display()
                            )
                        });
                    }
                    current = value;
                    source = "organisation";
                    Some(path.clone())
                }
            } else {
                None
            };
            values.push(Resolved {
                definition,
                current,
                source,
                locked_by,
                lock_conflict,
                note,
            });
        }
        Ok(Self {
            file,
            values,
            human_gates,
        })
    }
    fn json(&self, exe: &str) -> Value {
        let settings: Vec<_> = self
            .values
            .iter()
            .map(|resolved| {
                let mut value =
                    serde_json::to_value(&resolved.definition).expect("serializable definition");
                value["current"] = resolved.current.clone();
                value["source"] = json!(resolved.source);
                value["lockedBy"] = resolved
                    .locked_by
                    .as_ref()
                    .map(|file| json!({"level":"organisation", "file":file}))
                    .unwrap_or(Value::Null);
                if let Some(note) = &resolved.note {
                    value["note"] = json!(note);
                }
                for (printed, option) in value["options"]
                    .as_array_mut()
                    .expect("options")
                    .iter_mut()
                    .zip(&resolved.definition.options)
                {
                    let answer = option_text(option);
                    printed["apply"] = apply(exe, resolved.definition.key, &answer);
                }
                if resolved.definition.is_text() || takes_own_text(resolved.definition.key) {
                    value["apply"] = apply(exe, resolved.definition.key, "<text>");
                }
                value
            })
            .collect();
        let mut ask = serde_json::Map::new();
        let mut options = Vec::new();
        for resolved in &self.values {
            if resolved.locked_by.is_some() && !resolved.lock_conflict {
                continue;
            }
            let definition = &resolved.definition;
            if definition.is_text() {
                let current = resolved.current.as_str().expect("validated text");
                let label = if current.is_empty() {
                    "(empty)"
                } else {
                    current
                };
                options
                    .push(json!({"label":definition.title,"description":format!("Now: {label}")}));
                // The harness adds a free-form answer. No choices makes it the only answer.
                ask.insert(definition.key.into(), json!({"questions":[{"header":definition.title,"question":definition.meaning,"options":[]}]}));
                continue;
            }
            let run_current = if resolved.lock_conflict {
                json!(
                    !resolved
                        .current
                        .as_bool()
                        .expect("approval lock is boolean")
                )
            } else {
                resolved.current.clone()
            };
            // The owner's own text, such as a branch prefix, is not one of the options.
            let label = definition
                .options
                .iter()
                .find(|option| option.value == run_current)
                .map_or_else(
                    || {
                        run_current
                            .as_str()
                            .expect("validated own text")
                            .to_string()
                    },
                    |option| option.label.to_string(),
                );
            options.push(json!({"label":definition.title,"description":format!("Now: {label}")}));
            let choices: Vec<_> = definition.options.iter()
                .filter(|option| !resolved.lock_conflict || option.value == resolved.current)
                .map(|option| json!({"label":option.label,
                    "description":format!("{}{}", option.description, if option.value == run_current { " (current)" } else { "" })})).collect();
            ask.insert(definition.key.into(), json!({"questions":[{"header":definition.title,"question":definition.meaning,"options":choices}]}));
        }
        let mut questions = json!({"ask":ask});
        // With every setting locked there is nothing to pick, so the flow stops.
        if !options.is_empty() {
            questions["select"] = json!({"questions":[{"header":"Settings","question":"Which settings do you want to change?","multiple":true,"options":options}]});
        }
        json!({"ok":true,"file":self.file,"settings":settings,"questions":questions,"humanGates":self.human_gates})
    }
}
/// The one question about notifications at the first real `start` (contract §12,
/// "Notifications"): `None` when the personal file sets `notify.waiting`, or the core cannot
/// name the file or its own path, so no answer could be saved.
pub(crate) fn notify_question() -> Option<Value> {
    let path = configured_path()?;
    let value = match std::fs::read_to_string(&path) {
        Ok(text) => serde_json::from_str::<Value>(&text).ok()?,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => json!({}),
        Err(_) => return None,
    };
    if !value
        .get("notify")
        .and_then(|notify| notify.get("waiting"))
        .is_none_or(Value::is_null)
    {
        return None;
    }
    let exe = current_core().ok()?;
    Some(json!({
        "question": "Notify you when a run waits for you or finishes?",
        "options": [
            {"label": "Yes", "apply": apply(&exe, "notify.waiting", "true")},
            {"label": "No", "apply": apply(&exe, "notify.waiting", "false")},
        ],
        "instruction": "Ask the owner this yes/no question once, with the question tool when there is one, beside the packet's work; do not wait for the answer to go on. Run the apply.command of the owner's answer word for word. The answer is saved, so adlc-next does not ask again.",
    }))
}

fn apply(exe: &str, key: &str, answer: &str) -> Value {
    let args = ["settings", "set", key, answer];
    let command = format!(
        "{} settings set {key} {}",
        shell_quote(exe),
        shell_quote(answer)
    );
    json!({"args":args,"command":command})
}
/// The `worktree.mode` that applies in `cwd`: organisation lock, then personal, then repository.
pub(crate) fn effective_worktree_mode(cwd: &Path) -> Result<WorktreeMode, Refusal> {
    let context = Context::load(cwd)?;
    let value = context
        .values
        .iter()
        .find(|resolved| resolved.definition.key == "worktree.mode")
        .map(|resolved| resolved.current.clone())
        .unwrap_or_default();
    Ok(serde_json::from_value(value).unwrap_or_default())
}
/// The prefix of a branch that a new run makes, by `branch.prefix` in `cwd`: `rafael` for
/// `rafael/add-csv-export`. `None` when the name that the setting names cannot be read.
pub(crate) fn effective_branch_prefix(cwd: &Path) -> Option<String> {
    let setting = Context::load(cwd)
        .ok()?
        .values
        .iter()
        .find(|resolved| resolved.definition.key == "branch.prefix")
        .and_then(|resolved| resolved.current.as_str().map(str::to_owned))?;
    crate::branch_prefix::resolve_here(&setting)
}
pub fn list(cwd: &Path) -> Result<Value, Refusal> {
    let exe = current_core()?;
    Ok(Context::load(cwd)?.json(&exe))
}

fn current_core() -> Result<String, Refusal> {
    let path = std::env::current_exe().map_err(|_| unprintable_core())?;
    core_path(path)
}

fn unprintable_core() -> Refusal {
    Refusal::new(
        "settings-invalid",
        "Cannot print the absolute path of the running core.",
        "Run settings from a core binary at a UTF-8 path, then retry.",
    )
}

/// Linux names a running binary that was removed or replaced with this suffix.
/// That path no longer names the running core, so it must not be printed or allowed.
fn core_path(path: PathBuf) -> Result<String, Refusal> {
    let text = path
        .into_os_string()
        .into_string()
        .map_err(|_| unprintable_core())?;
    if text.ends_with(" (deleted)") {
        return Err(Refusal::new(
            "settings-invalid",
            "The running core was replaced or removed on disk.",
            "Restart the harness so that it starts the installed core, then retry.",
        ));
    }
    Ok(text)
}

fn shell_quote(text: &str) -> String {
    if !text.is_empty()
        && text
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || b"/_-.".contains(&byte))
    {
        text.into()
    } else {
        single_quote(text)
    }
}
pub(crate) fn single_quote(text: &str) -> String {
    adlc_paths::quote::shell_quote(text)
}
fn option_text(option: &OptionValue) -> String {
    option
        .value
        .as_str()
        .map_or_else(|| option.value.to_string(), str::to_string)
}
fn match_answer(definition: &Definition, answer: &str) -> Option<Value> {
    if definition.is_text() {
        return valid_text(definition.key, answer).then(|| json!(answer));
    }
    definition
        .options
        .iter()
        .find(|option| {
            option.label.eq_ignore_ascii_case(answer)
                || option_text(option).eq_ignore_ascii_case(answer)
        })
        .map(|option| option.value.clone())
        .or_else(|| {
            (takes_own_text(definition.key) && crate::branch_prefix::valid_prefix(answer))
                .then(|| json!(answer))
        })
}

pub(crate) fn validate_confirmation(key: &str, answer: &str) -> Result<Value, Refusal> {
    let definition = definitions()
        .into_iter()
        .find(|definition| definition.key == key)
        .ok_or_else(|| {
            Refusal::new(
                "setting-unknown",
                format!("Unknown setting: {key}."),
                "Use a known setting key.",
            )
        })?;
    match_answer(&definition, answer).ok_or_else(|| {
        Refusal::new(
            "setting-value",
            format!("Invalid value for {key}."),
            "Choose a value from settings.",
        )
    })
}

pub fn set(cwd: &Path, key: &str, answer: &str) -> Result<Value, Refusal> {
    let definition = definitions()
        .into_iter()
        .find(|definition| definition.key == key)
        .ok_or_else(|| {
            Refusal::new(
                "setting-unknown",
                format!("Unknown setting: {key}."),
                format!("Use one of {}, then retry.", known_keys()),
            )
        })?;
    let value = match_answer(&definition, answer).ok_or_else(|| {
        if definition.is_text() {
            let placeholders = if matches!(key, "session.titleRule" | "task.nameRule") {
                " Use only {label}, {request}, {repo} and {run} as placeholders."
            } else {
                ""
            };
            return Refusal::new(
                "setting-value",
                format!("Invalid text for {key}."),
                format!("Use one line of at most 200 characters with no control characters, or an empty value to clear it.{placeholders}"),
            );
        }
        if takes_own_text(key) {
            return Refusal::new(
                "setting-value",
                format!("Invalid value for {key}: {answer}."),
                "Set it to github, computer, or your own prefix of at most 40 characters: letters, digits, `.`, `_` and `-`, with `/` between parts, and not starting with adlc.",
            );
        }
        Refusal::new(
            "setting-value",
            format!("Invalid value for {key}: {answer}."),
            format!(
                "Set {key} to one of: {}.",
                definition
                    .options
                    .iter()
                    .map(|option| option
                        .value
                        .as_str()
                        .map_or_else(|| option.value.to_string(), str::to_string))
                    .collect::<Vec<_>>()
                    .join(", ")
            ),
        )
    })?;
    let context = Context::load(cwd)?;
    let resolved = context
        .values
        .iter()
        .find(|resolved| resolved.definition.key == key)
        .expect("known setting");
    if let Some(file) = &resolved.locked_by
        && !approval_lock_value(key).is_some_and(|allowed| value == allowed)
    {
        return Err(Refusal::new(
            "setting-locked",
            format!(
                "{key} is locked by organisation policy at {}.",
                file.display()
            ),
            format!(
                "Ask the organisation policy owner to change {key} in {}, then retry.",
                file.display()
            ),
        ));
    }
    // A relative path would let the caller's working folder choose where the file lands.
    let file = context.file.filter(|file| file.is_absolute()).ok_or_else(|| Refusal::new("settings-invalid", "No writable personal settings path.",
        "Unset ADLC_NEXT_SETTINGS if it is empty, or set it to an absolute file path; otherwise set your home folder, then retry."))?;
    let file = match fs::symlink_metadata(&file) {
        Ok(metadata) if metadata.is_symlink() => file.canonicalize()
            .ok().filter(|target| target.is_file()).ok_or_else(|| Refusal::new(
                "settings-invalid", format!("Cannot write personal settings through {}.", file.display()),
                "Point the settings symlink at an existing regular file, or replace it with a regular file, then retry."))?,
        _ => file,
    };
    let original = match fs::read_to_string(&file) {
        Ok(text) => Some(text),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => None,
        Err(_) => return Err(invalid(&file, key)),
    };
    let (section, field) = key.split_once('.').expect("setting has section");
    let personal = read_object(&file, true)?;
    if selected(&personal, &definition, &file)?.as_ref() == Some(&value) {
        return Ok(json!({"ok":true,"key":key,"from":value,"to":value,"unchanged":true}));
    }
    let mut object: Ordered = serde_json::from_str(original.as_deref().unwrap_or("{}"))
        .map_err(|_| invalid(&file, key))?;
    let mut fields: Ordered = object
        .0
        .iter()
        .find(|(name, _)| name == section)
        .map(|(_, raw)| serde_json::from_str(raw.get()))
        .transpose()
        .map_err(|_| invalid(&file, key))?
        .unwrap_or_default();
    fields.put(
        field,
        RawValue::from_string(value.to_string()).expect("JSON value"),
    );
    object.put(
        section,
        RawValue::from_string(serde_json::to_string(&fields).expect("JSON object"))
            .expect("JSON object"),
    );
    let text = serde_json::to_string_pretty(&object).expect("JSON object") + "\n";
    atomic_write(&file, original.as_deref(), text.as_bytes()).map_err(|_| Refusal::new(
        "settings-invalid", format!("Cannot write {} ({key}).", file.display()),
        format!("Check that {} is a regular file, check its folder permissions and review any concurrent edits, then retry setting {key}.", file.display())))?;
    Ok(json!({"ok":true,"key":key,"from":resolved.current,"to":value}))
}

/// The `harnesses` object of the personal settings file: the harnesses that `setup` connected,
/// each `"on"` or `"off"`. It is a record, not a setting: `settings` neither lists nor sets it.
/// Returns the object, or an empty one when there is no personal file, it is not JSON, or it
/// has no record.
pub(crate) fn harness_record() -> std::io::Result<serde_json::Map<String, Value>> {
    let Some(file) = configured_path() else {
        return Ok(serde_json::Map::new());
    };
    let text = match fs::read_to_string(&file) {
        Ok(text) => text,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            return Ok(serde_json::Map::new());
        }
        Err(error) => {
            return Err(std::io::Error::other(format!(
                "Cannot read {}: {error}. Check its permissions",
                file.display()
            )));
        }
    };
    let bad = || {
        std::io::Error::other(format!(
            "{} has a `harnesses` value that is not an object of \"on\" or \"off\". Fix or remove it by hand",
            file.display()
        ))
    };
    // A file that is not JSON has no record. `settings` reports the file itself.
    let Ok(value) = serde_json::from_str::<Value>(&text) else {
        return Ok(serde_json::Map::new());
    };
    match value.get("harnesses") {
        None => Ok(serde_json::Map::new()),
        Some(Value::Object(record))
            if record
                .values()
                .all(|state| matches!(state.as_str(), Some("on" | "off"))) =>
        {
            Ok(record.clone())
        }
        Some(_) => Err(bad()),
    }
}

/// Writes `record` as the `harnesses` object of the personal settings file, and keeps every
/// other key and its order. An empty record removes the key. Returns `false`, and writes
/// nothing, when there is no personal settings file to write.
pub(crate) fn write_harness_record(
    record: &serde_json::Map<String, Value>,
) -> std::io::Result<bool> {
    let value = (!record.is_empty()).then(|| Value::Object(record.clone()));
    write_record("harnesses", value.as_ref())
}

/// The `links.allowedHosts` record of the personal settings file: the hosts that the owner
/// chose to always allow at a link host question (contract 7.2, linked material). It is not a
/// setting: `settings` neither lists nor sets it. Returns an empty list when there is no
/// personal file or it is not JSON; `settings` reports such a file itself.
pub(crate) fn personal_allowed_hosts() -> std::io::Result<Vec<String>> {
    let Some(file) = configured_path() else {
        return Ok(Vec::new());
    };
    let text = match fs::read_to_string(&file) {
        Ok(text) => text,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(error) => {
            return Err(std::io::Error::other(format!(
                "Cannot read {}: {error}. Check its permissions",
                file.display()
            )));
        }
    };
    let Ok(value) = serde_json::from_str::<Value>(&text) else {
        return Ok(Vec::new());
    };
    adlc_paths::config::links_allowed_hosts(&value).map_err(|error| {
        std::io::Error::other(
            error
                .message
                .replace(".adlc/config.json", &file.display().to_string()),
        )
    })
}

/// Adds `hosts` to the `links.allowedHosts` record of the personal settings file, and keeps
/// every other key and its order. Returns `false`, and writes nothing, when there is no
/// personal settings file to write.
pub(crate) fn add_personal_allowed_hosts(hosts: &[String]) -> std::io::Result<bool> {
    let mut all = personal_allowed_hosts()?;
    for host in hosts {
        if !all.contains(host) {
            all.push(host.clone());
        }
    }
    if all.len() > adlc_paths::config::LINKS_ALLOWED_HOSTS_MAX {
        return Err(std::io::Error::other(format!(
            "The personal settings file allows at most {} link hosts. Remove some from links.allowedHosts by hand",
            adlc_paths::config::LINKS_ALLOWED_HOSTS_MAX
        )));
    }
    write_record("links", Some(&json!({ "allowedHosts": all })))
}

/// Writes `value` as the top-level `name` object of the personal settings file, and keeps every
/// other key and its order. `None` removes the key. Returns `false`, and writes nothing, when
/// there is no personal settings file to write.
fn write_record(name: &str, value: Option<&Value>) -> std::io::Result<bool> {
    let Some(file) = configured_path().filter(|file| file.is_absolute()) else {
        return Ok(false);
    };
    let file = match fs::symlink_metadata(&file) {
        Ok(metadata) if metadata.is_symlink() => file
            .canonicalize()
            .ok()
            .filter(|target| target.is_file())
            .ok_or_else(|| {
                std::io::Error::other(format!(
                    "Cannot write {} through its symlink. Point it at a regular file",
                    file.display()
                ))
            })?,
        _ => file,
    };
    let original = match fs::read_to_string(&file) {
        Ok(text) => Some(text),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => None,
        Err(error) => return Err(error),
    };
    let mut object: Ordered =
        serde_json::from_str(original.as_deref().unwrap_or("{}")).map_err(|error| {
            std::io::Error::other(format!(
                "{} is not a JSON object ({error}). Fix it by hand",
                file.display()
            ))
        })?;
    match value {
        None => object.0.retain(|(key, _)| key != name),
        Some(value) => object.put(
            name,
            RawValue::from_string(serde_json::to_string(value).expect("JSON object"))
                .expect("JSON object"),
        ),
    }
    let text = serde_json::to_string_pretty(&object).expect("JSON object") + "\n";
    if original.as_deref() == Some(text.as_str()) {
        return Ok(true);
    }
    atomic_write(&file, original.as_deref(), text.as_bytes()).map_err(|error| {
        std::io::Error::other(format!(
            "Cannot write {}: {error}. Check that it is a regular file and its folder is writable",
            file.display()
        ))
    })?;
    Ok(true)
}

// Keep unknown values as raw JSON, and only reconstruct the two object levels we touch.
// preserve_order would also change packet bytes throughout the workspace.
#[derive(Default)]
struct Ordered(Vec<(String, Box<RawValue>)>);
impl Ordered {
    fn put(&mut self, key: &str, value: Box<RawValue>) {
        if let Some((_, old)) = self.0.iter_mut().find(|(name, _)| name == key) {
            *old = value;
        } else {
            self.0.push((key.into(), value));
        }
    }
}
impl<'de> Deserialize<'de> for Ordered {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        struct Visitor;
        impl<'de> serde::de::Visitor<'de> for Visitor {
            type Value = Ordered;
            fn expecting(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
                f.write_str("a JSON object")
            }
            fn visit_map<M: serde::de::MapAccess<'de>>(
                self,
                mut map: M,
            ) -> Result<Ordered, M::Error> {
                let mut fields: Vec<(String, Box<RawValue>)> = Vec::new();
                while let Some((key, value)) = map.next_entry::<String, Box<RawValue>>()? {
                    if fields.iter().any(|(name, _)| name == &key) {
                        return Err(serde::de::Error::custom(format!("duplicate key {key}")));
                    }
                    fields.push((key, value));
                }
                Ok(Ordered(fields))
            }
        }
        deserializer.deserialize_map(Visitor)
    }
}
impl Serialize for Ordered {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        use serde::ser::SerializeMap;
        let mut map = serializer.serialize_map(Some(self.0.len()))?;
        for (key, value) in &self.0 {
            map.serialize_entry(key, value)?;
        }
        map.end()
    }
}
fn atomic_write(path: &Path, original: Option<&str>, bytes: &[u8]) -> std::io::Result<()> {
    use std::sync::atomic::{AtomicU64, Ordering};
    static SERIAL: AtomicU64 = AtomicU64::new(0);
    let folder = path
        .parent()
        .filter(|path| !path.as_os_str().is_empty())
        .unwrap_or(Path::new("."));
    fs::create_dir_all(folder)?;
    let metadata = match fs::symlink_metadata(path) {
        Ok(metadata) if metadata.is_file() && !metadata.is_symlink() => Some(metadata),
        Ok(_) => return Err(std::io::Error::other("settings must be a regular file")),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => None,
        Err(error) => return Err(error),
    };
    let nonce = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default()
        .as_nanos();
    let temporary = folder.join(format!(
        ".settings-{}-{nonce:x}-{}.tmp",
        std::process::id(),
        SERIAL.fetch_add(1, Ordering::Relaxed)
    ));
    let mut options = fs::OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    let mut file = options.open(&temporary)?;
    let result = (|| {
        if let Some(metadata) = metadata {
            file.set_permissions(metadata.permissions())?;
        }
        file.write_all(bytes)?;
        file.sync_all()?;
        drop(file);
        let current = match fs::read_to_string(path) {
            Ok(text) => Some(text),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => None,
            Err(error) => return Err(error),
        };
        if current.as_deref() != original {
            return Err(std::io::Error::other("settings changed during write"));
        }
        fs::rename(&temporary, path)?;
        #[cfg(unix)]
        if let Ok(folder) = fs::File::open(folder) {
            let _ = folder.sync_all();
        }
        Ok(())
    })();
    if result.is_err() {
        let _ = fs::remove_file(&temporary);
    }
    result
}

#[cfg(test)]
mod allowance_tests {
    use super::*;

    #[test]
    fn always_allowed_hosts_join_the_personal_record_and_keep_other_keys() {
        let dir = crate::testutil::temp_dir("personal-link-hosts");
        let file = dir.join("settings.json");
        let _guard = test_settings(&file);
        assert!(personal_allowed_hosts().unwrap().is_empty());
        fs::write(
            &file,
            r#"{"owner":{"away":"off"},"links":{"allowedHosts":["a.example"]}}"#,
        )
        .unwrap();
        assert!(add_personal_allowed_hosts(&["b.example".into(), "a.example".into()]).unwrap());
        assert_eq!(
            personal_allowed_hosts().unwrap(),
            ["a.example", "b.example"]
        );
        let value: Value = serde_json::from_str(&fs::read_to_string(&file).unwrap()).unwrap();
        assert_eq!(value["owner"]["away"], "off");
        fs::write(&file, r#"{"links":{"allowedHosts":"a.example"}}"#).unwrap();
        let error = personal_allowed_hosts().unwrap_err().to_string();
        assert!(
            error.contains("links.allowedHosts") && error.contains("settings.json"),
            "{error}"
        );
    }

    #[test]
    fn a_replaced_core_path_is_refused() {
        let refusal = core_path(PathBuf::from("/opt/adlc/adlc-next (deleted)")).unwrap_err();
        assert_eq!(refusal.code, "settings-invalid");
        assert!(
            refusal.next.contains("Restart the harness"),
            "{}",
            refusal.next
        );
        assert_eq!(
            core_path(PathBuf::from("/opt/adlc/adlc-next")).unwrap(),
            "/opt/adlc/adlc-next"
        );
    }
}
