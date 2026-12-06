//! The owner's update of the installed core from chat: confirm kind `update-core`.
//!
//! - The request resolves the exact target: the executable that runs, and a release with the checksum of its
//!   download, or one commit of the main branch. The page shows it, and the confirmation binds it.
//! - Only a click on the core's page installs it. The install reuses the checks of `adlc-next update`: the
//!   release checksum, the version check, the atomic swap and doctor. It holds the update lock throughout.

use crate::build_info::REPOSITORY;
use crate::refusal::Refusal;
use crate::update::{self, Commit, Failure, Release, TempFolder, UpdateLock};
use serde_json::{Value, json};
use std::cmp::Ordering;
use std::path::{Path, PathBuf};
use std::time::Duration;

pub(crate) const KIND: &str = "update-core";
pub(crate) const YES: &str = "Yes, install this core";
pub(crate) const NO: &str = "Keep the current core";

/// The adapter stops the page's process after ten minutes. The build and doctor stop well before that, so
/// the reply can say what happened.
const BUILD_LIMIT: Duration = Duration::from_secs(450);
const DOCTOR_LIMIT: Duration = Duration::from_secs(60);

/// The installed executable as it is now.
struct Probe {
    path: PathBuf,
    sha256: String,
    line: String,
    version: String,
    /// A release build prints only `adlc-next <version>`.
    release: bool,
}

fn refusal(failure: Failure) -> Refusal {
    Refusal::new("update-failed", failure.message, failure.next)
}

fn probe() -> Result<Probe, Failure> {
    let path = update::running_exe().map_err(|error| {
        Failure::new(
            format!("Cannot find the running adlc-next: {error}."),
            "Restart OpenCode so it runs the installed adlc-next, then ask again.",
        )
    })?;
    if !cfg!(unix) {
        return Err(Failure::new(
            "Installing a new adlc-next works on macOS and Linux only.",
            "Build from source on this computer: see docs/getting-started.md.",
        ));
    }
    let sha256 = update::sha256_file(&path)?;
    let line = update::check_version(&path, None).map_err(|failure| {
        Failure::new(
            format!(
                "The installed adlc-next at {} does not report its version: {}",
                path.display(),
                failure.message
            ),
            "Run adlc-next doctor in a terminal, then ask again.",
        )
    })?;
    let version = line
        .strip_prefix("adlc-next ")
        .and_then(|rest| rest.split(' ').next())
        .unwrap_or_default()
        .to_owned();
    let release = line == format!("adlc-next {version}");
    Ok(Probe {
        path,
        sha256,
        line,
        version,
        release,
    })
}

/// What the request resolved and the page showed.
pub(crate) struct Prepared {
    pub detail: String,
    pub params: Value,
    pub snapshot: String,
}

fn bad_request(message: &str) -> Refusal {
    Refusal::new(
        "bad-request",
        message,
        "Pass params target `release` with an optional tag such as v1.2.3, or target `main`.",
    )
}

/// Resolve the target that the agent asked for and build the page text. Nothing is installed.
pub(crate) fn request(params: &Value, reason: &str) -> Result<Prepared, Refusal> {
    let Some(fields) = params.as_object() else {
        return Err(bad_request("Confirmation params must be an object."));
    };
    if fields
        .keys()
        .any(|key| !matches!(key.as_str(), "target" | "tag"))
    {
        return Err(bad_request(
            "An update-core confirmation takes only target and tag.",
        ));
    }
    let target = params["target"].as_str().unwrap_or_default();
    let tag = match params.get("tag") {
        None | Some(Value::Null) => None,
        Some(Value::String(tag)) if update::is_release_tag(tag) => Some(tag.as_str()),
        Some(_) => return Err(bad_request("The tag is not a release tag such as v1.2.3.")),
    };
    if target != "release" && tag.is_some() {
        return Err(bad_request("Only target `release` takes a tag."));
    }
    let probe = probe().map_err(refusal)?;
    if update::installed_by_npm(&probe.path) {
        let next = update::npm_next(&match (target, tag) {
            ("main", _) => update::Target::Branch("main".into()),
            (_, Some(tag)) => update::Target::Release(tag.into()),
            _ => update::Target::Newest,
        });
        return Err(Refusal::new(
            "update-npm",
            format!("This adlc-next came from npm: {}.", probe.path.display()),
            format!("{next} Ask the owner to run it in their terminal."),
        ));
    }
    let mut tools = vec![Tool::resolve("gh").map_err(refusal)?];
    let _pinned = update::Pinned::new(&tools_map(&tools));
    let mut plan = match target {
        "release" => {
            let release = match tag {
                Some(tag) => update::release_by_tag(tag),
                None => update::list_releases().and_then(|releases| {
                    releases.into_iter().next().ok_or_else(|| {
                        Failure::new(
                            format!("No releases found in {REPOSITORY}."),
                            "Check gh auth status, then retry.",
                        )
                    })
                }),
            }
            .map_err(refusal)?;
            if probe.release && release.version == probe.version {
                return Err(Refusal::new(
                    "update-current",
                    format!("adlc-next {} is already installed.", release.version),
                    "Nothing changed. Pick another release, or target main.",
                ));
            }
            if update::compare_versions(&release.version, &probe.version) == Some(Ordering::Less) {
                return Err(Refusal::new(
                    "update-older",
                    format!(
                        "{} is older than the installed adlc-next {}.",
                        release.tag, probe.version
                    ),
                    format!(
                        "Ask the owner to run adlc-next update {} in their terminal to go back to an older release.",
                        release.tag
                    ),
                ));
            }
            let (asset, sha256) = update::release_checksum(&release).map_err(refusal)?;
            if asset.ends_with(".tar.gz") {
                tools.push(Tool::resolve("tar").map_err(refusal)?);
            }
            json!({"target":"release","tag":release.tag,"version":release.version,"prerelease":release.prerelease,"asset":asset,"sha256":sha256})
        }
        "main" => {
            tools.push(Tool::resolve("cargo").map_err(refusal)?);
            let _pinned = update::Pinned::new(&tools_map(&tools));
            update::cargo_ready().map_err(refusal)?;
            let commit = update::branch_commit("main").map_err(refusal)?;
            let shown =
                crate::build_info::local_time(commit.time, &crate::build_info::local_zone());
            json!({"target":"main","commit":commit.sha,"time":commit.time,"timeShown":shown})
        }
        _ => {
            return Err(bad_request(
                "An update-core confirmation needs target `release` or `main`.",
            ));
        }
    };
    plan["executable"] = json!(probe.path.to_string_lossy());
    plan["installedSha256"] = json!(probe.sha256);
    plan["installedLine"] = json!(probe.line);
    plan["tools"] = json!(tools);
    plan["reason"] = json!(one_line(reason));
    let detail = describe(&plan).ok_or_else(|| bad_request("The target cannot be shown."))?;
    let snapshot = digest(&plan);
    Ok(Prepared {
        detail,
        params: json!({"target":target,"plan":plan}),
        snapshot,
    })
}

/// A program the install runs, bound by its canonical path and content.
#[derive(serde::Serialize, serde::Deserialize, Clone, PartialEq, Eq, Debug)]
struct Tool {
    name: String,
    path: String,
    sha256: String,
}

impl Tool {
    fn resolve(name: &'static str) -> Result<Self, Failure> {
        let path = update::find_program(name)?;
        Ok(Self {
            name: name.into(),
            sha256: update::sha256_file(&path)?,
            path: path.to_string_lossy().into_owned(),
        })
    }
}

fn tools_map(tools: &[Tool]) -> Vec<(&'static str, PathBuf)> {
    tools
        .iter()
        .filter_map(|tool| {
            let name = match tool.name.as_str() {
                "gh" => "gh",
                "cargo" => "cargo",
                "tar" => "tar",
                _ => return None,
            };
            Some((name, PathBuf::from(&tool.path)))
        })
        .collect()
}

/// The agent's reason on one line, without control characters, so it cannot add lines to the page.
fn one_line(reason: &str) -> String {
    let flat: String = reason
        .chars()
        .map(|c| if c.is_control() { ' ' } else { c })
        .collect::<String>()
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ");
    if flat.chars().count() > 300 {
        format!("{}…", flat.chars().take(299).collect::<String>())
    } else {
        flat
    }
}

/// The page text, made only from the plan. The click finds this text on the page it confirms, so what is
/// installed is what was shown.
fn describe(plan: &Value) -> Option<String> {
    let text = |key: &str| plan[key].as_str();
    let tools: Vec<Tool> = serde_json::from_value(plan["tools"].clone()).ok()?;
    let mut lines = vec![
        "Install a new adlc-next core.".to_owned(),
        format!("Executable: {}", text("executable")?),
        format!("Installed now: {}", text("installedLine")?),
        format!("SHA-256 now: {}", text("installedSha256")?),
    ];
    match text("target")? {
        "release" => {
            let kind = if plan["prerelease"].as_bool()? {
                "pre-release"
            } else {
                "stable"
            };
            lines.push(format!(
                "New core: release {} ({kind}), version {}",
                text("tag")?,
                text("version")?
            ));
            lines.push(format!("Download: {}", text("asset")?));
            lines.push(format!("SHA-256 of the download: {}", text("sha256")?));
            lines.push("The install refuses a download with any other checksum.".into());
        }
        "main" => {
            lines.push(format!(
                "New core: a build of the main branch at commit {} ({})",
                text("commit")?,
                text("timeShown")?
            ));
            lines.push("Warning: this is a branch build, not a release. Its code may not be reviewed or tested like a release. The install builds exactly this commit, even if main moves.".into());
        }
        _ => return None,
    }
    for tool in &tools {
        lines.push(format!(
            "Runs {}: {} (SHA-256 {})",
            tool.name, tool.path, tool.sha256
        ));
    }
    lines.push(format!(
        "Reason given by the agent, not checked by the core: {}",
        text("reason")?
    ));
    lines.push(format!("After the install: {}", update::RESTART_NOTICE));
    Some(lines.join("\n"))
}

fn digest(plan: &Value) -> String {
    adlc_evidence::sha256(&serde_json::to_vec(plan).expect("plan serializes"))
}

fn stale(message: impl Into<String>) -> Refusal {
    Refusal::new(
        "update-stale",
        message,
        "Nothing changed. Call confirm with kind update-core again to see the current core.",
    )
}

/// Install the target of a clicked, current page. The caller has consumed the page and checked the session.
pub(crate) fn confirmed(pending: &Value) -> Result<Value, Refusal> {
    let plan = &pending["params"]["plan"];
    // The page must show exactly what the plan installs.
    let shown = describe(plan)
        .map(|text| crate::confirm::html_escape(&text))
        .ok_or_else(|| stale("The confirmation does not match its page."))?;
    if pending["snapshot"].as_str() != Some(digest(plan).as_str())
        || !pending["page"]["parameters"]["html"]
            .as_str()
            .is_some_and(|html| html.contains(&shown))
    {
        return Err(stale("The confirmation does not match its page."));
    }
    let text = |key: &str| {
        plan[key].as_str().map(str::to_owned).ok_or_else(|| {
            Refusal::new(
                "confirmation-io",
                format!("The confirmation lacks {key}."),
                "Call confirm with kind update-core again.",
            )
        })
    };
    let executable = PathBuf::from(text("executable")?);
    let installed_sha = text("installedSha256")?;
    let current = update::running_exe()
        .map_err(|error| stale(format!("Cannot find the running adlc-next: {error}.")))?;
    if current != executable {
        return Err(stale(format!(
            "The page named {}, but the running adlc-next is {}.",
            executable.display(),
            current.display()
        )));
    }
    if update::installed_by_npm(&executable) {
        return Err(Refusal::new(
            "update-npm",
            format!("This adlc-next came from npm: {}.", executable.display()),
            update::npm_next(&update::Target::Newest),
        ));
    }
    let _lock = UpdateLock::take(&executable).map_err(refusal)?;
    // Another install can finish between the page and the lock; the page then names an old core.
    let now = update::sha256_file(&executable).map_err(refusal)?;
    if now != installed_sha {
        return Err(stale(format!(
            "{} changed after the page was shown.",
            executable.display()
        )));
    }
    // The install runs exactly the programs that the page named.
    let tools: Vec<Tool> = serde_json::from_value(plan["tools"].clone())
        .map_err(|_| stale("The page names no programs."))?;
    for tool in &tools {
        if update::sha256_file(Path::new(&tool.path)).ok().as_deref() != Some(tool.sha256.as_str())
        {
            return Err(stale(format!(
                "{} changed after the page was shown.",
                tool.path
            )));
        }
    }
    let _pinned = update::Pinned::new(&tools_map(&tools));
    let folder = TempFolder::new().map_err(refusal)?;
    let unchanged = |failure: Failure| {
        Refusal::new(
            "update-failed",
            failure.message,
            format!(
                "{} The installed core at {} did not change.",
                failure.next,
                executable.display()
            ),
        )
    };
    let (binary, expected, line) = match text("target")?.as_str() {
        "release" => {
            let tag = text("tag")?;
            let version = text("version")?;
            let sha256 = text("sha256")?;
            let release: Release = update::release_by_tag(&tag).map_err(unchanged)?;
            if release.version != version {
                return Err(stale(format!(
                    "Release {tag} changed after the page was shown."
                )));
            }
            let fetched =
                update::fetch_release(&release, &folder.0, &mut |_| {}).map_err(unchanged)?;
            if fetched.sha256 != sha256 || fetched.asset != text("asset")? {
                return Err(unchanged(Failure::new(
                    format!(
                        "The download of {tag} has SHA-256 {}, not {sha256} as the page showed.",
                        fetched.sha256
                    ),
                    "Nothing changed. Ask the owner to check the release.",
                )));
            }
            let line = update::check_version(&fetched.binary, Some(&version)).map_err(unchanged)?;
            (fetched.binary, fetched.binary_sha256, line)
        }
        "main" => {
            let sha = text("commit")?;
            let time = plan["time"]
                .as_i64()
                .ok_or_else(|| stale("The page has no commit time."))?;
            if sha.len() != 40 || !adlc_evidence::object_id(&sha) {
                return Err(stale("The page has no full commit."));
            }
            let commit = Commit { sha, time };
            let binary = update::build_commit("main", &commit, &folder.0, Some(BUILD_LIMIT))
                .map_err(unchanged)?;
            // Hash the build output at once; the install copies only these bytes.
            let built = update::sha256_file(&binary).map_err(unchanged)?;
            let line = update::check_version(&binary, None).map_err(unchanged)?;
            if !line.contains(&format!("(main {}", &commit.sha[..8])) {
                return Err(unchanged(Failure::new(
                    format!(
                        "The build reports {line:?}, not main at {}.",
                        &commit.sha[..8]
                    ),
                    "Nothing changed. Report this with the commit.",
                )));
            }
            (binary, built, line)
        }
        _ => return Err(stale("The page names no target.")),
    };
    update::swap_checked(&binary, &executable, &expected).map_err(unchanged)?;
    let commit = plan["commit"].as_str();
    installed(&executable, &line, commit, &folder.0)
}

/// Install the release executable that a checked remote update-core decision names (contract §7.2,
/// "Remote decisions"). The caller checked the signature, the run, the repository, this machine's target
/// and the time window. `binary` is `sha256:` and the executable's hex digest, as the owner's machine read
/// it from the release.
///
/// The download travels through this machine's `gh` and `tar`, which an agent may have replaced. That
/// does not matter: the install copies only bytes whose SHA-256 is `binary`, from one read
/// ([`update::swap_checked`]). A file that changes after any check is refused, never installed.
pub(crate) fn remote_install(
    tag: &str,
    binary: &str,
    downgrade: bool,
) -> Result<Value, (&'static str, String)> {
    use adlc_signals::remote::Refused;
    let failed = |failure: Failure| {
        (
            "update-failed",
            format!(
                "{} {} The installed core did not change.",
                failure.message, failure.next
            ),
        )
    };
    let expected = binary
        .strip_prefix("sha256:")
        .filter(|hex| hex.len() == 64)
        .ok_or((
            Refused::Invalid.as_str(),
            "The decision names no executable SHA-256. Sign a new decision.".to_string(),
        ))?;
    if !cfg!(unix) {
        return Err(failed(Failure::new(
            "Installing a new adlc-next works on macOS and Linux only.",
            "Build from source on this computer: see docs/getting-started.md.",
        )));
    }
    let executable = update::running_exe().map_err(|error| {
        failed(Failure::new(
            format!("Cannot find the running adlc-next: {error}."),
            "Run the installed adlc-next, then ask the owner to sign again.",
        ))
    })?;
    if update::installed_by_npm(&executable) {
        return Err((
            "update-npm",
            format!(
                "This adlc-next came from npm: {}. {}",
                executable.display(),
                update::npm_next(&update::Target::Release(tag.into()))
            ),
        ));
    }
    let _lock = UpdateLock::take(&executable).map_err(failed)?;
    if update::sha256_file(&executable).map_err(failed)? == expected {
        return Ok(json!({
            "installed": false,
            "executable": executable.to_string_lossy(),
            "text": format!("{} already holds this executable. Nothing changed.", executable.display()),
        }));
    }
    let release: Release = update::release_by_tag(tag).map_err(failed)?;
    if release.tag != tag {
        return Err(failed(Failure::new(
            format!("GitHub returned release {} for {tag}.", release.tag),
            "Retry later.",
        )));
    }
    // The agent hands the owner the command, so it could name a release with a known gap. An older
    // release installs only when the signed decision says `downgrade: true`.
    if !downgrade
        && update::compare_versions(&release.version, crate::version()) == Some(Ordering::Less)
    {
        return Err((
            "update-older",
            format!(
                "{tag} is older than the running adlc-next {}. The installed core did not change. To go back to an older release, the owner signs again with --downgrade.",
                crate::version()
            ),
        ));
    }
    let folder = TempFolder::new().map_err(failed)?;
    let fetched = update::fetch_release(&release, &folder.0, &mut |_| {}).map_err(failed)?;
    if fetched.binary_sha256 != expected {
        return Err((
            Refused::Binary.as_str(),
            format!(
                "The executable of {tag} on this machine has SHA-256 {}, not {expected} as the decision names. The installed core did not change. Ask the owner to check the release and the target, then sign again.",
                fetched.binary_sha256
            ),
        ));
    }
    let line = update::check_version(&fetched.binary, Some(&release.version)).map_err(failed)?;
    // One read of the file: its hash must be the signed one, and those bytes are what is installed.
    update::swap_checked(&fetched.binary, &executable, expected).map_err(failed)?;
    let (passed, output) = update::doctor_quiet(&executable, &folder.0, DOCTOR_LIMIT);
    let text = if passed {
        format!(
            "Installed {line} at {}. Doctor passed. {}",
            executable.display(),
            update::RESTART_NOTICE
        )
    } else {
        format!(
            "Installed {line} at {}, but doctor reported a problem: {output} Ask the owner to run adlc-next doctor and fix what it reports. {}",
            executable.display(),
            update::RESTART_NOTICE
        )
    };
    Ok(json!({
        "installed": true,
        "executable": executable.to_string_lossy(),
        "version": line,
        "sha256": binary,
        "doctor": if passed { "passed" } else { "failed" },
        "text": text,
    }))
}

/// After the swap: the new binary is in place, so every reply from here says so.
fn installed(
    executable: &Path,
    line: &str,
    commit: Option<&str>,
    folder: &Path,
) -> Result<Value, Refusal> {
    let built = commit
        .map(|commit| format!(" Built from main at commit {commit}."))
        .unwrap_or_default();
    let (passed, output) = update::doctor_quiet(executable, folder, DOCTOR_LIMIT);
    if !passed {
        return Err(Refusal::new(
            "update-doctor-failed",
            format!(
                "The new core {line} is installed at {}.{built} But doctor reported a problem: {output}",
                executable.display()
            ),
            format!(
                "Ask the owner to run adlc-next doctor in a terminal and fix what it reports. {}",
                update::RESTART_NOTICE
            ),
        ));
    }
    Ok(json!({
        "ok": true,
        "installed": true,
        "executable": executable.to_string_lossy(),
        "version": line,
        "doctor": "passed",
        "commit": commit,
        "text": format!(
            "Installed {line} at {}.{built} Doctor passed. {}",
            executable.display(),
            update::RESTART_NOTICE
        ),
    }))
}

/// Only the owner updates the installed core: on the core's confirmation page or in a terminal. This holds
/// with or without an open run, for shell calls and for command-like arguments of unmapped tools. A named
/// write to the running executable, or to a link on PATH that leads to it, counts as an update. So does a
/// named write to the executable's folder when that folder is inside the working tree.
pub(crate) fn tool_denial(
    tool: &str,
    args: &Value,
    roots: &[&std::path::Path],
    harness: &str,
) -> Option<adlc_paths::decide::Decision> {
    if matches!(tool.to_ascii_lowercase().as_str(), "bash" | "shell")
        || !adlc_paths::tools::known_tool(tool)
    {
        let denial = adlc_paths::tools::command_texts(args)
            .unwrap_or_default()
            .iter()
            .find_map(|command| adlc_paths::shell::core_update_denial(command));
        if let Some(denial) = denial {
            return Some(adlc_paths::decide::core_update_denial(denial, harness));
        }
    }
    let executable = crate::update::running_exe().ok()?;
    let named = |protected: &Path| {
        matches!(
            adlc_paths::decide::protected_file_write(roots[0], protected, tool, args),
            Some(adlc_paths::decide::ProtectedWrite::Named)
        )
    };
    let in_tree = roots.iter().any(|root| {
        root.canonicalize()
            .is_ok_and(|root| executable.starts_with(root))
    });
    let folder = executable.parent().filter(|_| in_tree);
    let started = if cfg!(test) {
        None
    } else {
        std::env::current_exe().ok()
    };
    let paths = protected_paths(&executable, started, std::env::var_os("PATH"));
    let home = std::env::var_os("HOME").map(PathBuf::from);
    if matches!(tool.to_ascii_lowercase().as_str(), "bash" | "shell")
        && let Some(command) = args["command"].as_str()
        && let Some(part) = core_write(command, &paths, home.as_deref())
    {
        return Some(update_denial_naming(&part, harness));
    }
    paths
        .iter()
        .map(PathBuf::as_path)
        .chain(folder)
        .find(|path| named(path))
        .map(|path| update_denial_naming(&format!("It writes `{}`.", path.display()), harness))
}

/// The update denial, with the part of the call that matched after its reason.
fn update_denial_naming(part: &str, harness: &str) -> adlc_paths::decide::Decision {
    match adlc_paths::decide::core_update_denial(
        adlc_paths::shell::CoreUpdateDenial::Update,
        harness,
    ) {
        adlc_paths::decide::Decision::Deny { reason, next } => adlc_paths::decide::Decision::Deny {
            reason: format!("{reason} {part}"),
            next,
        },
        allow => allow,
    }
}

/// Whether a shell command may write the core. See [`core_write`].
#[cfg(test)]
fn writes_core(command: &str, paths: &[PathBuf], home: Option<&Path>) -> bool {
    core_write(command, paths, home).is_some()
}

/// The part of a shell command that may write the core, as a sentence for the denial: a writing program, or a
/// redirect, that names the executable, a link to it, or their folder. `~` and `$HOME` count as the home folder.
/// The guard's write scan reads only the forms it knows, so this text check covers downloads, archives, copies
/// and redirects as well. A program in the folder that a command runs by its path is not a write target, so
/// `/usr/local/bin/node --version` does not count. The core's own path always counts.
fn core_write(command: &str, paths: &[PathBuf], home: Option<&Path>) -> Option<String> {
    let mut text = command.to_owned();
    if let Some(home) = home.and_then(Path::to_str) {
        for form in [
            "\"${HOME}\"/",
            "\"$HOME\"/",
            "'~'/",
            "\"${HOME}/",
            "\"$HOME/",
            "${HOME}/",
            "$HOME/",
            "~/",
        ] {
            text = text.replace(form, &format!("{home}/"));
        }
    }
    let mut targets: Vec<String> = Vec::new();
    for path in paths {
        targets.push(path.to_string_lossy().into_owned());
        if let Some(folder) = path.parent() {
            targets.push(folder.to_string_lossy().into_owned());
        }
    }
    let names = |rest: &str| {
        let rest = rest.trim_start_matches(['\'', '"']);
        targets.iter().any(|target| {
            rest.strip_prefix(target.as_str()).is_some_and(|after| {
                after.is_empty()
                    || after.starts_with(|c: char| {
                        c == '/' || c == '\'' || c == '"' || c.is_whitespace() || c == ';'
                    })
            })
        })
    };
    // A redirect into a protected path.
    let redirect = text.match_indices('>').find_map(|(at, _)| {
        let rest = text[at + 1..]
            .trim_start_matches(['>', '|', '&'])
            .trim_start();
        names(rest).then(|| rest.split_whitespace().next().unwrap_or(rest))
    });
    if let Some(target) = redirect {
        return Some(format!("It redirects output into `{target}`."));
    }
    let spans = word_spans(&text);
    let words: Vec<&str> = spans.iter().map(|(_, word)| *word).collect();
    // A plain word that starts a command is the program it runs.
    let runs_program = |at: usize, word: &str| {
        command_start(&text, at)
            && word.chars().all(|c| {
                c.is_ascii_alphanumeric() || matches!(c, '/' | '.' | '_' | '-' | '+' | ',')
            })
    };
    // A word in the folder that a command runs as its program names another program, not a write target.
    let runs_other_program = |at: usize, word: &str| {
        runs_program(at, word)
            && !paths
                .iter()
                .any(|path| word.starts_with(path.to_string_lossy().as_ref()))
            && paths.iter().filter_map(|path| path.parent()).any(|folder| {
                word.strip_prefix(folder.to_string_lossy().as_ref())
                    .and_then(|after| after.strip_prefix('/'))
                    .is_some_and(|name| other_program_name(name, paths))
            })
    };
    let mentioned = spans.iter().find_map(|&(at, word)| {
        let named = names(word) && !runs_other_program(at, word)
            || word.split_once('=').is_some_and(|(_, value)| names(value));
        named.then_some(word)
    });
    let writer = words.iter().copied().find(|word| {
        let program = word
            .trim_matches(|c| c == '\'' || c == '"')
            .rsplit('/')
            .next()
            .unwrap_or(word);
        matches!(
            program,
            "cp" | "mv"
                | "install"
                | "ln"
                | "tee"
                | "dd"
                | "curl"
                | "wget"
                | "tar"
                | "bsdtar"
                | "unzip"
                | "rsync"
                | "scp"
                | "gh"
                | "ditto"
                | "rename"
                | "truncate"
                | "sponge"
                | "sed"
                | "perl"
                | "patch"
                | "rm"
                | "unlink"
                | "chmod"
                | "cargo"
        )
    });
    // After a `cd`, a relative path can name the core: compare the parts below the home folder, and the file
    // name as the last part of a word. The folder a `cd` names is not a write target, so a repository folder
    // called adlc-next, or a run folder under it, does not count.
    let moved = words.iter().any(|word| *word == "cd" || *word == "pushd");
    let names_core_file = |word: &str| {
        let word = word
            .trim_matches(|c| c == '\'' || c == '"')
            .trim_end_matches('/');
        let last = word.rsplit(['/', '\\']).next().unwrap_or(word);
        last == "adlc-next"
            || paths
                .iter()
                .filter_map(|path| path.file_name().and_then(|name| name.to_str()))
                .any(|name| name == last)
    };
    // A program that a command runs, such as `adlc-next doctor`, is not a write target either.
    let file_named = spans.iter().enumerate().any(|(index, &(at, word))| {
        let cd_folder = index > 0 && matches!(words[index - 1], "cd" | "pushd");
        !cd_folder && !runs_program(at, word) && names_core_file(word)
    });
    let relative = moved
        && paths.iter().any(|path| {
            let below = home.and_then(|home| path.strip_prefix(home).ok());
            file_named
                || below.is_some_and(|below| {
                    below
                        .parent()
                        .and_then(Path::to_str)
                        .is_some_and(|folder| !folder.is_empty() && text.contains(folder))
                })
        });
    let writer = writer?;
    let writer = writer
        .trim_matches(|c| c == '\'' || c == '"')
        .rsplit('/')
        .next()
        .unwrap_or(writer);
    if let Some(word) = mentioned {
        Some(format!(
            "It names `{word}` with the writing program `{writer}`."
        ))
    } else {
        relative.then(|| {
            format!("After `cd` or `pushd`, it names the core's folder or file with the writing program `{writer}`.")
        })
    }
}

/// The words of a shell command with their byte offsets. Blanks and `;`, `|`, `&`, `(`, `)` and backticks
/// separate words.
fn word_spans(text: &str) -> Vec<(usize, &str)> {
    let mut spans = Vec::new();
    let mut start = None;
    for (at, c) in text.char_indices() {
        let separator = c.is_whitespace() || matches!(c, ';' | '|' | '&' | '(' | ')' | '`');
        match (separator, start) {
            (true, Some(from)) => {
                spans.push((from, &text[from..at]));
                start = None;
            }
            (false, None) => start = Some(at),
            _ => {}
        }
    }
    if let Some(from) = start {
        spans.push((from, &text[from..]));
    }
    spans
}

/// Whether the word at byte `at` is the first word of a simple command: the first word of a line, or a word after
/// a `;`, `&` or `|` operator. The word before must be the operator alone, or plain text that ends in it. A quote,
/// backslash, `$`, redirect or glob there could make the operator part of an argument, so such a word is not a
/// command start.
fn command_start(text: &str, at: usize) -> bool {
    let before = text[..at].trim_end_matches([' ', '\t']);
    if before.is_empty() || before.ends_with('\n') {
        return true;
    }
    let last = before.rsplit(char::is_whitespace).next().unwrap_or(before);
    last.ends_with([';', '&', '|'])
        && last.chars().all(|c| {
            c.is_ascii_alphanumeric()
                || matches!(
                    c,
                    ';' | '&' | '|' | '/' | '.' | '_' | '-' | '+' | ',' | ':' | '=' | '%' | '@'
                )
        })
}

/// Whether `name`, one part below a protected folder, names a program other than the core. A name that starts
/// with `adlc` in any case, a protected file name, `.` and `..` all count as the core.
fn other_program_name(name: &str, paths: &[PathBuf]) -> bool {
    !name.is_empty()
        && !name.contains('/')
        && name != "."
        && name != ".."
        && !name.to_ascii_lowercase().starts_with("adlc")
        && !paths
            .iter()
            .filter_map(|path| path.file_name().and_then(|name| name.to_str()))
            .any(|file| file.eq_ignore_ascii_case(name))
}

/// The executable, and every path that leads to it: the path it was started by, and an `adlc-next` on PATH
/// that is a link to it. A write through such a link replaces the executable.
fn protected_paths(
    executable: &Path,
    started: Option<PathBuf>,
    search: Option<std::ffi::OsString>,
) -> Vec<PathBuf> {
    let mut paths = vec![executable.to_path_buf()];
    let on_path = search
        .map(|value| {
            std::env::split_paths(&value)
                .map(|folder| folder.join("adlc-next"))
                .collect::<Vec<_>>()
        })
        .unwrap_or_default();
    for path in started.into_iter().chain(on_path) {
        if path.is_absolute()
            && !paths.contains(&path)
            && path.canonicalize().is_ok_and(|real| real == executable)
        {
            paths.push(path);
        }
    }
    paths
}

#[cfg(test)]
#[path = "core_update_tests.rs"]
mod tests;
