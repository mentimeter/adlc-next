//! A view of a repository's settings: every key of its `.adlc/config.json`, grouped, with the
//! default of each known key that the file leaves out and the control that edits it. The web
//! view's settings page shows it. Saving a change is not built yet: for now a change is a pull
//! request to the repository.
use serde_json::{Value, json};
use std::path::Path;

/// The groups of the view, in order: id and title.
const GROUPS: &[(&str, &str)] = &[
    ("tests", "🧪 Tests"),
    ("checks", "✅ Checks and packs"),
    ("pullRequests", "🚀 Pull requests and commits"),
    ("planning", "🗺️ Planning"),
    ("review", "🔧 Review and mutation"),
    ("rounds", "🔁 Rounds and setup"),
    ("models", "🧠 Models"),
    ("safety", "🛂 Gate, signing and human gates"),
    ("links", "🌐 Links and publishing"),
    ("other", "🗃️ Not used by adlc-next"),
];

/// A known repository key: its dotted path, group, title, meaning, the text of its default, and
/// hidden words that also find it.
struct Known {
    key: &'static str,
    group: &'static str,
    title: &'static str,
    meaning: &'static str,
    default: &'static str,
    tags: &'static [&'static str],
}

const fn known(
    key: &'static str,
    group: &'static str,
    title: &'static str,
    meaning: &'static str,
    default: &'static str,
    tags: &'static [&'static str],
) -> Known {
    Known {
        key,
        group,
        title,
        meaning,
        default,
        tags,
    }
}

/// The repository keys that the view names, in the order they show. The default texts follow the
/// configuration guide.
const KNOWN: &[Known] = &[
    known(
        "test.command",
        "tests",
        "🧪 Test command",
        "The command that runs the tests.",
        "None: init asks for one",
        &["test", "command", "run"],
    ),
    known(
        "test.scopes",
        "tests",
        "🗂️ Test scopes",
        "Commands for changed paths, so a run tests only what changed.",
        "None",
        &["test", "scope", "paths", "slow", "fast"],
    ),
    known(
        "test.selection",
        "tests",
        "🎯 Test selection",
        "How ADLC picks related tests.",
        "auto",
        &["test", "related", "selection"],
    ),
    known(
        "test.broadTests",
        "tests",
        "🌐 Broad tests",
        "Where the broad test run happens.",
        "local",
        &["test", "broad", "ci", "full"],
    ),
    known(
        "test.ciChecks",
        "tests",
        "🤖 CI checks",
        "The CI checks that stand for the broad tests.",
        "None",
        &["test", "ci", "checks", "github"],
    ),
    known(
        "test.dataFiles",
        "tests",
        "📁 Test data files",
        "Files that count as test data.",
        "None",
        &["test", "data", "fixtures"],
    ),
    known(
        "packs.use",
        "checks",
        "📦 Rule packs",
        "The rule packs that the run checks.",
        "None",
        &["packs", "lint", "rules"],
    ),
    known(
        "packs.off",
        "checks",
        "🔕 Rules turned off",
        "Pack rules that the run does not check, each with its reason.",
        "None",
        &["packs", "rules", "off", "disable"],
    ),
    known(
        "packs.external",
        "checks",
        "🧩 External packs",
        "Packs that the repository holds, such as the storybook practice.",
        "None",
        &["packs", "external", "storybook", "practice"],
    ),
    known(
        "packs.visual-check",
        "checks",
        "🖼️ Visual check",
        "How the visual-check pack captures and compares screenshots.",
        "None",
        &["packs", "visual", "screenshots"],
    ),
    known(
        "repositoryChecks",
        "checks",
        "✅ Repository checks",
        "Extra checks that each run passes.",
        "None",
        &["checks", "lint", "format"],
    ),
    known(
        "staticChecks",
        "checks",
        "🔍 Static checks",
        "Static checks that the run passes.",
        "None",
        &["static", "checks", "lint"],
    ),
    known(
        "signals",
        "checks",
        "📡 Signals",
        "Path and size signals that make a change heavier, with their limits.",
        "None",
        &["signals", "paths", "limits", "risk"],
    ),
    known(
        "pullRequest.artifacts",
        "pullRequests",
        "📦 Run report and tour",
        "How often a run publishes artifacts on the pull request.",
        "complex with a GitHub origin, else off",
        &["artifact", "report", "tour", "diagram"],
    ),
    known(
        "pullRequest.titlePattern",
        "pullRequests",
        "🔤 Title pattern",
        "A regular expression that each pull request title matches.",
        "None",
        &["pr", "title", "pattern", "regex"],
    ),
    known(
        "pullRequest.titleRule",
        "pullRequests",
        "✏️ Title rule",
        "The team's rule for pull request titles. It wins over a personal rule.",
        "None",
        &["pr", "title", "rule"],
    ),
    known(
        "pullRequest.earlyDraft",
        "pullRequests",
        "📝 Early draft",
        "The run opens a draft pull request before review, so CI and bots start early.",
        "true",
        &["pr", "draft"],
    ),
    known(
        "pullRequest.feedbackRounds",
        "pullRequests",
        "💬 Feedback rounds",
        "The most feedback rounds one run may take.",
        "10",
        &["pr", "feedback", "rounds"],
    ),
    known(
        "pullRequest.skipTokens",
        "pullRequests",
        "⏭️ Skip tokens",
        "CI-skip markers that a title or description must not hold.",
        "None",
        &["pr", "ci", "skip"],
    ),
    known(
        "commit.subjectPattern",
        "pullRequests",
        "🧷 Commit subject pattern",
        "A regular expression that each commit subject matches.",
        "None",
        &["commit", "subject", "pattern"],
    ),
    known(
        "screenshots.comment",
        "pullRequests",
        "📸 Screenshot comment",
        "The comment that starts the repository's screenshot tool.",
        "None",
        &["screenshot", "comment"],
    ),
    known(
        "planReview.team",
        "planning",
        "👥 Team review of the plan",
        "Whether each plan opens for team review before approval.",
        "false",
        &["team", "review", "plan"],
    ),
    known(
        "planReview.diagram",
        "planning",
        "🗺️ Plan diagram",
        "How often the planner draws a plan diagram.",
        "complex",
        &["diagram", "plan", "visual"],
    ),
    known(
        "planReview.reviewers",
        "planning",
        "🧑‍🤝‍🧑 Plan reviewers",
        "The GitHub logins that review a plan when team review is on.",
        "None",
        &["team", "review", "plan", "reviewers"],
    ),
    known(
        "review.autofix",
        "review",
        "🔧 Review fixes",
        "The team's default level of the findings that the fixer fixes.",
        "medium",
        &["review", "autofix", "fix"],
    ),
    known(
        "review.rounds",
        "review",
        "🔂 Review rounds",
        "Still valid, but it changes no run.",
        "1",
        &["review", "rounds"],
    ),
    known(
        "review.reviewers",
        "review",
        "🧑‍⚖️ Reviewers",
        "Extra paths and limits for some reviewers.",
        "None",
        &["review", "reviewers", "paths"],
    ),
    known(
        "testFirst.mode",
        "review",
        "🧪 Test first",
        "Whether a builder writes a failing test before the code changes.",
        "off",
        &["test", "tdd", "failing"],
    ),
    known(
        "mutation.mode",
        "review",
        "🧬 Mutation testing",
        "Whether the mutation step runs mutants.",
        "off",
        &["mutation", "mutants"],
    ),
    known(
        "mutation.workers",
        "review",
        "👷 Mutation workers",
        "How many workers run mutants at the same time.",
        "1",
        &["mutation", "workers", "parallel"],
    ),
    known(
        "mutation.runawayMinutes",
        "review",
        "⏳ Mutation pause",
        "The estimated minutes above which a mutation run pauses for you.",
        "Two step budgets (about 50)",
        &["mutation", "pause", "slow"],
    ),
    known(
        "rounds.perCause",
        "rounds",
        "🔁 Rounds per cause",
        "Automatic agent rounds for one cause.",
        "2",
        &["rounds", "retry"],
    ),
    known(
        "rounds.perRun",
        "rounds",
        "🔁 Rounds per run",
        "Automatic agent rounds in one run.",
        "8",
        &["rounds", "retry", "limit"],
    ),
    known(
        "rounds.maxCostUsd",
        "rounds",
        "💵 Cost limit",
        "The run cost in US dollars at which automatic rounds stop.",
        "None",
        &["cost", "money", "limit", "budget"],
    ),
    known(
        "setup.command",
        "rounds",
        "⚙️ Setup command",
        "A command that runs once in each checkout, such as an install.",
        "None",
        &["setup", "install", "dependencies"],
    ),
    known(
        "worktree.mode",
        "rounds",
        "🌳 Where new runs work",
        "The team default for where a new run makes its changes.",
        "reuse",
        &["worktree", "checkout", "folder"],
    ),
    known(
        "models",
        "models",
        "🧠 Models",
        "The model for each strength and role, and the allowed families.",
        "The built-in models",
        &["models", "model", "llm", "planner", "builder"],
    ),
    known(
        "gate.mode",
        "safety",
        "🚦 Gate mode",
        "How the pull request gate acts: off, warn or enforce.",
        "warn",
        &["gate", "mode", "enforce"],
    ),
    known(
        "gate.allowExpress",
        "safety",
        "⚡ Express approvals",
        "Whether the gate accepts plans that express approval approved.",
        "false",
        &["gate", "express", "approval"],
    ),
    known(
        "gate.botAccounts",
        "safety",
        "🤖 Bot accounts",
        "Logins whose dependency-only pull requests pass without a run.",
        "None",
        &["gate", "bots", "dependabot"],
    ),
    known(
        "gate.exemptPaths",
        "safety",
        "🚪 Exempt paths",
        "Paths whose changes pass the gate without a run.",
        "None",
        &["gate", "exempt", "docs"],
    ),
    known(
        "gate.requireOfficialBuild",
        "safety",
        "🏷️ Official builds",
        "Whether the gate fails statements from a build that is not an official release.",
        "false",
        &["gate", "build", "official", "release"],
    ),
    known(
        "gate.minToolVersion",
        "safety",
        "🏷️ Oldest tool version",
        "The oldest adlc-next version whose statements the gate accepts.",
        "None",
        &["gate", "version", "minimum", "update"],
    ),
    known(
        "gate.newerWriter",
        "safety",
        "🗞️ Newer writer",
        "Whether a statement from a newer adlc-next warns or fails the gate.",
        "warn",
        &["gate", "version", "newer", "writer"],
    ),
    known(
        "signing",
        "safety",
        "🔏 Signing",
        "How the run's statements are signed.",
        "Signing on",
        &["signing", "keys", "evidence"],
    ),
    known(
        "humanGates",
        "safety",
        "🛂 Human gates",
        "Who decides each gate: a person, or a grant.",
        "strict",
        &["gates", "human", "grant", "approval"],
    ),
    known(
        "policy",
        "safety",
        "🏛️ Organisation policy",
        "The organisation policy file of this repository.",
        "None",
        &["policy", "organisation", "lock"],
    ),
    known(
        "links.allowedHosts",
        "links",
        "🔗 Allowed link hosts",
        "Hosts whose links in outside issues the planner reads without asking.",
        "None",
        &["links", "hosts", "allowed"],
    ),
    known(
        "links.publicHosts",
        "links",
        "🌍 Public link hosts",
        "Hosts whose links the run record may hold.",
        "Every link",
        &["links", "hosts", "public", "record"],
    ),
    known(
        "publication.branchMirror",
        "links",
        "🪞 Branch mirror",
        "Whether a run may publish to the branch mirror.",
        "true",
        &["publication", "mirror", "refs"],
    ),
    known(
        "publication.pushRunBranch",
        "links",
        "⬆️ Push the run branch",
        "When ADLC pushes the run branch after each step.",
        "cloud",
        &["publication", "push", "branch"],
    ),
    known(
        "harnessOwned",
        "links",
        "🧰 Harness files",
        "Paths that every step may write, such as agent notes.",
        "None",
        &["harness", "notes", "paths"],
    ),
    known(
        "learn.gate",
        "links",
        "🎓 Learn gate",
        "Whether the certificate asks for a learning for repeated findings.",
        "off",
        &["learn", "gate", "findings"],
    ),
];

/// An option of a choice control: its value, label and what it does.
fn choice(value: Value, label: &str, description: &str) -> Value {
    json!({"value": value, "label": label, "description": description})
}

/// The human gates of the contract's table, which `humanGates.gates` names.
const HUMAN_GATES: &[&str] = &[
    "questions",
    "planApproval.unclear-request",
    "handover",
    "planApproval.owner-decision",
    "planApproval.changed-tests",
    "planApproval.outside-states",
    "planApproval.sensitive-code",
    "planApproval.retroactive",
    "waiverNotBuilt",
    "planApproval.trust-root-change",
    "planApproval.instruction-change",
    "ownershipChange",
    "trustRoot",
    "waiver",
    "reviewDecision",
];

/// The built-in pack static checks, which `staticChecks` can give another command.
const PACK_CHECKS: &[&str] = &[
    "typescript/typecheck",
    "typescript/security-lint",
    "rust/check",
    "rust/security-lint",
    "python/mypy",
    "go/format",
    "go/vet",
];

/// The model roles that `models.roles` can pin.
const MODEL_ROLES: &[&str] = &[
    "planner",
    "builder",
    "verifier",
    "fixer",
    "triage",
    "second-opinion",
    "premortem",
    "approver",
    "tour",
    "reviewer",
];

/// A one-line text field, with a placeholder.
fn text(placeholder: &str) -> Value {
    json!({"type": "text", "placeholder": placeholder})
}

/// A one-line command, in the code font.
fn command(placeholder: &str) -> Value {
    json!({"type": "text", "mono": true, "placeholder": placeholder})
}

/// A list of strings, one per line.
fn list(placeholder: &str) -> Value {
    json!({"type": "list", "placeholder": placeholder})
}

/// A whole number in a range.
fn whole(min: u64, max: Option<u64>) -> Value {
    json!({"type": "number", "min": min, "max": max})
}

/// An object with known keys, each with its own control.
fn fields(parts: Vec<Value>) -> Value {
    json!({"type": "fields", "fields": parts})
}

/// A list of objects that each `item` control edits. `title` names the key whose value titles
/// each item.
fn items(item: Value, add: &str, title: &str) -> Value {
    json!({"type": "items", "item": item, "add": add, "title": title})
}

/// An object with keys that the team names, each value edited by `value`. `suggest` lists the
/// keys that ADLC knows.
fn map(key: &str, suggest: &[&str], value: Value, add: &str) -> Value {
    json!({"type": "map", "key": key, "suggest": suggest, "value": value, "add": add})
}

/// The value of a human gate.
fn gate_value() -> Value {
    json!({"type": "options", "options": [
        choice(json!("person"), "Person", "A person settles the gate."),
        choice(json!("grant"), "Grant", "A valid grant settles it: the rules, then the model approver."),
        choice(json!("policy"), "Policy", "The rules settle it."),
    ]})
}

/// The `signals` section.
fn signals_fields() -> Value {
    let level_rule = |levels: Vec<Value>, about: &str| {
        items(
            fields(vec![
                field(
                    "paths",
                    "Paths",
                    "Globs of the paths that the rule matches.",
                    list("db/migrations/**"),
                ),
                field(
                    "level",
                    "Level",
                    about,
                    json!({"type": "options", "options": levels}),
                ),
            ]),
            "Add a rule",
            "paths",
        )
    };
    let size = |parts: &[(&str, &str, u64)]| {
        fields(
            parts
                .iter()
                .map(|(key, title, max)| field(key, title, "", whole(1, Some(*max))))
                .collect(),
        )
    };
    fields(vec![
        field(
            "sensitive-code",
            "Sensitive code",
            "More paths that raise the sensitive-code signal. The built-in paths stay.",
            fields(vec![field("paths", "Paths", "", list("src/auth/**"))]),
        ),
        field(
            "trust-root-change",
            "Trust root",
            "More paths that raise the trust-root-change signal.",
            fields(vec![field("paths", "Paths", "", list("deploy/**"))]),
        ),
        field(
            "wide-change",
            "Wide change",
            "Lower limits for the wide-change signal. They can only be lower than the built-in ones.",
            size(&[
                ("lines", "Lines", 1000),
                ("files", "Files", 30),
                ("modules", "Modules", 5),
            ]),
        ),
        field(
            "scope-scan",
            "Scope scan",
            "The most files that one plan scope entry can expand to.",
            fields(vec![field("files", "Files", "", whole(1, None))]),
        ),
        field(
            "levels",
            "Run levels",
            "Rules that raise, size or cap the level of a run.",
            fields(vec![
                field(
                    "floors",
                    "Level floors",
                    "Gives a matching change at least a level.",
                    level_rule(
                        vec![
                            choice(json!("light"), "Light", ""),
                            choice(json!("full"), "Full", ""),
                            choice(json!("deep"), "Deep", ""),
                        ],
                        "The least level of a matching run.",
                    ),
                ),
                field(
                    "limits",
                    "Level limits",
                    "The size that keeps a run at its level.",
                    fields(vec![
                        field("light", "Light", "", size(&[("lines", "Lines", 150)])),
                        field(
                            "wide-change",
                            "Wide change",
                            "",
                            size(&[
                                ("lines", "Lines", 1000),
                                ("files", "Files", 30),
                                ("modules", "Modules", 5),
                            ]),
                        ),
                    ]),
                ),
                field(
                    "ceilings",
                    "Level ceilings",
                    "Keeps a change light when every changed path matches, unless a gated signal fires.",
                    level_rule(
                        vec![choice(json!("light"), "Light", "")],
                        "The most level of a matching run.",
                    ),
                ),
            ]),
        ),
    ])
}

/// The `models` section.
fn models_fields() -> Value {
    let strength = |title: &str| field(&title.to_lowercase(), title, "", list("vendor/model"));
    fields(vec![
        field(
            "families",
            "Allowed families",
            "The model families that roles may use, such as anthropic. Without it, every family is allowed.",
            list("anthropic"),
        ),
        field(
            "virtualFamilies",
            "Virtual families",
            "Gateway prefixes whose aliases each count as their own family.",
            list("vmc"),
        ),
        field(
            "strengths",
            "Strengths",
            "The models of each strength, in order of preference.",
            fields(vec![
                strength("Cheap"),
                strength("Mid"),
                strength("Frontier"),
            ]),
        ),
        field(
            "roles",
            "Roles",
            "Pins a role to a model or to a strength: cheap, mid or frontier. Reviewer roles also take a fallback model.",
            map("Role", MODEL_ROLES, json!({"type": "role"}), "Pin a role"),
        ),
        field(
            "effort",
            "Effort",
            "The reasoning effort of each strength, such as low, medium or high.",
            map(
                "Strength",
                &["cheap", "mid", "frontier"],
                text("high"),
                "Add an effort",
            ),
        ),
    ])
}

/// One part of a section that a `fields` control edits: its key in the section, title, meaning
/// and control.
fn field(key: &str, title: &str, meaning: &str, control: Value) -> Value {
    json!({"key": key, "title": title, "meaning": meaning, "control": control})
}

/// The parts of the `humanGates` section, with the presets and values of the contract.
fn human_gates_fields() -> Value {
    let choose = |default: &str, options: Vec<Value>| json!({"type": "options", "default": default, "options": options});
    let level = |default: &str, about: [&str; 3]| {
        choose(
            default,
            vec![
                choice(json!("strict"), "●○○ Strict", about[0]),
                choice(json!("standard"), "●●○ Standard", about[1]),
                choice(json!("autonomous"), "●●● Autonomous", about[2]),
            ],
        )
    };
    let allow = |default: &str, off: &str, allowed: &str| {
        choose(
            default,
            vec![
                choice(json!("off"), "Off", off),
                choice(json!("allowed"), "Allowed", allowed),
            ],
        )
    };
    json!({"type": "fields", "fields": [
        field("level", "Level", "The preset for every human gate that gates does not name.", level("strict", [
            "A person settles every human gate.",
            "The rules settle the low-risk gates, such as planning questions and handovers. A person settles the risky gates and the floor.",
            "Also lets a grant settle the risky gates, such as sensitive code. A person always settles the floor.",
        ])),
        field("max", "Highest level", "The most that any human gate can reach, whatever gates or a grant say.", level("autonomous", [
            "No gate leaves a person.",
            "Gates reach the rules at most for the low-risk gates. Risky gates stay with a person.",
            "Gates may reach their highest value.",
        ])),
        field("onPersonNeeded", "When a person is needed", "What a run does when a human gate needs a person.", choose("wait", vec![
            choice(json!("wait"), "Wait", "The run waits for the person."),
            choice(json!("stop"), "Stop", "The run stops. A person resumes it later."),
        ])),
        field("chatApproval", "Plan approval in chat", "Whether the agent may relay the owner's chat approval of a plan under Claude Code.", allow("allowed",
            "A person approves each plan through a prompt or the terminal.",
            "The agent may relay the owner's approval from the chat.")),
        field("promptApproval", "Plan approval in the prompt", "Whether a person may approve a plan in the harness's question prompt.", allow("allowed",
            "A person approves each plan in the terminal or the chat.",
            "A person may approve a plan in the harness's native question prompt.")),
        field("remoteApproval", "Remote approvals", "Whether the gate needs a person's plan approval to come from a remote decision.", choose("optional", vec![
            choice(json!("optional"), "Optional", "The gate accepts a person's plan approval from any approval route."),
            choice(json!("required"), "Required", "The gate accepts a person's plan approval only from a remote decision."),
        ])),
        field("ownerCountersign", "Owner countersignature", "Whether the gate needs the owner to countersign a run's closing statement.", choose("off", vec![
            choice(json!("off"), "Off", "The gate certifies a chain without a countersignature."),
            choice(json!("required"), "Required", "The gate certifies a chain only with the owner's countersignature. It also requires remote approvals."),
        ])),
        field("leaderAnswers", "Leader answers", "Whether a leader chat may answer for a child run.", allow("off",
            "Only a person answers a child run.",
            "A leader chat may answer a child run's questions, plan approval, handovers and stop. Its approval never counts as a person's.")),
        field("proxyAnswers", "Proxy answers", "Whether a relayed proxy may answer the planner questions, for a dogfood repository.", allow("allowed",
            "Only a person answers the planner questions.",
            "A relayed proxy may answer the planner questions.")),
        field("gates", "Gates by name", "Sets one human gate to person, grant or policy. It replaces the level preset for that gate.", map("Human gate", HUMAN_GATES, gate_value(), "Add a gate")),
        field("paths", "Gates by path", "Sets a gate value for changes that touch matching paths. At most 50 rules.", items(fields(vec![
            field("paths", "Paths", "Globs of the changed paths that the rule matches.", list("src/payments/**")),
            field("gate", "Value", "The value of every human gate for a matching change.", gate_value()),
        ]), "Add a path rule", "paths")),
        field("floorPaths", "Floor paths", "Globs of files that raise the trust root signal, so a person settles their changes.", list(".github/workflows/gate.yml")),
        field("grantKeys", "Grant keys", "The public keys that sign run grants and remote decisions. At most 20.", list("ssh-ed25519 AAAA…")),
    ]})
}

/// The control that edits a repository key in the view, with the typed default where the key
/// has one: `options`, `number`, `text`, `list` (one entry per line), `fields` (an object with
/// known keys), `items` (a list of objects), `map` (an object with keys that the team names), or
/// `auto` (the page edits the value by its own shape). `personal` marks a key that also has a personal setting, which wins over
/// the repository value.
fn control(key: &str) -> Value {
    let options = |default: Value, options: Vec<Value>| json!({"type": "options", "default": default, "options": options});
    let personal = |mut control: Value| {
        control["personal"] = json!(true);
        control
    };
    let number = |default: Value, min: u64, max: Option<u64>| json!({"type": "number", "default": default, "min": min, "max": max});
    match key {
        "test.command"
        | "pullRequest.titleRule"
        | "screenshots.comment"
        | "setup.command"
        | "policy"
        | "gate.minToolVersion"
        | "mutation.workers" => json!({"type": "text"}),
        "pullRequest.titlePattern" | "commit.subjectPattern" => {
            json!({"type": "text", "mono": true})
        }
        "test.ciChecks"
        | "test.dataFiles"
        | "packs.use"
        | "pullRequest.skipTokens"
        | "planReview.reviewers"
        | "gate.botAccounts"
        | "gate.exemptPaths"
        | "links.allowedHosts"
        | "links.publicHosts"
        | "harnessOwned" => json!({"type": "list"}),
        "test.selection" => options(
            json!("auto"),
            vec![
                choice(
                    json!("auto"),
                    "Auto",
                    "Run the related tests when ADLC picks them itself and they save time. Otherwise run the configured commands.",
                ),
                choice(
                    json!("configured"),
                    "Configured",
                    "Always run the configured test commands.",
                ),
                choice(
                    json!("related"),
                    "Related",
                    "Run only the tests that relate to the change.",
                ),
            ],
        ),
        "test.broadTests" => options(
            json!("local"),
            vec![
                choice(
                    json!("local"),
                    "Local",
                    "Run the configured test commands in the run.",
                ),
                choice(
                    json!("ci"),
                    "Trust CI",
                    "Run only the changed tests in the run, and leave the broad tests to the CI checks.",
                ),
            ],
        ),
        "pullRequest.artifacts" => personal(options(
            json!("complex"),
            vec![
                choice(
                    json!("off"),
                    "○○○ Off",
                    "Publish no pull request artifact, unless a person's own setting asks for one.",
                ),
                choice(
                    json!("complex"),
                    "●○○ Complex changes",
                    "Publish the run report only when something is unusual, and the tour only for complex changes.",
                ),
                choice(
                    json!("most"),
                    "●●○ Most changes",
                    "Publish the run report only when something is unusual, and the tour for medium complexity or more.",
                ),
                choice(
                    json!("every"),
                    "●●● Every change",
                    "Publish the run report on every run, and the tour on every code change.",
                ),
            ],
        )),
        "planReview.diagram" => personal(options(
            json!("complex"),
            vec![
                choice(
                    json!("off"),
                    "○○○ Off",
                    "Draw no plan diagram, unless a person's own setting asks for one.",
                ),
                choice(
                    json!("complex"),
                    "●○○ Complex changes",
                    "Draw the diagram only when the planned change is complex.",
                ),
                choice(
                    json!("most"),
                    "●●○ Most changes",
                    "Draw the diagram when the planned change is medium complexity or more.",
                ),
                choice(
                    json!("every"),
                    "●●● Every change",
                    "Draw the diagram for every plan.",
                ),
            ],
        )),
        "pullRequest.earlyDraft" => options(
            json!(true),
            vec![
                choice(
                    json!(false),
                    "Off",
                    "Open no draft before review. The pull request opens at the end.",
                ),
                choice(
                    json!(true),
                    "On",
                    "Open a draft pull request before review, and finish it after certification.",
                ),
            ],
        ),
        "planReview.team" => personal(options(
            json!(false),
            vec![
                choice(
                    json!(false),
                    "Off",
                    "Plans do not open for team review, unless a person turns it on for their own runs.",
                ),
                choice(
                    json!(true),
                    "On",
                    "Each plan opens as a draft pull request for team review before approval.",
                ),
            ],
        )),
        "gate.allowExpress" => options(
            json!(false),
            vec![
                choice(
                    json!(false),
                    "Off",
                    "A person must approve each plan. The gate rejects express approvals.",
                ),
                choice(
                    json!(true),
                    "On",
                    "The gate accepts plans that express approval approved.",
                ),
            ],
        ),
        "gate.requireOfficialBuild" => options(
            json!(false),
            vec![
                choice(
                    json!(false),
                    "Off",
                    "A build that is not an official release warns.",
                ),
                choice(
                    json!(true),
                    "On",
                    "A build that is not an official release fails the gate.",
                ),
            ],
        ),
        "gate.newerWriter" => options(
            json!("warn"),
            vec![
                choice(
                    json!("warn"),
                    "Warn",
                    "A statement from a newer adlc-next warns, and its step is not checked.",
                ),
                choice(
                    json!("fail"),
                    "Fail",
                    "A statement from a newer adlc-next fails the gate.",
                ),
            ],
        ),
        "publication.branchMirror" => options(
            json!(true),
            vec![
                choice(
                    json!(false),
                    "Off",
                    "Runs never publish to the branch mirror.",
                ),
                choice(json!(true), "On", "Runs may publish to the branch mirror."),
            ],
        ),
        "pullRequest.feedbackRounds" => number(json!(10), 1, Some(20)),
        "review.rounds" => number(json!(1), 1, Some(5)),
        "mutation.runawayMinutes" => number(Value::Null, 0, Some(1440)),
        "rounds.perCause" => number(json!(2), 1, Some(50)),
        "rounds.perRun" => number(json!(8), 1, Some(50)),
        "rounds.maxCostUsd" => number(Value::Null, 0, None),
        "review.autofix" => personal(options(
            json!("medium"),
            vec![
                choice(
                    json!("high"),
                    "High",
                    "Fix high and critical findings. The rest become follow-ups.",
                ),
                choice(
                    json!("medium"),
                    "Medium",
                    "Also fix medium findings. Low findings become follow-ups.",
                ),
                choice(json!("low"), "Low", "Fix every confirmed finding."),
            ],
        )),
        "testFirst.mode" => personal(options(
            json!("off"),
            vec![
                choice(
                    json!("off"),
                    "Off",
                    "The builder writes the tests at build, unless a person's own setting turns test-first on.",
                ),
                choice(
                    json!("on"),
                    "On",
                    "Every run writes a failing test first. A person's own setting cannot turn it off.",
                ),
            ],
        )),
        "mutation.mode" => personal(options(
            json!("off"),
            vec![
                choice(
                    json!("off"),
                    "Off",
                    "Run no mutants, unless a person's own setting turns mutation on.",
                ),
                choice(
                    json!("on"),
                    "On",
                    "Run mutants on the changed lines. A survivor needs a test or a reason.",
                ),
            ],
        )),
        "worktree.mode" => personal(options(
            json!("reuse"),
            vec![
                choice(
                    json!("off"),
                    "Off",
                    "Work in the main folder, unless a person's own setting picks a worktree.",
                ),
                choice(
                    json!("reuse"),
                    "Auto",
                    "Use an idle managed worktree, or make one when none is free.",
                ),
                choice(
                    json!("new"),
                    "New",
                    "Make a fresh worktree for each run. Setup takes longer.",
                ),
                choice(json!("ask"), "Ask", "Ask at the start of each run."),
            ],
        )),
        "gate.mode" => options(
            json!("warn"),
            vec![
                choice(json!("off"), "Off", "The pull request gate checks nothing."),
                choice(
                    json!("warn"),
                    "Warn",
                    "The gate reports problems, but does not block the merge.",
                ),
                choice(
                    json!("enforce"),
                    "Enforce",
                    "The gate fails its check, so a problem blocks the merge.",
                ),
            ],
        ),
        "publication.pushRunBranch" => options(
            json!("cloud"),
            vec![
                choice(
                    json!(false),
                    "Never",
                    "Never push the run branch after done.",
                ),
                choice(
                    json!("cloud"),
                    "Cloud sessions",
                    "Push the run branch after each step only in a Claude Code cloud session.",
                ),
                choice(
                    json!(true),
                    "Always",
                    "Push the run branch after each step, fast-forward only.",
                ),
            ],
        ),
        "learn.gate" => options(
            json!("off"),
            vec![
                choice(
                    json!("off"),
                    "Off",
                    "Show a notice about repeated findings, and block nothing.",
                ),
                choice(
                    json!("high"),
                    "High",
                    "Refuse the certificate while a high or critical repeated finding has no learning.",
                ),
            ],
        ),
        "humanGates" => human_gates_fields(),
        "staticChecks" => map(
            "Check",
            PACK_CHECKS,
            command("pnpm run typecheck:affected"),
            "Replace a check command",
        ),
        "packs.off" => items(
            fields(vec![
                field(
                    "rule",
                    "Rule",
                    "The rule as <pack>/<rule-id>, such as typescript-lint/sql-all-columns.",
                    text("typescript-lint/sql-all-columns"),
                ),
                field(
                    "reason",
                    "Reason",
                    "Why the repository does not follow this rule.",
                    text("Our generated SQL layer pins every selected column"),
                ),
            ]),
            "Turn a rule off",
            "rule",
        ),
        "packs.external" => items(
            fields(vec![
                field(
                    "id",
                    "Id",
                    "The pack's id, as in its pack.json.",
                    text("storybook"),
                ),
                field(
                    "path",
                    "Path",
                    "The pack folder in the repository.",
                    text(".adlc-packs/storybook"),
                ),
                field(
                    "paths",
                    "Paths",
                    "The pack applies to changed paths that match. Empty applies it to every change.",
                    list("src/components/**"),
                ),
                field(
                    "required",
                    "Required",
                    "A required pack that is refused refuses the run.",
                    json!({"type": "options", "optional": true, "options": [
                        choice(Value::Null, "No", "A refused pack gives a warning."),
                        choice(json!(true), "Yes", "A refused pack refuses the run."),
                    ]}),
                ),
            ]),
            "Add an external pack",
            "id",
        ),
        "repositoryChecks" => items(
            fields(vec![
                field(
                    "name",
                    "Name",
                    "Letters, digits, - and _. The check's key is repository/<name>.",
                    text("owners"),
                ),
                field(
                    "command",
                    "Command",
                    "The command that runs the check. {files} names the changed files.",
                    command("node scripts/check-owners.js"),
                ),
                field(
                    "kind",
                    "Kind",
                    "A formatter or a linter also runs on new tests at test-first.",
                    json!({"type": "options", "optional": true, "options": [
                        choice(Value::Null, "Other", "Runs only at static-checks."),
                        choice(json!("format"), "Format", "Also runs before the test command, on the changed test files."),
                        choice(json!("lint"), "Lint", "Also runs after the pack checks, on the changed test files."),
                    ]}),
                ),
                field(
                    "paths",
                    "Paths",
                    "Runs only when a changed file matches. Empty runs it for every change.",
                    list("**/*.rs"),
                ),
                field(
                    "covers",
                    "Covers",
                    "Check keys that this check also covers, such as rust/check.",
                    list("rust/check"),
                ),
            ]),
            "Add a repository check",
            "name",
        ),
        "test.scopes" => items(
            fields(vec![
                field(
                    "name",
                    "Name",
                    "A name that other scopes can list as a dependent.",
                    text("core"),
                ),
                field(
                    "paths",
                    "Paths",
                    "Globs of the changed paths that pick this scope.",
                    list("packages/core/**"),
                ),
                field(
                    "command",
                    "Command",
                    "The test command of the scope.",
                    command("npm test --workspace packages/core"),
                ),
                field(
                    "dependents",
                    "Dependents",
                    "Names of scopes that also run when this one runs.",
                    list("api"),
                ),
            ]),
            "Add a test scope",
            "name",
        ),
        "signals" => signals_fields(),
        "review.reviewers" => fields(vec![
            field(
                "contract",
                "Contract reviewer",
                "More paths that the contract reviewer reads.",
                fields(vec![field("paths", "Paths", "", list("docs/contract.md"))]),
            ),
            field(
                "accessibility",
                "Accessibility reviewer",
                "More paths that the accessibility reviewer reads.",
                fields(vec![field("paths", "Paths", "", list("src/ui/**"))]),
            ),
        ]),
        "models" => models_fields(),
        "signing" => fields(vec![
            field(
                "mode",
                "Mode",
                "How the run's statements are signed.",
                json!({"type": "options", "default": "git", "options": [
                    choice(json!("git"), "Git", "Statements are signed with the person's git signer."),
                    choice(json!("unsigned"), "Unsigned", "Statements are not signed. The gate reports them as unsigned, never certified."),
                ]}),
            ),
            field(
                "emailDomain",
                "Email domain",
                "The domain of the email that signs commits, in lowercase. The gate accepts only GitHub-verified signatures in it.",
                text("example.com"),
            ),
            field(
                "delegatedSigners",
                "Delegated signers",
                "Whether a run may sign with a key that a person delegated to it.",
                json!({"type": "options", "default": "allowed", "options": [
                    choice(json!("off"), "Off", "Runs sign only with the person's own signer."),
                    choice(json!("allowed"), "Allowed", "A run may use a delegated signer key."),
                ]}),
            ),
        ]),
        _ => json!({"type": "auto"}),
    }
}

/// When a repository key acts on a run, as the personal settings view shows it: the phase pill
/// and its label. A key that acts in any phase has `Any`; a key that adlc-next does not read has
/// `Other`.
fn phase_view(key: &str) -> Value {
    let number = match key {
        "setup.command" | "worktree.mode" => Some(0),
        "planReview.team"
        | "planReview.diagram"
        | "planReview.reviewers"
        | "signals"
        | "humanGates"
        | "links.allowedHosts"
        | "gate.allowExpress" => Some(1),
        "test.command" | "test.scopes" | "test.selection" | "test.dataFiles" | "testFirst.mode" => {
            Some(3)
        }
        "packs.use"
        | "packs.off"
        | "packs.external"
        | "packs.visual-check"
        | "repositoryChecks"
        | "staticChecks"
        | "test.broadTests"
        | "test.ciChecks"
        | "mutation.mode"
        | "mutation.workers"
        | "mutation.runawayMinutes" => Some(4),
        "review.autofix"
        | "review.rounds"
        | "review.reviewers"
        | "pullRequest.artifacts"
        | "pullRequest.titlePattern"
        | "pullRequest.titleRule"
        | "pullRequest.earlyDraft"
        | "pullRequest.feedbackRounds"
        | "pullRequest.skipTokens"
        | "screenshots.comment"
        | "gate.mode"
        | "gate.botAccounts"
        | "gate.exemptPaths"
        | "gate.requireOfficialBuild"
        | "gate.minToolVersion"
        | "gate.newerWriter"
        | "learn.gate" => Some(5),
        _ => None,
    };
    match number {
        Some(n) => {
            // P0 is the start of a run, which the step table has no step for.
            let name = if n == 0 {
                "Start"
            } else {
                adlc_signals::steps::phase_name(n).unwrap_or_default()
            };
            json!({"short": format!("P{n}"), "label": format!("P{n} • {name}")})
        }
        None if KNOWN.iter().any(|known| known.key == key) => {
            json!({"short": "Any", "label": "Any phase"})
        }
        None => json!({"short": "Other", "label": "Not used by adlc-next"}),
    }
}

/// The value at the dotted `path` of `config`.
fn at<'a>(config: &'a Value, path: &str) -> Option<&'a Value> {
    path.split('.')
        .try_fold(config, |value, part| value.get(part))
        .filter(|value| !value.is_null())
}

/// Every dotted path of `config` that holds a value which no known key covers.
fn unknown_paths(config: &Value, prefix: &str, out: &mut Vec<String>) {
    let Some(object) = config.as_object() else {
        return;
    };
    for (name, value) in object {
        let path = if prefix.is_empty() {
            name.clone()
        } else {
            format!("{prefix}.{name}")
        };
        let covered = KNOWN
            .iter()
            .any(|known| known.key == path || path.starts_with(&format!("{}.", known.key)));
        if covered {
            continue;
        }
        let parent = KNOWN
            .iter()
            .any(|known| known.key.starts_with(&format!("{path}.")));
        if parent && value.is_object() {
            unknown_paths(value, &path, out);
        } else {
            out.push(path);
        }
    }
}

/// The group of an unknown key: the group of known keys under the same top-level section, else
/// "other", the keys that adlc-next does not read.
fn group_of(path: &str) -> &'static str {
    let section = path.split('.').next().unwrap_or(path);
    KNOWN
        .iter()
        .find(|known| known.key.split('.').next() == Some(section))
        .map_or("other", |known| known.group)
}

/// The view of the repository whose main checkout is `top`.
/// The config that runs read: `.adlc/config.json` at the tip of origin's default branch. Gives
/// the tracking ref, its commit, the file's text when the commit has one, and the problem when
/// origin's default branch cannot be read. Without such a ref the first three are `None`, and
/// the problem is `None` only when origin has no ref of its default branch.
fn origin_config(
    top: &Path,
) -> (
    Option<&'static str>,
    Option<String>,
    Option<String>,
    Option<String>,
) {
    let (reference, problem) = match adlc_evidence::default_base(top) {
        Ok(adlc_evidence::DefaultBase::Found(reference)) => (Some(reference), None),
        Ok(adlc_evidence::DefaultBase::Ambiguous) => (
            None,
            Some(format!(
                "This clone has both origin/main and origin/master but no origin/HEAD, so origin's default branch is unclear. {}, then try again.",
                adlc_evidence::SET_HEAD
            )),
        ),
        Ok(adlc_evidence::DefaultBase::Missing) => (None, None),
        Err(error) => (
            None,
            Some(format!("{} {}", error.message.trim(), error.next.trim())),
        ),
    };
    let commit = reference.and_then(|reference| {
        crate::git::git_read(
            top,
            &[
                "rev-parse",
                "--verify",
                "-q",
                &format!("{reference}^{{commit}}"),
            ],
        )
        .ok()
        .map(|text| text.trim().to_owned())
    });
    let text = commit.as_ref().and_then(|commit| {
        crate::git::git_read(top, &["show", &format!("{commit}:.adlc/config.json")]).ok()
    });
    (reference, commit, text, problem)
}

/// The short label of a tracking ref, such as `origin/main` of `refs/remotes/origin/main`.
fn ref_label(reference: &str) -> String {
    reference
        .strip_prefix("refs/remotes/")
        .unwrap_or(reference)
        .to_owned()
}

/// The view of the repository whose main checkout is `top`. Its values come from the config that
/// runs read, at the tip of origin's default branch; without such a ref, from the checkout.
pub fn view(top: &Path, name: &str) -> Value {
    let (reference, commit, origin_text, base_problem) = origin_config(top);
    let file = top.join(".adlc").join("config.json");
    let worktree_text = std::fs::read_to_string(&file).ok();
    let parse = |text: &str| {
        serde_json::from_str::<Value>(text)
            .ok()
            .filter(Value::is_object)
    };
    if let (Some(reference), Some(commit)) = (reference, commit.as_ref()) {
        let config = origin_text
            .as_deref()
            .and_then(parse)
            .unwrap_or_else(|| json!({}));
        let differs =
            worktree_text.as_deref().and_then(parse) != origin_text.as_deref().and_then(parse);
        let label = ref_label(reference);
        let missing = origin_text.is_none().then(|| {
            format!("{label} has no .adlc/config.json, so every value shows its default.")
        });
        let mut value = view_of(top, name, &config, missing);
        value["base"] = json!({"ref": reference, "label": label, "commit": commit, "short": &commit[..commit.len().min(7)]});
        value["worktreeDiffers"] = json!(differs);
        return value;
    }
    let (config, problem) = match std::fs::read_to_string(&file) {
        Ok(text) => match serde_json::from_str::<Value>(&text) {
            Ok(value) if value.is_object() => (value, None),
            _ => (
                json!({}),
                Some(format!(
                    "{} is not a JSON object, so every value shows its default.",
                    file.display()
                )),
            ),
        },
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => (
            json!({}),
            Some("The repository has no .adlc/config.json, so every value shows its default. Run adlc-next init to create one.".into()),
        ),
        Err(error) => (
            json!({}),
            Some(format!("Cannot read {}: {error}.", file.display())),
        ),
    };
    let mut value = view_of(top, name, &config, base_problem.or(problem));
    value["base"] = Value::Null;
    value["worktreeDiffers"] = json!(false);
    value
}

/// The view of `config`, the repository config to show.
fn view_of(top: &Path, name: &str, config: &Value, problem: Option<String>) -> Value {
    let file = top.join(".adlc").join("config.json");
    let config = config.clone();
    let mut settings: Vec<Value> = KNOWN
        .iter()
        .map(|known| {
            let value = at(&config, known.key).cloned();
            json!({
                "key": known.key,
                "group": known.group,
                "title": known.title,
                "meaning": known.meaning,
                "default": known.default,
                "value": value,
                "source": if value.is_some() { "repository" } else { "default" },
                "tags": known.tags,
                "experimental": known.key.starts_with("mutation.") || known.key == "testFirst.mode",
                "control": control(known.key),
                "phase": phase_view(known.key),
            })
        })
        .collect();
    let mut unknown = Vec::new();
    unknown_paths(&config, "", &mut unknown);
    for path in unknown {
        settings.push(json!({
            "key": path,
            "group": group_of(&path),
            "title": format!("· {path}"),
            "meaning": "adlc-next does not read this key, so it changes no run. Another tool may use it, or it is left over.",
            "default": null,
            "value": at(&config, &path),
            "source": "repository",
            "tags": [],
            "control": {"type": "auto"},
            "phase": phase_view(&path),
        }));
    }
    let groups: Vec<Value> = GROUPS
        .iter()
        .map(|(id, title)| json!({"id": id, "title": title}))
        .collect();
    json!({
        "ok": true,
        "name": name,
        "file": file.to_string_lossy(),
        "problem": problem,
        "groups": groups,
        "settings": settings,
    })
}

/// Merges a JSON merge patch (RFC 7396) into `target`: an object merges key by key, `null`
/// removes a key, and any other value replaces it.
pub(crate) fn merge_patch(target: &Value, patch: &Value) -> Value {
    let Some(patch) = patch.as_object() else {
        return patch.clone();
    };
    let mut out = target.as_object().cloned().unwrap_or_default();
    for (key, value) in patch {
        if value.is_null() {
            out.remove(key);
        } else {
            let merged = merge_patch(out.get(key).unwrap_or(&Value::Null), value);
            // Removing a key that the file never had leaves no empty section behind.
            if out.contains_key(key) || merged.as_object().is_none_or(|object| !object.is_empty()) {
                out.insert(key.clone(), merged);
            }
        }
    }
    Value::Object(out)
}

/// A value as a short text for a change line: an option's label, else compact JSON.
fn shown(control: &Value, value: Option<&Value>) -> String {
    let Some(value) = value else {
        return "None".into();
    };
    if let Some(option) = control["options"]
        .as_array()
        .and_then(|options| options.iter().find(|option| option["value"] == *value))
    {
        let label = option["label"].as_str().unwrap_or_default();
        return label.trim_start_matches(['●', '○', ' ']).to_owned();
    }
    let text = match value {
        Value::String(text) => text.clone(),
        Value::Array(items) if items.iter().all(Value::is_string) => items
            .iter()
            .filter_map(Value::as_str)
            .collect::<Vec<_>>()
            .join(", "),
        other => other.to_string(),
    };
    let mut chars = text.chars();
    let short: String = chars.by_ref().take(80).collect();
    if chars.next().is_some() {
        format!("{short}…")
    } else {
        short
    }
}

/// The lines of `after` against `before`, each marked ` `, `-` or `+`, by their longest common
/// subsequence.
fn line_diff(before: &str, after: &str) -> Vec<(char, String)> {
    let a: Vec<&str> = before.lines().collect();
    let b: Vec<&str> = after.lines().collect();
    let mut table = vec![vec![0u32; b.len() + 1]; a.len() + 1];
    for i in (0..a.len()).rev() {
        for j in (0..b.len()).rev() {
            table[i][j] = if a[i] == b[j] {
                table[i + 1][j + 1] + 1
            } else {
                table[i + 1][j].max(table[i][j + 1])
            };
        }
    }
    let (mut i, mut j, mut out) = (0, 0, Vec::new());
    while i < a.len() || j < b.len() {
        if i < a.len() && j < b.len() && a[i] == b[j] {
            out.push((' ', a[i].to_owned()));
            i += 1;
            j += 1;
        } else if i < a.len() && (j == b.len() || table[i + 1][j] >= table[i][j + 1]) {
            out.push(('-', a[i].to_owned()));
            i += 1;
        } else {
            out.push(('+', b[j].to_owned()));
            j += 1;
        }
    }
    out
}

/// The problems of a whole repository config, from the readers that runs use and from the
/// controls of the view.
fn problems(config: &Value) -> Vec<String> {
    use adlc_paths::config as paths;
    let mut found = Vec::new();
    let mut keep = |result: Result<(), String>| {
        if let Err(message) = result
            && !found.contains(&message)
        {
            found.push(message);
        }
    };
    let text = config.to_string();
    keep(paths::round_limits(config).map(drop).map_err(|e| e.message));
    keep(
        paths::pull_request_feedback_rounds(config)
            .map(drop)
            .map_err(|e| e.message),
    );
    keep(
        paths::pull_request_early_draft(config)
            .map(drop)
            .map_err(|e| e.message),
    );
    keep(
        paths::pull_request_title_pattern(config)
            .map(drop)
            .map_err(|e| e.message),
    );
    keep(
        paths::pull_request_title_rule(config)
            .map(drop)
            .map_err(|e| e.message),
    );
    keep(
        paths::commit_subject_pattern(config)
            .map(drop)
            .map_err(|e| e.message),
    );
    keep(
        paths::pull_request_artifacts(config)
            .map(drop)
            .map_err(|e| e.message),
    );
    keep(
        paths::links_allowed_hosts(config)
            .map(drop)
            .map_err(|e| e.message),
    );
    keep(
        paths::links_public_hosts(config)
            .map(drop)
            .map_err(|e| e.message),
    );
    keep(
        paths::screenshots_comment(config)
            .map(drop)
            .map_err(|e| e.message),
    );
    keep(
        paths::harness_owned(Some(&text))
            .map(drop)
            .map_err(|e| e.message),
    );
    keep(
        adlc_signals::gates::HumanGates::from_config(config)
            .map(drop)
            .map_err(|e| e.message),
    );
    keep(
        adlc_models::config::ModelsConfig::from_config_json(Some(&text))
            .map(drop)
            .map_err(|e| e.0),
    );
    // The test, check and pack readers of the run, which read the file's text.
    {
        use adlc_packs::config as packs;
        let pack = |e: adlc_packs::PackError| e.message;
        keep(packs::check_test_settings(&text).map_err(pack));
        keep(packs::ci_checks_from(&text).map(drop).map_err(pack));
        keep(packs::step_budget_from(&text).map(drop).map_err(pack));
        keep(packs::mutation_workers_from(&text).map(drop).map_err(pack));
        keep(
            packs::mutation_runaway_minutes_from(&text)
                .map(drop)
                .map_err(pack),
        );
        keep(
            adlc_packs::rule_packs::parse(Some(&text))
                .map(drop)
                .map_err(pack),
        );
        match adlc_packs::manifest::builtin() {
            Ok(builtin) => {
                keep(
                    packs::static_checks_from(&text, builtin)
                        .map(drop)
                        .map_err(pack),
                );
                keep(
                    packs::repository_checks_from(&text)
                        .and_then(|checks| packs::validate_repository_covers(&checks, builtin))
                        .map_err(pack),
                );
            }
            Err(error) => keep(Err(error.message)),
        }
    }
    if config.get("signing").is_some() {
        keep(
            adlc_evidence::signing_settings(&text)
                .map(drop)
                .map_err(|e| e.message),
        );
    }
    // The values that the view's controls allow: an option, a number in its range.
    for known in KNOWN {
        let Some(value) = at(config, known.key) else {
            continue;
        };
        let control = control(known.key);
        let title = known
            .title
            .trim_start_matches(|c: char| !c.is_ascii_alphanumeric());
        match control["type"].as_str() {
            Some("options") => {
                let allowed = control["options"]
                    .as_array()
                    .is_some_and(|options| options.iter().any(|o| o["value"] == *value));
                if !allowed {
                    keep(Err(format!(
                        "{title} ({}) has a value that adlc-next does not accept.",
                        known.key
                    )));
                }
            }
            Some("number") => {
                let n = value.as_f64();
                let low = control["min"].as_f64();
                let high = control["max"].as_f64();
                if n.is_none()
                    || low.is_some_and(|low| n < Some(low))
                    || high.is_some_and(|high| n > Some(high))
                {
                    keep(Err(format!(
                        "{title} ({}) needs a number in its range.",
                        known.key
                    )));
                }
            }
            Some("list")
                if !value
                    .as_array()
                    .is_some_and(|items| items.iter().all(Value::is_string)) =>
            {
                keep(Err(format!(
                    "{title} ({}) needs a list of texts.",
                    known.key
                )));
            }
            Some("text") if !value.is_string() => {
                keep(Err(format!("{title} ({}) needs a text.", known.key)));
            }
            _ => {}
        }
    }
    found
}

/// The text of the `/adlc-next` request that applies `patch` to the repository `name`. The
/// dashboard adds the command itself. ADLC recognizes this exact text as a repository
/// settings request and keeps it on the minimal path.
pub(crate) fn request_text(name: &str, patch: &Value) -> String {
    adlc_signals::config_request::text(name, patch)
}

/// What a change to the repository config would do: the config at the tip of origin's default
/// branch, which runs read, merged with `patch`. It names each change in words, the line diff,
/// the problems that block the request, and the request text.
pub fn preview(top: &Path, name: &str, patch: &Value) -> Value {
    if !patch.is_object() || patch.as_object().is_some_and(serde_json::Map::is_empty) {
        return json!({"ok": false, "problems": ["The change is empty."]});
    }
    let (base, commit, base_text, base_problem) = origin_config(top);
    let before: Value = base_text
        .as_deref()
        .and_then(|text| serde_json::from_str(text).ok())
        .filter(Value::is_object)
        .unwrap_or_else(|| json!({}));
    let after = merge_patch(&before, patch);
    let worktree: Option<Value> = std::fs::read_to_string(top.join(".adlc").join("config.json"))
        .ok()
        .and_then(|text| serde_json::from_str(&text).ok());
    let mut changes = Vec::new();
    for known in KNOWN {
        let (from, to) = (at(&before, known.key), at(&after, known.key));
        if from != to {
            let control = control(known.key);
            changes.push(json!({
                "key": known.key,
                "title": known.title,
                "from": shown(&control, from),
                "to": shown(&control, to),
                "removed": to.is_none(),
            }));
        }
    }
    let mut unknown = Vec::new();
    unknown_paths(&after, "", &mut unknown);
    unknown_paths(&before, "", &mut unknown);
    unknown.sort();
    unknown.dedup();
    for path in unknown {
        let (from, to) = (at(&before, &path), at(&after, &path));
        if from != to {
            let control = json!({});
            changes.push(json!({
                "key": path,
                "title": format!("· {path}"),
                "from": shown(&control, from),
                "to": shown(&control, to),
                "removed": to.is_none(),
            }));
        }
    }
    let pretty = |value: &Value| serde_json::to_string_pretty(value).unwrap_or_default();
    let diff: Vec<Value> = line_diff(&pretty(&before), &pretty(&after))
        .into_iter()
        .map(|(op, text)| json!({"op": op.to_string(), "text": text}))
        .collect();
    let mut problems = problems(&after);
    if let Some(problem) = base_problem {
        problems.push(problem);
    } else if base.is_none() {
        problems.push("This clone has no local ref of origin's default branch. Run git fetch origin, then try again.".into());
    }
    json!({
        "ok": problems.is_empty() && !changes.is_empty(),
        "base": {
            "ref": base,
            "label": base.map(ref_label),
            "commit": commit,
            "short": commit.as_deref().map(|commit| &commit[..commit.len().min(7)]),
        },
        "worktreeDiffers": worktree.as_ref().is_some_and(|tree| *tree != before),
        "changes": changes,
        "problems": problems,
        "diff": diff,
        "patch": patch,
        "request": request_text(name, patch),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn values_come_from_the_file_and_defaults_fill_the_rest() {
        let config = json!({
            "test": {"command": "cargo test", "custom": true},
            "mutation": {"mode": "on"},
            "brandNew": {"flag": 1},
        });
        let mut unknown = Vec::new();
        unknown_paths(&config, "", &mut unknown);
        unknown.sort();
        // (path, group)
        for (path, group) in [("brandNew", "other"), ("test.custom", "tests")] {
            assert!(unknown.contains(&path.to_owned()), "{unknown:?}");
            assert_eq!(group_of(path), group, "{path}");
        }
        assert_eq!(unknown.len(), 2, "{unknown:?}");
        assert_eq!(at(&config, "mutation.mode"), Some(&json!("on")));
        assert_eq!(at(&config, "mutation.workers"), None);
        // (key, control type, typed default): each known key names the control that edits it.
        for (key, kind, default) in [
            ("gate.mode", "options", json!("warn")),
            ("pullRequest.earlyDraft", "options", json!(true)),
            ("rounds.perRun", "number", json!(8)),
            ("test.command", "text", Value::Null),
            ("gate.exemptPaths", "list", Value::Null),
            ("humanGates", "fields", Value::Null),
            ("signing", "fields", Value::Null),
            ("staticChecks", "map", Value::Null),
            ("repositoryChecks", "items", Value::Null),
            ("test.scopes", "items", Value::Null),
            ("signals", "fields", Value::Null),
            ("models", "fields", Value::Null),
            ("brandNew", "auto", Value::Null),
        ] {
            let control = control(key);
            assert_eq!(control["type"], kind, "{key}");
            assert_eq!(control["default"], default, "{key}");
        }
        // (humanGates field, its default): prompt approvals and proxy answers are on by default.
        let fields = control("humanGates")["fields"].as_array().unwrap().clone();
        for (key, default) in [
            ("promptApproval", json!("allowed")),
            ("proxyAnswers", json!("allowed")),
            ("leaderAnswers", json!("off")),
        ] {
            let field = fields.iter().find(|field| field["key"] == key).unwrap();
            assert_eq!(field["control"]["default"], default, "{key}");
        }
        // (target, patch, merged): a JSON merge patch sets, merges and removes keys.
        for (target, patch, merged) in [
            (json!({"a": 1}), json!({"a": 2}), json!({"a": 2})),
            (
                json!({"a": {"b": 1, "c": 2}}),
                json!({"a": {"b": null}}),
                json!({"a": {"c": 2}}),
            ),
            (
                json!({}),
                json!({"test": {"broadTests": "ci"}}),
                json!({"test": {"broadTests": "ci"}}),
            ),
            (
                json!({"keep": true}),
                json!({"list": ["x"]}),
                json!({"keep": true, "list": ["x"]}),
            ),
            (
                json!({"keep": true}),
                json!({"gone": {"key": null}}),
                json!({"keep": true}),
            ),
        ] {
            assert_eq!(merge_patch(&target, &patch), merged, "{patch}");
        }
        // (config, has a problem): the controls and the run readers check a whole config.
        for (config, bad) in [
            (json!({"gate": {"mode": "enforce"}}), false),
            (json!({"gate": {"mode": "strict"}}), true),
            (json!({"rounds": {"perRun": 99}}), true),
            (json!({"test": {"ciChecks": "test"}}), true),
            (json!({"humanGates": {"level": "standard"}}), false),
            (json!({"humanGates": {"level": "loose"}}), true),
            (
                json!({"staticChecks": {"typescript/typecheck": "pnpm tc"}}),
                false,
            ),
            (json!({"staticChecks": {"nope/check": "x"}}), true),
            (
                json!({"repositoryChecks": [{"name": "owners", "command": "x"}]}),
                false,
            ),
            (
                json!({"repositoryChecks": [{"name": "owners", "command": "x", "extra": 1}]}),
                true,
            ),
            (json!({"packs": {"use": ["no-such-pack"]}}), true),
        ] {
            assert_eq!(
                !problems(&config).is_empty(),
                bad,
                "{config}: {:?}",
                problems(&config)
            );
        }
        // (before, after, diff ops): the line diff marks the lines that differ.
        assert_eq!(
            line_diff("a\nb\nc", "a\nx\nc")
                .iter()
                .map(|(op, _)| *op)
                .collect::<String>(),
            " -+ "
        );
        // (key, phase pill, phase label): the view groups the keys by phase.
        for (key, short, label) in [
            ("worktree.mode", "P0", "P0 • Start"),
            ("planReview.team", "P1", "P1 • Plan"),
            ("test.command", "P3", "P3 • Test"),
            ("testFirst.mode", "P3", "P3 • Test"),
            ("mutation.mode", "P4", "P4 • Build"),
            ("gate.mode", "P5", "P5 • Review"),
            ("models", "Any", "Any phase"),
            ("brandNew", "Other", "Not used by adlc-next"),
        ] {
            let phase = phase_view(key);
            assert_eq!(
                (&phase["short"], &phase["label"]),
                (&json!(short), &json!(label)),
                "{key}"
            );
        }
    }
}
