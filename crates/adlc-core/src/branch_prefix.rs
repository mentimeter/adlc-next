//! The first part of the name of a branch that the core asks the agent to make
//! (contract §7.1, "New work in a worktree").
//!
//! The owner's `branch.prefix` setting is `github`, `computer` or their own text. The core turns
//! it into a name such as `rafael/add-csv-export`.

use std::io::Read;
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

/// The setting value for the owner's GitHub login.
pub(crate) const GITHUB: &str = "github";
/// The setting value for the owner's computer user name.
pub(crate) const COMPUTER: &str = "computer";
/// The longest wait for `gh` to name the GitHub login.
const LOGIN_LIMIT: Duration = Duration::from_secs(5);

/// Whether `text` is a prefix that the owner can type: path parts of letters, digits and `._-`.
pub(crate) fn valid_prefix(text: &str) -> bool {
    !text.is_empty()
        && text.len() <= 40
        && text.split('/').next() != Some("adlc")
        && text.split('/').all(|part| {
            !part.is_empty()
                && !part.starts_with(['.', '-'])
                && !part.ends_with(['.', '-'])
                && !part.ends_with(".lock")
                && !part.contains("..")
                && part
                    .chars()
                    .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-'))
        })
}

/// A user name as one branch name part: lower case, with other characters as `-`.
fn part(name: &str) -> String {
    let mut text = String::new();
    for c in name.chars() {
        if c.is_ascii_alphanumeric() {
            text.push(c.to_ascii_lowercase());
        } else if !text.is_empty() && !text.ends_with('-') {
            text.push('-');
        }
    }
    text.trim_end_matches('-').to_string()
}

/// The prefix that `setting` names. `github` and `computer` call their reader, and any other
/// value is the owner's text. `None` when a name cannot be read, so the branch has no prefix.
pub(crate) fn resolve(
    setting: &str,
    github: impl FnOnce() -> Option<String>,
    computer: impl FnOnce() -> Option<String>,
) -> Option<String> {
    let text = match setting {
        GITHUB => part(&github()?),
        COMPUTER => part(&computer()?),
        own => own.to_string(),
    };
    (!text.is_empty()).then_some(text)
}

/// The prefix of `setting` for this owner, from `gh` and the computer's user name.
pub(crate) fn resolve_here(setting: &str) -> Option<String> {
    resolve(setting, github_login, computer_user)
}

/// The branch name for new work: the prefix, then the worktree name of the request.
pub fn branch_name(prefix: Option<&str>, worktree: &str) -> String {
    match prefix {
        Some(prefix) => format!("{prefix}/{worktree}"),
        None => worktree.to_string(),
    }
}

/// The login that `gh` is signed in as. `None` when `gh` is missing, signed out or too slow.
fn github_login() -> Option<String> {
    let mut child = Command::new("gh")
        .args(["api", "user", "--jq", ".login"])
        .env("GH_HOST", "github.com")
        .env("GH_PROMPT_DISABLED", "1")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .ok()?;
    let deadline = Instant::now() + LOGIN_LIMIT;
    let status = loop {
        if let Some(status) = child.try_wait().ok()? {
            break status;
        }
        if Instant::now() >= deadline {
            let _ = child.kill();
            let _ = child.wait();
            return None;
        }
        std::thread::sleep(Duration::from_millis(50));
    };
    let mut login = String::new();
    child.stdout.take()?.read_to_string(&mut login).ok()?;
    status.success().then(|| login.trim().to_string())
}

/// The user name of the computer: `whoami` on macOS and Linux, else the environment.
fn computer_user() -> Option<String> {
    let named = Command::new("whoami")
        .stdin(Stdio::null())
        .stderr(Stdio::null())
        .output()
        .ok()
        .filter(|output| output.status.success())
        .map(|output| String::from_utf8_lossy(&output.stdout).trim().to_string());
    named
        .filter(|name| !name.is_empty())
        .or_else(|| {
            std::env::var("USER")
                .or_else(|_| std::env::var("USERNAME"))
                .ok()
        })
        .map(|name| name.rsplit('\\').next().unwrap_or(&name).to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_prefix_is_read_by_the_setting() {
        // (setting, GitHub login, computer user, prefix)
        let rows = [
            ("github", Some("Rafael-B"), Some("rb"), Some("rafael-b")),
            (
                "computer",
                Some("Rafael-B"),
                Some("Rafael B."),
                Some("rafael-b"),
            ),
            ("team/rafael", None, None, Some("team/rafael")),
            ("github", None, Some("rb"), None),
            ("computer", Some("rb"), None, None),
            ("github", Some("!!"), None, None),
            ("", Some("rb"), Some("rb"), None),
            ("github", Some(""), None, None),
            ("rb", None, None, Some("rb")),
        ];
        for (setting, github, computer, expected) in rows {
            let got = resolve(
                setting,
                || github.map(str::to_string),
                || computer.map(str::to_string),
            );
            assert_eq!(
                got.as_deref(),
                expected,
                "{setting:?} {github:?} {computer:?}"
            );
        }
    }

    #[test]
    fn a_typed_prefix_must_be_a_safe_branch_part() {
        let rows = [
            ("rafael", true),
            ("team/rafael", true),
            ("a.b_c-d", true),
            ("", false),
            ("adlc", false),
            ("adlc/x", false),
            ("adlcs", true),
            ("/rafael", false),
            ("rafael/", false),
            ("a//b", false),
            ("-rafael", false),
            ("rafael-", false),
            (".hidden", false),
            ("a..b", false),
            ("x.lock", false),
            ("with space", false),
            ("a:b", false),
            ("é", false),
            (&"a".repeat(41), false),
        ];
        for (text, valid) in rows {
            assert_eq!(valid_prefix(text), valid, "{text:?}");
        }
    }
}
