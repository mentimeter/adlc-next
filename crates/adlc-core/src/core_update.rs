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
    let installed = format!(
        "Executable: {}\nInstalled now: {}\nSHA-256 now: {}",
        probe.path.display(),
        probe.line,
        probe.sha256
    );
    let (plan, shown) = match target {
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
            let kind = if release.prerelease {
                "pre-release"
            } else {
                "stable"
            };
            let shown = format!(
                "New core: release {} ({kind}), version {}\nDownload: {asset}\nSHA-256 of the download: {sha256}\nThe install refuses a download with any other checksum.",
                release.tag, release.version
            );
            let plan = json!({"target":"release","tag":release.tag,"version":release.version,"asset":asset,"sha256":sha256});
            (plan, shown)
        }
        "main" => {
            update::cargo_ready().map_err(refusal)?;
            let commit = update::branch_commit("main").map_err(refusal)?;
            let time = crate::build_info::local_time(commit.time, &crate::build_info::local_zone());
            let shown = format!(
                "New core: a build of the main branch at commit {} ({time})\nWarning: this is a branch build, not a release. Its code may not be reviewed or tested like a release. The install builds exactly this commit, even if main moves.",
                commit.sha
            );
            let plan = json!({"target":"main","commit":commit.sha,"time":commit.time});
            (plan, shown)
        }
        _ => {
            return Err(bad_request(
                "An update-core confirmation needs target `release` or `main`.",
            ));
        }
    };
    let mut plan = plan;
    plan["executable"] = json!(probe.path.to_string_lossy());
    plan["installedSha256"] = json!(probe.sha256);
    plan["installedLine"] = json!(probe.line);
    let detail = format!(
        "Install a new adlc-next core.\n{installed}\n{shown}\nReason: {reason}\nAfter the install: {}",
        update::RESTART_NOTICE
    );
    let snapshot = digest(&plan);
    Ok(Prepared {
        detail,
        params: json!({"target":target,"plan":plan}),
        snapshot,
    })
}

fn digest(plan: &Value) -> String {
    adlc_evidence::sha256(&serde_json::to_vec(plan).expect("plan serializes"))
}

fn stale(message: impl Into<String>) -> Refusal {
    Refusal::new(
        "confirmation-stale",
        message,
        "Nothing changed. Call confirm with kind update-core again to see the current core.",
    )
}

/// Install the target of a clicked, current page. The caller has consumed the page and checked the session.
pub(crate) fn confirmed(pending: &Value) -> Result<Value, Refusal> {
    let plan = &pending["params"]["plan"];
    if pending["snapshot"].as_str() != Some(digest(plan).as_str()) {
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
    let (binary, line) = match text("target")?.as_str() {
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
            (fetched.binary, line)
        }
        "main" => {
            let sha = text("commit")?;
            let time = plan["time"]
                .as_i64()
                .ok_or_else(|| stale("The page has no commit time."))?;
            if sha.len() != 40 || !sha.bytes().all(|b| b.is_ascii_hexdigit()) {
                return Err(stale("The page has no full commit."));
            }
            let commit = Commit { sha, time };
            let binary = update::build_commit("main", &commit, &folder.0, Some(BUILD_LIMIT))
                .map_err(unchanged)?;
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
            (binary, line)
        }
        _ => return Err(stale("The page names no target.")),
    };
    update::swap(&binary, &executable).map_err(unchanged)?;
    installed(&executable, &line, &folder.0)
}

/// After the swap: the new binary is in place, so every reply from here says so.
fn installed(executable: &Path, line: &str, folder: &Path) -> Result<Value, Refusal> {
    let (passed, output) = update::doctor_quiet(executable, folder, DOCTOR_LIMIT);
    if !passed {
        return Err(Refusal::new(
            "update-doctor-failed",
            format!(
                "The new core {line} is installed at {}, but doctor reported a problem: {output}",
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
        "text": format!(
            "Installed {line} at {}. Doctor passed. {}",
            executable.display(),
            update::RESTART_NOTICE
        ),
    }))
}

/// Only the owner updates the installed core: on the core's confirmation page or in a terminal. This holds
/// with or without an open run, for shell calls and for command-like arguments of unmapped tools. A named
/// write to the running executable counts as an update, unless the executable is inside the working tree,
/// where a step may rebuild it.
pub(crate) fn tool_denial(
    tool: &str,
    args: &Value,
    roots: &[&std::path::Path],
) -> Option<adlc_paths::decide::Decision> {
    if matches!(tool.to_ascii_lowercase().as_str(), "bash" | "shell")
        || !adlc_paths::tools::known_tool(tool)
    {
        let denial = adlc_paths::tools::command_texts(args)
            .unwrap_or_default()
            .iter()
            .find_map(|command| adlc_paths::shell::core_update_denial(command));
        if let Some(denial) = denial {
            return Some(adlc_paths::decide::core_update_denial(denial));
        }
    }
    let executable = crate::update::running_exe().ok()?;
    if roots.iter().any(|root| {
        root.canonicalize()
            .is_ok_and(|root| executable.starts_with(root))
    }) {
        return None;
    }
    matches!(
        adlc_paths::decide::protected_file_write(roots[0], &executable, tool, args),
        Some(adlc_paths::decide::ProtectedWrite::Named)
    )
    .then(|| adlc_paths::decide::core_update_denial(adlc_paths::shell::CoreUpdateDenial::Update))
}

#[cfg(test)]
#[path = "core_update_tests.rs"]
mod tests;
