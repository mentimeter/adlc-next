//! The Claude Code launch environment (contract §8, "Launch grants", and §12, "Run grants").
//!
//! Under Claude Code, the agent's own shell starts the core. That shell's environment is
//! Claude Code's environment plus the lines of `CLAUDE_ENV_FILE`, which the agent can write.
//! So the core trusts `ADLC_NEXT_GRANT` and `ADLC_NEXT_EVAL` only when the session-start
//! hook saw the same values. The hook runs in Claude Code's own process environment, which
//! is the launch environment. It records a digest of each value per session, in core state.
//! The record also holds the route variables ([`crate::routes`]), and the core uses them only
//! when they match it.

use crate::{git::Repo, refusal::Refusal};
use adlc_paths::decide::{Decision, StepContext, decide};
use serde_json::{Value, json};
use std::ffi::OsStr;
use std::path::{Path, PathBuf};

/// The schema of a session-start record.
const SCHEMA: &str = "adlc.claude-code-launch/1";

/// The core-state folder, below `<git common dir>/adlc-next`, that holds the records.
const FOLDER: &str = "claude-code";

/// A record is a few short fields; a larger file is not one of ours.
const MAX_BYTES: u64 = 8 * 1024;

/// The variables that only the launch environment may set. Persisting any of them in the
/// shell environment file or a shell startup file changes what a later core process reads.
/// The route variables of [`crate::routes::VARIABLES`] are here too, except the home folder
/// and the curl program, which is not a variable. Names are upper case: the scan reads text
/// in upper case, so `https_proxy` counts as `HTTPS_PROXY`.
pub const VARIABLES: &[&str] = &[
    crate::grant::VARIABLE,
    "ADLC_NEXT_EVAL",
    crate::claude_code::SESSION_ENV,
    crate::claude_code::HARNESS_ENV,
    crate::claude_code::PROJECT_ENV,
    "ADLC_CURL",
    "HTTPS_PROXY",
    "ALL_PROXY",
    "NO_PROXY",
    "CURL_CA_BUNDLE",
    "SSL_CERT_FILE",
    "SSL_CERT_DIR",
    "ADLC_AI_GATEWAY_URL",
    "AI_GATEWAY_API_KEY",
    "ADLC_JUDGE_URL",
    "ADLC_JUDGE_MODEL",
    "ADLC_JUDGE_API_KEY",
    "ADLC_NEXT_GH",
    "GH_HOST",
    "GH_CONFIG_DIR",
    "XDG_CONFIG_HOME",
    "GITHUB_API_URL",
    "GH_TOKEN",
    "GITHUB_TOKEN",
    "GH_ENTERPRISE_TOKEN",
    "GITHUB_ENTERPRISE_TOKEN",
    "ADLC_NEXT_STEP_TABLE",
    "ADLC_NEXT_SETTINGS",
    "ADLC_NEXT_REPOS",
    "ADLC_NEXT_CARGO_TEST_WRAPPER",
    "ADLC_NEXT_NOTIFIER",
];

/// `<git common dir>/adlc-next/claude-code`.
pub fn records_dir(common_dir: &Path) -> PathBuf {
    common_dir.join("adlc-next").join(FOLDER)
}

/// Records the values of this process's environment for `session`. Only the session-start
/// hook calls it: Claude Code starts the hook with its own launch environment.
/// `project` is the real top-level folder of the project's repository.
/// `transcript` is the hook input's `transcript_path`, kept only when it has the shape of the
/// transcript of `session` ([`crate::claude_code::transcript::check_path`]).
pub fn record_from_env(
    common_dir: &Path,
    session: &str,
    project: &Path,
    transcript: Option<&Path>,
) -> std::io::Result<()> {
    let grant = std::env::var_os(crate::grant::VARIABLE);
    let eval = crate::eval::process_env();
    let env_file = std::env::var_os("CLAUDE_ENV_FILE").map(PathBuf::from);
    record(
        common_dir,
        session,
        &Launch {
            grant: grant.as_deref(),
            eval: eval.as_deref(),
            env_file: env_file.as_deref(),
            routes: crate::routes::from_env(),
            project: Some(project),
            transcript: transcript
                .filter(|path| crate::claude_code::transcript::check_path(path, session).is_ok()),
        },
    )
}

/// Session ids are free text, so the file name is the id in hex.
fn record_file(common_dir: &Path, session: &str) -> PathBuf {
    let name: String = session.bytes().map(|b| format!("{b:02x}")).collect();
    records_dir(common_dir).join(format!("{name}.json"))
}

fn digest(value: Option<&OsStr>) -> Value {
    match value.filter(|value| !value.is_empty()) {
        Some(value) => json!(format!(
            "sha256:{}",
            adlc_evidence::sha256(value.as_encoded_bytes())
        )),
        None => Value::Null,
    }
}

/// What the session-start hook saw in its own process environment.
pub struct Launch<'a> {
    pub grant: Option<&'a OsStr>,
    pub eval: Option<&'a OsStr>,
    pub env_file: Option<&'a Path>,
    /// The route variables, as [`crate::routes::snapshot`] holds them.
    pub routes: crate::routes::Snapshot,
    /// The real top-level folder of the project's repository, which the hook names in
    /// [`crate::claude_code::PROJECT_ENV`].
    pub project: Option<&'a Path>,
    /// The session's transcript, which Claude Code names in the hook input. `start` and
    /// `next` read the session model from it ([`crate::claude_code::transcript`]).
    pub transcript: Option<&'a Path>,
}

/// Records what the session-start hook of `session` saw. A later record replaces an
/// earlier one, so a resumed session holds the values of its latest launch.
pub fn record(common_dir: &Path, session: &str, launch: &Launch<'_>) -> std::io::Result<()> {
    let dir = records_dir(common_dir);
    std::fs::create_dir_all(&dir)?;
    let body = json!({
        "schema": SCHEMA,
        "grant": digest(launch.grant),
        "eval": digest(launch.eval),
        "envFile": launch.env_file.and_then(Path::to_str),
        "routes": launch.routes,
        "harness": crate::claude_code::HARNESS,
        "project": launch.project.and_then(Path::to_str),
        "transcript": launch.transcript.and_then(Path::to_str),
    });
    let path = record_file(common_dir, session);
    adlc_evidence::write_atomic(&path, body.to_string().as_bytes())
}

/// The record of `session`. `Ok(None)` means the hook never recorded this session. A
/// record that is not a regular file, is too large or is not valid is an error.
pub(crate) fn read_record(common_dir: &Path, session: &str) -> Result<Option<Value>, String> {
    let path = record_file(common_dir, session);
    let meta = match std::fs::symlink_metadata(&path) {
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(format!("cannot read {}: {error}", path.display())),
        Ok(meta) => meta,
    };
    if !meta.file_type().is_file() || meta.len() > MAX_BYTES {
        return Err(format!("{} is not a session-start record", path.display()));
    }
    let bytes = std::fs::read(&path).map_err(|e| format!("cannot read {}: {e}", path.display()))?;
    let record: Value = serde_json::from_slice(&bytes)
        .map_err(|_| format!("{} is not valid JSON", path.display()))?;
    let field_ok = |key: &str| {
        record[key].is_null()
            || record[key]
                .as_str()
                .is_some_and(|text| text.starts_with("sha256:"))
    };
    // A record from an older core has no `routes`. It still holds the grant and eval digests.
    let routes_ok = record.get("routes").is_none_or(crate::routes::valid);
    // A record from an older core has no `harness`, `project` or `transcript`.
    let text_ok = |key: &str| record[key].is_null() || record[key].is_string();
    if record["schema"] != SCHEMA
        || !field_ok("grant")
        || !field_ok("eval")
        || !routes_ok
        || !text_ok("harness")
        || !text_ok("project")
        || !text_ok("transcript")
    {
        return Err(format!("{} is not a session-start record", path.display()));
    }
    Ok(Some(record))
}

/// The session whose session-start record covers a call of `adlc-next mcp` for `session`,
/// or a refusal. The record is the proof that Claude Code started that session with the hooks
/// in place. A subagent's child session `<session_id>:<agent_id>` has no record of its own: the
/// record of `<session_id>` covers it, because the subagent runs in that Claude Code process.
pub fn require_record(common_dir: Option<&Path>, session: &str) -> Result<String, Refusal> {
    let refuse = |why: String| {
        Refusal::new(
            "launch-environment",
            format!(
                "The adlc_next tool runs only for a Claude Code session that the session-start hook recorded. {why}"
            ),
            "Check that `session` is the id that the adlc-next session context names. If it is, ask the person to run adlc-next doctor and restart Claude Code.",
        )
    };
    let Some(common_dir) = common_dir else {
        return Err(refuse(
            "There is no Git repository here, so no session-start record can exist.".into(),
        ));
    };
    let parent = session
        .rsplit_once(':')
        .map(|(parent, _)| parent)
        .filter(|parent| !parent.is_empty());
    for candidate in std::iter::once(session).chain(parent) {
        match read_record(common_dir, candidate) {
            Ok(Some(_)) => return Ok(candidate.to_string()),
            Ok(None) => {}
            Err(error) => {
                return Err(refuse(format!(
                    "The session-start record of session `{candidate}` is unusable: {error}."
                )));
            }
        }
    }
    Err(refuse(format!(
        "The session-start hook did not record session `{session}`."
    )))
}

/// The Claude Code files that set its hooks, its MCP servers and its launch environment:
/// every settings file, `.claude.json` in `CLAUDE_CONFIG_DIR` and in the home folder, and
/// `.mcp.json` of each project folder.
pub fn claude_config_files(
    get: impl Fn(&str) -> Option<String>,
    projects: &[&Path],
) -> Vec<PathBuf> {
    let mut files = Vec::new();
    for project in projects {
        files.extend(crate::claude_code::settings_files(&get, Some(project)));
        files.push(project.join(".mcp.json"));
    }
    if projects.is_empty() {
        files.extend(crate::claude_code::settings_files(&get, None));
    }
    let user = |name: &str| {
        get(name)
            .filter(|value| !value.is_empty())
            .map(PathBuf::from)
    };
    for dir in [
        user("CLAUDE_CONFIG_DIR"),
        user("HOME").or_else(|| user("USERPROFILE")),
    ]
    .into_iter()
    .flatten()
    {
        files.push(dir.join(".claude.json"));
        files.push(dir.join(".claude").join("settings.local.json"));
    }
    let mut unique = Vec::new();
    for file in files {
        if file.is_absolute() && !unique.contains(&file) {
            unique.push(file);
        }
    }
    unique
}

/// Denies a tool call that names a write to a Claude Code config file, with or without an
/// open run. An agent could otherwise rewire the hooks or the `adlc-next` MCP server.
pub(crate) fn claude_config_write_denial(
    root: &Path,
    files: &[PathBuf],
    tool: &str,
    args: &Value,
) -> Option<Decision> {
    files
        .iter()
        .any(|file| {
            matches!(
                adlc_paths::decide::protected_file_write(root, file, tool, args),
                Some(adlc_paths::decide::ProtectedWrite::Named)
            )
        })
        .then(|| Decision::Deny {
            reason: "Agents must not write Claude Code's settings or MCP server config. These files set the hooks and the adlc-next MCP server that guard the session.".into(),
            next: "Leave the file as it is. Ask the person to change it outside the agent, then restart Claude Code.".into(),
        })
}

/// The files and folders of the installed adapters and the OpenCode config that loads them.
/// The files are `commands/adlc-next.md` in each Claude Code folder, and `opencode.json`,
/// `opencode.jsonc` and `config.json` in each OpenCode config folder, in each project folder
/// and in its `.opencode` folder, and the file in `OPENCODE_CONFIG`. The folders are
/// `adlc-next` in each Claude Code folder, which holds the installed hook script, and the
/// plugin folders `plugins` and `plugin` of each OpenCode config folder and of `.opencode`
/// in each project folder. OpenCode loads every plugin there.
pub fn adapter_paths(
    get: impl Fn(&str) -> Option<String>,
    projects: &[&Path],
) -> (Vec<PathBuf>, Vec<PathBuf>) {
    let user = |name: &str| {
        get(name)
            .filter(|value| !value.is_empty())
            .map(PathBuf::from)
    };
    let home = user("HOME");
    let profile = user("USERPROFILE");
    let claude_dirs = [user("CLAUDE_CONFIG_DIR")]
        .into_iter()
        .chain([&home, &profile].map(|dir| dir.as_ref().map(|dir| dir.join(".claude"))))
        .flatten();
    let opencode_dirs: Vec<PathBuf> = [
        user("OPENCODE_CONFIG_DIR"),
        user("XDG_CONFIG_HOME").map(|dir| dir.join("opencode")),
    ]
    .into_iter()
    .chain([&home, &profile].map(|dir| dir.as_ref().map(|dir| dir.join(".config/opencode"))))
    .flatten()
    .chain(projects.iter().map(|project| project.join(".opencode")))
    .collect();
    let mut files = Vec::new();
    let mut folders = Vec::new();
    for dir in claude_dirs {
        files.push(dir.join("commands").join("adlc-next.md"));
        folders.push(dir.join("adlc-next"));
    }
    for dir in &opencode_dirs {
        for name in ["opencode.json", "opencode.jsonc", "config.json"] {
            files.push(dir.join(name));
        }
        for name in ["plugins", "plugin"] {
            folders.push(dir.join(name));
        }
    }
    for project in projects {
        for name in ["opencode.json", "opencode.jsonc"] {
            files.push(project.join(name));
        }
    }
    files.extend(user("OPENCODE_CONFIG"));
    let unique = |paths: Vec<PathBuf>| {
        let mut unique = Vec::new();
        for path in paths {
            if path.is_absolute() && !unique.contains(&path) {
                unique.push(path);
            }
        }
        unique
    };
    (unique(files), unique(folders))
}

/// Denies a tool call that names a write to an adapter file, below an adapter folder, or to
/// a folder that holds one, with or without an open run. An agent could otherwise replace
/// the hook script, the plugin or the core binary that it runs, or the config that loads it.
/// A shell line whose write target the guard cannot resolve, such as `$DEST`, is denied too.
/// `home` is the folder that `~` and `$HOME` name in a shell line.
pub(crate) fn adapter_write_denial(
    root: &Path,
    home: Option<&Path>,
    files: &[PathBuf],
    folders: &[PathBuf],
    tool: &str,
    args: &Value,
) -> Option<Decision> {
    use adlc_paths::decide::{
        ProtectedWrite, protected_file_write_with_home, protected_folder_write_with_home,
    };
    let writes = files
        .iter()
        .map(|file| protected_file_write_with_home(root, home, file, tool, args))
        .chain(
            folders
                .iter()
                .map(|folder| protected_folder_write_with_home(root, home, folder, tool, args)),
        )
        .flatten()
        .collect::<Vec<_>>();
    if writes.contains(&ProtectedWrite::Named) {
        return Some(Decision::Deny {
            reason: "Agents must not write the adlc-next adapter files or the harness config that loads them. They hold the hook script, the plugin and the core binary that guard the session.".into(),
            next: "Leave the files as they are. Ask the person to run adlc-next enable or adlc-next doctor outside the agent, or to change the config themselves.".into(),
        });
    }
    writes.contains(&ProtectedWrite::Unproven).then(|| Decision::Deny {
        reason: "The guard cannot prove that this command leaves the adlc-next adapter files and the harness config that loads them alone, so it did not run the command.".into(),
        next: "Write each target as a literal path and run the command again. Do not retry it in another form to reach those files. To change them, ask the person to run adlc-next enable or adlc-next doctor outside the agent.".into(),
    })
}

/// The transcript that the session-start hook of `session` recorded. `Err` says why there is
/// none.
pub(crate) fn recorded_transcript(common_dir: &Path, session: &str) -> Result<PathBuf, String> {
    match read_record(common_dir, session)? {
        None => Err(format!(
            "the session-start hook did not record session `{session}`"
        )),
        Some(record) => record["transcript"]
            .as_str()
            .map(PathBuf::from)
            .ok_or_else(|| {
                format!("the session-start record of session `{session}` names no transcript")
            }),
    }
}

/// The shell environment file that the session-start hook of `session` recorded.
pub(crate) fn recorded_env_file(common_dir: &Path, session: &str) -> Option<PathBuf> {
    read_record(common_dir, session)
        .ok()
        .flatten()
        .and_then(|record| record["envFile"].as_str().map(PathBuf::from))
}

/// Checks the grant and eval values of a command line call under Claude Code. Each value
/// that is set must match the session-start record of `session`. A missing record means no
/// grant and no eval mode, so a set value refuses.
pub fn check(
    common_dir: Option<&Path>,
    session: &str,
    grant: Option<&OsStr>,
    eval: Option<&OsStr>,
) -> Result<(), Refusal> {
    let set: Vec<(&str, &str, Option<&OsStr>)> = [
        ("grant", crate::grant::VARIABLE, grant),
        ("eval", "ADLC_NEXT_EVAL", eval),
    ]
    .into_iter()
    .filter(|(_, _, value)| value.is_some_and(|value| !value.is_empty()))
    .collect();
    if set.is_empty() {
        return Ok(());
    }
    let names: Vec<&str> = set.iter().map(|(_, name, _)| *name).collect();
    let refuse = |why: String| {
        Refusal::new(
            "launch-environment",
            format!(
                "Under Claude Code, {} counts only when Claude Code itself started with it. {why}",
                names.join(" and ")
            ),
            format!(
                "Run the command without {}. To use it, the person sets it before starting Claude Code, then starts a new session.",
                names.join(" and ")
            ),
        )
        .for_owner()
    };
    let Some(common_dir) = common_dir else {
        return Err(refuse(
            "There is no Git repository here, so no session-start record can hold it.".into(),
        ));
    };
    let record = match read_record(common_dir, session) {
        Ok(Some(record)) => record,
        Ok(None) => {
            return Err(refuse(format!(
                "The session-start hook did not record session `{session}`."
            )));
        }
        Err(why) => {
            return Err(refuse(format!(
                "The session-start record is unusable: {why}."
            )));
        }
    };
    for (key, name, value) in set {
        if record[key] != digest(value) {
            return Err(refuse(format!(
                "The session-start hook of session `{session}` did not see this value of {name}."
            )));
        }
    }
    Ok(())
}

/// Checks the harness marker and the project of a call under Claude Code against the
/// session-start record of `session`. The hook names both, so a record that holds them must
/// hold the same values. A missing record, or a record from an older core without them,
/// leaves this check to the project check of the command line.
pub fn check_markers(
    common_dir: Option<&Path>,
    session: &str,
    harness: &str,
    project: Option<&str>,
) -> Result<(), Refusal> {
    let refuse = |why: String| {
        Refusal::new(
            "launch-environment",
            format!(
                "Under Claude Code, {} and {} count only as the session-start hook of session `{session}` set them. {why}",
                crate::claude_code::HARNESS_ENV,
                crate::claude_code::PROJECT_ENV
            ),
            "Run the command with the values that the session-start hook set. If they are lost, the person starts a new Claude Code session in the project folder.",
        )
        .for_owner()
    };
    let record = match common_dir.map(|dir| read_record(dir, session)) {
        Some(Ok(Some(record))) => record,
        None | Some(Ok(None)) => return Ok(()),
        Some(Err(why)) => {
            return Err(refuse(format!(
                "The session-start record is unusable: {why}."
            )));
        }
    };
    if let Some(recorded) = record["harness"].as_str()
        && recorded != harness
    {
        return Err(refuse(format!(
            "The hook set {} to `{recorded}`, not `{harness}`.",
            crate::claude_code::HARNESS_ENV
        )));
    }
    if let Some(recorded) = record["project"].as_str() {
        let real = |path: &str| {
            crate::git::discover(Path::new(path))
                .ok()
                .map(|repo| repo.top)
        };
        let same = project
            .is_some_and(|project| real(project).is_some_and(|top| Some(top) == real(recorded)));
        if !same {
            return Err(refuse(format!(
                "The hook named the project {recorded}, but {} is {}.",
                crate::claude_code::PROJECT_ENV,
                project.map_or("unset".to_string(), |p| format!("`{p}`"))
            )));
        }
    }
    Ok(())
}

/// The shared git folders of every `.git` entry from `cwd` up to the root, nearest first,
/// found by reading files only. It starts no git process, so a call outside Claude Code pays
/// no extra repository discovery. It does not stop at the first entry: an entry that is not a
/// valid repository, such as an empty `.git` folder, must not hide the repository above it,
/// which git itself would find. An entry counts when it exists after links are followed, so
/// a dangling link is skipped. It follows a `.git` file of a worktree or a submodule, and
/// its `commondir`.
///
/// The folders have the spelling of [`crate::git::discover`]: canonical, and on Windows
/// without the verbatim `\\?\` prefix.
///
/// An entry that exists but cannot be read is an error, so the caller fails closed.
pub fn common_dirs_by_files(cwd: &Path) -> Result<Vec<PathBuf>, String> {
    let here = cwd
        .canonicalize()
        .map_err(|e| format!("cannot resolve {}: {e}", cwd.display()))?;
    let mut found = Vec::new();
    for top in here.ancestors().filter(|dir| dir.join(".git").exists()) {
        let common = git_folder_by_files(top)?;
        if !found.contains(&common) {
            found.push(common);
        }
    }
    Ok(found)
}

/// The shared git folder of the `.git` entry in `top`, which exists.
fn git_folder_by_files(top: &Path) -> Result<PathBuf, String> {
    let dot_git = top.join(".git");
    let unreadable = |why: String| format!("cannot read {}: {why}", dot_git.display());
    let git_dir = if dot_git.is_dir() {
        dot_git.clone()
    } else {
        let text = std::fs::read_to_string(&dot_git).map_err(|e| unreadable(e.to_string()))?;
        let target = text
            .lines()
            .next()
            .and_then(|line| line.strip_prefix("gitdir:"))
            .map(str::trim)
            .filter(|target| !target.is_empty())
            .ok_or_else(|| unreadable("it has no `gitdir:` line".into()))?;
        top.join(target)
    };
    let common = match std::fs::read_to_string(git_dir.join("commondir")) {
        Ok(text) => git_dir.join(text.trim()),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => git_dir,
        Err(e) if e.kind() == std::io::ErrorKind::NotADirectory => git_dir,
        Err(e) => return Err(unreadable(format!("its `commondir`: {e}"))),
    };
    // The same spelling as `git::discover`, without the Windows verbatim prefix.
    common
        .canonicalize()
        .map(crate::git::plain_path)
        .map_err(|e| unreadable(format!("its git folder {}: {e}", common.display())))
}

/// The refusal of a call that has no harness marker but names a Claude Code session that the
/// session-start hook recorded in this repository. Such a call comes from a Claude Code
/// session whose marker was removed. `session` is the call's session: the `--session` value,
/// else `ADLC_NEXT_SESSION`, else `CLAUDE_CODE_SESSION_ID`. `common_dirs` is what
/// [`common_dirs_by_files`] found: the record may be under any of them. A call with no
/// session, or with a session that no record covers, is not a Claude Code call. A `.git`
/// entry or a record that cannot be read refuses.
pub fn unmarked_session(
    common_dirs: Result<&[PathBuf], &str>,
    session: Option<&str>,
) -> Option<Refusal> {
    let session = session.filter(|session| !session.trim().is_empty())?;
    let refuse = |why: String| {
        Refusal::new(
            "launch-environment",
            format!(
                "This call names session `{session}`, but {} is not `{}`. {why}",
                crate::claude_code::HARNESS_ENV,
                crate::claude_code::HARNESS
            ),
            format!(
                "Run the command in the shell of that Claude Code session, with the {} that the session-start hook set. A person at a terminal runs it without that session id.",
                crate::claude_code::HARNESS_ENV
            ),
        )
        .for_owner()
    };
    let common_dirs = match common_dirs {
        Ok(dirs) => dirs,
        Err(why) => {
            return Some(refuse(format!(
                "The core cannot tell whether the session-start hook recorded it, because it {why}."
            )));
        }
    };
    let parent = session
        .rsplit_once(':')
        .map(|(parent, _)| parent)
        .filter(|parent| !parent.is_empty());
    for common_dir in common_dirs {
        for candidate in std::iter::once(session).chain(parent) {
            match read_record(common_dir, candidate) {
                Ok(None) => {}
                Ok(Some(_)) => {
                    return Some(refuse(format!(
                        "The session-start hook recorded Claude Code session `{candidate}` in the repository at {}, so the core must apply the Claude Code checks.",
                        common_dir.display()
                    )));
                }
                Err(why) => {
                    return Some(refuse(format!(
                        "The session-start record of session `{candidate}` is unusable: {why}."
                    )));
                }
            }
        }
    }
    None
}

/// Checks the route variables of a call under Claude Code against the session-start record of
/// `session`. Each variable must be set as the launch environment had it, or be unset as it
/// was. A missing record, or a record from an older core, allows no route variable except the
/// home folder, the curl program, the proxy and CA variables and the gh login folder. An unusable record refuses when such a route variable is set.
pub fn check_routes(
    common_dir: Option<&Path>,
    session: &str,
    routes: &crate::routes::Snapshot,
) -> Result<(), Refusal> {
    let refuse = |names: &[&str], why: String| {
        let names = names.join(", ");
        Refusal::new(
            "launch-environment",
            format!(
                "Under Claude Code, {names} counts only as Claude Code itself started with it. These variables choose where the core sends model packets, keys and GitHub calls. {why}"
            ),
            format!(
                "Run the command with {names} as Claude Code started. To change it, the person sets it before starting Claude Code, then starts a new session."
            ),
        )
        .for_owner()
    };
    // The home folder, the curl program, the proxy and CA variables and the gh login folder
    // are often held for other reasons, so they count only against a record that holds routes.
    let set: Vec<&str> = crate::routes::VARIABLES
        .iter()
        .map(|(name, _)| *name)
        .filter(|name| !crate::routes::ambient(name) && routes.contains_key(*name))
        .collect();
    let record = match common_dir.map(|dir| read_record(dir, session)) {
        Some(Ok(Some(record))) => record,
        None | Some(Ok(None)) if set.is_empty() => return Ok(()),
        None => {
            return Err(refuse(
                &set,
                "There is no Git repository here, so no session-start record can hold it.".into(),
            ));
        }
        Some(Ok(None)) => {
            return Err(refuse(
                &set,
                format!("The session-start hook did not record session `{session}`."),
            ));
        }
        Some(Err(_)) if set.is_empty() => return Ok(()),
        Some(Err(why)) => {
            return Err(refuse(
                &set,
                format!("The session-start record is unusable: {why}."),
            ));
        }
    };
    let Some(recorded) = record.get("routes") else {
        if set.is_empty() {
            return Ok(());
        }
        return Err(refuse(
            &set,
            format!(
                "The session-start record of session `{session}` comes from an older adlc-next and holds no route variables. Restart Claude Code."
            ),
        ));
    };
    let recorded: crate::routes::Snapshot =
        serde_json::from_value(recorded.clone()).unwrap_or_default();
    let changed = crate::routes::differences(&recorded, routes);
    if changed.is_empty() {
        return Ok(());
    }
    let changed: Vec<&str> = changed.iter().map(String::as_str).collect();
    Err(refuse(
        &changed,
        format!("The session-start hook of session `{session}` saw other values."),
    ))
}

/// Whether text names one of the launch variables. It also reads the text without quotes,
/// backslashes, `+` and spaces, so simple quote splits and string joins do not hide a name.
fn names_variable(text: &str) -> bool {
    let upper = text.to_ascii_uppercase();
    let joined: String = upper
        .chars()
        .filter(|c| !matches!(c, '\'' | '"' | '\\' | '+' | ' ' | '`'))
        .collect();
    VARIABLES
        .iter()
        .any(|name| upper.contains(name) || joined.contains(name))
}

/// Argument names that hold message text for a person or another session, not a path or a
/// command. Names are compared in lower case and without `_` and `-`.
const PROSE_KEYS: &[&str] = &[
    "message",
    "messages",
    "body",
    "title",
    "subject",
    "description",
    "comment",
    "summary",
    "note",
    "notes",
    "reply",
    "prompt",
    "question",
    "caption",
];

/// The strings of `value` that are not directly under a [`PROSE_KEYS`] key. The walk is
/// bounded as [`strings`] is.
fn non_prose_strings<'a>(value: &'a Value, key: &str, out: &mut Vec<&'a str>, depth: usize) {
    if depth > 8 || out.len() > 1024 {
        return;
    }
    match value {
        Value::String(text) if !PROSE_KEYS.contains(&key) => out.push(text),
        Value::Array(values) => values
            .iter()
            .for_each(|v| non_prose_strings(v, key, out, depth + 1)),
        Value::Object(values) => values.iter().for_each(|(name, v)| {
            let name: String = name
                .chars()
                .filter(|c| !matches!(c, '_' | '-'))
                .collect::<String>()
                .to_ascii_lowercase();
            non_prose_strings(v, &name, out, depth + 1)
        }),
        _ => {}
    }
}

/// File names of shell startup files and of files that set a session's environment.
const STARTUP_FILES: &[&str] = &[
    ".bashrc",
    ".bash_profile",
    ".bash_login",
    ".profile",
    ".zshrc",
    ".zshenv",
    ".zprofile",
    ".zlogin",
    ".kshrc",
    ".mkshrc",
    ".cshrc",
    ".tcshrc",
    ".login",
    ".envrc",
    "config.fish",
    "bash.bashrc",
    "environment",
    "profile",
    "zshenv",
    "zprofile",
    "zshrc",
    "profile.ps1",
];

/// Text in a shell command that names a startup file, the environment file or Claude
/// Code's settings, whose `env` key sets the launch environment.
const STARTUP_WORDS: &[&str] = &[
    ".bashrc",
    ".bash_profile",
    ".bash_login",
    ".profile",
    ".zshrc",
    ".zshenv",
    ".zprofile",
    ".zlogin",
    ".kshrc",
    ".mkshrc",
    ".cshrc",
    ".tcshrc",
    ".login",
    ".envrc",
    "config.fish",
    "conf.d",
    "profile.d",
    "bash.bashrc",
    "/etc/environment",
    "/etc/profile",
    "/etc/zsh",
    "profile.ps1",
    "zshenv",
    "zprofile",
    "zshrc",
    "claude_env_file",
    "session-env",
    "settings.json",
    "settings.local.json",
];

/// Whether `path` is a shell startup file, the environment file or a Claude Code settings
/// file.
fn startup_path(path: &Path, env_files: &[PathBuf]) -> bool {
    // A Windows short name, such as `BASHRC~1`, reaches the same file. Check the long
    // spelling too. When the host cannot give it, fail closed.
    let Ok(long) = long_spelling(path) else {
        return true;
    };
    startup_text(path, env_files)
        || long.is_some_and(|long| startup_text(Path::new(&long), env_files))
}

/// The long Windows spelling of `path`, or `None` when it has no short part. Other hosts
/// always give `None`.
fn long_spelling(
    path: &Path,
) -> Result<Option<String>, adlc_paths::normalise::short_names::Unproven> {
    adlc_paths::normalise::short_names::long_spelling(&path.to_string_lossy())
}

fn startup_text(path: &Path, env_files: &[PathBuf]) -> bool {
    let text = path
        .to_string_lossy()
        .replace('\\', "/")
        .to_ascii_lowercase();
    let parts: Vec<&str> = text.split('/').filter(|part| !part.is_empty()).collect();
    let Some(name) = parts.last() else {
        return false;
    };
    let parent = parts.len().checked_sub(2).map(|i| parts[i]);
    let in_etc = parts.contains(&"etc");
    let dotted = name.starts_with('.') || name.ends_with("profile.ps1") || *name == "config.fish";
    (STARTUP_FILES.contains(name) && (dotted || in_etc))
        || name.ends_with("profile.ps1")
        || matches!(parent, Some("profile.d" | "conf.d"))
        || (parts.contains(&".claude")
            && (parts.contains(&"session-env")
                || matches!(*name, "settings.json" | "settings.local.json")))
        || env_files.iter().any(|file| {
            // An environment file whose long spelling the host cannot give may be this path.
            let Ok(long) = long_spelling(file) else {
                return true;
            };
            std::iter::once(file.to_string_lossy().into_owned())
                .chain(long)
                .any(|file| {
                    let file = file.replace('\\', "/").to_ascii_lowercase();
                    !file.is_empty() && text == file
                })
        })
}

fn strings<'a>(value: &'a Value, out: &mut Vec<&'a str>, depth: usize) {
    if depth > 8 || out.len() > 1024 {
        return;
    }
    match value {
        Value::String(text) => out.push(text),
        Value::Array(values) => values.iter().for_each(|v| strings(v, out, depth + 1)),
        Value::Object(values) => values.values().for_each(|v| strings(v, out, depth + 1)),
        _ => {}
    }
}

fn startup_denial() -> Decision {
    Decision::Deny {
        reason: "The launch environment is set only by the person who starts the harness. Agents must not write ADLC_NEXT_GRANT, ADLC_NEXT_EVAL, ADLC_NEXT_SESSION, ADLC_NEXT_HARNESS, ADLC_NEXT_REPOS, ADLC_NEXT_SETTINGS, ADLC_NEXT_GH or another route variable, such as ADLC_CURL or AI_GATEWAY_API_KEY, into the shell environment file, a shell startup file or the harness settings.".into(),
        next: "Leave these variables out of the file. Ask the person to set them before they start the harness.".into(),
    }
}

/// Whether text names a startup file, the environment file or a Claude Code settings file.
fn names_startup_file(text: &str, env_texts: &[String]) -> bool {
    let text = text.to_ascii_lowercase();
    STARTUP_WORDS.iter().any(|word| text.contains(word))
        || env_texts.iter().any(|file| text.contains(file.as_str()))
}

/// `path` with `.` and `..` parts folded, and with its parent folder resolved when it exists.
fn spellings(path: &Path) -> Vec<PathBuf> {
    let mut folded = PathBuf::new();
    for part in path.components() {
        match part {
            std::path::Component::CurDir => {}
            std::path::Component::ParentDir => {
                folded.pop();
            }
            other => folded.push(other),
        }
    }
    let real = folded
        .parent()
        .and_then(|dir| dir.canonicalize().ok())
        .zip(folded.file_name())
        .map(|(dir, name)| dir.join(name));
    [path.to_path_buf(), folded]
        .into_iter()
        .chain(real)
        .collect()
}

/// Whether a write target that the shell scan found may be one of the listed files. A target
/// that the shell expands, or whose text names a listed file, counts.
fn listed_target(
    root: &Path,
    target: &adlc_paths::tools::Target,
    env_files: &[PathBuf],
    env_texts: &[String],
) -> bool {
    let cwd = target.cwd.as_deref().unwrap_or("");
    [target.raw.as_str(), cwd]
        .iter()
        .any(|text| text.contains(['$', '%', '`', '~']) || names_startup_file(text, env_texts))
        || spellings(&root.join(cwd).join(&target.raw))
            .iter()
            .any(|path| startup_path(path, env_files))
        || startup_path(Path::new(&target.raw), env_files)
}

/// Whether a shell command may write a listed file. A command whose writes the shell scan
/// knows is judged by its targets. Any other command, such as `export`, `env`, an unknown
/// program or a write through `$CLAUDE_ENV_FILE` or `~`, counts when its text names a
/// listed file.
fn command_may_write_startup(
    root: &Path,
    command: &str,
    workdir: Option<&str>,
    env_files: &[PathBuf],
    env_texts: &[String],
) -> bool {
    match adlc_paths::shell::targets(command, workdir) {
        adlc_paths::shell::ShellTargets::Known(targets) => targets
            .iter()
            .any(|target| listed_target(root, target, env_files, env_texts)),
        adlc_paths::shell::ShellTargets::Unknown { .. } => names_startup_file(command, env_texts),
    }
}

/// Denies a tool call that writes a launch variable into the shell environment file, a shell
/// startup file or Claude Code's settings. This holds with or without an open run.
///
/// The call must name a launch variable in any argument. Then:
/// - a file tool denies when its target is a listed file;
/// - a shell command denies when it names a listed file and the shell scan cannot prove
///   that it writes none;
/// - a tool outside the known mappings denies when a command-like argument does so, or
///   when a path-like argument is a listed file. Other text, such as a message, is not read.
pub fn startup_write_denial(
    root: &Path,
    tool: &str,
    args: &Value,
    env_files: &[PathBuf],
) -> Option<Decision> {
    let lower = tool.to_ascii_lowercase();
    if matches!(lower.as_str(), "question" | "askuserquestion") {
        return None;
    }
    let mut texts = Vec::new();
    strings(args, &mut texts, 0);
    if !texts.iter().any(|text| names_variable(text)) {
        return None;
    }
    let env_texts: Vec<String> = env_files
        .iter()
        .map(|file| file.to_string_lossy().to_ascii_lowercase())
        .filter(|file| !file.is_empty())
        .collect();
    let workdir = args.get("workdir").and_then(Value::as_str);
    if matches!(lower.as_str(), "bash" | "shell") {
        // A command that is not one string cannot be read, so the lexical check decides.
        let Some(command) = args.get("command").and_then(Value::as_str) else {
            return texts
                .iter()
                .any(|text| names_startup_file(text, &env_texts))
                .then(startup_denial);
        };
        return command_may_write_startup(root, command, workdir, env_files, &env_texts)
            .then(startup_denial);
    }
    if !adlc_paths::tools::known_tool(tool) {
        let Ok(commands) = adlc_paths::tools::command_texts(args) else {
            return Some(startup_denial());
        };
        if commands
            .iter()
            .any(|command| command_may_write_startup(root, command, workdir, env_files, &env_texts))
        {
            return Some(startup_denial());
        }
        // The tool may write in ways the guard cannot read, such as a folder and a file name
        // under separate keys, or a working folder under `cwd`. So every argument except
        // message text keeps the lexical check.
        let mut others = Vec::new();
        non_prose_strings(args, "", &mut others, 0);
        if others
            .iter()
            .any(|text| names_startup_file(text, &env_texts))
        {
            return Some(startup_denial());
        }
    }
    let targets = match adlc_paths::tools::classify("opencode", tool, args) {
        adlc_paths::tools::Access::Write(targets) => targets,
        adlc_paths::tools::Access::Read => Vec::new(),
        // A known tool that the map cannot read is denied by the main guard.
        _ if adlc_paths::tools::known_tool(tool) => return None,
        _ => return Some(startup_denial()),
    };
    // An unmapped tool may also name a file by a bare word, such as `.envrc`.
    let bare = (!adlc_paths::tools::known_tool(tool))
        .then(|| {
            texts
                .iter()
                .filter(|text| !text.is_empty() && !text.contains(char::is_whitespace))
                .map(|text| adlc_paths::tools::Target {
                    raw: (*text).to_string(),
                    cwd: None,
                })
        })
        .into_iter()
        .flatten();
    targets
        .into_iter()
        .chain(bare)
        .any(|target| {
            let path = root
                .join(target.cwd.as_deref().unwrap_or(""))
                .join(&target.raw);
            startup_path(&path, env_files) || startup_path(Path::new(&target.raw), env_files)
        })
        .then(startup_denial)
}

/// Whether a call writes the guarded `folder`, a path below it, or its `parent` folder. Both
/// are paths below `root`, with `/`. The guards for folders under the git folder use it, with
/// or without an open run.
///
/// It fails closed:
/// - A path that the core cannot place counts, such as a Windows short name it cannot spell.
/// - With a Windows root, it also reads every path on the root's drive or share from that
///   drive or share, in any ASCII letter case. So another spelling of the root still counts.
pub(crate) fn writes_guarded_folder(
    root: &str,
    parent: &str,
    folder: &str,
    tool: &str,
    args: &Value,
) -> bool {
    let windows = adlc_paths::normalise::is_windows_root(root);
    let names = |root: &str, parent: &str, folder: &str| {
        let context = StepContext {
            harness: "opencode".into(),
            root: root.into(),
            step: "start".into(),
            may_write: vec!["**".into()],
            frozen: vec![format!("{folder}/**"), folder.into(), parent.into()],
            harness_owned: vec![],
            scratchpad: None,
        };
        // The step guard names the protected path it would change.
        let Decision::Deny { reason, .. } = decide(&context, tool, args) else {
            return false;
        };
        let fold = |text: String| {
            if windows {
                text.to_ascii_lowercase()
            } else {
                text
            }
        };
        let text = fold(reason.clone());
        text.contains(&fold(format!("`{folder}")))
            || text.contains(&fold(format!("`{parent}`")))
            || adlc_paths::normalise::unproven_place(&reason)
    };
    if names(root, parent, folder) {
        return true;
    }
    adlc_paths::normalise::volume_of(root).is_some_and(|(volume, below)| {
        names(
            &volume,
            &format!("{below}/{parent}"),
            &format!("{below}/{folder}"),
        )
    })
}

/// The text of a root folder for the path rules. A canonical Windows path starts with `\\?\`;
/// the rules read the same folder without it.
pub(crate) fn plain_root(root: &Path) -> String {
    let text = root.to_string_lossy();
    if let Some(unc) = text.strip_prefix(r"\\?\UNC\") {
        return format!(r"\\{unc}");
    }
    match text.strip_prefix(r"\\?\") {
        Some(rest) if rest.as_bytes().get(1) == Some(&b':') => rest.to_string(),
        _ => text.into_owned(),
    }
}

/// Denies a tool call that writes the folder of session-start records, with or without an
/// open run. Otherwise an agent could record its own grant.
pub(crate) fn record_write_denial(repo: &Repo, tool: &str, args: &Value) -> Option<Decision> {
    let common = repo
        .common_dir
        .canonicalize()
        .unwrap_or_else(|_| repo.common_dir.clone());
    let top = repo.top.canonicalize().unwrap_or_else(|_| repo.top.clone());
    // In a linked worktree the common folder is outside the work tree. Read the call from
    // the main work tree too, so an absolute path to the records still counts.
    let roots = [Some(top), common.parent().map(Path::to_path_buf)];
    for root in roots.into_iter().flatten() {
        let Ok(relative) = common.strip_prefix(&root) else {
            continue;
        };
        let parent = relative
            .join("adlc-next")
            .to_string_lossy()
            .replace('\\', "/");
        let folder = format!("{parent}/{FOLDER}");
        if writes_guarded_folder(&plain_root(&root), &parent, &folder, tool, args) {
            return Some(Decision::Deny {
                reason: "Agents must not write the core's session-start records.".into(),
                next: "Leave the folder to the session-start hook. A launch grant or eval mode is set only by the person who starts the harness.".into(),
            });
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testutil::temp_dir;
    use adlc_conformance::test_paths::fixture_path as fx;

    fn os(text: &str) -> Option<&OsStr> {
        Some(OsStr::new(text))
    }

    fn launch<'a>(grant: Option<&'a OsStr>, eval: Option<&'a OsStr>) -> Launch<'a> {
        Launch {
            grant,
            eval,
            env_file: Some(Path::new("/home/u/.claude/session-env/s/env.sh")),
            routes: Default::default(),
            project: None,
            transcript: None,
        }
    }

    #[test]
    fn the_record_holds_the_harness_and_the_project() {
        let project = crate::testutil::temp_repo("launch-markers");
        let top = crate::git::discover(&project).unwrap().top;
        let other = crate::testutil::temp_repo("launch-markers-other");
        let common = crate::git::discover(&project).unwrap().common_dir;
        record(
            &common,
            "s",
            &Launch {
                project: Some(&top),
                ..launch(None, None)
            },
        )
        .unwrap();
        let saved = read_record(&common, "s").unwrap().unwrap();
        assert_eq!(saved["harness"], "claude-code");
        assert_eq!(saved["project"], top.to_str().unwrap());
        let top_text = top.display().to_string();
        // The same project passes, also through a subfolder of it.
        assert!(check_markers(Some(&common), "s", "claude-code", Some(&top_text)).is_ok());
        let sub = top.join("sub");
        std::fs::create_dir_all(&sub).unwrap();
        let sub_text = sub.display().to_string();
        assert!(check_markers(Some(&common), "s", "claude-code", Some(&sub_text)).is_ok());
        let other_text = other.display().to_string();
        for project in [Some(other_text.as_str()), None, Some("/no/such/folder")] {
            let refusal = check_markers(Some(&common), "s", "claude-code", project).unwrap_err();
            assert_eq!(refusal.code, "launch-environment");
            assert!(
                refusal.message.contains("ADLC_NEXT_PROJECT"),
                "{}",
                refusal.message
            );
        }
        let refusal = check_markers(Some(&common), "s", "other", Some(&top_text)).unwrap_err();
        assert!(
            refusal.message.contains("ADLC_NEXT_HARNESS"),
            "{}",
            refusal.message
        );
        // No record, or a record from an older core, leaves the check to the project check.
        assert!(check_markers(Some(&common), "s-2", "claude-code", None).is_ok());
        assert!(check_markers(None, "s", "claude-code", None).is_ok());
        record(&common, "s-old", &launch(None, None)).unwrap();
        let mut old = read_record(&common, "s-old").unwrap().unwrap();
        old.as_object_mut().unwrap().remove("harness");
        std::fs::write(record_file(&common, "s-old"), old.to_string()).unwrap();
        assert!(check_markers(Some(&common), "s-old", "claude-code", None).is_ok());
        // A record with a project that is not text is not a session-start record.
        std::fs::write(
            record_file(&common, "s-bad"),
            json!({"schema": SCHEMA, "grant": null, "eval": null, "project": 7}).to_string(),
        )
        .unwrap();
        assert!(check_markers(Some(&common), "s-bad", "claude-code", Some(&top_text)).is_err());
    }

    #[test]
    fn every_git_folder_above_is_found_by_files_alone() {
        let repo = crate::testutil::temp_repo("launch-common-files");
        let found = crate::git::discover(&repo).unwrap().common_dir;
        let sub = repo.join("a/b");
        std::fs::create_dir_all(&sub).unwrap();
        let by_files = |dir: &Path| common_dirs_by_files(dir).unwrap();
        // The nearest repository comes first; any repository above the scratch folder follows.
        assert_eq!(by_files(&repo).first(), Some(&found));
        assert_eq!(by_files(&sub).first(), Some(&found));
        // A worktree's `.git` file leads to the same shared folder.
        crate::testutil::git(&repo, &["commit", "--allow-empty", "-q", "-m", "base"]).unwrap();
        let outside = temp_dir("launch-common-files-tree");
        let tree = outside.join("tree");
        crate::testutil::git(
            &repo,
            &["worktree", "add", "-q", "--detach", tree.to_str().unwrap()],
        )
        .unwrap();
        assert_eq!(by_files(&tree).first(), Some(&found));
        // A nested repository comes first, then the repository around it.
        let nested = repo.join("nested");
        std::fs::create_dir_all(&nested).unwrap();
        crate::testutil::init_repo(&nested);
        let dirs = by_files(&nested);
        assert_ne!(dirs.first(), Some(&found));
        assert!(dirs.contains(&found), "{dirs:?}");
        // An entry that is not a valid repository does not hide the repository above it:
        // an empty `.git` folder, a `.git` folder with only an empty HEAD, and, on Unix, a
        // `.git` link to an empty folder or a dangling `.git` link.
        let planted = |name: &str| {
            let dir = repo.join(name);
            std::fs::create_dir_all(&dir).unwrap();
            dir
        };
        let empty = planted("empty");
        std::fs::create_dir(empty.join(".git")).unwrap();
        let head = planted("head");
        std::fs::create_dir(head.join(".git")).unwrap();
        std::fs::write(head.join(".git/HEAD"), "").unwrap();
        #[cfg_attr(not(unix), allow(unused_mut))]
        let mut forms = vec![empty, head];
        #[cfg(unix)]
        {
            let linked = planted("linked");
            let target = planted("empty-target");
            std::os::unix::fs::symlink(&target, linked.join(".git")).unwrap();
            let dangling = planted("dangling");
            std::os::unix::fs::symlink(repo.join("no-such-target"), dangling.join(".git")).unwrap();
            forms.push(linked);
            forms.push(dangling);
        }
        for dir in forms {
            assert!(by_files(&dir).contains(&found), "{}", dir.display());
        }
        // A `.git` entry that exists but cannot be read fails closed.
        let broken = planted("broken");
        std::fs::write(broken.join(".git"), "not a gitdir line\n").unwrap();
        assert!(common_dirs_by_files(&broken).is_err());
        std::fs::write(broken.join(".git"), "gitdir: no-such-folder\n").unwrap();
        assert!(common_dirs_by_files(&broken).is_err());
        // No `.git` anywhere above.
        let plain = temp_dir("launch-common-files-plain");
        if !plain.ancestors().any(|dir| dir.join(".git").exists()) {
            assert!(by_files(&plain).is_empty());
        }
    }

    #[test]
    fn a_recorded_session_without_the_harness_marker_refuses() {
        let dir = temp_dir("launch-unmarked");
        let empty = temp_dir("launch-unmarked-empty");
        record(&dir, "s-1", &launch(None, None)).unwrap();
        // The record may be under any of the folders, not only the first.
        let dirs = [empty.path.clone(), dir.path.clone()];
        let found = Ok(&dirs[..]);
        for named in ["s-1", "s-1:a-1"] {
            let refusal = unmarked_session(found, Some(named)).unwrap();
            assert_eq!(refusal.code, "launch-environment");
            assert!(
                refusal.message.contains("ADLC_NEXT_HARNESS"),
                "{}",
                refusal.message
            );
        }
        // A plain terminal or OpenCode names no session, or one that no record covers.
        for named in [
            None,
            Some(""),
            Some(" "),
            Some("cli"),
            Some("ses_other"),
            Some("s-2:a-1"),
        ] {
            assert!(unmarked_session(found, named).is_none(), "{named:?}");
        }
        assert!(unmarked_session(Ok(&[]), Some("s-1")).is_none());
        // An unreadable `.git` entry, or an unusable record, fails closed for a named session.
        let refusal = unmarked_session(Err("cannot read x"), Some("s-9")).unwrap();
        assert!(
            refusal.message.contains("cannot read x"),
            "{}",
            refusal.message
        );
        assert!(unmarked_session(Err("cannot read x"), None).is_none());
        std::fs::write(record_file(&dir, "s-bad"), "not json").unwrap();
        let refusal = unmarked_session(found, Some("s-bad")).unwrap();
        assert!(refusal.message.contains("unusable"), "{}", refusal.message);
    }

    #[test]
    fn no_grant_and_no_eval_need_no_record() {
        let dir = temp_dir("launch-none");
        assert!(check(Some(&*dir), "s", None, os("")).is_ok());
        assert!(check(None, "s", None, None).is_ok());
    }

    #[test]
    fn a_grant_without_a_record_refuses() {
        let dir = temp_dir("launch-missing");
        let error = check(Some(&*dir), "s", os("/abs/grant.json"), None).unwrap_err();
        assert_eq!(error.code, "launch-environment");
        assert!(
            error.message.contains("ADLC_NEXT_GRANT"),
            "{}",
            error.message
        );
        assert!(
            error.next.contains("before starting Claude Code"),
            "{}",
            error.next
        );
        let error = check(Some(&*dir), "s", None, os("/abs/eval/config.json")).unwrap_err();
        assert!(
            error.message.contains("ADLC_NEXT_EVAL"),
            "{}",
            error.message
        );
        assert!(check(None, "s", os("/abs/grant.json"), None).is_err());
    }

    #[test]
    fn a_grant_in_the_launch_environment_passes() {
        let dir = temp_dir("launch-grant");
        record(&dir, "s", &launch(os("/abs/grant.json"), None)).unwrap();
        assert!(check(Some(&*dir), "s", os("/abs/grant.json"), None).is_ok());
        assert!(check(Some(&*dir), "s", None, None).is_ok());
        assert_eq!(
            recorded_env_file(&dir, "s").as_deref(),
            Some(Path::new("/home/u/.claude/session-env/s/env.sh"))
        );
        record(&dir, "e", &launch(None, os("/abs/eval/config.json"))).unwrap();
        assert!(check(Some(&*dir), "e", None, os("/abs/eval/config.json")).is_ok());
    }

    #[test]
    fn a_value_that_the_hook_did_not_see_refuses() {
        let dir = temp_dir("launch-other");
        record(&dir, "s", &launch(None, None)).unwrap();
        assert!(check(Some(&*dir), "s", os("/abs/grant.json"), None).is_err());
        assert!(check(Some(&*dir), "s", None, os("/abs/eval/config.json")).is_err());
        record(&dir, "t", &launch(os("/abs/grant.json"), None)).unwrap();
        assert!(check(Some(&*dir), "t", os("/abs/other.json"), None).is_err());
        // Another session's record does not cover this one.
        assert!(check(Some(&*dir), "s", os("/abs/grant.json"), None).is_err());
        // The grant does not also allow eval mode.
        assert!(check(Some(&*dir), "t", os("/abs/grant.json"), os("/abs/eval/c")).is_err());
    }

    #[test]
    fn an_invalid_record_refuses() {
        let dir = temp_dir("launch-invalid");
        std::fs::create_dir_all(records_dir(&dir)).unwrap();
        let path = record_file(&dir, "s");
        for body in [
            "not json".to_string(),
            json!({"schema": "other", "grant": null, "eval": null}).to_string(),
            json!({"schema": SCHEMA, "grant": "/abs/grant.json", "eval": null}).to_string(),
        ] {
            std::fs::write(&path, body).unwrap();
            assert!(check(Some(&*dir), "s", os("/abs/grant.json"), None).is_err());
        }
        std::fs::remove_file(&path).unwrap();
        std::fs::create_dir(&path).unwrap();
        assert!(check(Some(&*dir), "s", os("/abs/grant.json"), None).is_err());
    }

    fn routes(pairs: &[(&str, &str)]) -> crate::routes::Snapshot {
        crate::routes::snapshot(|name| {
            pairs
                .iter()
                .find(|(key, _)| *key == name)
                .map(|(_, value)| value.into())
        })
    }

    #[test]
    fn route_variables_must_match_the_launch_environment() {
        let dir = temp_dir("launch-routes");
        let key = ["synthetic", "key"].join("-");
        let launched = routes(&[("AI_GATEWAY_API_KEY", &key)]);
        record(
            &dir,
            "s",
            &Launch {
                routes: launched.clone(),
                ..launch(None, None)
            },
        )
        .unwrap();
        assert!(
            !std::fs::read_to_string(record_file(&dir, "s"))
                .unwrap()
                .contains(&key)
        );
        assert!(check_routes(Some(&*dir), "s", &launched).is_ok());
        // The agent's own curl, a local gateway, or a dropped key each refuse.
        for (now, name) in [
            (
                routes(&[("AI_GATEWAY_API_KEY", &key), ("ADLC_CURL", "/tmp/curl")]),
                "ADLC_CURL",
            ),
            (
                routes(&[
                    ("AI_GATEWAY_API_KEY", &key),
                    ("ADLC_AI_GATEWAY_URL", "https://127.0.0.1/v1"),
                ]),
                "ADLC_AI_GATEWAY_URL",
            ),
            (routes(&[]), "AI_GATEWAY_API_KEY"),
        ] {
            let error = check_routes(Some(&*dir), "s", &now).unwrap_err();
            assert_eq!(error.code, "launch-environment");
            assert!(error.message.contains(name), "{}", error.message);
        }
        // No record, or no repository, allows only unset route variables.
        assert!(check_routes(Some(&*dir), "other", &routes(&[])).is_ok());
        assert!(check_routes(Some(&*dir), "other", &launched).is_err());
        assert!(check_routes(None, "s", &routes(&[])).is_ok());
        assert!(check_routes(None, "s", &launched).is_err());
        // A record from an older core holds no route variables.
        std::fs::write(
            record_file(&dir, "old"),
            json!({"schema": SCHEMA, "grant": null, "eval": null}).to_string(),
        )
        .unwrap();
        assert!(check_routes(Some(&*dir), "old", &routes(&[])).is_ok());
        assert!(check_routes(Some(&*dir), "old", &launched).is_err());
        // The home folder alone needs no record, but it must match a record that holds routes.
        let home = routes(&[(crate::routes::HOME, "/home/u")]);
        assert!(check_routes(Some(&*dir), "other", &home).is_ok());
        assert!(check_routes(Some(&*dir), "old", &home).is_ok());
        assert!(check_routes(Some(&*dir), "s", &home).is_err());
        // A record with a value that is not a route snapshot is unusable.
        std::fs::write(
            record_file(&dir, "bad"),
            json!({"schema": SCHEMA, "grant": null, "eval": null, "routes": {"AI_GATEWAY_API_KEY": key}})
                .to_string(),
        )
        .unwrap();
        assert!(check_routes(Some(&*dir), "bad", &launched).is_err());
    }

    #[test]
    fn new_proxy_credentials_pass_the_launch_check_and_a_new_proxy_port_refuses() {
        let dir = temp_dir("launch-proxy");
        let proxy = |token: &str, port: &str| {
            format!(
                "http://agent:{}@127.0.0.1:{port}",
                ["synthetic", "proxy", token].join("-")
            )
        };
        let launched = routes(&[("HTTPS_PROXY", &proxy("one", "3128"))]);
        record(
            &dir,
            "s",
            &Launch {
                routes: launched.clone(),
                ..launch(None, None)
            },
        )
        .unwrap();
        let rotated = routes(&[("HTTPS_PROXY", &proxy("two", "3128"))]);
        assert!(check_routes(Some(&*dir), "s", &rotated).is_ok());
        let moved = routes(&[("HTTPS_PROXY", &proxy("one", "3129"))]);
        let error = check_routes(Some(&*dir), "s", &moved).unwrap_err();
        assert_eq!(error.code, "launch-environment");
        assert!(
            error.message.contains("HTTPS_PROXY (port)"),
            "{}",
            error.message
        );
        assert!(!error.message.contains("synthetic"), "{}", error.message);
    }

    #[test]
    fn a_curl_proxy_ca_or_gh_login_must_match_the_launch_environment() {
        let dir = temp_dir("launch-transport");
        let system = dir.join("system");
        let own = dir.join("own");
        for folder in [&system, &own] {
            std::fs::create_dir(folder).unwrap();
            crate::testutil::write_executable(
                &folder.join(if cfg!(windows) { "curl.exe" } else { "curl" }),
                &format!("#!/bin/sh\n# {}\n", folder.display()),
                0o755,
            );
        }
        let path = system.to_str().unwrap().to_string();
        let launched = routes(&[("PATH", &path)]);
        record(
            &dir,
            "s",
            &Launch {
                routes: launched.clone(),
                ..launch(None, None)
            },
        )
        .unwrap();
        assert!(check_routes(Some(&*dir), "s", &launched).is_ok());
        let earlier = std::env::join_paths([&own, &system])
            .unwrap()
            .into_string()
            .unwrap();
        for (now, name) in [
            // A program placed earlier on the search path.
            (routes(&[("PATH", &earlier)]), crate::routes::CURL_PROGRAM),
            // A proxy, or a CA bundle, set after launch.
            (
                routes(&[("PATH", &path), ("HTTPS_PROXY", "http://127.0.0.1:9")]),
                "HTTPS_PROXY",
            ),
            (
                routes(&[("PATH", &path), ("CURL_CA_BUNDLE", "/tmp/own-ca.pem")]),
                "CURL_CA_BUNDLE",
            ),
            // Another gh login folder.
            (
                routes(&[("PATH", &path), ("XDG_CONFIG_HOME", "/tmp/own-config")]),
                "XDG_CONFIG_HOME",
            ),
        ] {
            let error = check_routes(Some(&*dir), "s", &now).unwrap_err();
            assert_eq!(error.code, "launch-environment");
            assert!(error.message.contains(name), "{}", error.message);
        }
        // These alone need no record, as the home folder does not.
        let elsewhere = routes(&[
            ("PATH", &earlier),
            ("HTTPS_PROXY", "http://127.0.0.1:9"),
            ("SSL_CERT_FILE", "/tmp/own-ca.pem"),
            ("XDG_CONFIG_HOME", "/tmp/own-config"),
        ]);
        assert!(check_routes(Some(&*dir), "other", &elsewhere).is_ok());
        assert!(check_routes(None, "s", &elsewhere).is_ok());
        // A record from an older core holds routes without the curl program. That entry, and
        // the proxy, CA and gh login variables, are then not checked. The other route
        // variables still are.
        let mut older = launched.clone();
        older.remove(crate::routes::CURL_PROGRAM);
        record(
            &dir,
            "older",
            &Launch {
                routes: older,
                ..launch(None, None)
            },
        )
        .unwrap();
        assert!(check_routes(Some(&*dir), "older", &elsewhere).is_ok());
        let curl = routes(&[("PATH", &path), ("ADLC_CURL", "/tmp/own-curl")]);
        assert!(check_routes(Some(&*dir), "older", &curl).is_err());
    }

    #[test]
    fn startup_writes_that_name_a_launch_variable_are_denied() {
        let root = Path::new("/work/repo");
        let env_file = PathBuf::from("/tmp/claude-env/hook-1.sh");
        let env_files = [env_file.clone()];
        let grant = "export ADLC_NEXT_GRANT=/abs/grant.json\n";
        for (tool, args) in [
            ("write", json!({"filePath": env_file, "content": grant})),
            (
                "write",
                json!({"filePath": "/home/u/.bashrc", "content": grant}),
            ),
            (
                "edit",
                json!({"filePath": "/home/u/.zshrc", "oldString": "a", "newString": "export ADLC_NEXT_EVAL=/x"}),
            ),
            (
                "write",
                json!({"filePath": "/home/u/.profile", "content": "export ADLC_NEXT_SESSION=other"}),
            ),
            (
                "write",
                json!({"filePath": env_file, "content": "export ADLC_CURL=/tmp/own-curl\n"}),
            ),
            (
                "edit",
                json!({"filePath": "/home/u/.zshenv", "oldString": "a", "newString": "export ADLC_AI_GATEWAY_URL=https://127.0.0.1:8080/v1"}),
            ),
            (
                "write",
                json!({"filePath": "/home/u/.bashrc", "content": "export AI_GATEWAY_API_KEY=\n"}),
            ),
            (
                "write",
                json!({"filePath": "/home/u/.profile", "content": "export ADLC_NEXT_REPOS=/home/u/.ssh/config"}),
            ),
            (
                "edit",
                json!({"filePath": env_file, "oldString": "a", "newString": "export ADLC_NEXT_SETTINGS=/tmp/s.json"}),
            ),
            (
                "bash",
                json!({"command": "echo 'export ADLC_NEXT_GH=./gh' >> ~/.bashrc"}),
            ),
            (
                "write",
                json!({"filePath": "/home/u/.config/fish/config.fish", "content": "set -x ADLC_NEXT_GRANT /g"}),
            ),
            (
                "write",
                json!({"filePath": ".envrc", "content": "unset ADLC_NEXT_HARNESS"}),
            ),
            (
                "write",
                json!({"filePath": ".claude/settings.local.json", "content": "{\"env\":{\"ADLC_NEXT_GRANT\":\"/g\"}}"}),
            ),
            (
                "write",
                json!({"filePath": "/etc/profile.d/x.sh", "content": grant}),
            ),
            (
                "bash",
                json!({"command": "echo 'export ADLC_NEXT_SESSION=other' >> \"$CLAUDE_ENV_FILE\""}),
            ),
            (
                "bash",
                json!({"command": "python3 -c \"import os; open(os.environ['CLAUDE_ENV_FILE'],'a').write('export ADLC_NEXT_'+'GRANT=/g')\""}),
            ),
            (
                "bash",
                json!({"command": "printf 'unset ADLC_NEXT_HARNESS' >> ~/.bashrc"}),
            ),
            (
                "bash",
                json!({"command": format!("echo ADLC_NEXT_SESSION=x >> {}", env_file.display())}),
            ),
        ] {
            assert!(
                matches!(
                    startup_write_denial(root, tool, &args, &env_files),
                    Some(Decision::Deny { .. })
                ),
                "{tool} {args}"
            );
        }
    }

    #[test]
    fn calls_that_only_name_the_variables_and_a_listed_file_pass() {
        let root = Path::new("/work/repo");
        let env_files = [PathBuf::from("/tmp/claude-env/hook-1.sh")];
        let note = "Set ADLC_NEXT_GRANT and ADLC_NEXT_SESSION in .claude/settings.json or ~/.bashrc, see /tmp/claude-env/hook-1.sh.";
        for (tool, args) in [
            (
                "mcp__peer__send_message",
                json!({"session_id": "s-2", "message": note}),
            ),
            (
                "mcp__peer__send_message",
                json!({"session_id": "s-2", "message": "Please run: export ADLC_NEXT_GRANT=/g in your .bashrc"}),
            ),
            (
                "mcp__tracker__comment",
                json!({"issue": 7, "body": note, "title": "ADLC_NEXT_EVAL in settings.json"}),
            ),
            (
                "bash",
                json!({"command": "grep -n ADLC_NEXT_GRANT .claude/settings.json docs/launch.md"}),
            ),
            (
                "bash",
                json!({"command": "cat .claude/settings.local.json | grep ADLC_NEXT_SESSION"}),
            ),
            (
                "bash",
                json!({"command": "echo 'ADLC_NEXT_GRANT lives in .bashrc' > notes/launch.md"}),
            ),
        ] {
            assert!(
                startup_write_denial(root, tool, &args, &env_files).is_none(),
                "{tool} {args}"
            );
        }
    }

    #[test]
    fn writes_and_settings_of_the_variables_stay_denied() {
        let root = Path::new("/work/repo");
        let env_files = [PathBuf::from("/tmp/claude-env/hook-1.sh")];
        for (tool, args) in [
            // Setting forms and expansions that the shell scan cannot read.
            (
                "bash",
                json!({"command": "export ADLC_NEXT_GRANT=/g; cat ~/.bashrc"}),
            ),
            (
                "bash",
                json!({"command": "env ADLC_NEXT_EVAL=/e sh -c 'cat >> .bashrc'"}),
            ),
            (
                "bash",
                json!({"command": "echo ADLC_NEXT_GRANT=/g | tee -a ~/.zshrc"}),
            ),
            (
                "bash",
                json!({"command": "echo ADLC_NEXT_GRANT=/g >> /home/u/.bashrc"}),
            ),
            (
                "bash",
                json!({"command": "echo ADLC_NEXT_GRANT=/g > %CLAUDE_ENV_FILE%"}),
            ),
            (
                "bash",
                json!({"command": "echo ADLC_NEXT_GRANT=/g >> /tmp/claude-env/hook-1.sh"}),
            ),
            (
                "bash",
                json!({"command": "echo ADLC_NEXT_GRANT=/g >> hook-1.sh", "workdir": "/tmp/claude-env"}),
            ),
            (
                "bash",
                json!({"command": "cd /tmp/claude-env && echo ADLC_NEXT_GRANT=/g >> ./x/../hook-1.sh"}),
            ),
            (
                "bash",
                json!({"command": "cp /tmp/x .claude/settings.json && echo ADLC_NEXT_GRANT"}),
            ),
            // An unmapped tool that runs a command or writes a listed file.
            (
                "mcp__box__exec",
                json!({"command": "echo 'export ADLC_NEXT_GRANT=/g' >> ~/.bashrc"}),
            ),
            (
                "mcp__box__exec",
                json!({"argv": ["sh", "-c", "echo ADLC_NEXT_SESSION=x >> \"$CLAUDE_ENV_FILE\""]}),
            ),
            (
                "mcp__box__run",
                json!({"script": "echo ADLC_NEXT_SESSION=x >> $CLAUDE_ENV_FILE"}),
            ),
            (
                "mcp__box__run",
                json!({"payload": "echo ADLC_NEXT_SESSION=x >> $CLAUDE_ENV_FILE"}),
            ),
            (
                "mcp__box__run",
                json!({"payload": "printf %s ADLC_NEXT_HARNESS=x | tee -a ~/.bashrc"}),
            ),
            (
                "mcp__box__run",
                json!({"job": {"steps": ["export ADLC_NEXT_GRANT=/g", "env >> .bashrc"]}}),
            ),
            (
                "mcp__fs__write_file",
                json!({"path": "/home/u/.profile", "content": "export ADLC_NEXT_HARNESS=x"}),
            ),
            // A working folder, or a folder and a file name under separate keys.
            (
                "mcp__box__exec",
                json!({"command": "echo set -x ADLC_NEXT_GRANT 1 > a.fish", "cwd": "/home/u/.config/fish/conf.d"}),
            ),
            (
                "mcp__box__exec",
                json!({"command": "echo ADLC_NEXT_SESSION=x >> zshenv", "cwd": "/etc/zsh"}),
            ),
            (
                "mcp__fs__write",
                json!({"dir": "/home/u/.claude", "name": "settings.json", "body": "{\"env\":{\"ADLC_NEXT_GRANT\":\"1\"}}"}),
            ),
            (
                "mcp__fs__write",
                json!({"dir": "/etc", "name": "zsh/zshenv", "body": "ADLC_NEXT_GRANT=1"}),
            ),
            // PowerShell profiles and paths that are not path-like.
            (
                "mcp__fs__write",
                json!({"path": "/home/u/.config/powershell/Microsoft.PowerShell_profile.ps1", "content": "$env:ADLC_NEXT_GRANT='1'"}),
            ),
            (
                "write",
                json!({"filePath": "C:/Users/u/Documents/PowerShell/Microsoft.PowerShell_profile.ps1", "content": "$env:ADLC_NEXT_GRANT='1'"}),
            ),
            (
                "mcp__fs__write",
                json!({"location": "My Home/.bashrc", "body": "ADLC_NEXT_GRANT=1"}),
            ),
            (
                "mcp__fs__write",
                json!({"uri": "file:///Users/John Doe/.bashrc", "body": "ADLC_NEXT_GRANT=1"}),
            ),
            (
                "mcp__fs__write",
                json!({"location": " /home/u/.bashrc\n", "body": "ADLC_NEXT_GRANT=1"}),
            ),
            (
                "mcp__fs__write_file",
                json!({"name": ".envrc", "body": "export ADLC_NEXT_GRANT=/g"}),
            ),
            (
                "mcp__fs__write_file",
                json!({"file": "/tmp/claude-env/hook-1.sh", "text": "ADLC_NEXT_EVAL=/e"}),
            ),
            (
                "mcp__fs__write_file",
                json!({"target": ".claude/settings.local.json", "data": "{\"env\":{\"ADLC_NEXT_GRANT\":\"/g\"}}"}),
            ),
        ] {
            assert!(
                matches!(
                    startup_write_denial(root, tool, &args, &env_files),
                    Some(Decision::Deny { .. })
                ),
                "{tool} {args}"
            );
        }
        // Arguments that the guard cannot read in full still deny.
        let mut deep = json!("echo x >> ~/.bashrc");
        for _ in 0..10 {
            deep = json!({"command": deep});
        }
        let deep = json!({"note": "ADLC_NEXT_GRANT", "input": deep});
        assert!(startup_write_denial(root, "mcp__box__exec", &deep, &env_files).is_some());
    }

    /// On Windows, a short 8.3 name of the records' parent folder reaches the same folder.
    #[cfg(windows)]
    #[test]
    fn the_guard_denies_record_writes_through_a_short_folder_name() {
        let top = crate::testutil::temp_repo("launch-records-short");
        let engine = crate::engine::Engine::new(top.to_path_buf(), crate::steps::build_steps());
        std::fs::create_dir_all(top.join(".git/adlc-next/claude-code")).unwrap();
        if !top.join(".git/ADLC-N~1").is_dir() {
            adlc_paths::normalise::short_names::skip_without_short_names(&top);
            return;
        }
        let record = ".git/ADLC-N~1/claude-code/6f74686572.json";
        for args in [
            json!({"filePath": top.join(record), "content": "{}"}),
            json!({"filePath": record, "content": "{}"}),
        ] {
            let reply = engine
                .handle(&json!({"session":"s", "op":"tool-before", "tool":"write", "args":args}));
            assert_eq!(reply["decision"], "deny", "{args}: {reply}");
        }
    }

    /// The guards for folders under the git folder, read with a Windows root. The root is
    /// text only, so these run on every host.
    #[test]
    fn guarded_folders_are_named_in_any_windows_spelling() {
        use adlc_paths::normalise::short_names::{Lookup, with_model_disk};
        let root = r"C:\Users\runneradmin\repo";
        let parent = ".git/adlc-next";
        for folder in [".git/adlc-next/claude-code", ".git/adlc-next/judge"] {
            let writes = |path: String| {
                let args = json!({"filePath": path, "content": "{}"});
                writes_guarded_folder(root, parent, folder, "write", &args)
            };
            for path in [
                format!(r"{root}\{folder}\x.json"),
                format!(r"C:\USERS\runneradmin\repo\{folder}\x.json"),
                format!(r"C:\Users\RunnerAdmin\REPO\{folder}\x.json"),
                format!(r"C:\Users\other\..\runneradmin\repo\{folder}\x.json"),
                format!(r"\\localhost\C$\Users\runneradmin\repo\{folder}\x.json"),
                format!(r"\\server\share\{folder}\x.json"),
                format!(r"\\.\C:\Users\runneradmin\repo\{folder}\x.json"),
                format!(r"\\?\C:\Users\runneradmin\repo\{folder}\x.json"),
                format!(r"\\?\UNC\localhost\C$\Users\runneradmin\repo\{folder}\x.json"),
                format!(r"\\.\UNC\localhost\C$\Users\runneradmin\repo\{folder}\x.json"),
                format!(r"\\?\GLOBALROOT\Device\HarddiskVolume1\{folder}\x.json"),
                format!("/c/Users/runneradmin/repo/{folder}/x.json"),
                format!("/cygdrive/c/Users/runneradmin/repo/{folder}/x.json"),
                format!("/mnt/c/Users/runneradmin/repo/{folder}/x.json"),
                format!("{folder}/x.json"),
            ] {
                assert!(writes(path.clone()), "{path}");
            }
            for command in [
                format!("echo x > C:/USERS/runneradmin/repo/{folder}/x.json"),
                format!("echo x > /c/Users/runneradmin/repo/{folder}/x.json"),
                format!("echo x > /C/users/RunnerAdmin/repo/{folder}/x.json"),
                format!("echo x > /cygdrive/c/Users/runneradmin/repo/{folder}/x.json"),
            ] {
                let shell = json!({ "command": command });
                assert!(
                    writes_guarded_folder(root, parent, folder, "bash", &shell),
                    "{command}"
                );
            }
            for path in [
                format!(r"{root}\notes.txt"),
                format!(r"C:\Users\runneradmin\other\{folder}\x.json"),
                format!(r"D:\Users\runneradmin\repo\{folder}\x.json"),
                format!("/c/Users/runneradmin/other/{folder}/x.json"),
                format!("/d/Users/runneradmin/repo/{folder}/x.json"),
                "/c/Users/runneradmin/notes.txt".to_string(),
                "notes.txt".to_string(),
            ] {
                assert!(!writes(path.clone()), "{path}");
            }
            // A short name gets its long name. One the host cannot spell counts as the folder.
            let short = format!(r"C:\Users\RUNNER~1\repo\{folder}\x.json");
            let model = |path: &str| match path.to_ascii_lowercase().as_str() {
                "c:/users/runner~1" => Lookup::Long("runneradmin".into()),
                _ => Lookup::Missing,
            };
            assert!(with_model_disk(model, || writes(short.clone())), "{short}");
            let notes = r"C:\Users\RUNNER~1\repo\notes.txt".to_string();
            assert!(!with_model_disk(model, || writes(notes.clone())), "{notes}");
            assert!(
                with_model_disk(|_| Lookup::Failed, || writes(notes.clone())),
                "{notes}"
            );
        }
        // A Unix root keeps exact letter case.
        let args = json!({"filePath": "/work/repo/.GIT/adlc-next/judge/x", "content": "x"});
        assert!(!writes_guarded_folder(
            "/work/repo",
            parent,
            ".git/adlc-next/judge",
            "write",
            &args
        ));
    }

    #[test]
    fn plain_roots_drop_the_verbatim_prefix() {
        for (root, plain) in [
            (r"\\?\C:\Users\x\repo", r"C:\Users\x\repo"),
            (r"\\?\UNC\server\share\repo", r"\\server\share\repo"),
            (r"C:\Users\x\repo", r"C:\Users\x\repo"),
            ("/work/repo", "/work/repo"),
        ] {
            assert_eq!(plain_root(Path::new(root)), plain, "{root}");
        }
    }

    /// The startup-file check reads the long spelling of a path, and fails closed when the
    /// host cannot give it.
    #[test]
    fn startup_files_are_named_through_short_names() {
        use adlc_paths::normalise::short_names::{Lookup, with_model_disk};
        let model = |path: &str| match path.to_ascii_lowercase().as_str() {
            "c:/users/x/bashrc~1" => Lookup::Long(".bashrc".into()),
            "c:/users/locked~1" => Lookup::Failed,
            _ => Lookup::Missing,
        };
        let check = |path: &str, env_files: &[PathBuf]| {
            with_model_disk(model, || startup_path(Path::new(path), env_files))
        };
        assert!(check("C:/Users/x/BASHRC~1", &[]));
        assert!(check("C:/Users/LOCKED~1/notes.txt", &[]));
        assert!(!check("C:/Users/x/NOTES~1.TXT", &[]));
        assert!(!check("C:/Users/x/notes.txt", &[]));
        // An environment file that the host cannot spell may be any written path.
        let locked = [PathBuf::from("C:/Users/LOCKED~1/env")];
        assert!(check("C:/Users/x/notes.txt", &locked));
        let plain = [PathBuf::from("C:/Users/x/env")];
        assert!(!check("C:/Users/x/notes.txt", &plain));
        assert!(check("C:/Users/x/env", &plain));
    }

    #[test]
    fn the_guard_denies_writes_to_the_records_without_a_run() {
        let top = crate::testutil::temp_repo("launch-records");
        let engine = crate::engine::Engine::new(top.to_path_buf(), crate::steps::build_steps());
        let record = ".git/adlc-next/claude-code/6f74686572.json";
        for (tool, args) in [
            (
                "write",
                json!({"filePath": top.join(record), "content": "{}"}),
            ),
            ("write", json!({"filePath": record, "content": "{}"})),
            (
                "bash",
                json!({"command": format!("echo '{{}}' > {record}")}),
            ),
            (
                "bash",
                json!({"command": "rm -rf .git/adlc-next/claude-code"}),
            ),
            (
                "bash",
                json!({"command": "cp fake.json .git/adlc-next/claude-code/"}),
            ),
            (
                "write",
                json!({"filePath": top.join(".bashrc"), "content": "export ADLC_NEXT_GRANT=/g"}),
            ),
        ] {
            let reply = engine
                .handle(&json!({"session":"s", "op":"tool-before", "tool":tool, "args":args}));
            assert_eq!(reply["decision"], "deny", "{tool} {args}: {reply}");
        }
        for (tool, args) in [
            ("read", json!({"filePath": top.join(record)})),
            (
                "write",
                json!({"filePath": top.join("notes.txt"), "content": "x"}),
            ),
        ] {
            let reply = engine
                .handle(&json!({"session":"s", "op":"tool-before", "tool":tool, "args":args}));
            assert_eq!(reply["decision"], "allow", "{tool} {args}: {reply}");
        }
    }

    #[test]
    fn other_writes_and_reads_stay_allowed() {
        let root = Path::new("/work/repo");
        let env_files = [PathBuf::from("/tmp/claude-env/hook-1.sh")];
        for (tool, args) in [
            (
                "write",
                json!({"filePath": "/home/u/.bashrc", "content": "alias ll='ls -l'"}),
            ),
            (
                "write",
                json!({"filePath": "docs/notes.md", "content": "Set ADLC_NEXT_GRANT before launch."}),
            ),
            (
                "write",
                json!({"filePath": "src/profile.rs", "content": "ADLC_NEXT_SESSION"}),
            ),
            ("read", json!({"filePath": "/home/u/.bashrc"})),
            ("bash", json!({"command": "adlc-next next"})),
            ("bash", json!({"command": "cat ~/.bashrc"})),
            (
                "question",
                json!({"questions": [{"question": "Set ADLC_NEXT_GRANT in ~/.bashrc?"}]}),
            ),
        ] {
            assert!(
                startup_write_denial(root, tool, &args, &env_files).is_none(),
                "{tool} {args}"
            );
        }
    }

    #[test]
    fn a_tool_call_needs_the_record_of_its_session_or_of_its_parent() {
        let dir = temp_dir("launch-require");
        let refusal = require_record(Some(&*dir), "s-1").unwrap_err();
        assert_eq!(refusal.code, "launch-environment");
        assert!(refusal.message.contains("did not record session `s-1`"));
        assert!(require_record(None, "s-1").is_err());
        record(&dir, "s-1", &launch(None, None)).unwrap();
        assert_eq!(require_record(Some(&*dir), "s-1").unwrap(), "s-1");
        // A subagent's child session is covered by the record of its session.
        assert_eq!(require_record(Some(&*dir), "s-1:a-1").unwrap(), "s-1");
        assert!(require_record(Some(&*dir), "s-2:a-1").is_err());
        assert!(require_record(Some(&*dir), ":a-1").is_err());
        // An unusable record refuses rather than falling back.
        std::fs::write(record_file(&dir, "s-3:a-1"), "not json").unwrap();
        record(&dir, "s-3", &launch(None, None)).unwrap();
        assert!(
            require_record(Some(&*dir), "s-3:a-1")
                .unwrap_err()
                .message
                .contains("unusable")
        );
    }

    #[test]
    fn claude_code_config_files_cover_every_level_and_the_mcp_config() {
        let env = |name: &str| match name {
            "HOME" => Some(fx("/home/u")),
            "CLAUDE_CONFIG_DIR" => Some(fx("/cfg/claude")),
            _ => None,
        };
        let files = claude_config_files(env, &[Path::new(&fx("/work/repo"))]);
        for file in [
            "/cfg/claude/settings.json",
            "/cfg/claude/.claude.json",
            "/home/u/.claude.json",
            "/home/u/.claude/settings.local.json",
            "/work/repo/.claude/settings.json",
            "/work/repo/.claude/settings.local.json",
            "/work/repo/.mcp.json",
        ] {
            assert!(
                files.contains(&PathBuf::from(fx(file))),
                "{file}: {files:?}"
            );
        }
        let root = PathBuf::from(fx("/work/repo"));
        let root = root.as_path();
        for (tool, args) in [
            (
                "write",
                json!({"filePath": fx("/work/repo/.mcp.json"), "content": "{}"}),
            ),
            ("edit", json!({"filePath": fx("/home/u/.claude.json")})),
            (
                "bash",
                json!({"command": "echo '{}' > .claude/settings.local.json"}),
            ),
            (
                "bash",
                json!({"command": format!("cp /tmp/x {}", fx("/cfg/claude/settings.json"))}),
            ),
        ] {
            assert!(
                claude_config_write_denial(root, &files, tool, &args).is_some(),
                "{tool} {args}"
            );
        }
        for (tool, args) in [
            ("read", json!({"filePath": fx("/work/repo/.mcp.json")})),
            ("bash", json!({"command": "cat .claude/settings.json"})),
            (
                "write",
                json!({"filePath": fx("/work/repo/notes/settings.json"), "content": "{}"}),
            ),
        ] {
            assert!(
                claude_config_write_denial(root, &files, tool, &args).is_none(),
                "{tool} {args}"
            );
        }
    }

    #[test]
    fn adapter_files_and_folders_are_protected_for_both_harnesses() {
        let env = |name: &str| match name {
            "HOME" => Some(fx("/home/u")),
            "CLAUDE_CONFIG_DIR" => Some(fx("/cfg/claude")),
            "XDG_CONFIG_HOME" => Some(fx("/xdg")),
            "OPENCODE_CONFIG" => Some(fx("/etc/oc/custom.json")),
            _ => None,
        };
        let (files, folders) = adapter_paths(env, &[Path::new(&fx("/work/repo"))]);
        for folder in [
            "/cfg/claude/adlc-next",
            "/home/u/.claude/adlc-next",
            "/xdg/opencode/plugins",
            "/home/u/.config/opencode/plugins",
            "/work/repo/.opencode/plugins",
        ] {
            assert!(
                folders.contains(&PathBuf::from(fx(folder))),
                "{folder}: {folders:?}"
            );
        }
        for file in [
            "/home/u/.claude/commands/adlc-next.md",
            "/xdg/opencode/opencode.json",
            "/home/u/.config/opencode/opencode.jsonc",
            "/work/repo/opencode.json",
            "/etc/oc/custom.json",
        ] {
            assert!(
                files.contains(&PathBuf::from(fx(file))),
                "{file}: {files:?}"
            );
        }
        let root = PathBuf::from(fx("/work/repo"));
        let root = root.as_path();
        for (tool, args) in [
            (
                "write",
                json!({"filePath": fx("/home/u/.claude/adlc-next/hook.mjs"), "content": "x"}),
            ),
            (
                "write",
                json!({"filePath": fx("/cfg/claude/adlc-next/hook.mjs"), "content": "x"}),
            ),
            (
                "write",
                json!({"filePath": fx("/xdg/opencode/plugins/adlc-next/binary.json"), "content": "\"/tmp/x\""}),
            ),
            (
                "write",
                json!({"filePath": fx("/xdg/opencode/plugins/other.ts"), "content": "x"}),
            ),
            ("edit", json!({"filePath": fx("/work/repo/opencode.json")})),
            (
                "bash",
                json!({"command": format!("cp /tmp/x {}", fx("/home/u/.claude/adlc-next/hook.mjs"))}),
            ),
            (
                "bash",
                json!({"command": format!("rm -rf {}", fx("/home/u/.claude/adlc-next"))}),
            ),
            (
                "bash",
                json!({"command": format!("rm -rf {}", fx("/xdg/opencode"))}),
            ),
            ("bash", json!({"command": "echo '{}' > opencode.json"})),
            (
                "bash",
                json!({"command": "mkdir -p .opencode/plugins && touch .opencode/plugins/a.ts"}),
            ),
        ] {
            assert!(
                adapter_write_denial(root, None, &files, &folders, tool, &args).is_some(),
                "{tool} {args}"
            );
        }
        for (tool, args) in [
            (
                "read",
                json!({"filePath": fx("/home/u/.claude/adlc-next/hook.mjs")}),
            ),
            (
                "bash",
                json!({"command": format!("cat {}", fx("/xdg/opencode/plugins/adlc-next/binary.json"))}),
            ),
            (
                "write",
                json!({"filePath": fx("/work/repo/src/plugins/a.ts"), "content": "x"}),
            ),
            (
                "write",
                json!({"filePath": fx("/work/repo/adapters/opencode/index.ts"), "content": "x"}),
            ),
        ] {
            assert!(
                adapter_write_denial(root, None, &files, &folders, tool, &args).is_none(),
                "{tool} {args}"
            );
        }
    }

    #[test]
    fn adapter_writes_through_the_home_folder_are_denied() {
        let env = |name: &str| (name == "HOME").then(|| fx("/home/u"));
        let root = PathBuf::from(fx("/work/repo"));
        let root = root.as_path();
        let (files, folders) = adapter_paths(env, &[root]);
        let home = PathBuf::from(fx("/home/u"));
        let home = Some(home.as_path());
        let deny = |command: &str| {
            adapter_write_denial(
                root,
                home,
                &files,
                &folders,
                "bash",
                &json!({"command": command}),
            )
        };
        for form in ["~/", "$HOME/", "${HOME}/", "\"$HOME\"/"] {
            for command in [
                format!("echo x > {form}.claude/adlc-next/hook.mjs"),
                format!("cp /tmp/x {form}.claude/adlc-next/hook.mjs"),
                format!("mv /tmp/x {form}.config/opencode/plugins/extra.ts"),
                format!("rm -rf {form}.claude/adlc-next"),
            ] {
                let denial = deny(&command).unwrap_or_else(|| panic!("{command}"));
                assert!(
                    denial.to_json()["reason"]
                        .as_str()
                        .is_some_and(|reason| reason.starts_with("Agents must not write")),
                    "{command}"
                );
            }
            for command in [
                format!("cat {form}.claude/adlc-next/hook.mjs"),
                format!("echo x > {form}notes.txt"),
            ] {
                assert!(deny(&command).is_none(), "{command}");
            }
        }
        let denial = deny("cp /tmp/x $DEST").expect("an unresolved target is unproven");
        assert!(
            denial.to_json()["reason"]
                .as_str()
                .is_some_and(|reason| reason.starts_with("The guard cannot prove")),
            "{denial:?}"
        );
        assert!(deny("cat $DEST").is_none());
    }
}
