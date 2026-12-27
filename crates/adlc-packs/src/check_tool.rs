//! A done-when check that fails because its program is in a package folder, not at the
//! repository root (contract §4, "Check lines"). ADLC runs every check from the
//! repository root, so the check must select the package itself.
use crate::mutation::workspace::{self, Manager, Member};
use std::path::Path;

/// The start of the line that names the package. ADLC finds the line in a saved refusal
/// by this text (contract §7.2, "Refusals").
pub const LINE_START: &str = "Each check runs from the repository root";

/// The next action that a refusal with such a line adds.
pub const NEXT: &str = " A check whose program is in a package folder is not a blocker for the owner: rewrite it as its line says, in spec.md under ### Checks, commit, then call done.";

/// The most packages that one line names.
const NAMED: usize = 5;

/// The program that `output` says the shell or the package manager did not find. It reads
/// `Command "<tool>" not found` (pnpm and Yarn 1), `<tool>: command not found` and
/// `command not found: <tool>` (bash and zsh), `<tool>: not found` (sh), and
/// `Couldn't find a script named "<tool>"` (Yarn 2 and later).
pub fn missing_tool(output: &str) -> Option<String> {
    let plain = |tool: &str| {
        let tool = tool.trim();
        (!tool.is_empty()
            && tool
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.' | '@' | '+')))
        .then(|| tool.to_owned())
    };
    for line in output.lines() {
        let line = line.trim();
        for (before, after) in [
            ("Command \"", "\" not found"),
            ("Couldn't find a script named \"", "\""),
        ] {
            if let Some((_, rest)) = line.split_once(before)
                && let Some((tool, _)) = rest.split_once(after)
                && let Some(tool) = plain(tool)
            {
                return Some(tool);
            }
        }
        if let Some((_, tool)) = line.split_once("command not found: ")
            && let Some(tool) = plain(tool)
        {
            return Some(tool);
        }
        for end in [": command not found", ": not found"] {
            if let Some(head) = line.strip_suffix(end)
                && let Some(tool) = plain(head.rsplit(": ").next().unwrap_or(head))
            {
                return Some(tool);
            }
        }
    }
    None
}

/// The next action that a refusal with a missing tool adds. The builder never changes the
/// machine outside the repository (contract §6, "`build`: a check that fails for a missing
/// tool").
pub const MISSING_NEXT: &str = " Do not install, upgrade or remove a tool, a package or a setting outside the repository. Call done with `reason` that names the missing tool and gives the owner a ```bash command to install it.";

/// The line that a failed check adds when its output shows that the machine lacks `tool`.
pub fn missing_line(tool: &str) -> String {
    format!("The output shows that `{tool}` is missing on this machine.")
}

/// The program or Python module that `output` says the machine lacks. It reads the lines of
/// [`missing_tool`] and `No module named <module>`. A module that the repository holds is
/// code of the change, not a tool, so it does not count.
pub fn missing_on_machine(top: &Path, output: &str) -> Option<String> {
    missing_tool(output).or_else(|| missing_module(top, output))
}

fn missing_module(top: &Path, output: &str) -> Option<String> {
    output.lines().find_map(|line| {
        let (_, rest) = line.split_once("No module named ")?;
        let name = rest.split_whitespace().next()?.trim_matches(['\'', '"']);
        let root = name.split('.').next().unwrap_or(name);
        let plain = !root.is_empty()
            && root
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_'));
        let local = ["", "src"].iter().any(|dir| {
            let base = top.join(dir);
            base.join(root).exists() || base.join(format!("{root}.py")).exists()
        });
        (plain && !local).then(|| root.to_owned())
    })
}

/// The line that a failed check adds when `tool` is missing at the repository root but a
/// workspace package holds it. `None` when ADLC cannot say so for certain: the root holds
/// the program too, no package holds it, or ADLC cannot read the workspace.
pub fn hint(top: &Path, command: &str, tool: &str) -> Option<String> {
    let (manager, holders) = workspace::tool_holders(top, tool)?;
    if holders.is_empty() {
        return None;
    }
    // A path in the command that is in exactly one holder's folder picks that package.
    let words: Vec<&str> = command
        .split_whitespace()
        .map(|word| word.trim_matches(['"', '\'']))
        .collect();
    let picked: Vec<&Member> = holders
        .iter()
        .filter(|member| {
            words.iter().any(|word| {
                word.contains('/')
                    && !word.starts_with('/')
                    && !word.split('/').any(|part| part == "..")
                    && top.join(&member.folder).join(word).exists()
            })
        })
        .collect();
    let chosen: Option<&Member> = match (holders.as_slice(), picked.as_slice()) {
        ([one], _) => Some(one),
        (_, [one]) => Some(*one),
        _ => None,
    };
    let rest = after_tool(command, tool);
    let run = |name: Option<&str>, folder: &str| -> Option<String> {
        let words = match (manager, name) {
            (Manager::Pnpm, Some(name)) => format!("pnpm --filter {name} exec {tool}"),
            (Manager::Npm, _) => format!("npm exec --workspace={folder} -- {tool}"),
            (Manager::Yarn(major), Some(name)) => {
                format!("yarn workspace {name} {} {tool}", major.exec().join(" "))
            }
            _ => return None,
        };
        Some(match rest {
            Some(rest) if !rest.is_empty() => format!("{words} {rest}"),
            _ => words,
        })
    };
    let named = |member: &Member| match &member.name {
        Some(name) => format!("`{name}` (`{}`)", member.folder),
        None => format!("in `{}`", member.folder),
    };
    let mut line = format!("{LINE_START}, where `{tool}` is not installed. ");
    match chosen {
        Some(member) => {
            line.push_str(&format!("The package {} holds it.", named(member)));
            match run(member.name.as_deref(), &member.folder) {
                Some(run) => line.push_str(&format!(
                    " Rewrite the check so that it selects that package from the root, such as `{run}`."
                )),
                None => line.push_str(
                    " Rewrite the check so that it selects that package from the root.",
                ),
            }
        }
        None => {
            let list: Vec<String> = holders.iter().take(NAMED).map(named).collect();
            line.push_str(&format!(
                "These packages hold it: {}. Rewrite the check so that it selects the package of the files that it tests from the root",
                list.join(", ")
            ));
            match run(Some("<package>"), "<folder>") {
                Some(run) => line.push_str(&format!(", such as `{run}`.")),
                None => line.push('.'),
            }
        }
    }
    Some(line)
}

/// The text of `command` after its first word that is `tool`, or `None` when no word is.
fn after_tool<'a>(command: &'a str, tool: &str) -> Option<&'a str> {
    let mut rest = command;
    loop {
        let trimmed = rest.trim_start();
        let end = trimmed.find(char::is_whitespace).unwrap_or(trimmed.len());
        let (word, tail) = trimmed.split_at(end);
        if word.is_empty() {
            return None;
        }
        if word == tool {
            return Some(tail.trim());
        }
        rest = tail;
    }
}
