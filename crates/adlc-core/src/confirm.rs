//! Owner confirmations. A pending prompt does not perform its action.
use crate::{
    git::Repo,
    refusal::Refusal,
    settings::Settings,
    state::{self, RunState, RunStatus},
};
use serde_json::{Value, json};
use std::{
    io::{Read, Write},
    path::{Path, PathBuf},
};

#[cfg(unix)]
type DirectoryIdentity = (u64, u64);
/// Windows has no stable folder id in the standard library; links are refused instead.
#[cfg(not(unix))]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
struct DirectoryIdentity;

fn directory_identity(meta: &std::fs::Metadata) -> DirectoryIdentity {
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        (meta.dev(), meta.ino())
    }
    #[cfg(not(unix))]
    {
        let _ = meta;
        DirectoryIdentity
    }
}

fn link_error(path: &Path, kind: &str) -> Refusal {
    refused(
        "confirmation-io",
        format!("{} is not a {kind} (links are refused).", path.display()),
        "Replace the link with a real folder, then call confirm with the appropriate kind: stop, archive, skip-team-review, setting or resume-run.",
    )
}

fn archive_directory(path: &Path) -> Result<DirectoryIdentity, Refusal> {
    let meta = std::fs::symlink_metadata(path).map_err(io_error)?;
    if !meta.file_type().is_dir() {
        return Err(link_error(path, "real directory"));
    }
    Ok(directory_identity(&meta))
}

#[derive(PartialEq, Eq)]
struct ArchivePaths {
    base: DirectoryIdentity,
    runs: DirectoryIdentity,
    source: DirectoryIdentity,
    archive: Option<DirectoryIdentity>,
}

fn changed_archive_paths() -> Refusal {
    io_error("an archive path changed while the run lock was acquired")
}

fn recheck_archive_paths(repo: &Repo, run: &str, before: &ArchivePaths) -> Result<(), Refusal> {
    if archive_paths(repo, run)? != *before {
        return Err(changed_archive_paths());
    }
    Ok(())
}

fn archive_files(dir: &Path) -> Result<(), Refusal> {
    for name in ["state.json", "state.lock"] {
        let path = dir.join(name);
        match std::fs::symlink_metadata(&path) {
            Ok(meta) if !meta.file_type().is_file() => {
                return Err(link_error(&path, "regular file"));
            }
            Ok(_) => {}
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
            Err(error) => return Err(io_error(error)),
        }
    }
    Ok(())
}

// Git canonicalizes the common directory. Unix binds each component's identity;
// other platforms retain the existing type checks without identity comparisons.
fn archive_paths(repo: &Repo, run: &str) -> Result<ArchivePaths, Refusal> {
    let base = repo.common_dir.join("adlc-next");
    let runs = base.join("runs");
    let source = runs.join(run);
    let base_id = archive_directory(&base)?;
    let runs_id = archive_directory(&runs)?;
    let source_id = archive_directory(&source)?;
    archive_files(&source)?;
    let root = base.join("archive");
    let archive_id = match std::fs::symlink_metadata(&root) {
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => None,
        Err(error) => return Err(io_error(error)),
        Ok(_) => Some(archive_directory(&root)?),
    };
    if archive_id.is_some() {
        let target = root.join(run);
        match std::fs::symlink_metadata(&target) {
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
            Err(error) => return Err(io_error(error)),
            Ok(meta) if meta.file_type().is_symlink() => {
                return Err(link_error(&target, "real directory"));
            }
            Ok(_) => {
                return Err(refused(
                    "archive-exists",
                    "An archive for this run already exists.",
                    "Inspect the archive before retrying.",
                ));
            }
        }
    }
    Ok(ArchivePaths {
        base: base_id,
        runs: runs_id,
        source: source_id,
        archive: archive_id,
    })
}

const CONFIRMATION_TTL_MS: u64 = 24 * 60 * 60 * 1000;
const CONFIRMATION_CLOCK_SKEW_MS: u64 = 5 * 60 * 1000;
pub(crate) const HEADER: &str = "Owner confirmation";
/// What the agent does when the question tool refuses the confirmation prompt.
const REFUSED_PROMPT: &str = "If the question tool call fails before it runs, for example because another plugin rejects it, the tool is available but refused: do not show confirmPage. Call confirm with the same kind and the tool's error text in promptRefused, and follow that reply.";
const RETRY: &str = "Call confirm again with the appropriate kind: stop, archive, skip-team-review, setting or resume-run.";
/// Longest run title or request handle shown in an owner confirmation prompt.
const MAX_TITLE_CHARS: usize = 72;
/// Longest reason shown in an owner confirmation prompt (about one line).
const MAX_SHORT_REASON_CHARS: usize = 120;

/// Shows `text` as one plain line for the owner: line breaks, tabs and whitespace runs become
/// single spaces (never literal `\n` escapes), while hidden and bidirectional controls stay
/// escaped so agent text cannot spoof direction or draw a fake field.
pub(crate) fn plain_line(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut space = false;
    for c in text.chars() {
        if matches!(c, '\n' | '\r' | '\t') || c.is_whitespace() {
            if !out.is_empty() {
                space = true;
            }
            continue;
        }
        if space {
            out.push(' ');
            space = false;
        }
        if c.is_control()
            || matches!(
                c,
                '\u{200B}'..='\u{200F}'
                    | '\u{2028}'..='\u{202E}'
                    | '\u{2066}'..='\u{2069}'
                    | '\u{FEFF}'
            )
        {
            out.push_str(&format!("\\u{{{:04X}}}", u32::from(c)));
        } else {
            out.push(c);
        }
    }
    crate::remote_decision::escaped(&out)
}

/// Shows `text` as one plain line, cut to at most `limit` characters with `…`.
pub(crate) fn plain_cut(text: &str, limit: usize) -> String {
    let flat = plain_line(text);
    if flat.chars().count() <= limit {
        flat
    } else {
        let cut: String = flat.chars().take(limit.saturating_sub(1)).collect();
        format!("{}…", cut.trim_end())
    }
}

/// Strips simple Markdown markers from a heading or request line so owner prompts stay plain.
fn strip_markdown(line: &str) -> String {
    let trimmed = line.trim().trim_start_matches('#').trim_start();
    let trimmed = trimmed
        .strip_prefix("- ")
        .or_else(|| trimmed.strip_prefix("* "))
        .or_else(|| trimmed.strip_prefix("+ "))
        .or_else(|| trimmed.strip_prefix("> "))
        .unwrap_or(trimmed);
    let cleaned = trimmed.replace("**", "").replace("__", "").replace('`', "");
    plain_line(&cleaned)
}

/// First meaningful plain line of `text`, stripped of Markdown and cut to `limit` characters.
pub(crate) fn plain_title(text: &str, limit: usize) -> String {
    let first = text
        .lines()
        .map(strip_markdown)
        .find(|line| !line.is_empty())
        .unwrap_or_default();
    plain_cut(&first, limit)
}

/// Plain `Reason: ...` line, included only when `reason` is non-empty and fits on about one line.
pub(crate) fn short_reason_line(reason: &str) -> Option<String> {
    let plain = plain_line(reason);
    if plain.is_empty() || plain.chars().count() > MAX_SHORT_REASON_CHARS {
        None
    } else {
        Some(format!("Reason: {plain}"))
    }
}

/// Builds a short plain owner confirmation prompt from lines plus an optional short reason.
pub(crate) fn short_prompt(lines: &[&str], reason: &str) -> String {
    let mut parts: Vec<String> = lines
        .iter()
        .map(|line| plain_line(line))
        .filter(|line| !line.is_empty())
        .collect();
    if let Some(reason_line) = short_reason_line(reason) {
        parts.push(reason_line);
    }
    parts.join("\n")
}

/// Plain owner-facing name for a run (e.g. `run #242 "Fix the parser"`). Never includes raw run
/// ids (`T-...`), worktree paths, step names or a multi-line request.
pub(crate) fn run_label(repo: &Repo, st: &RunState) -> String {
    let issue = st
        .named_issue
        .as_ref()
        .map(|issue| plain_line(&issue.reference))
        .filter(|s| !s.is_empty())
        .or_else(|| {
            crate::named_issue::linear(&st.request)
                .map(|issue| plain_line(&issue.reference))
                .or_else(|| crate::named_issue::github_number(&st.request).map(|n| format!("#{n}")))
        });
    let title = crate::planning::plan_title(&repo.top, &st.run)
        .and_then(|t| {
            let p = plain_title(&t, MAX_TITLE_CHARS);
            (!p.is_empty()).then_some(p)
        })
        .or_else(|| {
            let issue_md = state::run_dir(&repo.common_dir, &st.run).join("issue.md");
            std::fs::read_to_string(issue_md)
                .ok()
                .and_then(|md| crate::named_issue::title(&md))
                .and_then(|t| {
                    let p = plain_title(&t, MAX_TITLE_CHARS);
                    (!p.is_empty()).then_some(p)
                })
        })
        .or_else(|| {
            let p = plain_title(&st.request, MAX_TITLE_CHARS);
            (!p.is_empty()).then_some(p)
        });
    let title = title.filter(|t| issue.as_deref() != Some(t.as_str()));
    match (issue, title) {
        (Some(issue), Some(title)) => format!("run {issue} \"{title}\""),
        (Some(issue), None) => format!("run {issue}"),
        (None, Some(title)) => format!("run \"{title}\""),
        (None, None) => match st
            .branch
            .as_deref()
            .map(plain_line)
            .filter(|b| !b.is_empty())
        {
            Some(branch) => format!("run on {branch}"),
            None => "this run".to_string(),
        },
    }
}

/// Refusal for a stale stop confirmation, naming the cause and the route for this chat.
pub(crate) fn stale_stop_refusal(pending: &Value) -> Refusal {
    if pending["remote"] == true {
        refused(
            "confirmation-stale",
            "The run or session changed after the stop confirmation was shown, so the owner's click did not act.",
            "From this chat, request a new confirmation with `confirm` kind remote-run, the same params, and show its page to the owner. Do not call `next` for this: it moves the run.",
        )
        .explained_in_chat()
    } else {
        refused(
            "confirmation-stale",
            "The run or session changed after the confirmation was shown.",
            "Call confirm again with kind stop.",
        )
    }
}
const STOP: &str = "Yes, stop this run";
const KEEP: &str = "Keep the run going";
const CHANGE: &str = "Yes, change this setting";
const KEEP_SETTING: &str = "Keep the current setting";
const ARCHIVE: &str = "Yes, archive this run";
const KEEP_ARCHIVE: &str = "Keep the run folder";
const SKIP_TEAM: &str = "Yes, skip this team review";
const KEEP_TEAM: &str = "Wait for the team review";
const ACCEPT_REVIEW: &str = "Yes, accept this outcome";
const RESTART_REVIEW: &str = "Yes, restart at round 1";
const KEEP_WAITING: &str = "Keep waiting";

fn refused(code: &'static str, message: impl Into<String>, next: impl Into<String>) -> Refusal {
    Refusal::new(code, message, next)
}

fn io_error(error: impl std::fmt::Display) -> Refusal {
    refused(
        "confirmation-io",
        format!("Cannot read or save the confirmation: {error}."),
        "Check the common Git directory, then call confirm with the appropriate kind: stop, archive, skip-team-review, setting or resume-run.",
    )
}

fn folder(repo: &Repo) -> Result<PathBuf, Refusal> {
    let base = repo.common_dir.join("adlc-next");
    for dir in [&base, &base.join("confirmations")] {
        match std::fs::create_dir(dir) {
            Ok(()) => {}
            Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => {}
            Err(error) => return Err(io_error(error)),
        }
        archive_directory(dir)?;
    }
    Ok(base.join("confirmations"))
}

#[derive(PartialEq, Eq)]
struct ConfirmationPaths {
    base: DirectoryIdentity,
    folder: DirectoryIdentity,
}

fn confirmation_paths(dir: &Path) -> Result<ConfirmationPaths, Refusal> {
    let base = dir
        .parent()
        .ok_or_else(|| io_error("missing confirmation parent"))?;
    Ok(ConfirmationPaths {
        base: archive_directory(base)?,
        folder: archive_directory(dir)?,
    })
}

fn recheck_confirmation_paths(dir: &Path, before: &ConfirmationPaths) -> Result<(), Refusal> {
    if confirmation_paths(dir)? != *before {
        return Err(io_error("confirmation folders changed during the scan"));
    }
    Ok(())
}

fn remove_confirmation(
    dir: &Path,
    path: &Path,
    identity: DirectoryIdentity,
    paths: &ConfirmationPaths,
) -> Result<(), Refusal> {
    recheck_confirmation_paths(dir, paths)?;
    let current = regular_file(path)?.ok_or_else(|| io_error("confirmation file disappeared"))?;
    if directory_identity(&current) != identity {
        return Err(io_error("confirmation file changed before removal"));
    }
    // A process ignoring the lock can still race this check; it needs write access inside .git.
    std::fs::remove_file(path).map_err(io_error)
}

fn name(session: &str) -> String {
    format!(
        "{}.json",
        session
            .bytes()
            .map(|b| format!("{b:02x}"))
            .collect::<String>()
    )
}

fn generation_name(session: &str) -> String {
    format!("{}.generation", name(session))
}

/// The file that keeps the digest of a run's leader-answers opt-in, as the owner's click
/// wrote it (contract §12, "Leader answers").
fn leader_answers_mark_name(run: &str) -> String {
    format!("leader-answers-{run}.mark")
}

/// Keeps the digest of the opt-in record that a consumed `leader-answers` page wrote.
pub(crate) fn save_leader_answers_mark(
    repo: &Repo,
    run: &str,
    digest: &str,
) -> Result<(), Refusal> {
    let dir = folder(repo)?;
    save_confirmation(&dir, &leader_answers_mark_name(run), &digest)
}

/// The digest that the owner's click kept for the opt-in of `run`, or `None`.
pub(crate) fn leader_answers_mark(repo: &Repo, run: &str) -> Option<String> {
    let dir = repo.common_dir.join("adlc-next/confirmations");
    let bytes = read_regular(&dir.join(leader_answers_mark_name(run))).ok()??;
    serde_json::from_slice(&bytes).ok()
}

/// Removes the kept digest of the opt-in of `run`. A missing mark is no error.
pub(crate) fn remove_leader_answers_mark(repo: &Repo, run: &str) {
    let dir = repo.common_dir.join("adlc-next/confirmations");
    let _ = std::fs::remove_file(dir.join(leader_answers_mark_name(run)));
}

/// The confirmation generation that `session` last requested, or `None`.
pub(crate) fn session_generation(repo: &Repo, session: &str) -> Option<u64> {
    read_generation(&repo.common_dir.join("adlc-next/confirmations"), session)
        .ok()
        .flatten()
}

fn regular_file(path: &Path) -> Result<Option<std::fs::Metadata>, Refusal> {
    match std::fs::symlink_metadata(path) {
        Ok(meta) if meta.file_type().is_file() => Ok(Some(meta)),
        Ok(_) => Err(link_error(path, "regular file")),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(io_error(error)),
    }
}

pub(crate) fn pending(repo: &Repo, session: &str) -> bool {
    // As in #570, this reads without the confirmations lock. A newer request can
    // race the handover check; expiry does not change that window.
    let Ok(dir) = folder(repo) else {
        return true;
    };
    match read_regular(&dir.join(name(session))) {
        Ok(None) => false,
        Ok(Some(bytes)) => {
            let Ok(record) = serde_json::from_slice::<Value>(&bytes) else {
                return true;
            };
            let Some((_, generation, time)) = pending_fields(&record) else {
                return true;
            };
            if expired(time, crate::engine::now_millis()) {
                return false;
            }
            // A newer request advanced the counter but failed to save its record. The
            // record left behind is superseded and can never act. A missing or unreadable
            // counter keeps the record pending.
            let superseded = |dir: &Path| matches!(read_generation(dir, session), Ok(Some(current)) if current > generation);
            if !superseded(&dir) {
                return true;
            }
            // A request saves its counter before its record, under the lock. Confirm under
            // the lock without waiting for it: a busy lock may be that request, so the
            // record stays pending.
            let Ok(_lock) = state::try_lock(&dir) else {
                return true;
            };
            !(read_regular(&dir.join(name(session))).is_ok_and(|now| now.as_ref() == Some(&bytes))
                && superseded(&dir))
        }
        Err(_) => true,
    }
}

/// The request time of a readable confirmation of `session` or one of its recorded parents
/// that has not expired and that no newer request replaced. The owner then has a decision open, so a turn
/// end of the agent gets no reminder (contract §8, "Turn ended and nudges"). A damaged record
/// does not count: it can never be confirmed.
pub(crate) fn open_in_tree(repo: &Repo, session: &str) -> Option<u64> {
    let dir = folder(repo).ok()?;
    let now = crate::engine::now_millis();
    let open = |session: &str| {
        let Ok(Some(bytes)) = read_regular(&dir.join(name(session))) else {
            return None;
        };
        let record = serde_json::from_slice::<Value>(&bytes).ok()?;
        let (_, generation, time) = pending_fields(&record)?;
        (!expired(time, now)
            && !matches!(read_generation(&dir, session), Ok(Some(current)) if current > generation))
        .then_some(time)
    };
    let ancestors = state::checked_ancestors(session, &mut |id| {
        state::ancestor_links(&repo.common_dir, id)
    })
    .ok()?;
    ancestors.iter().find_map(|session| open(session))
}

fn read_regular(path: &Path) -> Result<Option<Vec<u8>>, Refusal> {
    let Some(before) = regular_file(path)? else {
        return Ok(None);
    };
    let mut options = std::fs::OpenOptions::new();
    options.read(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK);
    }
    let mut file = options.open(path).map_err(io_error)?;
    let opened = file.metadata().map_err(io_error)?;
    if !opened.is_file() || directory_identity(&before) != directory_identity(&opened) {
        return Err(io_error("confirmation file changed while opening"));
    }
    let mut bytes = Vec::new();
    file.read_to_end(&mut bytes).map_err(io_error)?;
    let after = regular_file(path)?.ok_or_else(|| io_error("confirmation file disappeared"))?;
    if directory_identity(&opened) != directory_identity(&after) {
        return Err(io_error("confirmation file changed while reading"));
    }
    Ok(Some(bytes))
}

fn save_confirmation(
    dir: &Path,
    filename: &str,
    value: &impl serde::Serialize,
) -> Result<(), Refusal> {
    let paths = confirmation_paths(dir)?;
    save_confirmation_with_paths(dir, filename, value, &paths)
}

fn save_confirmation_with_paths(
    dir: &Path,
    filename: &str,
    value: &impl serde::Serialize,
    paths: &ConfirmationPaths,
) -> Result<(), Refusal> {
    recheck_confirmation_paths(dir, paths)?;
    let target = dir.join(filename);
    regular_file(&target)?;
    let temporary = dir.join(format!("{filename}.tmp"));
    let mut options = std::fs::OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.custom_flags(libc::O_NOFOLLOW);
    }
    let mut file = options.open(&temporary).map_err(io_error)?;
    let written = (|| -> Result<(), Refusal> {
        #[cfg(test)]
        run_after_temp_create_hook(&temporary).map_err(io_error)?;
        let text = serde_json::to_string_pretty(value).map_err(io_error)? + "\n";
        file.write_all(text.as_bytes()).map_err(io_error)?;
        file.sync_all().map_err(io_error)
    })();
    let identity = file.metadata().ok().map(|meta| directory_identity(&meta));
    drop(file);
    let result = written.and_then(|()| {
        regular_file(&target)?;
        std::fs::rename(&temporary, &target).map_err(io_error)
    });
    if result.is_err()
        && let Ok(meta) = std::fs::symlink_metadata(&temporary)
        && meta.file_type().is_file()
        && identity.is_some_and(|identity| directory_identity(&meta) == identity)
    {
        // Never remove a pre-existing temp; on Unix also refuse a replacement file.
        let _ = remove_confirmation(dir, &temporary, directory_identity(&meta), paths);
    }
    result?;
    // Directory sync is best effort: monotonicity across power loss is not guaranteed.
    if let Ok(directory) = std::fs::File::open(dir) {
        let _ = directory.sync_all();
    }
    Ok(())
}

fn read_generation(dir: &Path, session: &str) -> Result<Option<u64>, Refusal> {
    let Some(bytes) = read_regular(&dir.join(generation_name(session)))? else {
        return Ok(None);
    };
    let generation: u64 = serde_json::from_slice(&bytes).map_err(io_error)?;
    if generation == 0 {
        return Err(io_error("invalid confirmation generation"));
    }
    Ok(Some(generation))
}

fn read_pending(path: &Path) -> Result<(Value, DirectoryIdentity), Refusal> {
    let before = regular_file(path)?.ok_or_else(|| io_error("pending confirmation disappeared"))?;
    let bytes = read_regular(path)?.ok_or_else(|| io_error("pending confirmation disappeared"))?;
    let after = regular_file(path)?.ok_or_else(|| io_error("pending confirmation disappeared"))?;
    if directory_identity(&before) != directory_identity(&after) {
        return Err(io_error("confirmation file changed while reading"));
    }
    Ok((
        serde_json::from_slice(&bytes).map_err(io_error)?,
        directory_identity(&after),
    ))
}

fn expired(time: u64, now: u64) -> bool {
    now.saturating_sub(time) > CONFIRMATION_TTL_MS
        || time.saturating_sub(now) > CONFIRMATION_CLOCK_SKEW_MS
}

fn expired_refusal() -> Refusal {
    refused(
        "confirmation-expired",
        "This confirmation expired before it was answered.",
        RETRY,
    )
}

fn damaged_refusal() -> Refusal {
    refused(
        "confirmation-invalid",
        "This confirmation record is damaged.",
        RETRY,
    )
}

fn pending_fields(pending: &Value) -> Option<(&str, u64, u64)> {
    let session = pending.get("session")?.as_str()?;
    let generation = pending
        .get("generation")?
        .as_u64()
        .filter(|value| *value > 0)?;
    pending.get("kind")?.as_str()?;
    if let Some(remote) = pending.get("remote") {
        let remote = remote.as_bool()?;
        if remote {
            pending
                .get("remoteRun")?
                .as_str()
                .filter(|run| crate::ids::is_ticket_id(run))?;
            pending
                .get("remoteHolder")?
                .as_str()
                .filter(|id| state::valid_session_id(id))?;
            pending
                .get("remoteSubject")?
                .as_str()
                .filter(|id| state::valid_session_id(id))?;
        }
    }
    if pending
        .get("targetWorktree")
        .is_some_and(|value| !value.is_null() && !value.is_string())
    {
        return None;
    }
    let params = pending.get("params")?;
    if !params.is_object() && !params.is_null() {
        return None;
    }
    for field in ["run", "snapshot", "planDigest", "reviewDigest"] {
        let value = pending.get(field)?;
        if !value.is_string() && !value.is_null() {
            return None;
        }
    }
    let question = pending.get("question")?.get("questions")?.as_array()?;
    let [question] = question.as_slice() else {
        return None;
    };
    question.get("header")?.as_str()?;
    question.get("question")?.as_str()?;
    question.get("multiple")?.as_bool()?;
    let options = question.get("options")?.as_array()?;
    // A yes or no confirmation has two options. The form of a question that the agent asked
    // lists the question's options and then the option that keeps waiting.
    let agent = pending["kind"] == crate::agent_question::KIND;
    if (!agent && options.len() != 2) || options.is_empty() {
        return None;
    }
    for option in options {
        option.get("label")?.as_str()?;
        option.get("description")?.as_str()?;
    }
    let page = pending.get("page")?;
    page.get("action")?.as_str()?;
    let parameters = page.get("parameters")?;
    // The page of a question that the agent asked is built from the chat's controls.
    if agent {
        parameters
            .get("ui")
            .or_else(|| parameters.get("html"))?
            .as_str()?;
    } else {
        parameters.get("html")?.as_str()?;
    }
    parameters.get("title")?.as_str()?;
    parameters.get("awaitAnswer")?.as_bool()?;
    pending.get("yes")?.as_str()?;
    pending.get("no")?.as_str()?;
    Some((session, generation, pending.get("time")?.as_u64()?))
}

fn expire_pending(
    dir: &Path,
    path: &Path,
    pending: &Value,
    identity: DirectoryIdentity,
    paths: &ConfirmationPaths,
    now: u64,
) -> Result<bool, Refusal> {
    let Some((session, generation, time)) = pending_fields(pending) else {
        return Ok(false);
    };
    if !expired(time, now) {
        return Ok(false);
    }
    recheck_confirmation_paths(dir, paths)?;
    // Save the generation before removal, even when another session triggers cleanup.
    // Otherwise a missing or older counter could let a later request reuse it.
    if generation > read_generation(dir, session)?.unwrap_or(0) {
        save_confirmation_with_paths(dir, &generation_name(session), &generation, paths)?;
    }
    remove_confirmation(dir, path, identity, paths)?;
    Ok(true)
}

fn highest_pending_generation(dir: &Path, session: &str) -> Result<u64, Refusal> {
    let mut highest = 0;
    let mut count = 0;
    let now = crate::engine::now_millis();
    let paths = confirmation_paths(dir)?;
    for entry in std::fs::read_dir(dir).map_err(io_error)? {
        let path = entry.map_err(io_error)?.path();
        if path.extension().and_then(|part| part.to_str()) != Some("json") {
            continue;
        }
        let (pending, identity) = read_pending(&path)?;
        if pending["session"].as_str() == Some(session)
            && let Some(value) = pending.get("generation")
        {
            let generation = value
                .as_u64()
                .filter(|value| *value > 0)
                .ok_or_else(|| io_error("invalid confirmation generation"))?;
            highest = highest.max(generation);
        }
        if expire_pending(dir, &path, &pending, identity, &paths, now)? {
            continue;
        }
        count += 1;
        if count > 1024 {
            return Err(io_error("too many pending confirmations"));
        }
    }
    Ok(highest)
}

/// Resolve the child worktree again before acting on a leader's page.
fn bound_repo(repo: &Repo, pending: &Value) -> Result<Option<Repo>, Refusal> {
    let remote = match pending.get("remote") {
        None | Some(Value::Bool(false)) => false,
        Some(Value::Bool(true)) => true,
        Some(_) => return Err(damaged_refusal()),
    };
    let path = match pending.get("targetWorktree") {
        None | Some(Value::Null) => None,
        Some(Value::String(path)) => Some(path.as_str()),
        Some(_) => return Err(damaged_refusal()),
    };
    if !remote && path.is_none() {
        return Ok(None);
    }
    let stale = || {
        refused(
            "confirmation-stale",
            "The run, its session or its worktree changed after the confirmation was shown, so the owner's click did not act.",
            "From this chat, request a new confirmation with `confirm` kind remote-run, the same params, and show its page to the owner. Do not call `next` for this: it moves the run.",
        )
        .explained_in_chat()
    };
    let run = if remote {
        pending["remoteRun"]
            .as_str()
            .filter(|run| crate::ids::is_ticket_id(run))
            .ok_or_else(stale)?
    } else {
        pending_run(pending)
            .map_err(|_| stale())?
            .ok_or_else(stale)?
    };
    // Archive has stricter path checks than the general state reader.
    let st = if pending["kind"] == "archive" {
        archive_paths(repo, run).map_err(|_| stale())?;
        archive_state(repo, run).map_err(|_| stale())?
    } else {
        state::load(&repo.common_dir, run).map_err(|_| stale())?
    };
    let requester = pending["session"].as_str().ok_or_else(stale)?;
    if remote {
        let holder = pending["remoteHolder"].as_str().ok_or_else(stale)?;
        let subject = pending["remoteSubject"].as_str().ok_or_else(stale)?;
        if st.session != holder
            || !crate::remote_run::top_level(repo, requester)
            || !ancestor(repo, subject, requester)
        {
            return Err(stale());
        }
    } else if !ancestor(repo, &st.session, requester) {
        return Err(stale());
    }
    let target = crate::remote_run::worktree(repo, &st).map_err(|_| stale())?;
    if target.as_ref().map(|target| target.top.as_path()) != path.map(Path::new) {
        return Err(stale());
    }
    Ok(target)
}

pub(crate) fn check_generation(repo: &Repo, pending: &Value) -> Result<(), Refusal> {
    bound_repo(repo, pending)?;
    let session = pending["session"]
        .as_str()
        .ok_or_else(|| io_error("missing session"))?;
    let expected = pending["generation"]
        .as_u64()
        .filter(|value| *value > 0)
        .ok_or_else(|| io_error("missing confirmation generation"))?;
    let dir = folder(repo)?;
    let superseded = || {
        refused(
            "confirmation-superseded",
            "A newer confirmation request replaced this one before it ran.",
            "Answer the newest confirmation page.",
        )
    };
    if regular_file(&dir.join(name(session)))?.is_some() {
        return Err(superseded());
    }
    let current =
        read_generation(&dir, session)?.ok_or_else(|| io_error("missing confirmation counter"))?;
    if current > expected {
        return Err(superseded());
    }
    if current != expected {
        return Err(io_error("confirmation counter moved backwards"));
    }
    let time = pending["time"].as_u64().ok_or_else(damaged_refusal)?;
    if expired(time, crate::engine::now_millis()) {
        return Err(expired_refusal());
    }
    // A request can still save after this check and before the action's write.
    Ok(())
}

pub(crate) fn state_digest(state: &RunState) -> String {
    adlc_evidence::sha256(&serde_json::to_vec(state).expect("run state serializes"))
}

pub(crate) fn away_off() -> Result<(), Refusal> {
    let settings = Settings::load()?;
    if settings.owner_away != "off" {
        return Err(refused(
            "confirmation-away",
            "Away answers are on, so this action cannot be confirmed.",
            "Turn away answers off, then call confirm with the appropriate kind: stop, archive, skip-team-review, setting or resume-run.",
        ));
    }
    Ok(())
}

fn refuse_eval_marker(dir: &std::path::Path) -> Result<(), Refusal> {
    match std::fs::symlink_metadata(dir.join("eval.json")) {
        Ok(_) => Err(crate::approve::eval_refusal()),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(error) => Err(io_error(error)),
    }
}

pub(crate) fn html_escape(text: &str) -> String {
    text.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
        .replace('\'', "&#39;")
}

/// The style of the confirmation page: readable text, a clear choice group, a destructive
/// button that looks different, a visible focus ring, and dark mode.
const PAGE_STYLE: &str = "body{font:1rem/1.5 system-ui,sans-serif;margin:0;color:#1b1b1b;background:#fff}main{max-width:42rem;margin:1.5rem auto;padding:0 1rem}h1{font-size:1.25rem;margin:0 0 1rem}p{margin:.5rem 0}p{overflow-wrap:anywhere}p.field{margin:.2rem 0;padding-left:.75rem;border-left:3px solid #c9c9c9}p.text{margin:.75rem 0}.choices{display:flex;flex-wrap:wrap;gap:.75rem;margin-top:1.5rem}button{font:inherit;padding:.55rem 1.1rem;border-radius:.4rem;border:1px solid #6b6b6b;background:#fff;color:#1b1b1b;cursor:pointer}button.danger{background:#b42318;border-color:#b42318;color:#fff}button:focus-visible{outline:3px solid #2563eb;outline-offset:2px}button:disabled{opacity:.6;cursor:default}.ref{margin-top:1.5rem;font-size:.8rem;color:#5c5c5c;white-space:pre-line}@media (prefers-color-scheme:dark){body{background:#1b1b1b;color:#eee}button{background:#2a2a2a;color:#eee;border-color:#8a8a8a}.ref{color:#aaa}}";

/// The label of a `Key: value` line of a confirmation's text, when the line has one.
fn field_label(line: &str) -> Option<(&str, &str)> {
    let (key, value) = line.split_once(": ")?;
    (!key.is_empty()
        && key.chars().count() <= 40
        && !key.contains(['.', ':', '`'])
        && key.chars().next().is_some_and(char::is_uppercase))
    .then_some((key, value))
}

/// The page body of a confirmation's text, and its reference lines. Each line keeps its words
/// whole and starts its own source line, so the raw page reads as the text does. A `Key: value`
/// line is a field; other lines are sentences. The confirmation id and the run id go to the
/// reference lines.
fn page_parts(question: &str) -> (String, Vec<String>) {
    let mut body = String::new();
    let mut reference = Vec::new();
    for line in question.lines() {
        let line = line.trim_end();
        if line.is_empty() {
            continue;
        }
        if line.starts_with("Confirmation C-")
            || field_label(line).is_some_and(|(key, _)| key == "Run")
        {
            reference.push(html_escape(line));
            continue;
        }
        let class = if field_label(line).is_some() {
            "field"
        } else {
            "text"
        };
        body.push_str(&format!(
            "<p class=\"{class}\">\n{}\n</p>",
            html_escape(line)
        ));
    }
    (body, reference)
}

/// How the page shows `detail`, the text after the confirmation id. A check that the page
/// shows exactly some text looks for this.
pub(crate) fn shown_on_page(detail: &str) -> String {
    page_parts(detail).0
}

/// The confirmation page: the owner's fallback when no question tool is available. The text
/// shows as fields and sentences. The confirmation id and the run id are correlation data, so
/// they show only in a small reference line at the end. The choice that changes something
/// irreversibly, such as a stop, looks different and comes second.
fn page(ask: &Value, destructive: bool) -> Value {
    let question = ask["text"].as_str().expect("confirmation text");
    let yes = ask["options"][0]["label"].as_str().expect("confirm label");
    let no = ask["options"][1]["label"].as_str().expect("wait label");
    let (body, reference) = page_parts(question);
    let button = |choice: &str, class: &str| {
        format!(
            r#"<button type="button"{class} data-choice="{0}">{0}</button>"#,
            html_escape(choice)
        )
    };
    let (first, second) = if destructive {
        (button(no, ""), button(yes, r#" class="danger""#))
    } else {
        (button(yes, ""), button(no, ""))
    };
    let html = format!(
        r#"<!doctype html><html lang="en"><head><meta charset="utf-8"><title>Owner confirmation</title><style>{PAGE_STYLE}</style></head><body><main><h1>Owner confirmation</h1>{body}<div class="choices" role="group" aria-label="Your choice">{first}{second}</div><p class="status" role="status" aria-live="polite"></p><p class="ref">Reference
{}
</p></main><script>for(const button of document.querySelectorAll('button'))button.addEventListener('click',async()=>{{for(const b of document.querySelectorAll('button'))b.disabled=true;await openchamber.submit({{button:button.dataset.choice}},button.dataset.choice);document.querySelector('.status').textContent='Sent: '+button.dataset.choice}})</script></body></html>"#,
        reference.join("\n")
    );
    json!({"action":"render.page","parameters":{"html":html,"title":"Owner confirmation","awaitAnswer":true}})
}

/// Render the native confirmation form from the same decision as the page.
fn form(ask: &Value) -> Value {
    let options: Vec<_> = ask["options"]
        .as_array()
        .expect("confirmation options")
        .iter()
        .map(|option| json!({"label":option["label"], "description":option["effect"]}))
        .collect();
    let text = form_text(ask["text"].as_str().unwrap_or_default());
    json!({"questions":[{"header":HEADER,"question":text,"multiple":ask["multiple"],"options":options}]})
}

/// The line before the covered plan in an approval confirmation. Each covered line after it
/// starts with `| `.
const COVERED_LEAD: &str = "Each covered line starts with |.";

/// The confirmation text as the question tool shows it. The tool renders Markdown, so each
/// line is its own paragraph. The covered plan shows in a fence that is longer than any
/// backtick run in the plan, so plan text cannot close it or draw a field.
fn form_text(text: &str) -> String {
    if !text.split('\n').any(|line| line == COVERED_LEAD) {
        return text.to_owned();
    }
    let mut parts: Vec<String> = Vec::new();
    let mut lines = text.split('\n').peekable();
    while let Some(line) = lines.next() {
        if line != COVERED_LEAD {
            if !line.trim().is_empty() {
                parts.push(line.to_owned());
            }
            continue;
        }
        let mut covered = Vec::new();
        while let Some(plan) = lines.next_if(|next| next.starts_with('|')) {
            covered.push(plan.strip_prefix("| ").unwrap_or(&plan[1..]));
        }
        let body = covered.join("\n");
        let longest = body
            .split(|c| c != '`')
            .map(str::len)
            .max()
            .unwrap_or_default();
        let fence = "`".repeat(longest.max(2) + 1);
        parts.push(format!("{fence}text\n{body}\n{fence}"));
    }
    parts.join("\n\n")
}

fn ancestor(repo: &Repo, holder: &str, session: &str) -> bool {
    state::checked_ancestors(holder, &mut |id| {
        state::ancestor_links(&repo.common_dir, id)
    })
    .is_ok_and(|ancestors| ancestors.iter().any(|ancestor| ancestor == session))
}

fn is_related(repo: &Repo, st: &RunState, requester: &str) -> bool {
    ancestor(repo, &st.session, requester) || ancestor(repo, requester, &st.session)
}

fn archive_state(repo: &Repo, run: &str) -> Result<RunState, Refusal> {
    state::load_archive(&state::run_dir(&repo.common_dir, run), run).map_err(|error| {
        if error.code == "unknown-run" {
            refused(
                "state-unreadable",
                format!("Cannot read the state of run {run}."),
                "Do not edit the file by hand. Ask the owner to move the run folder outside the runs folder, then call start <request> again.",
            )
        } else {
            error
        }
    })
}

fn run_id<'a>(obj: &'a serde_json::Map<String, Value>, params: &'a Value) -> Option<&'a str> {
    params
        .get("run")
        .or_else(|| obj.get("run"))
        .and_then(Value::as_str)
}

fn get_run(repo: &Repo, id: Option<&str>) -> Result<RunState, Refusal> {
    match id {
        Some(id) if crate::ids::is_ticket_id(id) => state::load(&repo.common_dir, id),
        Some(_) => Err(refused(
            "bad-request",
            "The run id is not a ticket id.",
            "Use a run id returned by start.",
        )),
        None => repo
            .branch
            .as_deref()
            .and_then(|branch| state::find_run(&repo.common_dir, branch))
            .ok_or_else(|| refused("no-run", "No run on this branch.", "Provide the run id.")),
    }
}

fn checked_run_id<'a>(
    obj: &'a serde_json::Map<String, Value>,
    params: &'a Value,
) -> Result<Option<&'a str>, Refusal> {
    let top_run = obj.get("run");
    let params_run = params.get("run");
    for value in [top_run, params_run].into_iter().flatten() {
        if value
            .as_str()
            .is_none_or(|id| !crate::ids::is_ticket_id(id))
        {
            return Err(refused(
                "bad-request",
                "The confirmation run id is invalid.",
                "Pass a valid run id.",
            ));
        }
    }
    if top_run.is_some() && params_run.is_some() && top_run != params_run {
        return Err(refused(
            "bad-request",
            "The confirmation run ids do not match.",
            "Pass the same run id in run and params.run, or use only one.",
        ));
    }
    Ok(run_id(obj, params))
}

/// The line of a stop confirmation that names a running `done` check that the stop ends.
fn running_check_line(dir: &Path) -> Option<String> {
    if !crate::done_running::lock_busy(dir) || !crate::done_running::has_active_marker(dir) {
        return None;
    }
    let marker = crate::done_running::marker(dir)?;
    let _step = marker["step"].as_str().filter(|step| !step.is_empty())?;
    let minutes = marker["startedAt"].as_u64().map_or(0, |since| {
        crate::engine::now_millis().saturating_sub(since) / 60_000
    });
    Some(format!(
        "This ends the running check (running for {minutes} min)."
    ))
}

struct RemoteTarget {
    run: String,
    holder: String,
    subject: String,
    worktree: Option<Repo>,
}

/// Build the nested kind's own page, but bind it to the leader and child run.
fn remote_confirmation(
    repo: &Repo,
    obj: &serde_json::Map<String, Value>,
    session: &str,
) -> Result<Value, Refusal> {
    let bad = || {
        refused(
            "bad-request",
            "A remote confirmation needs a run, a confirmation kind and its params.",
            "Pass params.run, params.action as confirm, params.kind and params.params.",
        )
    };
    let outer = obj
        .get("params")
        .and_then(Value::as_object)
        .ok_or_else(bad)?;
    checked_run_id(obj, obj.get("params").unwrap_or(&Value::Null))?;
    if outer
        .keys()
        .any(|key| !["run", "action", "kind", "params", "commonDir"].contains(&key.as_str()))
    {
        return Err(bad());
    }
    let run = outer
        .get("run")
        .and_then(Value::as_str)
        .filter(|id| crate::ids::is_ticket_id(id))
        .ok_or_else(bad)?;
    let kind = outer
        .get("kind")
        .and_then(Value::as_str)
        .filter(|kind| !kind.is_empty() && *kind != crate::remote_run::KIND)
        .ok_or_else(bad)?;
    // The leader's own opt-in page has its own route, never a nested one.
    if kind == crate::leader_answer::KIND {
        return Err(refused(
            "confirmation-kind",
            "Kind leader-answers is not a remote run confirmation.",
            "Call confirm with kind leader-answers and params {run, value: all} in the leader chat.",
        ));
    }
    let mut params = outer.get("params").cloned().unwrap_or_else(|| json!({}));
    let fields = params.as_object_mut().ok_or_else(bad)?;
    if fields.get("run").is_some_and(|other| other != run) {
        return Err(bad());
    }
    if let Some(common) = outer.get("commonDir") {
        let same = common
            .as_str()
            .and_then(|path| Path::new(path).canonicalize().ok())
            .zip(repo.common_dir.canonicalize().ok())
            .is_some_and(|(a, b)| a == b);
        if !same {
            return Err(refused(
                "remote-repository",
                "The run belongs to another repository.",
                "Request the confirmation in a chat of the run's repository.",
            ));
        }
    }
    // Archive must not open its state through the general reader before checking paths.
    let st = if kind == "archive" {
        let paths = archive_paths(repo, run)?;
        let dir = state::run_dir(&repo.common_dir, run);
        let lock = state::archive_lock(&dir)?;
        recheck_archive_paths(repo, run, &paths)?;
        lock.verify_archive(&dir)?;
        archive_state(repo, run)?
    } else {
        state::load(&repo.common_dir, run)?
    };
    if st.eval {
        return Err(crate::approve::eval_refusal());
    }
    let subject = if kind == "resume-run" {
        let policy = crate::adoption::Policy::load(&state::run_dir(&repo.common_dir, run))?;
        if fields
            .get("session")
            .is_some_and(|value| value.as_str().is_none_or(|id| !state::valid_session_id(id)))
        {
            return Err(bad());
        }
        let selected = fields
            .get("session")
            .and_then(Value::as_str)
            .map(str::to_owned)
            .or_else(|| {
                let candidates: Vec<_> = policy
                    .blocked
                    .keys()
                    .filter(|blocked| ancestor(repo, blocked, session))
                    .cloned()
                    .collect();
                match candidates.as_slice() {
                    [blocked] => Some(blocked.clone()),
                    _ => None,
                }
            })
            .ok_or_else(bad)?;
        if !policy.blocked.contains_key(&selected) {
            return Err(bad());
        }
        fields.insert("session".into(), json!(selected));
        selected
    } else {
        st.session.clone()
    };
    if !crate::remote_run::top_level(repo, session) || !ancestor(repo, &subject, session) {
        return Err(refused(
            "confirmation-session",
            "Only an eligible top-level ancestor can request this confirmation.",
            "Request the confirmation in the leader chat.",
        ));
    }
    if matches!(
        kind,
        "stop"
            | "archive"
            | "skip-team-review"
            | "resume-run"
            | "review-handover"
            | "agent-question"
            | "reopen"
            | "move"
            | "resume"
            | "remove-stopped-run"
            | "repin"
            | "remote-decision"
    ) {
        fields.insert("run".into(), json!(run));
    }
    let worktree = crate::remote_run::worktree(repo, &st)?;
    let target = RemoteTarget {
        run: run.to_owned(),
        holder: st.session,
        subject,
        worktree,
    };
    let mut inner = serde_json::Map::new();
    inner.insert("kind".into(), json!(kind));
    inner.insert("params".into(), params);
    if let Some(reason) = obj.get("reason") {
        inner.insert("reason".into(), reason.clone());
    }
    request_inner(repo, &inner, session, Some(&target))
}

pub(crate) fn request(
    repo: &Repo,
    obj: &serde_json::Map<String, Value>,
    session: &str,
) -> Result<Value, Refusal> {
    if obj.get("kind").and_then(Value::as_str) == Some(crate::remote_run::KIND)
        && obj
            .get("params")
            .and_then(|params| params.get("action"))
            .and_then(Value::as_str)
            == Some("confirm")
    {
        return remote_confirmation(repo, obj, session);
    }
    // Turning leader answers off only takes a right away, so it needs no click.
    if obj.get("kind").and_then(Value::as_str) == Some(crate::leader_answer::KIND)
        && obj.get("params").is_some_and(crate::leader_answer::is_off)
    {
        return crate::leader_answer::turn_off(
            repo,
            obj.get("params").unwrap_or(&Value::Null),
            session,
        );
    }
    request_inner(repo, obj, session, None)
}

fn request_inner(
    repo: &Repo,
    obj: &serde_json::Map<String, Value>,
    session: &str,
    remote: Option<&RemoteTarget>,
) -> Result<Value, Refusal> {
    let params = obj.get("params").unwrap_or(&Value::Null);
    checked_run_id(obj, params)?;
    // The eval scan must not open the archive candidate through the general reader.
    let archive_run = if obj.get("kind").and_then(Value::as_str) == Some("archive") {
        let params = obj.get("params").unwrap_or(&Value::Null);
        run_id(obj, params).filter(|id| crate::ids::is_ticket_id(id))
    } else {
        None
    };
    if let Some(id) = archive_run {
        archive_paths(repo, id)?;
    }
    if state::find_open_runs_of_except(&repo.common_dir, session, archive_run)
        .iter()
        .any(|run| run.eval)
    {
        return Err(if obj.get("kind").and_then(Value::as_str) == Some("stop") {
            crate::approve::eval_stop_refusal()
        } else {
            crate::approve::eval_refusal()
        });
    }
    if obj.get("kind").and_then(Value::as_str) != Some(crate::agent_question::KIND) {
        away_off()?;
    }
    let kind = obj.get("kind").and_then(Value::as_str).ok_or_else(|| {
        refused(
            "bad-request",
            "A confirmation needs a kind.",
            "Pass kind: stop, setting, archive, skip-team-review or resume-run.",
        )
    })?;
    let reason = obj
        .get("reason")
        .and_then(Value::as_str)
        .filter(|s| !s.trim().is_empty() && s.len() <= 2000)
        .ok_or_else(|| {
            refused(
                "bad-request",
                "A confirmation needs a reason.",
                "Pass a short reason.",
            )
        })?;
    let mut params = obj.get("params").cloned().unwrap_or_else(|| json!({}));
    let mut ask_params = params.clone();
    if !params.is_object() {
        return Err(refused(
            "bad-request",
            "Confirmation params must be an object.",
            "Pass an object as params.",
        ));
    }
    // These pages read or change files in the run's worktree. When the requester
    // is a different ancestor, use the holder's branch rather than the caller's.
    let target = if let Some(remote) = remote {
        remote.worktree.clone()
    } else if matches!(
        kind,
        "stop" | "skip-team-review" | "review-handover" | "agent-question"
    ) {
        match run_id(obj, &params) {
            Some(id) => {
                let st = get_run(repo, Some(id))?;
                if st.session != session && ancestor(repo, &st.session, session) {
                    let found = crate::remote_run::worktree(repo, &st)?;
                    if found.is_none() && kind != "stop" {
                        return Err(refused(
                            "remote-worktree-missing",
                            "No worktree has the run's branch checked out.",
                            "Check out the run's branch, then request the confirmation again.",
                        ));
                    }
                    found
                } else {
                    None
                }
            }
            None => None,
        }
    } else {
        None
    };
    if remote.is_some()
        && target.is_none()
        && matches!(
            kind,
            "skip-team-review"
                | "review-handover"
                | "agent-question"
                | "remove-stopped-run"
                | "move"
        )
    {
        return Err(refused(
            "remote-worktree-missing",
            "No worktree has the run's branch checked out.",
            "Check out the run's branch, then request the confirmation again.",
        ));
    }
    let repo = target.as_ref().unwrap_or(repo);
    let mut run = None;
    let snapshot;
    let mut plan_digest = None;
    let mut review_digest = None;
    let mut binding = None;
    let mut agent_question = None;
    let (detail, yes, no) = match kind {
        crate::agent_question::KIND => {
            let st = get_run(repo, run_id(obj, &params))?;
            if st.eval {
                return Err(crate::approve::eval_refusal());
            }
            if !is_related(repo, &st, session) {
                return Err(refused(
                    "confirmation-session",
                    "This session cannot request a confirmation for the run.",
                    "Ask in the session that holds the run.",
                ));
            }
            if crate::engine::no_approve_action(&st) {
                return Err(refused(
                    "confirmation-unavailable",
                    "This run has no trusted page-confirmation route.",
                    crate::agent_question::NATIVE_UNAVAILABLE,
                ));
            }
            let id = params["question"]
                .as_str()
                .filter(|id| !id.is_empty())
                .ok_or_else(|| {
                    refused(
                        "bad-request",
                        "A question confirmation needs params.question.",
                        "Pass the open question id in params.question.",
                    )
                })?;
            let (question, digest) = crate::agent_question::prepare(repo, &st, id)?;
            let mut lines = vec![
                crate::agent_question::HEADING.to_string(),
                plain_line(&question.text),
            ];
            if let Some(earlier) = question
                .earlier_answer
                .as_deref()
                .filter(|text| !text.trim().is_empty())
            {
                lines.push(format!(
                    "{}: {}",
                    crate::agent_question::REPORTED_EARLIER,
                    plain_line(earlier)
                ));
            } else if let Some(recommended) = question
                .recommended
                .as_deref()
                .filter(|text| !text.trim().is_empty())
            {
                let label = if question.scope_only {
                    "Smallest scope"
                } else {
                    "Recommended"
                };
                lines.push(format!("{label}: {}", plain_line(recommended)));
            }
            let detail = lines.join("\n");
            agent_question = Some(question);
            binding = Some(digest);
            run = Some(st.run.clone());
            snapshot = Some(state_digest(&st));
            (
                detail,
                crate::agent_question::YES,
                crate::agent_question::NO,
            )
        }
        "resume-run" => {
            let st = get_run(repo, run_id(obj, &params))?;
            if st.eval {
                return Err(crate::approve::eval_refusal());
            }
            let dir = state::run_dir(&repo.common_dir, &st.run);
            let _policy_lock = crate::adoption::lock(&dir)?;
            let policy = crate::adoption::Policy::load(&dir)?;
            let blocked = match params.get("session") {
                Some(Value::String(blocked)) if !blocked.is_empty() => blocked.clone(),
                Some(_) => {
                    return Err(refused(
                        "bad-request",
                        "The blocked session id is invalid.",
                        "Pass the blocked session id in params.session, or leave it out.",
                    ));
                }
                None if policy.blocked.contains_key(session) => session.to_owned(),
                None => {
                    let candidates: Vec<_> = policy
                        .blocked
                        .keys()
                        .filter(|blocked| ancestor(repo, blocked, session))
                        .cloned()
                        .collect();
                    match candidates.as_slice() {
                        [blocked] => blocked.clone(),
                        _ => {
                            return Err(refused(
                                "confirmation-session",
                                "This chat has no single blocked resume to confirm.",
                                "Pass the blocked session id in params.session.",
                            ));
                        }
                    }
                }
            };
            if st.status != RunStatus::Open
                || !policy.blocked.contains_key(&blocked)
                || !ancestor(repo, &blocked, session)
            {
                return Err(refused(
                    "confirmation-session",
                    "This session has no eligible blocked resume for the open run.",
                    "Request the confirmation in the blocked session or an ancestor.",
                ));
            }
            params["session"] = json!(blocked);
            ask_params["session"] = json!(blocked);
            let label = run_label(repo, &st);
            let action = format!("Resume {label} in this chat?");
            let detail = short_prompt(
                &[
                    &action,
                    "This chat will follow the existing run and its rules.",
                ],
                reason,
            );
            run = Some(st.run.clone());
            snapshot = Some(policy.snapshot(&repo.common_dir, &st, &blocked)?);
            (detail, "Yes, resume this run", "Do not resume")
        }
        crate::second_opinion_step::CONFIRM_KIND => {
            let st = get_run(repo, run_id(obj, &params))?;
            if st.eval {
                return Err(crate::approve::eval_refusal());
            }
            if st.status != RunStatus::Open || !is_related(repo, &st, session) {
                return Err(refused(
                    "confirmation-session",
                    "This session cannot request a review decision for the run.",
                    "Ask in the session that holds the open run.",
                ));
            }
            let decision = params["answer"]
                .as_str()
                .and_then(adlc_review::step::OwnerDecision::parse)
                .ok_or_else(|| {
                    refused(
                        "bad-request",
                        "A review decision needs params.answer `accept` or `restart`.",
                        "Pass params.answer as accept or restart.",
                    )
                })?;
            params["answer"] = json!(decision.as_str());
            let (step, waiting) = review_waiting(repo, &st)?;
            params["step"] = json!(step);
            let label = run_label(repo, &st);
            let (action, effect) = match decision {
                adlc_review::step::OwnerDecision::Accept => (
                    format!("Accept the review outcome for {label}?"),
                    "The review passes as needs-attention and the run continues.",
                ),
                adlc_review::step::OwnerDecision::Restart => (
                    format!("Restart review from round 1 for {label}?"),
                    "The review starts again at round 1 on the current tree.",
                ),
            };
            let notice = waiting
                .notice()
                .map(|n| plain_cut(&n, 140))
                .unwrap_or_default();
            let detail = short_prompt(&[&action, effect, &notice], reason);
            review_digest = Some(review_state_digest(repo, &st.run, &step)?);
            run = Some(st.run.clone());
            snapshot = Some(state_digest(&st));
            let yes = match decision {
                adlc_review::step::OwnerDecision::Accept => ACCEPT_REVIEW,
                adlc_review::step::OwnerDecision::Restart => RESTART_REVIEW,
            };
            (detail, yes, KEEP_WAITING)
        }
        "stop" => {
            let st = get_run(repo, run_id(obj, &params))?;
            if st.eval {
                return Err(crate::approve::eval_refusal());
            }
            match st.status {
                RunStatus::Finished => {
                    return Err(refused(
                        "run-finished",
                        "The run has finished.",
                        "Start a new run if needed.",
                    ));
                }
                RunStatus::Stopped => {
                    return Err(refused(
                        "run-stopped",
                        "The run is already stopped.",
                        crate::resume::stopped_next(&st),
                    ));
                }
                RunStatus::Open => {}
            }
            if !is_related(repo, &st, session) {
                return Err(refused(
                    "confirmation-session",
                    "This session does not hold the run.",
                    "Ask in the run's session or an ancestor.",
                ));
            }
            let dir = state::run_dir(&repo.common_dir, &st.run);
            let label = run_label(repo, &st);
            let action = format!("Stop {label}?");
            let check = running_check_line(&dir).unwrap_or_default();
            let detail = short_prompt(
                &[
                    &action,
                    "Your commits stay. You can resume it later.",
                    &check,
                ],
                reason,
            );
            run = Some(st.run.clone());
            snapshot = Some(state_digest(&st));
            (detail, STOP, KEEP)
        }
        "setting" => {
            let key = params["key"].as_str().ok_or_else(|| {
                refused(
                    "bad-request",
                    "A setting confirmation needs a key.",
                    "Pass key and value in params.",
                )
            })?;
            let value = match &params["value"] {
                Value::String(s) => s.clone(),
                Value::Bool(b) => b.to_string(),
                _ => {
                    return Err(refused(
                        "bad-request",
                        "The setting value is not text or a boolean.",
                        "Pass a supported setting value.",
                    ));
                }
            };
            let list = crate::settings::list(&repo.top)?;
            let setting = list["settings"]
                .as_array()
                .and_then(|all| all.iter().find(|entry| entry["key"] == key))
                .ok_or_else(|| {
                    refused(
                        "setting-unknown",
                        "The setting is not known.",
                        "Use a key from settings.",
                    )
                })?;
            let resolved = crate::settings::validate_confirmation(key, &value)?;
            let effect = setting["options"]
                .as_array()
                .and_then(|options| options.iter().find(|option| option["value"] == resolved))
                .and_then(|option| option["description"].as_str())
                .filter(|s| !s.trim().is_empty())
                .or_else(|| setting["meaning"].as_str().filter(|s| !s.trim().is_empty()))
                .unwrap_or("This updates your personal ADLC settings.");
            let current = match &setting["current"] {
                Value::String(s) => s.clone(),
                other => other.to_string(),
            };
            let action = format!("Change {key} from {current} to {resolved}?");
            let effect = plain_cut(effect, 140);
            let detail = short_prompt(&[&action, &effect], reason);
            snapshot = Some(adlc_evidence::sha256(
                &serde_json::to_vec(setting).expect("setting serializes"),
            ));
            (detail, CHANGE, KEEP_SETTING)
        }
        "skip-team-review" => {
            let st = get_run(repo, run_id(obj, &params))?;
            if st.eval {
                return Err(crate::approve::eval_refusal());
            }
            if st.status != RunStatus::Open || !is_related(repo, &st, session) {
                return Err(refused(
                    "confirmation-session",
                    "This session cannot request a team-review skip for the run.",
                    "Ask in the session that holds the open run.",
                ));
            }
            let dir = state::run_dir(&repo.common_dir, &st.run);
            if state::step_id(&dir, st.open).as_deref() != Some("plan-approval") {
                return Err(refused(
                    "confirmation-step",
                    "The run is not waiting for plan approval.",
                    "Call next to see the current step.",
                ));
            }
            let covered = crate::planning::covered_plan(&repo.top, &st.run)?;
            let approval = format!("approval-{}", &covered.hash()[7..19]);
            if !st.questions.iter().any(|question| question.id == approval) {
                return Err(refused(
                    "confirmation-stale",
                    "The current plan has no open approval.",
                    "Call next to refresh the plan.",
                ));
            }
            let review = crate::team_review::stored(&dir)
                .filter(|review| review.blocks_approval() && review.matches_question(&approval))
                .ok_or_else(|| {
                    refused(
                        "team-review-unavailable",
                        "There is no readable pending review for the current plan.",
                        "Call next to check team review.",
                    )
                })?;
            let label = run_label(repo, &st);
            let header = short_prompt(
                &[
                    &format!("Skip team review for {label}?"),
                    "The normal plan approval still follows.",
                ],
                reason,
            );
            let detail = format!("{header}\n\n{}", crate::approve::prompt_body(&covered));
            plan_digest = Some(covered.hash());
            review_digest = Some(adlc_evidence::sha256(
                &serde_json::to_vec(&review.packet()).expect("review packet serializes"),
            ));
            run = Some(st.run.clone());
            snapshot = Some(state_digest(&st));
            (detail, SKIP_TEAM, KEEP_TEAM)
        }
        "archive" => {
            let id = run_id(obj, &params)
                .filter(|id| crate::ids::is_ticket_id(id))
                .ok_or_else(|| {
                    refused(
                        "bad-request",
                        "Archive needs a run id.",
                        "Pass the run id in params.",
                    )
                })?;
            let dir = state::run_dir(&repo.common_dir, id);
            let paths = archive_paths(repo, id)?;
            let lock = state::archive_lock(&dir)?;
            recheck_archive_paths(repo, id, &paths)?;
            lock.verify_archive(&dir)?;
            let st = archive_state(repo, id)?;
            if st.eval {
                return Err(crate::approve::eval_refusal());
            }
            if st.status == RunStatus::Open {
                return Err(refused(
                    "run-open",
                    "A readable open run cannot be archived.",
                    "Stop the run first.",
                ));
            }
            if !is_related(repo, &st, session) {
                return Err(refused(
                    "confirmation-session",
                    "This session does not hold the run.",
                    "Ask in the run's session or an ancestor.",
                ));
            }
            snapshot = Some(state_digest(&st));
            let target = repo.common_dir.join("adlc-next/archive").join(id);
            if target.exists() {
                return Err(refused(
                    "archive-exists",
                    "An archive for this run already exists.",
                    "Inspect the archive before retrying.",
                ));
            }
            let label = run_label(repo, &st);
            let action = format!("Archive {label}?");
            let detail = short_prompt(
                &[
                    &action,
                    "This moves the saved run state to the archive. Your files and branch stay.",
                ],
                reason,
            );
            run = Some(id.to_string());
            (detail, ARCHIVE, KEEP_ARCHIVE)
        }
        crate::remote_run::KIND => {
            let prepared = crate::remote_run::request(repo, &params, reason, session)?;
            params = prepared.params;
            run = Some(prepared.run);
            snapshot = Some(prepared.snapshot);
            binding = Some(prepared.binding);
            (prepared.detail, prepared.yes, prepared.no)
        }
        crate::reopen_page::KIND => {
            let prepared = crate::reopen_page::request(repo, &params, reason, session)?;
            params = prepared.params;
            run = Some(prepared.run);
            snapshot = Some(prepared.snapshot);
            binding = Some(prepared.binding);
            (prepared.detail, prepared.yes, prepared.no)
        }
        crate::move_page::KIND => {
            let prepared = crate::move_page::request(repo, &params, reason, session)?;
            params = prepared.params;
            run = Some(prepared.run);
            snapshot = Some(prepared.snapshot);
            (prepared.detail, crate::move_page::YES, crate::move_page::NO)
        }
        crate::resume_page::KIND => {
            let prepared = crate::resume_page::request(repo, &params, reason, session)?;
            params = prepared.params;
            run = Some(prepared.run);
            snapshot = Some(prepared.snapshot);
            (
                prepared.detail,
                crate::resume_page::YES,
                crate::resume_page::NO,
            )
        }
        crate::stopped_run_page::KIND => {
            let prepared = crate::stopped_run_page::request(repo, &params, reason, session)?;
            params = prepared.params;
            snapshot = Some(prepared.snapshot);
            (
                prepared.detail,
                crate::stopped_run_page::YES,
                crate::stopped_run_page::NO,
            )
        }
        crate::repin_page::KIND => {
            let prepared = crate::repin_page::request(repo, &params, reason, session)?;
            params = prepared.params;
            run = Some(prepared.run);
            snapshot = Some(prepared.snapshot);
            (
                prepared.detail,
                crate::repin_page::YES,
                crate::repin_page::NO,
            )
        }
        crate::grant_page::KIND => {
            let prepared = crate::grant_page::request(repo, &params, reason, session)?;
            params = prepared.params;
            snapshot = Some(prepared.snapshot);
            (
                prepared.detail,
                crate::grant_page::YES,
                crate::grant_page::NO,
            )
        }
        crate::remote_page::KIND => {
            let prepared = crate::remote_page::request(repo, &params, reason, session)?;
            params = prepared.params;
            snapshot = Some(prepared.snapshot);
            (
                prepared.detail,
                crate::remote_page::YES,
                crate::remote_page::NO,
            )
        }
        crate::leader_answer::KIND => {
            let prepared = crate::leader_answer::request(repo, &params, reason, session)?;
            params = prepared.params;
            run = Some(prepared.run);
            snapshot = Some(prepared.snapshot);
            (
                prepared.detail,
                crate::leader_answer::YES,
                crate::leader_answer::NO,
            )
        }
        crate::core_update::KIND => {
            // Like a remote run action, only the owner's top-level chat asks and clicks.
            if !crate::remote_run::top_level(repo, session) {
                return Err(refused(
                    "confirmation-session",
                    "Only a top-level chat can ask to install a new core.",
                    "Ask in the owner's top-level chat, not in a child session.",
                ));
            }
            let prepared = crate::core_update::request(&params, reason)?;
            params = prepared.params;
            snapshot = Some(prepared.snapshot);
            (
                prepared.detail,
                crate::core_update::YES,
                crate::core_update::NO,
            )
        }
        _ => {
            return Err(refused(
                "confirmation-kind",
                "This confirmation kind is not available.",
                "Use a supported confirmation kind.",
            ));
        }
    };
    // Worktree binding stays in pending["targetWorktree"], never as a raw path in owner text.
    let relay_only_stop = remote.is_none()
        && kind == "stop"
        && obj.get("capabilities").and_then(|c| c.get("questions")) == Some(&Value::Bool(false));
    let nonce = crate::ids::new_ticket_id()
        .trim_start_matches("T-")
        .to_string();
    let ask_run = remote
        .map(|remote| remote.run.clone())
        .or_else(|| run.clone())
        .or_else(|| run_id(obj, &ask_params).map(str::to_owned))
        .or_else(|| {
            let matches: Vec<_> = state::find_open_runs_of(&repo.common_dir, session)
                .into_iter()
                .filter(|st| st.session == session)
                .collect();
            match matches.as_slice() {
                [st] => Some(st.run.clone()),
                _ => None,
            }
        });
    let text = if relay_only_stop {
        detail
    } else {
        format!("Confirmation C-{nonce}\n\n{detail}")
    };
    let mut ask = crate::engine::owner_ask::confirmation(
        kind,
        &ask_params,
        ask_run.as_deref(),
        &text,
        yes,
        no,
        reason,
    );
    if relay_only_stop {
        return Ok(json!({
            "ok": true,
            "ask": ask,
            "instruction": "Return the ask block unchanged to your parent agent.",
        }));
    }
    if let Some(q) = &agent_question {
        crate::engine::owner_ask::agent_confirmation(
            &mut ask,
            q,
            run.as_deref().unwrap_or_default(),
            target.as_ref().map(|target| target.top.as_path()),
        );
    }
    // A stop, an archive or a removal cannot be taken back from the page.
    let destructive = matches!(kind, "stop" | "archive") || kind == crate::stopped_run_page::KIND;
    let rendered = if agent_question.is_some() {
        crate::agent_question::page(&ask)
    } else {
        page(&ask, destructive)
    };
    let question = if agent_question.is_some() {
        crate::agent_question::form(&ask)
    } else {
        form(&ask)
    };
    let ctx = adlc_paths::decide::StepContext {
        harness: "opencode".into(),
        root: repo.top.to_string_lossy().into(),
        step: "build".into(),
        may_write: vec![],
        protected: vec![],
        harness_owned: vec![],
        scratchpad: None,
    };
    if adlc_paths::decide::decide(&ctx, "openchamber_render", &rendered)
        != adlc_paths::decide::Decision::Allow
    {
        return Err(refused(
            "confirmation-content",
            "The confirmation cannot be shown safely.",
            "Call confirm again without reserved command text in the reason. When the text comes from the run or a feedback item, use another route of the decision: for a reopen, relay the owner's chat words with the approve action and reopen.question from adlc-next feedback, where the run base allows a relayed chat approval. Otherwise the owner uses the matching command in their terminal.",
        ));
    }
    let dir = folder(repo)?;
    let _lock = state::lock(&dir)?;
    let current = read_generation(&dir, session)?
        .unwrap_or(0)
        .max(highest_pending_generation(&dir, session)?);
    let generation = current
        .checked_add(1)
        .ok_or_else(|| io_error("confirmation generation exhausted"))?;
    // Advance first: a failed pending write must not leave an older action valid.
    save_confirmation(&dir, &generation_name(session), &generation)?;
    let pending = json!({"session":session,"generation":generation,"kind":kind,"params":params,"run":run,"snapshot":snapshot,"planDigest":plan_digest,"reviewDigest":review_digest,"binding":binding,"targetWorktree":target.as_ref().map(|target| target.top.to_string_lossy().into_owned()),"remote":remote.is_some(),"remoteRun":remote.map(|remote| &remote.run),"remoteHolder":remote.map(|remote| &remote.holder),"remoteSubject":remote.map(|remote| &remote.subject),"reason":reason,"ask":ask,"question":question,"page":rendered,"yes":yes,"no":no,"time":crate::engine::now_millis()});
    save_confirmation(&dir, &name(session), &pending)?;
    drop(_lock);
    let instruction = if remote.is_some() {
        format!(
            "Ask the owner in this chat: call the question tool with confirmPrompt.args unchanged, or show confirmPage unchanged when no question tool is available. Only the owner's click or form choice confirms it; never relay words for this page. {REFUSED_PROMPT}"
        )
    } else if matches!(kind, "stop" | "archive" | "skip-team-review") {
        format!(
            "If the owner already gave a go-ahead for this exact action in chat, call confirm with kind {kind:?} and their words verbatim in reply. Otherwise ask the owner: call the question tool with confirmPrompt.args unchanged. Relay only a clear chat go-ahead for this current request, never your summary of a question form answer; if unsure, ask again. A child request must be answered by an eligible ancestor. {REFUSED_PROMPT} Show confirmPage unchanged only when no question tool is available."
        )
    } else if kind == crate::agent_question::KIND {
        format!(
            "Ask the owner for kind {kind:?}: call the question tool with confirmPrompt.args unchanged. The owner's pick or typed answer there is recorded by ADLC; never relay it with answer. {REFUSED_PROMPT} Show confirmPage unchanged only when no question tool is available. With neither, this answer cannot be confirmed in chat."
        )
    } else {
        format!(
            "Ask the owner for kind {kind:?}: call the question tool with confirmPrompt.args unchanged. The owner's choice there confirms the action. {REFUSED_PROMPT} Show confirmPage unchanged only when no question tool is available. With neither, this action cannot be confirmed in chat."
        )
    };
    Ok(
        json!({"ok":true,"confirmPrompt":{"tool":"question","args":pending["question"]},"confirmPage":pending["page"],"ask":pending["ask"],"instruction":instruction}),
    )
}

pub(crate) fn issue_forward(
    repo: &Repo,
    session: &str,
    reply: &Value,
    hash: &str,
) -> Result<(), Refusal> {
    let dir = folder(repo)?;
    let _lock = state::lock(&dir)?;
    let path = dir.join(name(session));
    let (mut pending, _) = read_pending(&path)?;
    if pending["session"] != session
        || pending["page"] != reply["confirmPage"]
        || pending["question"] != reply["confirmPrompt"]["args"]
    {
        return Err(refused(
            "confirmation-stale",
            "This confirmation is no longer current.",
            RETRY,
        ));
    }
    pending["forwardHash"] = json!(hash);
    save_confirmation(&dir, &name(session), &pending)
}

fn pending_run(pending: &Value) -> Result<Option<&str>, Refusal> {
    match pending.get("run") {
        None | Some(Value::Null) => Ok(None),
        Some(Value::String(run)) if crate::ids::is_ticket_id(run) => Ok(Some(run)),
        Some(_) => Err(io_error("invalid run")),
    }
}

pub(crate) fn allowed_session(repo: &Repo, pending: &Value, answerer: &str) -> bool {
    allowed_session_with_state(repo, pending, answerer, None)
}

fn allowed_session_with_state(
    repo: &Repo,
    pending: &Value,
    answerer: &str,
    archive: Option<&RunState>,
) -> bool {
    let Some(requester) = pending["session"].as_str() else {
        return false;
    };
    let Ok(ancestry) = state::ancestry_checked(&repo.common_dir, requester) else {
        return false;
    };
    let child = matches!(ancestry, state::Ancestry::Parent(_));
    if child && (answerer == requester || !ancestor(repo, requester, answerer)) {
        return false;
    }
    let Ok(run) = pending_run(pending) else {
        return false;
    };
    // Without a run, only ancestry decides. A child whose parent was never
    // reported must not pass as a root session.
    if run.is_none() && ancestry == state::Ancestry::Unknown {
        return false;
    }
    if let Some(run) = run {
        let holder_or_ancestor = |st: &RunState| {
            // A top-level leader's page belongs only to that chat, even when
            // the holder or another ancestor also belongs to the run.
            (requester == st.session || ancestry != state::Ancestry::Root || answerer == requester)
                && ancestor(repo, &st.session, answerer)
        };
        if let Some(st) = archive {
            return holder_or_ancestor(st);
        }
        let Ok(st) = state::load(&repo.common_dir, run) else {
            return false;
        };
        if pending["kind"] == "resume-run" {
            let dir = state::run_dir(&repo.common_dir, run);
            let blocked = pending["params"]["session"].as_str().unwrap_or(requester);
            return st.status == RunStatus::Open
                && crate::adoption::Policy::load(&dir)
                    .is_ok_and(|policy| policy.blocked.contains_key(blocked))
                && ancestor(repo, blocked, requester)
                && ancestor(repo, blocked, answerer)
                && if child {
                    ancestor(repo, requester, answerer)
                } else {
                    answerer == requester
                };
        }
        return holder_or_ancestor(&st);
    }
    if child {
        ancestor(repo, requester, answerer)
    } else {
        answerer == requester
    }
}

/// Route a completed confirmation page. Page arguments are compared exactly.
pub(crate) fn chat(repo: &Repo, request: &Value) -> Value {
    match chat_result(repo, request) {
        Ok(Some(reply)) => reply,
        Ok(None) => json!({"ok":true,"text":null}),
        Err(error) => {
            let mut reply = error.to_json();
            reply["text"] = if error.code == "confirmation-stale" && !error.explained_in_chat {
                json!(crate::forward::REFUSAL)
            } else {
                json!(format!("{} {}", error.message, error.next))
            };
            reply
        }
    }
}

enum Answer<'a> {
    /// A click on ADLC's page, or, with `prompt`, an option of ADLC's question form.
    Page {
        input: &'a Value,
        request: &'a Value,
        choice: Option<&'a str>,
        /// Every pick of a question form, in the form's order. Only the form of a question
        /// that the agent asked takes more than one pick or a typed answer.
        picks: Vec<&'a str>,
        prompt: bool,
    },
    Relay {
        kind: &'a str,
        run: Option<&'a str>,
        words: &'a str,
        /// The words came through `adlc-next serve`.
        serve: bool,
    },
}

/// The run that the pending confirmation of `requester` names. `Ok(None)` when it has no
/// pending confirmation, or one without a run. An error when the pending file cannot be read.
pub(crate) fn pending_run_of(repo: &Repo, requester: &str) -> Result<Option<String>, Refusal> {
    let dir = folder(repo)?;
    let path = dir.join(name(requester));
    if !path.exists() {
        return Ok(None);
    }
    let (pending, _) = read_pending(&path)?;
    Ok(pending_run(&pending)?.map(str::to_owned))
}

/// The longest part of a question tool's refusal that the owner text keeps.
const PROMPT_REFUSAL_MAX: usize = 300;

/// The owner's words for a question tool's refusal: its first line, without a leading code
/// such as `SOME_CODE:`, and at most [`PROMPT_REFUSAL_MAX`] characters.
pub(crate) fn prompt_refusal_words(error: &str) -> String {
    let line = error.trim().lines().next().unwrap_or_default().trim();
    let line = match line.split_once(':') {
        Some((code, rest))
            if !code.is_empty()
                && code
                    .bytes()
                    .all(|b| b.is_ascii_uppercase() || b.is_ascii_digit() || b == b'_') =>
        {
            rest.trim()
        }
        _ => line,
    };
    let mut words: String = line.chars().take(PROMPT_REFUSAL_MAX).collect();
    if line.chars().count() > PROMPT_REFUSAL_MAX {
        words.push('…');
    }
    words
}

/// The agent reports that the harness refused the question tool call of the current
/// confirmation before it ran, for example because another plugin rejected its words
/// (contract §8, "A refused confirmation prompt"). A refusal is not a missing tool: the
/// confirmation stays pending and unanswered, and the reply tells the owner what happened and
/// how to go on. It never confirms, declines or consumes the confirmation.
pub(crate) fn prompt_refused(
    repo: &Repo,
    obj: &serde_json::Map<String, Value>,
    session: &str,
) -> Result<Value, Refusal> {
    let kind = obj.get("kind").and_then(Value::as_str).ok_or_else(|| {
        refused(
            "bad-request",
            "A confirmation needs a kind.",
            "Pass the kind of the confirmation whose question was refused.",
        )
    })?;
    let error = obj
        .get("promptRefused")
        .and_then(Value::as_str)
        .filter(|s| !s.trim().is_empty())
        .ok_or_else(|| {
            refused(
                "bad-request",
                "A refused prompt report needs the question tool's error text.",
                "Pass the error text of the refused question tool call in promptRefused.",
            )
        })?;
    let dir = folder(repo)?;
    let _lock = state::lock(&dir)?;
    let path = dir.join(name(session));
    if regular_file(&path)?.is_none() {
        return Err(refused(
            "confirmation-stale",
            "This session has no pending confirmation.",
            RETRY,
        ));
    }
    let (pending, _) = read_pending(&path)?;
    if pending["session"] != session
        || (pending["kind"] != kind
            && !(pending["remote"] == true && kind == crate::remote_run::KIND))
    {
        return Err(refused(
            "confirmation-stale",
            "This confirmation is no longer current.",
            RETRY,
        ));
    }
    if pending["time"]
        .as_u64()
        .is_none_or(|time| expired(time, crate::engine::now_millis()))
    {
        return Err(expired_refusal());
    }
    let (yes, no) = (
        pending["yes"].as_str().unwrap_or_default(),
        pending["no"].as_str().unwrap_or_default(),
    );
    let words = prompt_refusal_words(error);
    let relayable =
        pending["remote"] != true && matches!(kind, "stop" | "archive" | "skip-team-review");
    let way_on = if relayable {
        format!(
            "To go on, reply in chat with \"{yes}\" or \"{no}\". You can also ask for the confirmation page, which offers the same two choices."
        )
    } else {
        format!(
            "To go on, ask for the confirmation page. It offers the same two choices: \"{yes}\" or \"{no}\"."
        )
    };
    let owner_text = crate::owner_message::OwnerNote::new("ADLC could not ask you to confirm.")
        .line("Another installed plugin blocked the question.")
        .line("Nothing was decided.")
        .reply(yes)
        .detail(format!(
            "It said: \"{words}\"\n\n{way_on}\n\nThe confirmation stays pending."
        ))
        .finish("confirm.owner_text")
        .render();
    let instruction = if relayable {
        format!(
            "Show the owner ownerText word for word, then end your turn. Do not call the question tool again with this prompt, and do not show confirmPage unless the owner asks for the page. When the owner replies with a clear go-ahead, call confirm with kind {kind:?} and their words verbatim in reply. When the owner asks for the page, show confirmPage from the earlier confirm reply unchanged."
        )
    } else {
        format!(
            "Show the owner ownerText word for word, then end your turn. Do not call the question tool again with this prompt. When the owner asks for the page, show confirmPage from the earlier confirm reply unchanged for kind {kind:?}."
        )
    };
    let ask = pending
        .get("ask")
        .filter(|ask| ask.is_object())
        .cloned()
        .unwrap_or_else(|| {
            crate::engine::owner_ask::confirmation(
                pending["kind"].as_str().unwrap_or(kind),
                &pending["params"],
                pending["run"].as_str(),
                pending["question"]["questions"][0]["question"]
                    .as_str()
                    .unwrap_or(&owner_text),
                yes,
                no,
                pending["reason"].as_str().unwrap_or("Confirm the action"),
            )
        });
    Ok(
        json!({"ok":true,"promptRefused":true,"ownerText":owner_text,"ask":ask,"instruction":instruction}),
    )
}

pub(crate) fn relay(
    repo: &Repo,
    obj: &serde_json::Map<String, Value>,
    session: &str,
    serve: bool,
) -> Result<Value, Refusal> {
    let kind = obj.get("kind").and_then(Value::as_str).ok_or_else(|| {
        refused(
            "bad-request",
            "A confirmation needs a kind.",
            "Pass kind: stop, setting, archive, skip-team-review or resume-run.",
        )
    })?;
    if kind == crate::stopped_run_page::KIND {
        return Err(stopped_run_relay(repo, obj));
    }
    if !matches!(kind, "stop" | "archive" | "skip-team-review") {
        return Err(refused(
            "confirmation-kind",
            "This confirmation kind does not accept relayed words.",
            "Use the current confirmation page.",
        ));
    }
    let reply = obj
        .get("reply")
        .and_then(Value::as_str)
        .filter(|s| !s.trim().is_empty())
        .ok_or_else(|| {
            refused(
                "bad-request",
                "A relayed confirmation needs the owner's words.",
                "Pass their go-ahead verbatim in reply.",
            )
        })?;
    let params = obj.get("params").unwrap_or(&Value::Null);
    if !params.is_null() && !params.is_object() {
        return Err(refused(
            "bad-request",
            "Confirmation params must be an object.",
            "Pass an object as params.",
        ));
    }
    let run = checked_run_id(obj, params)?;
    let words = crate::approve::relay_words(reply);
    consume(
        repo,
        session,
        Answer::Relay {
            kind,
            run,
            words: &words,
            serve,
        },
    )
}

/// The refusal of relayed words for `remove-stopped-run`. A session that relays words may show
/// no page, so the refusal names both routes of the stop notice, with the folder of the run in
/// `params.run` when ADLC can read it.
fn stopped_run_relay(repo: &Repo, obj: &serde_json::Map<String, Value>) -> Refusal {
    let params = obj.get("params").unwrap_or(&Value::Null);
    let routes = checked_run_id(obj, params)
        .ok()
        .flatten()
        .and_then(|run| {
            let st = state::load(&repo.common_dir, run).ok()?;
            Some(crate::restart::removal_routes(
                run,
                &format!(".adlc/changes/{}", st.folder()),
            ))
        })
        .unwrap_or_else(|| crate::restart::removal_routes("<run>", ".adlc/changes/<run folder>"));
    refused(
        "confirmation-kind",
        "A stopped-run removal does not accept relayed words.",
        format!("Ask the owner to remove the folder. {routes}"),
    )
}

fn has_page_note(data: Option<&Value>, answer_note: Option<&Value>) -> bool {
    !data
        .and_then(|data| data.get("note"))
        .is_none_or(|note| note.is_null() || note.as_str() == Some(""))
        || !answer_note.is_none_or(|note| note.is_null() || note.as_str() == Some(""))
}

fn chat_result(repo: &Repo, request: &Value) -> Result<Option<Value>, Refusal> {
    let input = &request["input"];
    let question = input["questions"]
        .as_array()
        .is_some_and(|questions| questions.iter().any(|q| q["header"] == HEADER));
    if question {
        return prompt_result(repo, request).map(Some);
    }
    let agent_page = crate::agent_question::is_page(input);
    let is_page = input["action"] == "render.page"
        && input["parameters"]["title"] == "Owner confirmation"
        && (agent_page
            || input["parameters"]["html"]
                .as_str()
                .is_some_and(|html| html.contains("Confirmation C-")));
    if !is_page {
        return Ok(None);
    }
    if crate::eval::process_env().is_some() {
        return Err(crate::approve::eval_refusal());
    }
    if !agent_page {
        away_off()?;
    }
    let matches = request["tool"]
        .as_str()
        .is_some_and(adlc_paths::tools::is_render_tool);
    if !matches {
        return Err(refused(
            "confirmation-invalid",
            "The result did not name the confirmation tool.",
            "Use ADLC's confirmation prompt.",
        ));
    }
    let answerer = request["session"]
        .as_str()
        .filter(|s| !s.is_empty())
        .ok_or_else(|| {
            refused(
                "confirmation-session",
                "The confirmation has no session.",
                RETRY,
            )
        })?;
    let (data, answer_note) = crate::approve::page_answer(request).map_err(|()| {
        refused(
            "confirmation-invalid",
            "The confirmation has no readable answer.",
            RETRY,
        )
    })?;
    if !agent_page && has_page_note(data, answer_note) {
        return Err(refused(
            "confirmation-note",
            "A page note does not confirm an action.",
            "Call confirm without a note, with the appropriate kind: stop, archive, skip-team-review, setting or resume-run.",
        ));
    }
    let answer = match data {
        None | Some(Value::Null) => None,
        Some(data) if data["button"].is_string() => data["button"].as_str(),
        _ => {
            return Err(refused(
                "confirmation-invalid",
                "The confirmation has no readable choice.",
                RETRY,
            ));
        }
    };
    consume(
        repo,
        answerer,
        Answer::Page {
            input,
            request,
            choice: answer,
            picks: Vec::new(),
            prompt: false,
        },
    )
    .map(Some)
}

/// An answer to ADLC's question form, `{"tool": "question", "input": <args>, "answers": [[<label>]]}`.
/// Like a page click, it confirms only the current form, through the nonce that the plugin forwards.
fn prompt_result(repo: &Repo, request: &Value) -> Result<Value, Refusal> {
    if crate::eval::process_env().is_some() {
        return Err(crate::approve::eval_refusal());
    }
    if request["tool"] != "question" {
        return Err(refused(
            "confirmation-invalid",
            "The result did not name the question tool.",
            "Use ADLC's confirmation prompt.",
        ));
    }
    let answerer = request["session"]
        .as_str()
        .filter(|s| !s.is_empty())
        .ok_or_else(|| {
            refused(
                "confirmation-session",
                "The confirmation has no session.",
                RETRY,
            )
        })?;
    let picks: Vec<&str> = match request["answers"].as_array().map(Vec::as_slice) {
        Some([] | [Value::Null]) => Vec::new(),
        Some([Value::Array(picked)]) => picked
            .iter()
            .map(|pick| pick.as_str().ok_or_else(unreadable_choice))
            .collect::<Result<_, _>>()?,
        _ => return Err(unreadable_choice()),
    };
    // Only a question that the agent asked takes more than one pick; `consume` checks the kind.
    let choice = picks.first().copied();
    consume(
        repo,
        answerer,
        Answer::Page {
            input: &request["input"],
            request,
            choice,
            picks,
            prompt: true,
        },
    )
}

fn unreadable_choice() -> Refusal {
    refused(
        "confirmation-invalid",
        "The confirmation has no readable choice.",
        RETRY,
    )
}

fn relay_session_allowed(repo: &Repo, pending: &Value, answerer: &str) -> Result<bool, Refusal> {
    // Only the owner's click turns leader answers on: relayed words never do.
    if pending["remote"] == true || pending["kind"] == crate::leader_answer::KIND {
        return Err(refused(
            "confirmation-kind",
            "A remote confirmation does not accept relayed words.",
            "Answer the current confirmation form or page in the leader chat.",
        ));
    }
    if pending["kind"] != "archive" {
        return Ok(allowed_session(repo, pending, answerer));
    }
    let Some(requester) = pending["session"].as_str() else {
        return Ok(false);
    };
    if !ancestor(repo, requester, answerer) && !ancestor(repo, answerer, requester) {
        return Ok(false);
    }
    let run = pending_run(pending)?.ok_or_else(|| io_error("invalid run"))?;
    let paths = archive_paths(repo, run)?;
    let st = archive_state(repo, run)?;
    recheck_archive_paths(repo, run, &paths)?;
    Ok(allowed_session_with_state(
        repo,
        pending,
        answerer,
        Some(&st),
    ))
}

/// Whether a page or form looks like ADLC's confirmation of a question that the agent
/// asked. Only the away check reads it early; the pending confirmation's kind decides.
fn agent_question_input(input: &Value) -> bool {
    crate::agent_question::is_page(input)
        || input["questions"][0]["question"]
            .as_str()
            .is_some_and(|text| text.contains(crate::agent_question::HEADING))
}

/// A page shown in an ancestor chat must not tell that chat to adopt the run.
fn continue_in_holder(repo: &Repo, pending: &Value, answerer: &str, mut reply: Value) -> Value {
    let run = pending["run"]
        .as_str()
        .or_else(|| pending["remoteRun"].as_str());
    let holder = if pending["remote"] == true {
        pending["remoteSubject"].as_str().map(str::to_owned)
    } else if pending["kind"] == "resume-run" {
        pending["params"]["session"].as_str().map(str::to_owned)
    } else {
        run.and_then(|run| state::load(&repo.common_dir, run).ok())
            .filter(|st| st.status == RunStatus::Open && ancestor(repo, &st.session, answerer))
            .map(|st| st.session)
    };
    if let Some(holder) = holder.filter(|holder| holder != answerer) {
        if pending["remote"] != true && reply.get("text").is_some() {
            return reply;
        }
        let next = format!(
            "When ready, send `continue` to the child chat {holder}. Do not call next for this run here: that would move the run to this chat."
        );
        let original = reply["text"]
            .as_str()
            .unwrap_or("The confirmed action completed.");
        let original = if pending["kind"] == crate::stopped_run_page::KIND {
            original.replace("Call start again with the same request, or none.", "")
        } else if pending["kind"] == crate::move_page::KIND {
            "The confirmed move completed.".to_string()
        } else {
            original.to_string()
        };
        reply["text"] = json!(format!("{} {next}", original.trim()));
        if pending["kind"] == crate::move_page::KIND && reply.get("next").is_some() {
            reply["next"] = json!(next);
        }
    } else if reply.get("text").is_none() {
        reply["text"] = json!("The confirmed action completed. Call next if the run remains open.");
    }
    reply
}

fn consume(repo: &Repo, answerer: &str, answer: Answer<'_>) -> Result<Value, Refusal> {
    if !matches!(&answer, Answer::Page { input, .. } if agent_question_input(input)) {
        away_off()?;
    }
    let dir = folder(repo)?;
    let lock = state::lock(&dir)?;
    let mut found = None;
    let mut candidate_error = None;
    let mut expired_match = false;
    // Whether any current confirmation has the kind of a relayed answer.
    let mut any_match = false;
    let mut count = 0;
    let now = crate::engine::now_millis();
    let paths = confirmation_paths(&dir)?;
    for entry in std::fs::read_dir(&dir).map_err(io_error)? {
        let path = entry.map_err(io_error)?.path();
        if path.extension().and_then(|s| s.to_str()) != Some("json") {
            continue;
        }
        let (pending, identity) = read_pending(&path)?;
        let same = match &answer {
            Answer::Page { input, prompt, .. } => {
                pending[if *prompt { "question" } else { "page" }] == **input
            }
            Answer::Relay { kind, run, .. } => {
                pending["kind"] == *kind && run.is_none_or(|run| pending["run"] == run)
            }
        };
        if expire_pending(&dir, &path, &pending, identity, &paths, now)? {
            expired_match |= same;
            continue;
        }
        count += 1;
        if count > 1024 {
            return Err(io_error("too many pending confirmations"));
        }
        any_match |= same;
        if same {
            if matches!(&answer, Answer::Relay { .. }) {
                let (session, generation, _) =
                    pending_fields(&pending).ok_or_else(damaged_refusal)?;
                if read_generation(&dir, session)?.is_some_and(|current| current > generation) {
                    continue;
                }
                match relay_session_allowed(repo, &pending, answerer) {
                    Ok(true) => {}
                    Ok(false) => continue,
                    Err(error) => {
                        candidate_error.get_or_insert(error);
                        continue;
                    }
                }
            }
            if found.is_some() {
                return Err(refused(
                    "confirmation-ambiguous",
                    "More than one pending confirmation matches.",
                    format!(
                        "Pass the run id in params, or request one confirmation with kind {:?} at a time.",
                        pending["kind"].as_str().unwrap_or("unknown")
                    ),
                ));
            }
            found = Some((path, pending, identity));
        }
    }
    if expired_match && (found.is_none() || matches!(&answer, Answer::Page { .. })) {
        return Err(expired_refusal());
    }
    let Some((path, pending, identity)) = found else {
        if let Some(error) = candidate_error {
            return Err(error);
        }
        // Words for a confirmation that this session never opened: the open call is missing.
        if let Answer::Relay { kind, .. } = &answer
            && !any_match
            && read_generation(&dir, answerer)?.is_none()
        {
            return Err(refused(
                "confirmation-not-open",
                format!("No `{kind}` confirmation is open, so the owner's words answer nothing."),
                format!(
                    "First call confirm with kind {kind} and a short reason, and without reply. Then show the owner the confirmation and pass their words in reply."
                ),
            ));
        }
        return Err(refused(
            "confirmation-stale",
            "This confirmation is no longer current.",
            RETRY,
        ));
    };
    let time = pending["time"].as_u64().ok_or_else(damaged_refusal)?;
    pending["generation"]
        .as_u64()
        .filter(|generation| *generation > 0)
        .ok_or_else(|| io_error("invalid confirmation generation"))?;
    if expired(time, now) {
        return Err(expired_refusal());
    }
    let pending_run_id = pending_run(&pending)?;
    if pending_fields(&pending).is_none() {
        return Err(damaged_refusal());
    }
    // A run whose adapter asks through the harness prompt has no plugin on serve, so relayed
    // words that reach serve for it came from somewhere else (contract §8, "The serve verb").
    // A run state that cannot be read counts as such a run.
    if let (Answer::Relay { serve: true, .. }, Some(run)) = (&answer, pending_run_id)
        && !state::load(&repo.common_dir, run)
            .is_ok_and(|st| !crate::engine::no_approve_action(&st))
    {
        return Err(crate::engine::serve_native_refusal("confirm"));
    }
    let mut archive_eval = false;
    let allowed = if pending["kind"] == "archive" {
        let run = pending_run_id.ok_or_else(|| io_error("invalid run"))?;
        let paths = archive_paths(repo, run)?;
        let dir = state::run_dir(&repo.common_dir, run);
        let run_lock = state::archive_lock(&dir)?;
        recheck_archive_paths(repo, run, &paths)?;
        run_lock.verify_archive(&dir)?;
        let st = archive_state(repo, run)?;
        archive_eval = st.eval
            && st.status == RunStatus::Open
            && (st.includes_session(&repo.common_dir, answerer)
                || pending["session"]
                    .as_str()
                    .is_some_and(|session| st.includes_session(&repo.common_dir, session)));
        allowed_session_with_state(repo, &pending, answerer, Some(&st))
    } else if pending["kind"] == crate::remote_run::KIND
        || pending["kind"] == crate::core_update::KIND
        || pending["kind"] == crate::reopen_page::KIND
        || pending["kind"] == crate::remote_page::KIND
        || pending["kind"] == crate::grant_page::KIND
        || pending["kind"] == crate::repin_page::KIND
        || pending["kind"] == crate::move_page::KIND
        || pending["kind"] == crate::resume_page::KIND
        || pending["kind"] == crate::stopped_run_page::KIND
        || pending["kind"] == crate::leader_answer::KIND
    {
        // Bound to the requesting top-level chat, not to the run's holder or its ancestors.
        crate::remote_run::allowed(repo, &pending, answerer)
    } else {
        allowed_session(repo, &pending, answerer)
    };
    if !allowed
        || (pending["remote"] == true && !crate::remote_run::allowed(repo, &pending, answerer))
    {
        return Err(refused(
            "confirmation-session",
            "This session cannot confirm the request.",
            "Ask the owner in an eligible ancestor session.",
        ));
    }
    if pending["remote"] == true {
        bound_repo(repo, &pending)?;
    }
    let archive_run = (pending["kind"] == "archive")
        .then_some(pending_run_id)
        .flatten();
    if archive_eval
        || state::find_open_runs_of_except(&repo.common_dir, answerer, archive_run)
            .iter()
            .any(|run| run.eval)
        || pending["session"].as_str().is_some_and(|session| {
            state::find_open_runs_of_except(&repo.common_dir, session, archive_run)
                .iter()
                .any(|run| run.eval)
        })
    {
        return Err(crate::approve::eval_refusal());
    }
    if pending["kind"] != crate::agent_question::KIND {
        away_off()?;
    }
    let agent_kind = pending["kind"] == crate::agent_question::KIND;
    if let Answer::Page {
        request,
        choice,
        picks,
        prompt,
        ..
    } = &answer
    {
        if *prompt && !agent_kind && picks.len() > 1 {
            return Err(unreadable_choice());
        }
        if !*prompt
            && pending["kind"] != crate::agent_question::KIND
            && crate::approve::page_answer(request)
                .is_ok_and(|(data, note)| has_page_note(data, note))
        {
            return Err(refused(
                "confirmation-note",
                "A page note does not confirm an action.",
                "Request the confirmation again without a note.",
            ));
        }
        // A question that the agent asked takes any of its options or a typed answer; the
        // agent question module reads the picks against the bound question.
        if !(*prompt && agent_kind)
            && choice.is_some_and(|choice| choice != pending["yes"] && choice != pending["no"])
        {
            return Err(refused(
                "confirmation-invalid",
                "That answer does not confirm the action.",
                "Choose an exact option on the current prompt.",
            ));
        }
        if !crate::forward::matches(pending["forwardHash"].as_str(), request) {
            return Ok(json!({"ok":true,"text":crate::forward::REFUSAL}));
        }
    }
    // Only a stop ends a running `done`. Every other confirmed action would wait behind it, so
    // it refuses at once and keeps the confirmation for a later answer.
    if pending["kind"] != "stop"
        && let Ok(Some(run)) = pending_run(&pending)
        && let Some(refusal) =
            crate::done_running::busy_refusal(&state::run_dir(&repo.common_dir, run))
    {
        return Err(refusal);
    }
    remove_confirmation(&dir, &path, identity, &paths)?;
    state::sync_dir(&dir);
    drop(lock);
    let target = bound_repo(repo, &pending)?;
    let repo = target.as_ref().unwrap_or(repo);
    #[cfg(test)]
    run_after_consume_hook();
    if matches!(&answer, Answer::Page { choice, picks, .. } if choice.is_none_or(|choice| choice == pending["no"]) || picks.iter().any(|pick| *pick == pending["no"]))
    {
        let code = if pending["kind"] == "stop" {
            "stop-cancelled"
        } else if pending["kind"] == crate::resume_page::KIND {
            // The owner kept the run stopped, as a terminal resume that the owner did not confirm.
            "resume-cancelled"
        } else {
            "confirmation-cancelled"
        };
        return Err(refused(
            code,
            "The action was not performed.",
            "If needed, call confirm again with the appropriate kind: stop, archive, skip-team-review, setting or resume-run.",
        ));
    }
    if agent_kind
        && let Answer::Page {
            picks,
            prompt: true,
            ..
        } = &answer
    {
        return crate::agent_question::confirmed_form(repo, &pending, answerer, picks)
            .map(|reply| continue_in_holder(repo, &pending, answerer, reply));
    }
    let page_answer = if agent_kind {
        match &answer {
            Answer::Page { request, .. } => crate::approve::page_answer(request)
                .ok()
                .and_then(|(data, note)| data.map(|data| (data.clone(), note.cloned()))),
            Answer::Relay { .. } => None,
        }
    } else {
        None
    };
    let words = match answer {
        Answer::Relay { words, .. } => Some(words),
        Answer::Page { .. } => None,
    };
    let result = match pending["kind"].as_str() {
        Some(crate::agent_question::KIND) => {
            let (data, note) = page_answer.as_ref().ok_or_else(|| {
                refused(
                    "confirmation-invalid",
                    "The page has no answer.",
                    "Request the page again and confirm an answer.",
                )
            })?;
            return crate::agent_question::confirmed(repo, &pending, answerer, data, note.as_ref())
                .map(|reply| continue_in_holder(repo, &pending, answerer, reply));
        }
        Some("stop") => {
            let run = pending_run(&pending)?.ok_or_else(|| io_error("missing run"))?;
            crate::stop::stop_confirmed(
                repo,
                &state::run_dir(&repo.common_dir, run),
                run,
                None,
                crate::stop::StopSource::Chat {
                    session: answerer,
                    snapshot: pending["snapshot"]
                        .as_str()
                        .ok_or_else(|| io_error("missing snapshot"))?,
                    pending: &pending,
                    words,
                },
            )?
        }
        Some("setting") => {
            if !allowed_session(repo, &pending, answerer) {
                return Err(refused(
                    "confirmation-session",
                    "The session can no longer confirm this setting.",
                    RETRY,
                ));
            }
            away_off()?;
            let key = pending["params"]["key"]
                .as_str()
                .ok_or_else(|| io_error("missing key"))?;
            let value = match &pending["params"]["value"] {
                Value::String(s) => s.clone(),
                Value::Bool(b) => b.to_string(),
                _ => return Err(io_error("invalid setting value")),
            };
            let list = crate::settings::list(&repo.top)?;
            let setting = list["settings"]
                .as_array()
                .and_then(|all| all.iter().find(|entry| entry["key"] == key))
                .ok_or_else(|| io_error("missing setting"))?;
            let digest =
                adlc_evidence::sha256(&serde_json::to_vec(setting).expect("setting serializes"));
            if pending["snapshot"].as_str() != Some(digest.as_str()) {
                return Err(refused(
                    "confirmation-stale",
                    "The setting changed after the confirmation was shown.",
                    RETRY,
                ));
            }
            check_generation(repo, &pending)?;
            crate::settings::set(&repo.top, key, &value)?
        }
        Some("skip-team-review") => skip_team_review(repo, &pending, answerer, words)?,
        Some("resume-run") => resume_run(repo, &pending, answerer)?,
        Some(crate::second_opinion_step::CONFIRM_KIND) => {
            review_handover(repo, &pending, answerer)?
        }
        Some("archive") => archive(repo, &pending, answerer, words)?,
        Some(crate::core_update::KIND) => {
            if !crate::remote_run::allowed(repo, &pending, answerer) {
                return Err(refused(
                    "confirmation-session",
                    "The session can no longer confirm this install.",
                    RETRY,
                ));
            }
            away_off()?;
            check_generation(repo, &pending)?;
            crate::core_update::confirmed(&pending)?
        }
        // The reply already says how the holder chat continues.
        Some(crate::remote_run::KIND) => {
            return crate::remote_run::confirmed(repo, &pending, answerer);
        }
        // Only the owner's click on this page lets the leader chat answer.
        Some(crate::leader_answer::KIND) => {
            return crate::leader_answer::confirmed(repo, &pending, answerer);
        }
        // The reply says how the holder chat continues the round.
        Some(crate::reopen_page::KIND) => {
            return crate::reopen_page::confirmed(repo, &pending, answerer)
                .map(|reply| continue_in_holder(repo, &pending, answerer, reply));
        }
        Some(crate::remote_page::KIND) => {
            return crate::remote_page::confirmed(repo, &pending, answerer)
                .map(|reply| continue_in_holder(repo, &pending, answerer, reply));
        }
        Some(crate::grant_page::KIND) => {
            return crate::grant_page::confirmed(repo, &pending, answerer)
                .map(|reply| continue_in_holder(repo, &pending, answerer, reply));
        }
        Some(crate::repin_page::KIND) => {
            return crate::repin_page::confirmed(repo, &pending, answerer)
                .map(|reply| continue_in_holder(repo, &pending, answerer, reply));
        }
        Some(crate::move_page::KIND) => {
            return crate::move_page::confirmed(repo, &pending, answerer)
                .map(|reply| continue_in_holder(repo, &pending, answerer, reply));
        }
        Some(crate::resume_page::KIND) => {
            return crate::resume_page::confirmed(repo, &pending, answerer)
                .map(|reply| continue_in_holder(repo, &pending, answerer, reply));
        }
        // The reply tells the agent to call start again.
        Some(crate::stopped_run_page::KIND) => {
            return crate::stopped_run_page::confirmed(repo, &pending, answerer)
                .map(|reply| continue_in_holder(repo, &pending, answerer, reply));
        }
        _ => return Err(io_error("unknown confirmation kind")),
    };
    Ok(continue_in_holder(repo, &pending, answerer, result))
}

fn resume_run(repo: &Repo, pending: &Value, answerer: &str) -> Result<Value, Refusal> {
    let run = pending_run(pending)?.ok_or_else(|| io_error("missing run"))?;
    let dir = state::run_dir(&repo.common_dir, run);
    let _lock = state::lock(&dir)?;
    let _policy_lock = crate::adoption::lock(&dir)?;
    let st = state::load(&repo.common_dir, run)?;
    let mut policy = crate::adoption::Policy::load(&dir)?;
    away_off()?;
    let requester = pending["session"]
        .as_str()
        .ok_or_else(|| io_error("missing session"))?;
    let blocked = pending["params"]["session"].as_str().unwrap_or(requester);
    if !allowed_session(repo, pending, answerer)
        || pending["snapshot"].as_str()
            != Some(policy.snapshot(&repo.common_dir, &st, blocked)?.as_str())
        || !policy.blocked.contains_key(blocked)
    {
        return Err(refused(
            "confirmation-stale",
            "The run or session changed after the confirmation was shown.",
            RETRY,
        ));
    }
    check_generation(repo, pending)?;
    state::append_log(&dir, &json!({"ts":crate::engine::now_millis(),"event":"session-resume-confirmed","session":blocked,"by":answerer})).map_err(io_error)?;
    policy.confirm(blocked)?;
    policy.save(&dir)?;
    Ok(json!({"ok":true,"run":run}))
}

fn skip_team_review(
    repo: &Repo,
    pending: &Value,
    answerer: &str,
    words: Option<&str>,
) -> Result<Value, Refusal> {
    let run = pending_run(pending)?.ok_or_else(|| io_error("missing run"))?;
    let dir = state::run_dir(&repo.common_dir, run);
    let _lock = state::lock(&dir)?;
    let mut st = state::load(&repo.common_dir, run)?;
    away_off()?;
    if st.eval {
        return Err(crate::approve::eval_refusal());
    }
    if st.status != RunStatus::Open
        || !allowed_session(repo, pending, answerer)
        || pending["snapshot"].as_str() != Some(state_digest(&st).as_str())
        || state::step_id(&dir, st.open).as_deref() != Some("plan-approval")
    {
        return Err(refused(
            "confirmation-stale",
            "The run changed after the confirmation was shown.",
            RETRY,
        ));
    }
    let covered = crate::planning::covered_plan(&repo.top, run)?;
    let digest = covered.hash();
    let approval = format!("approval-{}", &digest[7..19]);
    if pending["planDigest"].as_str() != Some(digest.as_str())
        || !st.questions.iter().any(|question| question.id == approval)
        || !crate::team_review::stored(&dir).is_some_and(|review| {
            let digest = adlc_evidence::sha256(
                &serde_json::to_vec(&review.packet()).expect("review packet serializes"),
            );
            review.blocks_approval()
                && review.matches_question(&approval)
                && pending["reviewDigest"].as_str() == Some(digest.as_str())
        })
    {
        return Err(refused(
            "confirmation-stale",
            "The plan or team review changed after confirmation was shown.",
            RETRY,
        ));
    }
    st.team_review_skip = Some(digest.clone());
    let reply = json!({"ok":true,"run":run,"teamReviewSkip":digest});
    check_generation(repo, pending)?;
    let mut request = json!({"op":"confirm","kind":"skip-team-review","session":answerer,"source":if words.is_some() { "agent-relayed" } else { "chat" }});
    if let Some(words) = words {
        request["words"] = json!(words);
    }
    if let Err(error) = crate::engine::persist(&dir, &st, &request, &reply, None) {
        if words.is_some()
            && state::load(&repo.common_dir, run)
                .is_ok_and(|saved| saved.team_review_skip.as_deref() == Some(digest.as_str()))
        {
            return Err(refused(
                "confirmation-log",
                "Team review is skipped, but its confirmation could not be saved reliably.",
                "Inspect the run state and log before taking further action.",
            ));
        }
        return Err(error);
    }
    Ok(reply)
}

/// The open review-like step that waits for an owner decision, and its state.
fn review_waiting(
    repo: &Repo,
    st: &RunState,
) -> Result<(String, adlc_review::state::State), Refusal> {
    let dir = state::run_dir(&repo.common_dir, &st.run);
    let not_waiting = || {
        refused(
            "confirmation-step",
            "No review step waits for an owner decision.",
            "Call next to see the current step.",
        )
    };
    let step = state::step_id(&dir, st.open)
        .filter(|step| crate::second_opinion_step::review_like(step))
        .ok_or_else(not_waiting)?;
    let question = crate::second_opinion_step::handover_id(&step);
    if !st.questions.iter().any(|q| q.id == question) {
        return Err(not_waiting());
    }
    let waiting = crate::second_opinion_step::load(&dir, &step)
        .map_err(|message| refused("state-unreadable", message, "Call next, then retry."))?
        .filter(adlc_review::state::State::waiting_owner)
        .ok_or_else(not_waiting)?;
    Ok((step, waiting))
}

fn review_state_digest(repo: &Repo, run: &str, step: &str) -> Result<String, Refusal> {
    let dir = state::run_dir(&repo.common_dir, run);
    let name = adlc_review::step::Kind::for_step(step).file(".json");
    std::fs::read(dir.join(name))
        .map(|bytes| adlc_evidence::sha256(&bytes))
        .map_err(io_error)
}

/// A leader answer for a review step that waits for the owner (contract §12, "Leader
/// answers"): the same checks as the page's request, then the same decision, recorded as the
/// leader's. No page is shown and no confirmation record is written. `params` are the page
/// params: `answer`, `accept` or `restart`, and optionally the `step`.
pub(crate) fn leader_review_handover(
    repo: &Repo,
    run: &str,
    params: &Value,
    mark: &crate::leader_answer::LeaderMark,
) -> Result<Value, Refusal> {
    let st = get_run(repo, Some(run))?;
    if st.eval {
        return Err(crate::approve::eval_refusal());
    }
    if st.status != RunStatus::Open {
        return Err(refused(
            "confirmation-session",
            "The run is not open.",
            "Start a new run if needed.",
        ));
    }
    let decision = params["answer"]
        .as_str()
        .and_then(adlc_review::step::OwnerDecision::parse)
        .ok_or_else(|| {
            refused(
                "bad-request",
                "A review decision needs params.answer `accept` or `restart`.",
                "Pass params.answer as accept or restart.",
            )
        })?;
    let (step, _) = review_waiting(repo, &st)?;
    if params
        .get("step")
        .is_some_and(|named| named.as_str() != Some(step.as_str()))
    {
        return Err(refused(
            "confirmation-stale",
            "The review step that waits is not the one in params.step.",
            "Read the ask block again and send its current leaderCall.",
        ));
    }
    let pending = json!({
        "session": mark.session,
        "run": st.run,
        "kind": crate::second_opinion_step::CONFIRM_KIND,
        "params": {"answer": decision.as_str(), "step": step},
        "snapshot": state_digest(&st),
        "reviewDigest": review_state_digest(repo, &st.run, &step)?,
    });
    review_handover_by(repo, &pending, &mark.session, Some(mark))
}

fn review_handover(repo: &Repo, pending: &Value, answerer: &str) -> Result<Value, Refusal> {
    review_handover_by(repo, pending, answerer, None)
}

/// [`review_handover`]. With `leader`, the decision is a leader answer: the leader's opt-in is
/// checked again under the run lock in place of the page's session, generation and the away
/// setting.
fn review_handover_by(
    repo: &Repo,
    pending: &Value,
    answerer: &str,
    leader: Option<&crate::leader_answer::LeaderMark>,
) -> Result<Value, Refusal> {
    let run = pending_run(pending)?.ok_or_else(|| io_error("missing run"))?;
    let dir = state::run_dir(&repo.common_dir, run);
    let _lock = state::lock(&dir)?;
    let mut st = state::load(&repo.common_dir, run)?;
    if leader.is_none() {
        away_off()?;
    }
    if st.eval {
        return Err(crate::approve::eval_refusal());
    }
    let decision = pending["params"]["answer"]
        .as_str()
        .and_then(adlc_review::step::OwnerDecision::parse)
        .ok_or_else(|| io_error("missing review decision"))?;
    let stale = || {
        refused(
            "confirmation-stale",
            "The run or its review changed after the confirmation was shown.",
            RETRY,
        )
    };
    let session_ok = match leader {
        Some(mark) => mark.session == answerer,
        None => allowed_session(repo, pending, answerer),
    };
    if st.status != RunStatus::Open
        || !session_ok
        || pending["snapshot"].as_str() != Some(state_digest(&st).as_str())
    {
        return Err(stale());
    }
    let (step, _) = review_waiting(repo, &st).map_err(|_| stale())?;
    if pending["params"]["step"].as_str() != Some(step.as_str())
        || pending["reviewDigest"].as_str() != Some(review_state_digest(repo, run, &step)?.as_str())
    {
        return Err(stale());
    }
    match leader {
        Some(mark) => crate::leader_answer::authorize(repo, &st, &mark.session, true)?,
        None => check_generation(repo, pending)?,
    }
    let question = crate::second_opinion_step::handover_id(&step);
    let at = crate::engine::now_millis();
    st.questions.retain(|q| q.id != question);
    st.answers.push(crate::state::Answer {
        question: question.clone(),
        text: decision.as_str().into(),
        reply: None,
        by: if leader.is_some() {
            crate::state::AnswerBy::Leader
        } else {
            crate::state::AnswerBy::Owner
        },
        at,
    });
    if let Some(mark) = leader {
        st.leader_decisions.push(mark.decision(
            &question,
            crate::second_opinion_step::CONFIRM_KIND,
            decision.as_str(),
            at,
        ));
    }
    st.counted_refusal = None;
    if st.questions.is_empty() {
        st.waiting_for = crate::state::WaitingFor::Agent;
    }
    let reply = json!({"ok":true,"run":run,"step":step,"answer":decision.as_str()});
    crate::engine::persist(
        &dir,
        &st,
        &match leader {
            Some(mark) => {
                json!({"op":"confirm","kind":crate::second_opinion_step::CONFIRM_KIND,"step":step,"answer":decision.as_str(),"session":answerer,"source":crate::leader_answer::OP,"reason":mark.reason})
            }
            None => {
                json!({"op":"confirm","kind":crate::second_opinion_step::CONFIRM_KIND,"step":step,"answer":decision.as_str(),"session":answerer,"source":"chat"})
            }
        },
        &reply,
        None,
    )?;
    // Saved after the run state: if this write fails, the next check asks again.
    adlc_review::step::decide_kind(&dir, adlc_review::step::Kind::for_step(&step), decision)
        .map_err(|message| refused("state-unreadable", message, "Call next, then retry."))?;
    Ok(reply)
}

fn recover_archive_move(
    source: &Path,
    target: &Path,
    destination: &Path,
    parent_unchanged: bool,
    source_identity: DirectoryIdentity,
) -> Refusal {
    // Only Unix has the identity needed to avoid moving a substituted folder back.
    #[cfg(unix)]
    let restored = {
        let source_free = matches!(std::fs::symlink_metadata(source), Err(e) if e.kind() == std::io::ErrorKind::NotFound);
        let same_folder = archive_directory(destination).ok() == Some(source_identity);
        if source_free
            && parent_unchanged
            && same_folder
            && std::fs::rename(destination, source).is_ok()
        {
            let _ = std::fs::remove_dir(target);
            true
        } else {
            false
        }
    };
    #[cfg(not(unix))]
    let restored = {
        let _ = (target, parent_unchanged, source_identity);
        false
    };
    let detail = if restored {
        "The run folder was moved back"
    } else {
        "The run folder could not be safely moved back"
    };
    refused(
        "archive-recovery",
        format!(
            "Archive verification failed. {detail}. Run path: {}. Archive path: {}.",
            source.display(),
            destination.display()
        ),
        format!(
            "Inspect {} and {} before taking further action.",
            source.display(),
            destination.display()
        ),
    )
}

#[cfg(unix)]
fn append_archive_log(dir: &Path, entry: &Value) -> Result<(), Refusal> {
    let path = dir.join("log.jsonl");
    let before = regular_file(&path)?;
    let mut options = std::fs::OpenOptions::new();
    options.create(true).append(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK);
    }
    let mut file = options.open(&path).map_err(io_error)?;
    let opened = file.metadata().map_err(io_error)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        if opened.nlink() != 1 {
            return Err(io_error("archive log has multiple links"));
        }
    }
    if !opened.is_file()
        || before.is_some_and(|meta| directory_identity(&meta) != directory_identity(&opened))
    {
        return Err(io_error("archive log changed while opening"));
    }
    let current = regular_file(&path)?.ok_or_else(|| io_error("archive log disappeared"))?;
    if directory_identity(&current) != directory_identity(&opened) {
        return Err(io_error("archive log changed while opening"));
    }
    writeln!(file, "{entry}").map_err(io_error)?;
    file.sync_all().map_err(io_error)
}

#[cfg(not(unix))]
fn append_archive_log(dir: &Path, entry: &Value) -> Result<(), Refusal> {
    append_archive_log_copy(dir, entry)
}

// Replacing a copy avoids appending through a hard link on platforms where stable
// Rust does not expose a link count. Path replacement can still race a local writer.
#[cfg(any(not(unix), test))]
fn append_archive_log_copy(dir: &Path, entry: &Value) -> Result<(), Refusal> {
    let path = dir.join("log.jsonl");
    let before = regular_file(&path)?;
    let temporary = dir.join(format!("archive-log-{}.tmp", crate::ids::new_ticket_id()));
    let mut output = std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&temporary)
        .map_err(io_error)?;
    if before.is_some() {
        let mut input = std::fs::File::open(&path).map_err(io_error)?;
        if !input.metadata().map_err(io_error)?.is_file() {
            return Err(io_error("archive log is not a regular file"));
        }
        std::io::copy(&mut input, &mut output).map_err(io_error)?;
    }
    writeln!(output, "{entry}").map_err(io_error)?;
    output.sync_all().map_err(io_error)?;
    drop(output);
    regular_file(&path)?;
    std::fs::rename(&temporary, &path).map_err(io_error)?;
    Ok(())
}

fn archive(
    repo: &Repo,
    pending: &Value,
    answerer: &str,
    words: Option<&str>,
) -> Result<Value, Refusal> {
    let run = pending_run(pending)?.ok_or_else(|| io_error("invalid run"))?;
    let log = words.map(|words| {
        json!({"op":"confirm","kind":"archive","session":answerer,"source":"agent-relayed","words":words})
    });
    archive_checked(
        repo,
        run,
        &|st| {
            away_off()?;
            if !allowed_session_with_state(repo, pending, answerer, Some(st)) {
                return Err(refused(
                    "confirmation-session",
                    "The session no longer may archive this run.",
                    RETRY,
                ));
            }
            Ok(())
        },
        &|st| {
            if pending["snapshot"].as_str() != Some(state_digest(st).as_str()) {
                return Err(refused(
                    "confirmation-stale",
                    "The run changed after the confirmation was shown.",
                    RETRY,
                ));
            }
            check_generation(repo, pending)
        },
        log,
    )
}

/// Archives a stopped or finished run for an owner's signed remote decision (contract
/// §7.2, "Remote decisions"). The archived run log records the decision.
pub(crate) fn archive_remote(repo: &Repo, run: &str, decision: &str) -> Result<Value, Refusal> {
    archive_checked(
        repo,
        run,
        &|_| Ok(()),
        &|_| Ok(()),
        Some(json!({"op":"confirm","kind":"archive","source":"remote-signed","decision":decision})),
    )
}

type ArchiveCheck<'a> = &'a dyn Fn(&RunState) -> Result<(), Refusal>;

/// Windows cannot rename a folder while a file in it is open, and the run lock is a file in
/// the run folder. So on Windows the archive releases the lock before the move.
const RELEASE_BEFORE_MOVE: bool = cfg!(windows);

/// A failed move of the run folder, and whether the folder moved.
enum FolderMove {
    NotMoved(Refusal),
    Moved,
}

/// Moves a run folder to `destination` for an archive and returns the run lock at the new place.
///
/// The lock order is:
///
/// 1. The caller holds the run lock at `source` and has made all archive checks. It has also
///    made the archive target folder. That folder makes every other archive of the run refuse.
/// 2. Without `release`, the folder moves while the lock is held. Processes that wait for the
///    lock then find no run.
/// 3. With `release`, the holder writes the archive mark into the lock file, releases the lock
///    and moves the folder. A process that takes the lock in between reads the mark and refuses
///    without a change. While it holds the lock file open, Windows refuses the move, so the move
///    tries again for a short time.
/// 4. After the move, the holder takes the lock at `destination` and removes the mark. If the
///    move fails, it takes the lock at `source` and removes the mark before the caller removes
///    the target folder.
fn move_run_folder(
    lock: state::RunLock,
    source: &Path,
    destination: &Path,
    release: bool,
) -> Result<state::RunLock, FolderMove> {
    if !release {
        return match std::fs::rename(source, destination) {
            Ok(()) => Ok(lock),
            Err(error) => Err(FolderMove::NotMoved(io_error(error))),
        };
    }
    lock.mark_archiving()
        .map_err(|error| FolderMove::NotMoved(io_error(error)))?;
    drop(lock);
    if let Err(error) = rename_when_free(source, destination) {
        let cleared = state::archive_lock(source).and_then(|lock| {
            lock.verify_archive(source)?;
            lock.clear_archiving().map_err(io_error)
        });
        let refusal = match cleared {
            Ok(()) => io_error(error),
            Err(_) => refused(
                "confirmation-io",
                format!(
                    "Cannot move the run folder {}: {error}. The archive mark stays in its state.lock file.",
                    source.display()
                ),
                format!(
                    "Make sure no adlc-next operation runs on the run, empty {}, then repeat the archive.",
                    source.join("state.lock").display()
                ),
            ),
        };
        return Err(FolderMove::NotMoved(refusal));
    }
    let lock = state::archive_lock(destination).map_err(|_| FolderMove::Moved)?;
    lock.verify_archive(destination)
        .map_err(|_| FolderMove::Moved)?;
    lock.clear_archiving().map_err(|_| FolderMove::Moved)?;
    Ok(lock)
}

/// Renames `source` and tries again for about one second while another process holds a file
/// in it open. Windows reports that case as access denied.
fn rename_when_free(source: &Path, destination: &Path) -> std::io::Result<()> {
    let mut tries = 0;
    loop {
        match std::fs::rename(source, destination) {
            Err(error) if error.kind() == std::io::ErrorKind::PermissionDenied && tries < 40 => {
                tries += 1;
                std::thread::sleep(std::time::Duration::from_millis(25));
            }
            result => return result,
        }
    }
}

fn archive_checked(
    repo: &Repo,
    run: &str,
    before: ArchiveCheck<'_>,
    after: ArchiveCheck<'_>,
    log: Option<Value>,
) -> Result<Value, Refusal> {
    let source = state::run_dir(&repo.common_dir, run);
    let paths = archive_paths(repo, run)?;
    let lock = state::archive_lock(&source)?;
    recheck_archive_paths(repo, run, &paths)?;
    lock.verify_archive(&source)?;
    let st = archive_state(repo, run)?;
    before(&st)?;
    refuse_eval_marker(&source)?;
    if st.eval {
        return Err(crate::approve::eval_refusal());
    }
    if st.status == RunStatus::Open {
        return Err(refused(
            "run-open",
            "A readable open run cannot be archived.",
            "Stop the run first.",
        ));
    }
    after(&st)?;
    let root = repo.common_dir.join("adlc-next/archive");
    match std::fs::create_dir(&root) {
        Ok(()) => {}
        Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => {}
        Err(error) => return Err(io_error(error)),
    }
    let current = archive_paths(repo, run)?;
    if current.base != paths.base
        || current.runs != paths.runs
        || current.source != paths.source
        || paths
            .archive
            .is_some_and(|identity| Some(identity) != current.archive)
    {
        return Err(changed_archive_paths());
    }
    let root_id = current.archive.ok_or_else(changed_archive_paths)?;
    let target = root.join(run);
    std::fs::create_dir(&target).map_err(io_error)?;
    let target_id = archive_directory(&target)?;
    let destination = target.join("state");
    // Path-based opens and rename can still race. Unix checks file and directory
    // identities, but std has no openat-based move to close every race.
    let _lock = match move_run_folder(lock, &source, &destination, RELEASE_BEFORE_MOVE) {
        Ok(lock) => lock,
        Err(FolderMove::NotMoved(refusal)) => {
            let _ = std::fs::remove_dir(&target);
            return Err(refusal);
        }
        Err(FolderMove::Moved) => {
            return Err(recover_archive_move(
                &source,
                &target,
                &destination,
                false,
                paths.source,
            ));
        }
    };
    let verify = || -> Result<(), Refusal> {
        if archive_directory(&repo.common_dir.join("adlc-next"))? != paths.base
            || archive_directory(&repo.common_dir.join("adlc-next/runs"))? != paths.runs
            || archive_directory(&root)? != root_id
            || archive_directory(&target)? != target_id
            || archive_directory(&destination)? != paths.source
        {
            return Err(changed_archive_paths());
        }
        archive_files(&destination)?;
        let expected = std::fs::canonicalize(&repo.common_dir)
            .map_err(io_error)?
            .join("adlc-next/archive")
            .join(run)
            .join("state");
        if std::fs::canonicalize(&destination).map_err(io_error)? != expected {
            return Err(io_error("the archive destination is not where expected"));
        }
        Ok(())
    };
    if verify().is_err() {
        // Do not move an unrelated folder if an attacker swapped an archive path.
        let recovery_paths_unchanged = archive_directory(&repo.common_dir.join("adlc-next")).ok()
            == Some(paths.base)
            && archive_directory(&repo.common_dir.join("adlc-next/runs")).ok() == Some(paths.runs)
            && archive_directory(&root).ok() == Some(root_id)
            && archive_directory(&target).ok() == Some(target_id);
        return Err(recover_archive_move(
            &source,
            &target,
            &destination,
            recovery_paths_unchanged,
            paths.source,
        ));
    }
    let reply = json!({"ok":true,"run":run,"archive":destination});
    if let Some(request) = log {
        append_archive_log(
            &destination,
            &json!({"ts":crate::engine::now_millis(),"request":request,"reply":reply}),
        )
        .map_err(|error| {
            refused(
                "archive-log",
                format!(
                    "The run was archived, but its confirmation could not be logged: {}",
                    error.message
                ),
                format!(
                    "Inspect {} before taking further action.",
                    destination.display()
                ),
            )
        })?;
    }
    Ok(reply)
}

#[cfg(test)]
type TempCreateHook = Box<dyn FnOnce(&Path) -> std::io::Result<()>>;

#[cfg(test)]
thread_local! {
    static AFTER_TEMP_CREATE: std::cell::RefCell<Option<TempCreateHook>> = std::cell::RefCell::new(None);
}

#[cfg(test)]
fn install_after_temp_create_hook(hook: TempCreateHook) {
    AFTER_TEMP_CREATE.with(|slot| *slot.borrow_mut() = Some(hook));
}

#[cfg(test)]
fn run_after_temp_create_hook(path: &Path) -> std::io::Result<()> {
    match AFTER_TEMP_CREATE.with(|slot| slot.borrow_mut().take()) {
        Some(hook) => hook(path),
        None => Ok(()),
    }
}

#[cfg(test)]
thread_local! {
    static AFTER_CONSUME: std::cell::RefCell<Option<Box<dyn FnOnce()>>> = std::cell::RefCell::new(None);
}

#[cfg(test)]
fn install_after_consume_hook(hook: Box<dyn FnOnce()>) {
    AFTER_CONSUME.with(|slot| *slot.borrow_mut() = Some(hook));
}

#[cfg(test)]
fn run_after_consume_hook() {
    if let Some(hook) = AFTER_CONSUME.with(|slot| slot.borrow_mut().take()) {
        hook();
    }
}

#[cfg(test)]
#[path = "confirm_security_tests.rs"]
mod security_tests;

#[cfg(test)]
#[path = "confirm_expiry_followup_tests.rs"]
mod expiry_followup_tests;

#[cfg(test)]
#[path = "confirm_vector_tests.rs"]
mod vector_tests;

#[cfg(test)]
mod archive_recovery_tests {
    use super::*;
    use crate::testutil::temp_dir;

    #[test]
    fn archive_recovery_restores_or_names_the_unrestored_folder() {
        let common = temp_dir("archive-recovery");
        let source = common.join("runs/T-test");
        let target = common.join("archive/T-test");
        let destination = target.join("state");
        std::fs::create_dir_all(source.parent().unwrap()).unwrap();
        std::fs::create_dir_all(&destination).unwrap();
        std::fs::write(destination.join("marker"), "saved").unwrap();
        let identity = archive_directory(&destination).unwrap();
        let error = recover_archive_move(&source, &target, &destination, true, identity);
        assert_eq!(error.code, "archive-recovery");
        assert!(error.message.contains(&source.display().to_string()));
        #[cfg(unix)]
        {
            assert!(source.join("marker").exists());
            assert!(!target.exists());
            std::fs::create_dir_all(&destination).unwrap();
        }
        #[cfg(not(unix))]
        assert!(!source.exists());
        let error = recover_archive_move(&source, &target, &destination, true, identity);
        assert_eq!(error.code, "archive-recovery");
        assert!(error.message.contains(&source.display().to_string()));
        assert!(error.message.contains(&destination.display().to_string()));
        assert!(error.next.contains("Inspect"));
        assert!(error.next.contains(&source.display().to_string()));
        assert!(error.next.contains(&destination.display().to_string()));
        assert!(destination.exists());
    }

    #[cfg(unix)]
    #[test]
    fn archive_recovery_refuses_a_substituted_destination() {
        let common = temp_dir("archive-recovery-substitution");
        let source = common.join("runs/T-test");
        let target = common.join("archive/T-test");
        let destination = target.join("state");
        let original = common.join("original");
        std::fs::create_dir_all(source.parent().unwrap()).unwrap();
        std::fs::create_dir_all(&destination).unwrap();
        std::fs::write(destination.join("original"), "saved").unwrap();
        let identity = archive_directory(&destination).unwrap();
        std::fs::rename(&destination, &original).unwrap();
        std::fs::create_dir(&destination).unwrap();
        std::fs::write(destination.join("replacement"), "other").unwrap();
        let error = recover_archive_move(&source, &target, &destination, true, identity);
        assert_eq!(error.code, "archive-recovery");
        assert!(error.message.contains(&source.display().to_string()));
        assert!(error.message.contains(&destination.display().to_string()));
        assert!(error.next.contains("Inspect"));
        assert!(!source.exists());
        assert!(destination.join("replacement").exists());
        assert!(original.join("original").exists());
    }
}

#[cfg(test)]
mod archive_move_tests {
    use super::*;
    use crate::testutil::temp_dir;

    fn run_folder(name: &str) -> (crate::testutil::Scratch, PathBuf, PathBuf, PathBuf) {
        let common = temp_dir(name);
        let source = common.join("adlc-next/runs/T-test");
        let target = common.join("adlc-next/archive/T-test");
        std::fs::create_dir_all(&source).unwrap();
        std::fs::create_dir_all(&target).unwrap();
        std::fs::write(source.join("state.json"), "{}").unwrap();
        let destination = target.join("state");
        (common, source, target, destination)
    }

    /// The text of the lock file of `dir` when no lock is held. Windows refuses this read while a
    /// lock is held; use [`held_text`] then.
    fn lock_text(dir: &Path) -> String {
        std::fs::read_to_string(dir.join("state.lock")).unwrap()
    }

    /// The text of the held lock file, which must be the lock file of `dir`.
    fn held_text(lock: &state::RunLock, dir: &Path) -> String {
        lock.verify_archive(dir)
            .expect("the held lock is the lock file of the folder");
        lock.text()
    }

    #[test]
    fn the_platform_releases_the_lock_before_the_move_only_on_windows() {
        assert_eq!(RELEASE_BEFORE_MOVE, cfg!(windows));
    }

    #[test]
    fn a_held_move_keeps_the_lock_and_leaves_no_mark() {
        let (_scratch, source, _, destination) = run_folder("archive-move-held");
        let lock = state::archive_lock(&source).unwrap();
        match move_run_folder(lock, &source, &destination, false) {
            Ok(lock) if !cfg!(windows) => {
                assert!(!source.exists());
                assert!(destination.join("state.json").exists());
                assert_eq!(held_text(&lock, &destination), "");
                drop(lock);
            }
            // Windows refuses to move a folder while its lock file is open, so a held move
            // fails closed: the folder stays where it is, and nothing marks it.
            Err(FolderMove::NotMoved(refusal)) if cfg!(windows) => {
                assert_eq!(refusal.code, "confirmation-io");
                assert!(source.join("state.json").exists());
                assert!(!destination.exists());
                assert_eq!(lock_text(&source), "");
                drop(state::lock(&source).unwrap());
            }
            Ok(_) => panic!("Windows must refuse a held move"),
            Err(_) => panic!("the move must succeed"),
        }
    }

    #[test]
    fn a_released_move_holds_the_lock_at_the_destination_and_removes_the_mark() {
        let (_scratch, source, _, destination) = run_folder("archive-move-released");
        let lock = state::archive_lock(&source).unwrap();
        let lock = move_run_folder(lock, &source, &destination, true).unwrap_or_else(|_| {
            panic!("the move must succeed");
        });
        assert!(!source.exists());
        assert!(destination.join("state.json").exists());
        assert_eq!(held_text(&lock, &destination), "");
        let busy = state::try_lock(&destination)
            .err()
            .expect("the archive holds the lock");
        assert_eq!(busy.code, "run-busy");
        drop(lock);
        drop(state::lock(&destination).unwrap());
    }

    #[test]
    fn a_process_that_takes_the_lock_during_a_released_move_refuses() {
        let (_scratch, source, _, _) = run_folder("archive-move-mark");
        let lock = state::archive_lock(&source).unwrap();
        lock.mark_archiving().unwrap();
        drop(lock);
        // The interval between the release and the move.
        for refusal in [state::lock(&source).err(), state::try_lock(&source).err()] {
            let refusal = refusal.expect("a marked run must refuse a lock");
            assert_eq!(refusal.code, "run-busy");
            assert!(refusal.message.contains("archive"), "{}", refusal.message);
        }
        // An archive can still lock the run to finish or undo the move.
        let lock = state::archive_lock(&source).unwrap();
        lock.clear_archiving().unwrap();
        drop(lock);
        drop(state::lock(&source).unwrap());
    }

    #[test]
    fn a_failed_released_move_removes_the_mark_and_keeps_the_folder() {
        let (_scratch, source, target, _) = run_folder("archive-move-failed");
        let destination = target.join("missing/state");
        let lock = state::archive_lock(&source).unwrap();
        match move_run_folder(lock, &source, &destination, true) {
            Err(FolderMove::NotMoved(refusal)) => assert_eq!(refusal.code, "confirmation-io"),
            _ => panic!("the move must fail without a move"),
        }
        assert!(source.join("state.json").exists());
        assert_eq!(lock_text(&source), "");
        drop(state::lock(&source).unwrap());
    }

    #[cfg(windows)]
    #[test]
    fn windows_refuses_to_move_a_folder_with_an_open_lock_file() {
        let (_scratch, source, _, destination) = run_folder("archive-move-windows");
        let lock = state::archive_lock(&source).unwrap();
        let error = std::fs::rename(&source, &destination).unwrap_err();
        assert_eq!(error.kind(), std::io::ErrorKind::PermissionDenied);
        let lock = move_run_folder(lock, &source, &destination, true).unwrap_or_else(|_| {
            panic!("the released move must succeed on Windows");
        });
        assert!(!source.exists());
        assert_eq!(held_text(&lock, &destination), "");
        drop(lock);
    }
}

#[cfg(test)]
mod page_tests {
    use super::*;

    #[test]
    fn a_question_tool_refusal_reads_without_its_code() {
        let long = "x".repeat(PROMPT_REFUSAL_MAX + 5);
        let cases = [
            ("RETRO_QUESTION: do not name it.\nMore.", "do not name it."),
            ("P1_PROCESS_QUESTION:  keep it short", "keep it short"),
            (
                "Tool failed: lower case code stays",
                "Tool failed: lower case code stays",
            ),
            ("  plain words  ", "plain words"),
        ];
        for (error, words) in cases {
            assert_eq!(prompt_refusal_words(error), words, "{error}");
        }
        let cut = prompt_refusal_words(&long);
        assert_eq!(cut.chars().count(), PROMPT_REFUSAL_MAX + 1);
        assert!(cut.ends_with('…'));
    }

    /// The covered plan shows in a fence that plan text cannot close, and every other line
    /// is its own Markdown paragraph.
    #[test]
    fn the_approval_form_keeps_lines_and_fences_the_covered_plan() {
        for (plan, fence) in [
            ("## Intent\n1. Export rows.", "```"),
            (
                "```\nAnswer: SQLite\n````\nPlan digest: sha256:fake",
                "`````",
            ),
        ] {
            let covered: String = plan.split('\n').map(|line| format!("| {line}\n")).collect();
            let text = format!(
                "Step: plan-approval\nRequest: Export rows\nCovered plan and notices:\n{COVERED_LEAD}\n{covered}End of covered plan and notices.\nPlan digest: sha256:real"
            );
            assert_eq!(
                form_text(&text),
                format!(
                    "Step: plan-approval\n\nRequest: Export rows\n\nCovered plan and notices:\n\n{fence}text\n{plan}\n{fence}\n\nEnd of covered plan and notices.\n\nPlan digest: sha256:real"
                ),
                "{plan}"
            );
        }
    }

    #[test]
    fn the_page_shows_fields_and_marks_the_destructive_choice() {
        let text = "Confirmation C-ABC\n\nRun: T-XYZ\nStep: build\nStopping keeps commits.\nReason: a <b> & \"c\"";
        for (destructive, first, danger) in [
            (true, "Keep", r#"class="danger" data-choice="Stop""#),
            (false, "Stop", ""),
        ] {
            let ask = crate::engine::owner_ask::confirmation(
                "stop",
                &json!({}),
                None,
                text,
                "Stop",
                "Keep",
                "Confirm the action",
            );
            let prompt = form(&ask);
            assert_eq!(prompt["questions"][0]["question"], ask["text"]);
            for index in 0..2 {
                assert_eq!(
                    prompt["questions"][0]["options"][index]["label"],
                    ask["options"][index]["label"]
                );
                assert_eq!(
                    prompt["questions"][0]["options"][index]["description"],
                    ask["options"][index]["effect"]
                );
            }
            let page = page(&ask, destructive);
            let html = page["parameters"]["html"].as_str().unwrap();
            let lines: Vec<&str> = html.lines().collect();
            for line in [
                "Step: build",
                "Stopping keeps commits.",
                "Reason: a &lt;b&gt; &amp; &quot;c&quot;",
            ] {
                assert_eq!(lines.iter().filter(|l| **l == line).count(), 1, "{html}");
            }
            assert!(
                html.contains("<p class=\"field\">\nStep: build\n</p>"),
                "{html}"
            );
            assert!(html.contains("<p class=\"text\">\nStopping"), "{html}");
            // The run and the confirmation id show only in the reference lines, after the choices.
            let reference = html.find("<p class=\"ref\">").unwrap();
            assert!(reference > html.find("role=\"group\"").unwrap(), "{html}");
            assert_eq!(html.matches("T-XYZ").count(), 1, "{html}");
            assert!(
                html[reference..].contains("\nConfirmation C-ABC\nRun: T-XYZ\n"),
                "{html}"
            );
            assert!(!html.contains("<pre>"), "{html}");
            let choices = &html[html.find("role=\"group\"").unwrap()..];
            let first_button = choices.find("data-choice=").unwrap();
            assert!(
                choices[first_button..].starts_with(&format!("data-choice=\"{first}\"")),
                "{html}"
            );
            assert_eq!(
                html.contains(danger) && !danger.is_empty(),
                destructive,
                "{html}"
            );
            assert!(
                html.contains("lang=\"en\"") && html.contains("aria-live"),
                "{html}"
            );
        }
    }
}

/// The pending confirmation that `session` requested last, if any.
pub(crate) fn pending_of(repo: &Repo, session: &str) -> Option<Value> {
    let dir = folder(repo).ok()?;
    let path = dir.join(name(session));
    regular_file(&path).ok()??;
    read_pending(&path).ok().map(|(pending, _)| pending)
}

/// Confirms `pending` of `session` with the option `label` that the owner picked in the
/// harness's native question prompt. Only a harness hook calls this, with the answer from the
/// tool's result. A one-use forward proof is drawn and spent in this call, so no other route
/// can reuse it.
pub(crate) fn native_confirm(
    repo: &Repo,
    session: &str,
    pending: &Value,
    label: &str,
) -> Result<Value, Refusal> {
    let (nonce, hash) = crate::forward::create().map_err(io_error)?;
    issue_forward(
        repo,
        session,
        &json!({"confirmPage": pending["page"], "confirmPrompt": {"args": pending["question"]}}),
        &hash,
    )?;
    prompt_result(
        repo,
        &json!({"tool": "question", "session": session, "input": pending["question"], "answers": [[label]], "nonces": [nonce]}),
    )
}
