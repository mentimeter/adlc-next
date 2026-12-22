//! The name of a run's folder under `.adlc/changes/` and the run's handle (contract §2,
//! "Run folders").
//!
//! A run's id is `T-` and a ULID. Its folder is named once, at `start`, from the issue that
//! the request names and the run's code:
//!
//! | The request names | Handle | Folder |
//! |---|---|---|
//! | A Linear issue | `ABC-12` | `ABC-12-k7q2mp` |
//! | A GitHub issue | `#242` | `242-k7q2mp` |
//! | No issue | `t-k7q2mp` | `t-k7q2mp` |
//!
//! A folder named by the bare run id is also the run's folder.

/// The characters of a ULID, in Crockford base32.
const ALPHABET: &[u8; 32] = b"0123456789ABCDEFGHJKMNPQRSTVWXYZ";
/// The number of ULID characters after `T-`.
const ULID_LEN: usize = 26;
/// The number of characters in a run's code.
pub const CODE_LEN: usize = 6;

/// The issue that names a run.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Issue<'a> {
    /// A Linear key, such as `ABC-12`.
    Linear(&'a str),
    /// A GitHub issue number.
    GitHub(u64),
}

/// True when `run` is `T-` and a ULID.
fn ulid_run(run: &str) -> bool {
    run.strip_prefix("T-").is_some_and(|body| {
        body.len() == ULID_LEN
            && body.bytes().all(|b| ALPHABET.contains(&b))
            && body.as_bytes()[0] <= b'7'
    })
}

/// The run's code: the last six characters of its ULID, in lower case. They are random bits,
/// so runs that start close in time get different codes. `None` when `run` is not a ULID id.
pub fn code(run: &str) -> Option<String> {
    ulid_run(run).then(|| run[run.len() - CODE_LEN..].to_ascii_lowercase())
}

/// True for a Linear key: a letter, then up to 15 letters or digits, `-`, and a number
/// without a leading zero.
pub fn linear_key(text: &str) -> bool {
    let Some((team, number)) = text.split_once('-') else {
        return false;
    };
    team.chars().next().is_some_and(|c| c.is_ascii_alphabetic())
        && team.chars().all(|c| c.is_ascii_alphanumeric())
        && team.len() <= 16
        && number.len() <= 9
        && !number.starts_with('0')
        && !number.is_empty()
        && number.bytes().all(|b| b.is_ascii_digit())
}

/// The handle of a run: the Linear key, `#N`, or `t-` and the code. `None` when `run` is not a
/// ULID id and names no issue.
pub fn handle(run: &str, issue: Option<Issue<'_>>) -> Option<String> {
    match issue {
        Some(Issue::Linear(key)) if linear_key(key) => Some(key.to_ascii_uppercase()),
        Some(Issue::GitHub(number)) if number > 0 => Some(format!("#{number}")),
        _ => code(run).map(|code| format!("t-{code}")),
    }
}

/// The folder name for a new run. A run id that is not a ULID keeps its id as its folder.
pub fn name(run: &str, issue: Option<Issue<'_>>) -> String {
    let Some(code) = code(run) else {
        return run.to_string();
    };
    match issue {
        Some(Issue::Linear(key)) if linear_key(key) => {
            format!("{}-{code}", key.to_ascii_uppercase())
        }
        Some(Issue::GitHub(number)) if number > 0 => format!("{number}-{code}"),
        _ => format!("t-{code}"),
    }
}

/// The prefix and code of a readable folder name. `None` for any other name.
fn readable(folder: &str) -> Option<(&str, &str)> {
    let (prefix, code) = folder.rsplit_once('-')?;
    let code_ok = code.len() == CODE_LEN
        && code
            .bytes()
            .all(|b| ALPHABET.contains(&b.to_ascii_uppercase()) && !b.is_ascii_uppercase());
    let prefix_ok = prefix == "t"
        || (linear_key(prefix) && !prefix.bytes().any(|b| b.is_ascii_lowercase()))
        || (!prefix.is_empty()
            && !prefix.starts_with('0')
            && prefix.bytes().all(|b| b.is_ascii_digit())
            && prefix.parse::<u64>().is_ok_and(|n| n > 0));
    (code_ok && prefix_ok).then_some((prefix, code))
}

/// True when `folder` is a readable folder name (`ABC-12-k7q2mp`, `242-k7q2mp` or `t-k7q2mp`).
pub fn is_readable(folder: &str) -> bool {
    readable(folder).is_some()
}

/// True when `folder` may name a run folder: a readable name, or a run id of letters, digits
/// and `-`. The core and the gate check a folder name with this before it reaches a path.
pub fn valid(folder: &str) -> bool {
    readable(folder).is_some()
        || (!folder.is_empty()
            && folder.len() <= 64
            && folder
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b == b'-'))
}

/// True when `folder` is the folder of `run`: its id, or a readable name with its code.
pub fn belongs(folder: &str, run: &str) -> bool {
    folder == run
        || readable(folder)
            .zip(code(run))
            .is_some_and(|((_, folder_code), run_code)| folder_code == run_code)
}

/// The run that a folder holds, given the bytes of its `ticket.json`. A readable folder holds
/// the ticket's id when the id has the folder's code; `None` when it does not. Any other valid
/// folder holds the run its name gives.
pub fn run_of(folder: &str, ticket: Option<&[u8]>) -> Option<String> {
    if !valid(folder) {
        return None;
    }
    if readable(folder).is_none() {
        return Some(folder.to_string());
    }
    let ticket: serde_json::Value = serde_json::from_slice(ticket?).ok()?;
    let id = ticket["id"].as_str()?;
    (id != folder && belongs(folder, id)).then(|| id.to_string())
}

/// The folders among `names` that belong to `run`, in the order given.
pub fn matches<'a, I>(run: &str, names: I) -> Vec<&'a str>
where
    I: IntoIterator<Item = &'a str>,
{
    names
        .into_iter()
        .filter(|name| belongs(name, run))
        .collect()
}

/// The handle that a readable folder name shows: `ABC-12`, `#242` or `t-k7q2mp`.
pub fn folder_handle(folder: &str) -> Option<String> {
    let (prefix, code) = readable(folder)?;
    Some(if prefix == "t" {
        format!("t-{code}")
    } else if prefix.bytes().all(|b| b.is_ascii_digit()) {
        format!("#{prefix}")
    } else {
        prefix.to_string()
    })
}

/// True when the text that an owner typed selects the run with this id and folder: the id,
/// the folder name, the handle or the code, ignoring case.
pub fn selects(text: &str, run: &str, folder: &str) -> bool {
    let text = text.trim();
    if text.is_empty() {
        return false;
    }
    let handle = folder_handle(folder);
    let code = code(run);
    [Some(run), Some(folder), handle.as_deref(), code.as_deref()]
        .into_iter()
        .flatten()
        .any(|form| form.eq_ignore_ascii_case(text))
        || handle
            .as_deref()
            .and_then(|h| h.strip_prefix('#'))
            .is_some_and(|number| number == text)
}

/// The folders of `run` under `.adlc/changes/` in the tree of `commit`.
///
/// A folder named by the run id is the run's folder. A readable folder counts only when its
/// `ticket.json` holds the run id. The result is empty when the tree holds neither. More than
/// one result means the tree holds two folders for one run.
pub fn in_tree(
    repo: &std::path::Path,
    commit: &str,
    run: &str,
) -> Result<Vec<String>, crate::Error> {
    // A listing of a full commit id cannot change, so a request reads it once.
    let args = [
        "--literal-pathspecs",
        "ls-tree",
        "-z",
        "--name-only",
        commit,
        "--",
        ".adlc/changes/",
    ];
    let listing =
        crate::memo::reuse_object_output(repo, &args, || crate::git::run(repo, &args, &[]))?;
    let mut found = Vec::new();
    for path in listing.split(|b| *b == 0).filter(|p| !p.is_empty()) {
        let Some(name) = std::str::from_utf8(path)
            .ok()
            .and_then(|p| p.strip_prefix(".adlc/changes/"))
        else {
            continue;
        };
        if !valid(name) || !belongs(name, run) {
            continue;
        }
        if name == run {
            if ticket_id(repo, commit, name).is_none_or(|id| id == run) {
                found.push(name.to_string());
            }
        } else if ticket_id(repo, commit, name).as_deref() == Some(run) {
            found.push(name.to_string());
        }
    }
    Ok(found)
}

/// The folder of `run` under `.adlc/changes/` in the working tree at `top`. A folder named by
/// the run id comes first. Among readable folders with the run's code, only one whose
/// `ticket.json` holds the run id counts. `None` when the tree holds none or more than one.
pub fn in_worktree(top: &std::path::Path, run: &str) -> Option<String> {
    let changes = top.join(".adlc").join("changes");
    if valid(run) && changes.join(run).is_dir() {
        return Some(run.to_string());
    }
    let mut names: Vec<String> = std::fs::read_dir(&changes)
        .ok()?
        .filter_map(|entry| entry.ok()?.file_name().into_string().ok())
        .filter(|name| name != run && valid(name) && belongs(name, run))
        .filter(|name| changes.join(name).is_dir())
        .filter(|name| {
            std::fs::read(changes.join(name).join("ticket.json"))
                .ok()
                .and_then(|bytes| serde_json::from_slice::<serde_json::Value>(&bytes).ok())
                .is_some_and(|ticket| ticket["id"] == run)
        })
        .collect();
    names.sort();
    (names.len() == 1).then(|| names.remove(0))
}

/// The `id` in `ticket.json` of the folder `name` at `commit`, when it is readable.
pub(crate) fn ticket_id(repo: &std::path::Path, commit: &str, name: &str) -> Option<String> {
    let spec = format!("{commit}:.adlc/changes/{name}/ticket.json");
    let args = ["cat-file", "blob", spec.as_str()];
    let bytes =
        crate::memo::reuse_object_output(repo, &args, || crate::git::run(repo, &args, &[])).ok()?;
    let value: serde_json::Value = serde_json::from_slice(&bytes).ok()?;
    value.get("id")?.as_str().map(str::to_string)
}

#[cfg(test)]
mod tests {
    use super::*;

    const RUN: &str = "T-01M9TQMVKFTVR9BX7M4EP9QW4B";

    #[test]
    fn names_and_handles() {
        // (name, issue, folder, handle)
        let rows: &[(&str, Option<Issue>, &str, &str)] = &[
            (
                "linear",
                Some(Issue::Linear("abc-12")),
                "ABC-12-p9qw4b",
                "ABC-12",
            ),
            ("github", Some(Issue::GitHub(242)), "242-p9qw4b", "#242"),
            (
                "github u64 max",
                Some(Issue::GitHub(u64::MAX)),
                "18446744073709551615-p9qw4b",
                "#18446744073709551615",
            ),
            ("none", None, "t-p9qw4b", "t-p9qw4b"),
            (
                "bad key",
                Some(Issue::Linear("12-ab")),
                "t-p9qw4b",
                "t-p9qw4b",
            ),
            ("issue zero", Some(Issue::GitHub(0)), "t-p9qw4b", "t-p9qw4b"),
        ];
        for (label, issue, folder, handle_text) in rows {
            assert_eq!(name(RUN, *issue), *folder, "{label}");
            assert_eq!(
                handle(RUN, *issue).as_deref(),
                Some(*handle_text),
                "{label}"
            );
            assert!(valid(folder), "{label}");
            assert!(belongs(folder, RUN), "{label}");
            assert_eq!(
                folder_handle(folder).as_deref(),
                Some(*handle_text),
                "{label}"
            );
        }
        // A run id that is not a ULID keeps its id as its folder.
        assert_eq!(name("T-x", Some(Issue::GitHub(3))), "T-x");
        assert_eq!(code("T-x"), None);
    }

    #[test]
    fn folder_checks() {
        // (name, folder, valid, belongs to RUN)
        let rows: &[(&str, &str, bool, bool)] = &[
            ("legacy", RUN, true, true),
            ("readable", "ABC-12-p9qw4b", true, true),
            ("other code", "ABC-12-p9qw4c", true, false),
            ("upper code", "ABC-12-P9QW4B", true, false),
            ("lower key", "abc-12-p9qw4b", true, false),
            ("excluded letter", "t-p9qw4u", true, false),
            ("leading zero", "042-p9qw4b", true, false),
            ("dot dot", "..", false, false),
            ("slash", "t/p9qw4b", false, false),
            ("empty", "", false, false),
            ("space", "t p9qw4b", false, false),
        ];
        for (label, folder, is_valid, is_own) in rows {
            assert_eq!(valid(folder), *is_valid, "{label}");
            assert_eq!(belongs(folder, RUN), *is_own, "{label}");
        }
        assert_eq!(
            matches(RUN, ["t-p9qw4b", "T-x", RUN, "ABC-1-p9qw4c"]),
            vec!["t-p9qw4b", RUN]
        );
    }

    #[test]
    fn a_folder_names_its_run() {
        let own = format!(r#"{{"id":"{RUN}"}}"#);
        let other = r#"{"id":"T-01M9TQMVKFTVR9BX7M4EP9QW4C"}"#;
        // (name, folder, ticket.json, run)
        let rows: &[(&str, &str, Option<&str>, Option<&str>)] = &[
            ("legacy", RUN, None, Some(RUN)),
            ("readable", "ABC-12-p9qw4b", Some(&own), Some(RUN)),
            ("other code", "ABC-12-p9qw4b", Some(other), None),
            ("no ticket", "t-p9qw4b", None, None),
            ("not json", "t-p9qw4b", Some("{"), None),
            ("unsafe", "..", Some(&own), None),
        ];
        for (label, folder, ticket, run) in rows {
            assert_eq!(
                run_of(folder, ticket.map(str::as_bytes)).as_deref(),
                *run,
                "{label}"
            );
        }
    }

    #[test]
    fn owner_text_selects_a_run() {
        // (name, text, folder, selects)
        let rows: &[(&str, &str, &str, bool)] = &[
            ("id", RUN, "ABC-12-p9qw4b", true),
            ("folder", "abc-12-P9QW4B", "ABC-12-p9qw4b", true),
            ("handle", "abc-12", "ABC-12-p9qw4b", true),
            ("code", "P9QW4B", "ABC-12-p9qw4b", true),
            ("issue", "#242", "242-p9qw4b", true),
            ("issue number", "242", "242-p9qw4b", true),
            ("fallback handle", "t-p9qw4b", "t-p9qw4b", true),
            ("other key", "ABC-13", "ABC-12-p9qw4b", false),
            ("blank", " ", "ABC-12-p9qw4b", false),
            ("legacy folder code", "p9qw4b", RUN, true),
        ];
        for (label, text, folder, expected) in rows {
            assert_eq!(selects(text, RUN, folder), *expected, "{label}");
        }
    }
}
