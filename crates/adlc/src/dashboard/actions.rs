//! The live actions of the dashboard: stop, delete, message, new request, export and resume.
//! The terminal view and the web view call the same functions, so both act the same way.
use super::{Row, export, opencode};
use std::path::{Path, PathBuf};

/// The owner already answered the dashboard's own question.
struct AnsweredInView;
impl crate::stop::Confirm for AnsweredInView {
    fn confirm(&mut self, _text: &str) -> bool {
        true
    }
}
impl crate::resume::Confirm for AnsweredInView {
    fn confirm(&mut self, _text: &str) -> bool {
        true
    }
}

fn repo_of(row: &Row) -> crate::git::Repo {
    crate::git::Repo {
        top: row.folder.clone().unwrap_or_else(|| row.common_dir.clone()),
        common_dir: row.common_dir.clone(),
        branch: row.branch.clone(),
    }
}

pub fn stop_one(row: &Row, eval: Option<&crate::eval::EvalMode>) -> Result<(), String> {
    crate::stop::stop_from_dashboard(&repo_of(row), &row.run, &mut AnsweredInView, eval)
        .map(|_| ())
        .map_err(|error| format!("{} {}", error.message, error.next))
}

fn stop(row: &Row, eval: Option<&crate::eval::EvalMode>) -> String {
    match stop_one(row, eval) {
        Ok(()) => format!(
            "Stopped the run on {}.",
            row.branch.as_deref().unwrap_or("(detached)")
        ),
        Err(error) => error,
    }
}

/// Stop each run in order. One result line names the stopped runs and the first failure.
pub fn stop_all(rows: &[Row], eval: Option<&crate::eval::EvalMode>) -> String {
    if let [row] = rows {
        return stop(row, eval);
    }
    let mut stopped = vec![];
    let mut failed = vec![];
    for row in rows {
        match stop_one(row, eval) {
            Ok(()) => stopped.push(row.branch.as_deref().unwrap_or("(detached)")),
            Err(error) => failed.push(format!("#{}: {error}", row.n)),
        }
    }
    let mut message = format!("Stopped {} of {} runs", stopped.len(), rows.len());
    if !stopped.is_empty() {
        message.push_str(&format!(": {}", stopped.join(", ")));
    }
    message.push('.');
    if let Some(first) = failed.first() {
        message.push_str(&format!(" {first}"));
    }
    message
}

fn delete_one(row: &Row, eval: Option<&crate::eval::EvalMode>) -> Result<(), String> {
    let open = match crate::state::load(&row.common_dir, &row.run) {
        Ok(st) => st.status == crate::state::RunStatus::Open,
        Err(error) if error.code == "unknown-run" => false,
        Err(error) => return Err(format!("{} {}", error.message, error.next)),
    };
    if open {
        stop_one(row, eval)?;
    }
    super::delete_run(row).map_err(|error| format!("{} {}", error.message, error.next))
}

/// Stop and delete each run in order. Returns the deleted rows and each failure with its row.
pub fn delete_each<'a>(
    rows: &'a [Row],
    eval: Option<&crate::eval::EvalMode>,
) -> (Vec<&'a Row>, Vec<(&'a Row, String)>) {
    let mut deleted = vec![];
    let mut failed = vec![];
    for row in rows {
        match delete_one(row, eval) {
            Ok(()) => deleted.push(row),
            Err(error) => failed.push((row, error)),
        }
    }
    (deleted, failed)
}

/// Stop and delete each run in order. One result line names the deleted runs and the first
/// failure.
pub fn delete_all(rows: &[Row], eval: Option<&crate::eval::EvalMode>) -> String {
    let (deleted, failed) = delete_each(rows, eval);
    let deleted: Vec<String> = deleted.iter().map(|row| format!("#{}", row.n)).collect();
    let failed: Vec<String> = failed
        .iter()
        .map(|(row, error)| format!("#{}: {error}", row.n))
        .collect();
    let mut message = match deleted.as_slice() {
        [] => String::new(),
        [one] => format!("Deleted run {one}."),
        many => format!("Deleted {} runs ({}).", many.len(), many.join(", ")),
    };
    if let Some(first) = failed.first() {
        if message.is_empty() {
            message.push_str("Deleted nothing. ");
        } else {
            message.push(' ');
        }
        message.push_str(&format!("Not deleted: {first}"));
    }
    message
}

/// Send `text` to each run's OpenCode session. One result line names where it went.
pub fn message_all(rows: &[Row], text: &str, skipped: &[String]) -> String {
    let mut sent = vec![];
    let mut failed = vec![];
    match opencode::server() {
        None => failed.push("no OpenCode server answers. Start OpenCode, then try again".into()),
        Some(mut server) => {
            for row in rows {
                server.renew();
                match server.prompt(&row.session.open, text) {
                    Ok(()) => sent.push(format!("#{}", row.n)),
                    Err(error) => failed.push(format!("#{}: {error}", row.n)),
                }
            }
        }
    }
    let mut message = if sent.is_empty() {
        "Sent no message".to_owned()
    } else {
        format!("Sent to {}", sent.join(", "))
    };
    if !skipped.is_empty() {
        message.push_str(&format!(". Skipped {}", skipped.join(", ")));
    }
    if let Some(first) = failed.first() {
        message.push_str(&format!(". Not sent: {first}"));
    }
    message.push('.');
    message
}

/// Write each export. One result line names the saved files and the first failure.
pub fn export_all(files: &[(Row, PathBuf)], overwrite: bool, skipped: &[String]) -> String {
    let home = export::home();
    let mut saved = vec![];
    let mut size = 0;
    let mut failed = vec![];
    for (row, path) in files {
        match export::content(row).and_then(|value| export::write(path, &value, overwrite)) {
            Ok(bytes) => {
                size += bytes;
                saved.push(path.clone());
            }
            Err(error) => failed.push(format!("#{}: {error}", row.n)),
        }
    }
    let mut message = match saved.as_slice() {
        [] => "Saved no file".to_owned(),
        [one] => format!(
            "Saved {} ({})",
            export::shown_path(one, home.as_deref()),
            export::size_text(size)
        ),
        many => format!(
            "Saved {} files to {} ({})",
            many.len(),
            many[0]
                .parent()
                .map(|folder| export::folder_text(folder, home.as_deref()))
                .unwrap_or_default(),
            export::size_text(size)
        ),
    };
    if !skipped.is_empty() {
        message.push_str(&format!(". Skipped {}", skipped.join(", ")));
    }
    if let Some(first) = failed.first() {
        message.push_str(&format!(". Not saved: {first}"));
    }
    message.push('.');
    message
}

/// The repository's main checkout, updated to the latest origin default branch when it can.
pub fn fresh_main_checkout(common_dir: &Path) -> Result<PathBuf, String> {
    let folder = super::worktrees(common_dir)
        .into_iter()
        .next()
        .map(|(path, _)| path)
        .ok_or("the repository has no checkout on this computer")?;
    // Best effort: a different branch, uncommitted changes or a failed update keep the
    // checkout as it is, and the new session still starts there.
    let _ = crate::worktree::update_main_branch(&folder);
    Ok(folder)
}

/// Start a new OpenCode session in the repository's main checkout and run `/adlc-next <text>`
/// in it. Returns the session id and its folder.
pub fn start_request(common_dir: &Path, text: &str) -> Result<(String, PathBuf), String> {
    let folder = fresh_main_checkout(common_dir)?;
    let mut server =
        opencode::server().ok_or("no OpenCode server answers. Start OpenCode, then try again")?;
    server.renew();
    let id = server.start_request(&folder, text)?;
    Ok((id, folder))
}

/// Resume the stopped run of `row` after the owner confirmed it on the dashboard's own page.
pub fn resume_confirmed(row: &Row) -> Result<(), String> {
    if row.folder.is_none() {
        return Err(format!(
            "Run #{} has no checkout of its branch on this computer. Check out {} and run adlc-next resume there.",
            row.n,
            row.branch.as_deref().unwrap_or("its branch")
        ));
    }
    let table = crate::cli_support::step_table()
        .map_err(|error| format!("{} {}", error.message, error.next))?;
    crate::resume::resume_from(
        &repo_of(row),
        &table,
        Some(&row.run),
        &mut AnsweredInView,
        crate::resume::Source::Dashboard,
    )
    .map(|_| ())
    .map_err(|error| format!("{} {}", error.message, error.next))
}
