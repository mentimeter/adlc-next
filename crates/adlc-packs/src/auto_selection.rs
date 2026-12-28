//! Resolution of `test.selection: "auto"` (contract §11.1, "Automatic test selection").
//!
//! The pure [`decide`] function pins the fallback order. `steps.rs` gathers its facts and
//! stops as early as each row allows.
use crate::{command, related_plan::Plan, team_rules, test_proof};
use serde_json::{Value, json};
use std::path::Path;

/// The most commands that a plan of `test.selection: "auto"` may run.
pub const MAX_COMMANDS: usize = 4;
/// The most time, in milliseconds, that `test.selection: "auto"` spends selecting tests.
pub const SELECTION_BUDGET_MS: u64 = 1000;
/// The duration of [`SELECTION_BUDGET_MS`].
pub const SELECTION_BUDGET: std::time::Duration =
    std::time::Duration::from_millis(SELECTION_BUDGET_MS);
/// The schema of a stored `test-selection` value.
pub const SCHEMA: &str = adlc_evidence::TEST_SELECTION_SCHEMA;
/// The most package scripts that command resolution follows.
const MAX_SCRIPTS: usize = 3;

std::thread_local! {
    static SELECTION_DEADLINE: std::cell::Cell<Option<std::time::Instant>> =
        const { std::cell::Cell::new(None) };
}

/// Starts the selection time budget of one `"auto"` check and clears it on drop.
pub(crate) struct BudgetGuard;

impl BudgetGuard {
    pub(crate) fn start() -> Self {
        SELECTION_DEADLINE.with(|deadline| {
            deadline.set(Some(adlc_base::clock::now() + SELECTION_BUDGET));
        });
        Self
    }
}

impl Drop for BudgetGuard {
    fn drop(&mut self) {
        SELECTION_DEADLINE.with(|deadline| deadline.set(None));
    }
}

/// Whether the `"auto"` selection time budget is spent.
pub(crate) fn budget_expired() -> bool {
    SELECTION_DEADLINE.with(|deadline| {
        deadline
            .get()
            .is_some_and(|deadline| adlc_base::clock::now() >= deadline)
    })
}

/// The instant at which the `"auto"` selection time budget is spent, when one is active.
pub(crate) fn budget_deadline() -> Option<std::time::Instant> {
    SELECTION_DEADLINE.with(|deadline| deadline.get())
}

/// Why `"auto"` resolved a check to the configured test commands.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Fallback {
    BroadCi,
    AffectedRunner,
    CoreCannotSelect,
    LeavesOutNothing,
    TooManyCommands,
    SelectionBudget,
}

impl Fallback {
    pub fn id(self) -> &'static str {
        match self {
            Self::BroadCi => "broad-tests-ci",
            Self::AffectedRunner => "affected-runner",
            Self::CoreCannotSelect => "core-cannot-select",
            Self::LeavesOutNothing => "leaves-out-nothing",
            Self::TooManyCommands => "too-many-commands",
            Self::SelectionBudget => "selection-budget",
        }
    }

    pub fn parse(id: &str) -> Option<Self> {
        match id {
            "broad-tests-ci" => Some(Self::BroadCi),
            "affected-runner" => Some(Self::AffectedRunner),
            "core-cannot-select" => Some(Self::CoreCannotSelect),
            "leaves-out-nothing" => Some(Self::LeavesOutNothing),
            "too-many-commands" => Some(Self::TooManyCommands),
            "selection-budget" => Some(Self::SelectionBudget),
            _ => None,
        }
    }

    /// The clause of the statement notice and the run report.
    pub fn sentence(self) -> &'static str {
        match self {
            Self::BroadCi => "test.broadTests is \"ci\"",
            Self::AffectedRunner => "a configured command is an affected-style runner",
            Self::CoreCannotSelect => "ADLC cannot pick the related tests itself",
            Self::LeavesOutNothing => {
                "the related tests are all the tests of the configured commands"
            }
            Self::TooManyCommands => "the related tests need more than 4 commands",
            Self::SelectionBudget => "selecting the related tests took longer than 1 s",
        }
    }
}

/// The mode that `"auto"` resolved to.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Mode {
    Related,
    Configured(Fallback),
}

impl Mode {
    pub fn id(self) -> &'static str {
        match self {
            Self::Related => "related",
            Self::Configured(_) => "configured",
        }
    }

    pub fn reason(self) -> Option<&'static str> {
        match self {
            Self::Related => None,
            Self::Configured(fallback) => Some(fallback.id()),
        }
    }
}

/// The facts that decide the mode, in the order the check learns them.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Facts {
    pub ci: bool,
    pub affected: bool,
    pub plan: Option<PlanFacts>,
}

/// The facts of ADLC's plan. `after_scan` is `None` before the run-time path scan.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct PlanFacts {
    pub leaves_out_nothing: bool,
    pub commands: usize,
    pub after_scan: Option<usize>,
    pub accepted: bool,
}

/// The mode for `facts`, by the rows of "Automatic test selection" in order.
pub(crate) fn decide(facts: &Facts) -> Mode {
    if facts.ci {
        return Mode::Configured(Fallback::BroadCi);
    }
    if facts.affected {
        return Mode::Configured(Fallback::AffectedRunner);
    }
    let Some(plan) = &facts.plan else {
        return Mode::Configured(Fallback::CoreCannotSelect);
    };
    if plan.leaves_out_nothing {
        return Mode::Configured(Fallback::LeavesOutNothing);
    }
    if plan.commands > MAX_COMMANDS || plan.after_scan.is_some_and(|count| count > MAX_COMMANDS) {
        return Mode::Configured(Fallback::TooManyCommands);
    }
    if !plan.accepted {
        return Mode::Configured(Fallback::CoreCannotSelect);
    }
    Mode::Related
}

/// The affected-style runner that `command` resolves to (contract §11.1, "Affected-style
/// runners"). A package script is read from the run base `base`.
pub fn affected_runner(top: &Path, base: &str, command: &str) -> Option<&'static str> {
    resolve_runner(top, Some(base), command, classify, 0)
}

/// Whether `command` already limits itself to the changed packages or the tests related to
/// the changed files, by the same resolved form as [`affected_runner`] (contract §11.1,
/// "Scoped test commands", rule 7, and "Affected-style runners"). A package script is read
/// from `base`, or from the working tree without a base.
pub fn limits_to_changes(top: &Path, base: Option<&str>, command: &str) -> bool {
    limits_runner(top, base, command).is_some()
}

/// The resolved runner id, by [`limits`], of a command that limits itself to the changed
/// packages or tests. `None` when it does not.
pub(crate) fn limits_runner(top: &Path, base: Option<&str>, command: &str) -> Option<&'static str> {
    resolve_runner(top, base, command, limits, 0)
}

/// How a resolved form is classified: [`classify`] or [`limits`].
type Classify = fn(&[String]) -> Option<&'static str>;

fn resolve_runner(
    top: &Path,
    base: Option<&str>,
    command: &str,
    kind: Classify,
    depth: usize,
) -> Option<&'static str> {
    let original = command::words(command);
    if original.is_empty() {
        return None;
    }
    let unwrapped = drop_wrapper(&original);
    let wrapped = unwrapped.len() != original.len();
    let script = if wrapped {
        test_proof::script_of(&unwrapped.join(" "))
    } else {
        test_proof::script_of(command)
    };
    if let Some(script) = script {
        return resolve_script(top, base, &script, &unwrapped, kind, depth);
    }
    kind(&unwrapped)
}

/// The text of the `package.json` at `file`: at `base`, or in the working tree without one.
/// `Err` when the file is not a regular UTF-8 file.
fn package_text(top: &Path, base: Option<&str>, file: &str) -> Result<Option<String>, ()> {
    match base {
        Some(base) => team_rules::base_text(top, base, file).map_err(|_| ()),
        None => match adlc_paths::config::read_regular_to_string(&top.join(file)) {
            Ok(text) => Ok(Some(text)),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(None),
            Err(_) => Err(()),
        },
    }
}

fn drop_wrapper(words: &[String]) -> Vec<String> {
    let mut current = words;
    loop {
        while let Some((name, _)) = current.first().and_then(|word| word.split_once('='))
            && is_name(name)
        {
            current = &current[1..];
        }
        let Some(first) = current.first() else {
            return Vec::new();
        };
        let rest = &current[1..];
        let next = match crate::mutation::related::program_name(first) {
            "env" => {
                let mut rest = rest;
                while let Some(word) = rest.first() {
                    if is_assignment(word)
                        || matches!(
                            word.as_str(),
                            "-i" | "--ignore-environment" | "-0" | "--null"
                        )
                    {
                        rest = &rest[1..];
                    } else {
                        break;
                    }
                }
                if rest.first().is_some_and(|arg| arg == "--") {
                    &rest[1..]
                } else {
                    rest
                }
            }
            "cross-env" => {
                let mut rest = rest;
                while rest.first().is_some_and(|word| is_assignment(word)) {
                    rest = &rest[1..];
                }
                rest
            }
            "dotenv" if rest.first().is_some_and(|arg| arg == "--") => &rest[1..],
            "npx" | "bunx" => {
                let mut rest = rest;
                while let Some(option) = rest.first() {
                    if matches!(option.as_str(), "--no-install" | "--yes" | "-y" | "--no") {
                        rest = &rest[1..];
                    } else {
                        break;
                    }
                }
                rest
            }
            "pnpm" | "yarn" if rest.first().is_some_and(|arg| arg == "exec") => &rest[1..],
            "pnpm" if rest.first().is_some_and(|arg| arg == "dlx") => &rest[1..],
            "bun" if rest.first().is_some_and(|arg| arg == "x") => &rest[1..],
            "npm" if rest.first().is_some_and(|arg| arg == "exec") => {
                let mut rest = &rest[1..];
                while let Some(option) = rest.first() {
                    if matches!(option.as_str(), "--no" | "--") {
                        rest = &rest[1..];
                    } else {
                        break;
                    }
                }
                rest
            }
            _ => return current.to_vec(),
        };
        if next.is_empty() {
            return Vec::new();
        }
        current = next;
    }
}

fn is_assignment(word: &str) -> bool {
    word.split_once('=').is_some_and(|(name, _)| is_name(name))
}

fn is_name(name: &str) -> bool {
    let mut chars = name.chars();
    chars
        .next()
        .is_some_and(|c| c.is_ascii_alphabetic() || c == '_')
        && chars.all(|c| c.is_ascii_alphanumeric() || c == '_')
}

fn resolve_script(
    top: &Path,
    base: Option<&str>,
    script: &test_proof::Script,
    words: &[String],
    kind: Classify,
    depth: usize,
) -> Option<&'static str> {
    let text = match package_text(top, base, &script.file) {
        Ok(Some(text)) => text,
        Ok(None) => {
            return if script.bare {
                bare_program(script, words, kind)
            } else {
                None
            };
        }
        Err(_) => return None,
    };
    let value: Value = serde_json::from_str(&text).ok()?;
    let object = value.as_object()?;
    let scripts = match object.get("scripts") {
        None => None,
        Some(Value::Object(scripts)) => Some(scripts),
        Some(_) => return None,
    };
    let script_text = scripts
        .and_then(|scripts| scripts.get(&script.name))
        .and_then(Value::as_str);
    let Some(script_text) = script_text else {
        return if script.bare {
            bare_program(script, words, kind)
        } else {
            None
        };
    };
    if depth >= MAX_SCRIPTS {
        return None;
    }
    let mut parts = split_chain(script_text)?;
    let passed = script_args(script, words);
    if !passed.is_empty() {
        let last = parts.last_mut().expect("split_chain returns a part");
        for word in passed {
            last.push(' ');
            last.push_str(&shell_word(&word));
        }
    }
    for part in parts {
        if let Some(runner) = resolve_runner(top, base, &part, kind, depth + 1) {
            return Some(runner);
        }
    }
    None
}

fn script_args(script: &test_proof::Script, words: &[String]) -> Vec<String> {
    let rest = script.rest.min(words.len());
    let raw = &words[words.len() - rest..];
    if script.manager == "npm" {
        return match raw.iter().position(|word| word == "--") {
            Some(index) => raw[index + 1..].to_vec(),
            None => raw
                .iter()
                .filter(|word| !matches!(word.as_str(), "--silent" | "-s" | "--if-present"))
                .cloned()
                .collect(),
        };
    }
    if raw.first().is_some_and(|word| word == "--") {
        raw[1..].to_vec()
    } else {
        raw.to_vec()
    }
}

fn shell_word(word: &str) -> String {
    if !word.is_empty()
        && word
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || "_-./:=@%+,".contains(c))
    {
        word.to_owned()
    } else {
        format!("'{}'", word.replace('\'', r"'\''"))
    }
}

fn bare_program(
    script: &test_proof::Script,
    words: &[String],
    kind: Classify,
) -> Option<&'static str> {
    let rest = script.rest.min(words.len());
    let mut resolved = vec![script.name.clone()];
    resolved.extend_from_slice(&words[words.len() - rest..]);
    kind(&resolved)
}

fn split_chain(text: &str) -> Option<Vec<String>> {
    let mut parts = Vec::new();
    let mut current = String::new();
    let mut chars = text.chars().peekable();
    let mut quote: Option<char> = None;
    let take = |current: &mut String| -> Option<String> {
        let part = current.trim().to_owned();
        current.clear();
        (!part.is_empty()).then_some(part)
    };
    let push = |parts: &mut Vec<String>, current: &mut String| {
        if let Some(part) = take(current) {
            parts.push(part);
        }
    };
    while let Some(ch) = chars.next() {
        if let Some(delimiter) = quote {
            current.push(ch);
            if delimiter == '"' && ch == '\\' {
                current.push(chars.next()?);
            } else if ch == delimiter {
                quote = None;
            }
            continue;
        }
        match ch {
            '\'' | '"' => {
                quote = Some(ch);
                current.push(ch);
            }
            '\\' => {
                current.push(ch);
                current.push(chars.next()?);
            }
            '&' if chars.peek() == Some(&'&') => {
                chars.next();
                push(&mut parts, &mut current);
            }
            '|' if chars.peek() == Some(&'|') => {
                chars.next();
                push(&mut parts, &mut current);
            }
            ';' => push(&mut parts, &mut current),
            _ => current.push(ch),
        }
    }
    if quote.is_some() {
        return None;
    }
    push(&mut parts, &mut current);
    (!parts.is_empty()).then_some(parts)
}

fn classify(words: &[String]) -> Option<&'static str> {
    let (first, args) = words.split_first()?;
    match crate::mutation::related::program_name(first) {
        "turbo" => Some("turbo"),
        "nx" => Some("nx"),
        "lerna" if args.iter().any(|arg| arg == "run") => Some("lerna"),
        "pnpm" if pnpm_ref_filter(args) => Some("changed-packages"),
        "yarn" if yarn_foreach_since(args) => Some("changed-packages"),
        "vitest"
            if args
                .iter()
                .any(|arg| arg == "--changed" || arg.starts_with("--changed=")) =>
        {
            Some("vitest-changed")
        }
        "jest"
            if args.iter().any(|arg| {
                matches!(
                    arg.as_str(),
                    "-o" | "--onlyChanged" | "--changedSince" | "--lastCommit"
                ) || arg.starts_with("--changedSince=")
            }) =>
        {
            Some("jest-changed")
        }
        _ => None,
    }
}

/// The resolved forms that limit themselves to the change: `turbo` or `nx` with `--affected`,
/// `nx affected`, `vitest related`, `jest --findRelatedTests`, and the `changed-packages`,
/// `vitest-changed` and `jest-changed` forms of [`classify`]. Any other `turbo`, `nx` or
/// `lerna` form runs every package that its own graph selects, so it does not count.
fn limits(words: &[String]) -> Option<&'static str> {
    let (first, args) = words.split_first()?;
    let has = |option: &str| args.iter().any(|arg| arg == option);
    match crate::mutation::related::program_name(first) {
        "turbo" if has("--affected") => Some("turbo"),
        "nx" if has("--affected") || args.first().is_some_and(|arg| arg == "affected") => {
            Some("nx")
        }
        "vitest" if args.first().is_some_and(|arg| arg == "related") => Some("vitest-related"),
        "jest" if has("--findRelatedTests") => Some("jest-related"),
        _ => classify(words).filter(|runner| {
            matches!(
                *runner,
                "changed-packages" | "vitest-changed" | "jest-changed"
            )
        }),
    }
}

fn holds_bracket(value: &str) -> bool {
    value
        .find('[')
        .is_some_and(|start| value[start + 1..].contains(']'))
}

fn pnpm_ref_filter(args: &[String]) -> bool {
    args.iter().enumerate().any(|(index, arg)| {
        if matches!(arg.as_str(), "--filter" | "-F") {
            return args.get(index + 1).is_some_and(|next| holds_bracket(next));
        }
        arg.strip_prefix("--filter=")
            .or_else(|| arg.strip_prefix("-F="))
            .is_some_and(holds_bracket)
    })
}

fn yarn_foreach_since(args: &[String]) -> bool {
    args.len() >= 2
        && args[0] == "workspaces"
        && args[1] == "foreach"
        && args[2..]
            .iter()
            .any(|arg| arg == "--since" || arg.starts_with("--since="))
}

/// Whether every configured command is run whole by `plan` (contract §11.1, "A plan that
/// leaves out no test"). `whole` names the configured commands whose "Rust changes" package
/// command runs every tested package.
pub(crate) fn leaves_out_nothing(configured: &[&str], plan: &Plan, whole: &[String]) -> bool {
    !configured.is_empty()
        && configured.iter().all(|command| {
            whole.iter().any(|base| base.as_str() == *command)
                || plan
                    .commands
                    .iter()
                    .any(|planned| crate::related_plan::same_words(&planned.command, command))
        })
}

/// The evidence value of one check that resolved `test.selection: "auto"`.
pub fn record(step: &str, tree: &str, mode: Mode) -> Value {
    json!({
        "schema": SCHEMA,
        "step": step,
        "tree": tree,
        "setting": "auto",
        "mode": mode.id(),
        "reason": mode.reason(),
    })
}

/// Parse and validate a stored `test-selection` value.
pub fn read(value: &Value) -> Option<(Mode, String, String)> {
    let object = value.as_object()?;
    const KEYS: [&str; 6] = ["schema", "step", "tree", "setting", "mode", "reason"];
    if object.len() != KEYS.len() || object.keys().any(|key| !KEYS.contains(&key.as_str())) {
        return None;
    }
    if object.get("schema")?.as_str()? != SCHEMA {
        return None;
    }
    let step = object.get("step")?.as_str()?;
    let tree = object.get("tree")?.as_str()?;
    if step.is_empty() || tree.is_empty() {
        return None;
    }
    if object.get("setting")?.as_str()? != "auto" {
        return None;
    }
    let mode = match object.get("mode")?.as_str()? {
        "related" => {
            if !object.get("reason")?.is_null() {
                return None;
            }
            Mode::Related
        }
        "configured" => Mode::Configured(Fallback::parse(object.get("reason")?.as_str()?)?),
        _ => return None,
    };
    Some((mode, step.to_owned(), tree.to_owned()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn auto_selection_rows() {
        if adlc_conformance::test_env::in_git_isolated_child() {
            return;
        }
        const VECTORS: &str = "packs/auto-selection.jsonl";
        let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../target/tmp");
        for (index, case) in adlc_conformance::vectors::load(VECTORS)
            .unwrap()
            .iter()
            .enumerate()
        {
            adlc_conformance::schema::check_vector(VECTORS, &case.value)
                .unwrap_or_else(|error| panic!("{}: {error}", case.at()));
            let scratch =
                adlc_conformance::fixture::Scratch::new(&root, &format!("auto-selection-{index}"))
                    .unwrap();
            let top = &scratch.path;
            for (path, text) in case.value["files"].as_object().unwrap() {
                let path = top.join(path);
                std::fs::create_dir_all(path.parent().unwrap()).unwrap();
                std::fs::write(path, text.as_str().unwrap()).unwrap();
            }
            adlc_conformance::test_env::init_repo(top);
            adlc_conformance::test_env::git_in(top, &["add", "-A"]).unwrap();
            adlc_conformance::test_env::git_in(
                top,
                &["commit", "--quiet", "--allow-empty", "-m", "base"],
            )
            .unwrap();
            let base = adlc_conformance::test_env::git_in(top, &["rev-parse", "HEAD"]).unwrap();
            let command = case.value["command"].as_str().unwrap();
            let got = affected_runner(top, base.trim(), command);
            assert_eq!(got, case.value["runner"].as_str(), "{}", case.id());
            let limited = case.value["limits"].as_bool().unwrap();
            assert_eq!(
                limits_to_changes(top, Some(base.trim()), command),
                limited,
                "{}: limits at the base",
                case.id()
            );
            assert_eq!(
                limits_to_changes(top, None, command),
                limited,
                "{}: limits in the working tree",
                case.id()
            );
        }

        let plan = |leaves_out_nothing, commands, after_scan, accepted| PlanFacts {
            leaves_out_nothing,
            commands,
            after_scan,
            accepted,
        };
        let rows: [(&str, Facts, Mode); 9] = [
            (
                "ci-wins-over-everything",
                Facts {
                    ci: true,
                    affected: true,
                    plan: Some(plan(true, 9, Some(9), false)),
                },
                Mode::Configured(Fallback::BroadCi),
            ),
            (
                "affected-before-plan",
                Facts {
                    ci: false,
                    affected: true,
                    plan: Some(plan(true, 9, Some(9), false)),
                },
                Mode::Configured(Fallback::AffectedRunner),
            ),
            (
                "no-plan",
                Facts {
                    ci: false,
                    affected: false,
                    plan: None,
                },
                Mode::Configured(Fallback::CoreCannotSelect),
            ),
            (
                "leaves-out-nothing-before-count",
                Facts {
                    ci: false,
                    affected: false,
                    plan: Some(plan(true, 5, None, true)),
                },
                Mode::Configured(Fallback::LeavesOutNothing),
            ),
            (
                "five-commands",
                Facts {
                    ci: false,
                    affected: false,
                    plan: Some(plan(false, 5, None, true)),
                },
                Mode::Configured(Fallback::TooManyCommands),
            ),
            (
                "four-commands-related",
                Facts {
                    ci: false,
                    affected: false,
                    plan: Some(plan(false, 4, Some(4), true)),
                },
                Mode::Related,
            ),
            (
                "scan-adds-a-fifth",
                Facts {
                    ci: false,
                    affected: false,
                    plan: Some(plan(false, 4, Some(5), true)),
                },
                Mode::Configured(Fallback::TooManyCommands),
            ),
            (
                "plan-refused-by-fresh-reply-checks",
                Facts {
                    ci: false,
                    affected: false,
                    plan: Some(plan(false, 1, Some(1), false)),
                },
                Mode::Configured(Fallback::CoreCannotSelect),
            ),
            (
                "related",
                Facts {
                    ci: false,
                    affected: false,
                    plan: Some(plan(false, 1, Some(1), true)),
                },
                Mode::Related,
            ),
        ];
        for (name, facts, expected) in rows {
            assert_eq!(decide(&facts), expected, "{name}");
        }

        for mode in [
            Mode::Related,
            Mode::Configured(Fallback::BroadCi),
            Mode::Configured(Fallback::AffectedRunner),
            Mode::Configured(Fallback::CoreCannotSelect),
            Mode::Configured(Fallback::LeavesOutNothing),
            Mode::Configured(Fallback::TooManyCommands),
        ] {
            let tree = "a".repeat(40);
            let value = record("build", &tree, mode);
            assert_eq!(
                read(&value),
                Some((mode, "build".to_owned(), tree)),
                "{mode:?}"
            );
        }
    }
}
