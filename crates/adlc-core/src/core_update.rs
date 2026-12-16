//! The owner's update of the installed core from chat: confirm kind `update-core`.
//!
//! - The request resolves the exact target: the executable that runs, and a release with the checksum of its
//!   download, or one commit of the main branch, another branch, a pull request of this repository or a local
//!   clone. The page shows it, and the confirmation binds it.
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
            "Run adlc-next doctor, then ask again.",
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
    Refusal::new("bad-request", message, PARAMS_NEXT)
}

const PARAMS_NEXT: &str = "Pass params target `release` with an optional tag such as v1.2.3, target `main`, target `branch` with `branch`, target `pr` with `pr` (the pull request number), or target `local` with `path` (the absolute path of a local clone).";

/// The most uncommitted files that the page lists for a local clone.
const UNCOMMITTED_SHOWN: usize = 20;

/// The target that the request's params name, checked for shape only.
enum Wanted<'a> {
    Release(Option<&'a str>),
    Main,
    Branch(&'a str),
    Pr(u64),
    Local(&'a str),
}

fn wanted(params: &Value) -> Result<Wanted<'_>, Refusal> {
    let Some(fields) = params.as_object() else {
        return Err(bad_request("Confirmation params must be an object."));
    };
    let target = params["target"].as_str().unwrap_or_default();
    let allowed: &[&str] = match target {
        "release" => &["target", "tag"],
        "main" => &["target"],
        "branch" => &["target", "branch"],
        "pr" => &["target", "pr"],
        "local" => &["target", "path"],
        _ => {
            return Err(bad_request(
                "An update-core confirmation needs target `release`, `main`, `branch`, `pr` or `local`.",
            ));
        }
    };
    if let Some(key) = fields.keys().find(|key| !allowed.contains(&key.as_str())) {
        return Err(bad_request(&format!(
            "Target `{target}` does not take `{key}`."
        )));
    }
    Ok(match target {
        "release" => Wanted::Release(match params.get("tag") {
            None | Some(Value::Null) => None,
            Some(Value::String(tag)) if update::is_release_tag(tag) => Some(tag.as_str()),
            Some(_) => return Err(bad_request("The tag is not a release tag such as v1.2.3.")),
        }),
        "main" => Wanted::Main,
        "branch" => Wanted::Branch(
            params["branch"]
                .as_str()
                .filter(|branch| crate::build_info::valid_branch(branch))
                .ok_or_else(|| {
                    bad_request("`branch` must be a branch name: letters, digits and `._/-`.")
                })?,
        ),
        "pr" => Wanted::Pr(
            params["pr"]
                .as_u64()
                .filter(|number| *number > 0)
                .ok_or_else(|| bad_request("`pr` must be a pull request number such as 42."))?,
        ),
        _ => Wanted::Local(
            params["path"]
                .as_str()
                .filter(|path| {
                    Path::new(path).is_absolute()
                        && path.len() <= 4096
                        && !path.chars().any(char::is_control)
                })
                .ok_or_else(|| {
                    bad_request("`path` must be the absolute path of a local clone, on one line.")
                })?,
        ),
    })
}

/// The chat command that opens this page.
pub(crate) const COMMAND: &str = "adlc-next-update";

/// The text of `/adlc-next-update <arguments>`: the confirm call that opens the page for the target that the
/// arguments name. Empty arguments name the newest release.
pub(crate) fn command_text(arguments: &str) -> Result<String, Refusal> {
    let words: Vec<&str> = arguments.split_whitespace().collect();
    let params = match words.as_slice() {
        [] | ["release"] => Some(json!({"target":"release"})),
        ["release", tag] if update::is_release_tag(tag) => {
            Some(json!({"target":"release","tag":tag}))
        }
        ["main"] => Some(json!({"target":"main"})),
        ["branch", branch] if crate::build_info::valid_branch(branch) => {
            Some(json!({"target":"branch","branch":branch}))
        }
        ["pr", number] => number
            .trim_start_matches('#')
            .parse::<u64>()
            .ok()
            .filter(|number| *number > 0)
            .map(|number| json!({"target":"pr","pr":number})),
        // A path can hold spaces: it is the rest of the arguments.
        ["local", ..] => {
            let path = arguments
                .trim()
                .strip_prefix("local")
                .unwrap_or_default()
                .trim();
            (Path::new(path).is_absolute() && !path.chars().any(char::is_control))
                .then(|| json!({"target":"local","path":path}))
        }
        _ => None,
    };
    let Some(params) = params else {
        return Err(Refusal::new(
            "bad-request",
            format!("/{COMMAND} cannot read {:?}.", arguments.trim()),
            format!(
                "Type /{COMMAND} alone for the newest release, or add one of: release v1.2.3, main, branch <name>, pr <number>, local <absolute path>."
            ),
        ));
    };
    Ok(format!(
        "The owner asked to install a new adlc-next core. Call adlc_next with action confirm, kind {KIND}, params {params}, and the reason \"The owner asked with /{COMMAND}.\" Follow the reply's instruction to show the page, and wait for the owner's click. Then tell the owner the result in one or two sentences. Do not install the core in another way."
    ))
}

/// The commit of a branch build, with the time that the page shows.
fn commit_plan(target: &str, branch: &str, commit: &Commit) -> Value {
    let shown = crate::build_info::local_time(commit.time, &crate::build_info::local_zone());
    json!({"target":target,"branch":branch,"commit":commit.sha,"time":commit.time,"timeShown":shown})
}

/// Resolve the target that the agent asked for and build the page text. Nothing is installed.
pub(crate) fn request(params: &Value, reason: &str) -> Result<Prepared, Refusal> {
    let wanted = wanted(params)?;
    let target = params["target"].as_str().unwrap_or_default();
    let probe = probe().map_err(refusal)?;
    if update::installed_by_npm(&probe.path) {
        let next = update::npm_next(&match wanted {
            Wanted::Release(Some(tag)) => update::Target::Release(tag.into()),
            Wanted::Release(None) => update::Target::Newest,
            _ => update::Target::Branch("main".into()),
        });
        return Err(Refusal::new(
            "update-npm",
            format!("This adlc-next came from npm: {}.", probe.path.display()),
            format!("{next} Run it in the shell."),
        ));
    }
    // A local clone needs no GitHub read.
    let mut tools = match wanted {
        Wanted::Local(_) => vec![],
        _ => vec![Tool::resolve("gh").map_err(refusal)?],
    };
    if !matches!(wanted, Wanted::Release(_)) {
        tools.push(Tool::resolve("cargo").map_err(refusal)?);
    }
    let _pinned = update::Pinned::new(&tools_map(&tools));
    if !matches!(wanted, Wanted::Release(_)) {
        update::cargo_ready().map_err(refusal)?;
    }
    let mut plan = match wanted {
        Wanted::Release(tag) => {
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
            let older =
                update::compare_versions(&release.version, &probe.version) == Some(Ordering::Less);
            let (asset, sha256) = update::release_checksum(&release).map_err(refusal)?;
            if asset.ends_with(".tar.gz") {
                tools.push(Tool::resolve("tar").map_err(refusal)?);
            }
            json!({"target":"release","tag":release.tag,"version":release.version,"prerelease":release.prerelease,"older":older,"asset":asset,"sha256":sha256})
        }
        Wanted::Main => {
            let commit = update::branch_commit("main").map_err(refusal)?;
            commit_plan("main", "main", &commit)
        }
        Wanted::Branch(branch) => {
            let commit = update::branch_commit(branch).map_err(refusal)?;
            commit_plan("branch", branch, &commit)
        }
        Wanted::Pr(number) => {
            let head = update::pull_request_head(number).map_err(refusal)?;
            let ours = head
                .repository
                .as_deref()
                .is_some_and(|repository| repository.eq_ignore_ascii_case(REPOSITORY));
            if !ours {
                return Err(Refusal::new(
                    "update-fork",
                    format!(
                        "Pull request #{number} comes from {}, not from {REPOSITORY}. The page builds only pull requests of {REPOSITORY}.",
                        head.repository.as_deref().unwrap_or("a deleted fork")
                    ),
                    format!(
                        "Nothing changed. To try it anyway, read its code first, then install its branch by hand in a terminal: cargo install --locked --git <the fork's URL> --rev {} adlc-core, then adlc-next doctor.",
                        head.sha
                    ),
                ));
            }
            // The pull request does not hold the commit time; the commit does.
            let commit = update::branch_commit(&head.sha).map_err(refusal)?;
            if commit.sha != head.sha {
                return Err(refusal(Failure::new(
                    format!(
                        "GitHub returned commit {} for the head {} of pull request #{number}.",
                        commit.sha, head.sha
                    ),
                    "Retry later.",
                )));
            }
            // The build labels itself with the head branch, or with the number when the name cannot be shown.
            let label = if crate::build_info::valid_branch(&head.branch) {
                head.branch.clone()
            } else {
                format!("pr-{number}")
            };
            let mut plan = commit_plan("pr", &label, &commit);
            plan["pr"] = json!(number);
            plan
        }
        Wanted::Local(path) => local_plan(Path::new(path)).map_err(refusal)?,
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

/// The HEAD commit of the local clone at `path`, and the uncommitted files that a build of it leaves out.
fn local_plan(path: &Path) -> Result<Value, Failure> {
    let not_clone = |why: String| {
        Failure::new(
            format!("{} is not a git clone with a commit: {why}", path.display()),
            "Pass the absolute path of a local clone of adlc-next whose HEAD is a commit.",
        )
    };
    let repo = crate::git::discover(path).map_err(|refusal| not_clone(refusal.message))?;
    // The page shows the path on one line; a link can lead to a name that a path in params cannot have.
    if [&repo.top, &repo.common_dir]
        .iter()
        .any(|path| path.to_string_lossy().chars().any(char::is_control))
    {
        return Err(not_clone("its path holds a control character.".into()));
    }
    let sha = crate::git::git_read(
        &repo.top,
        &["rev-parse", "--verify", "--quiet", "HEAD^{commit}"],
    )
    .map_err(|_| not_clone("HEAD is not a commit.".into()))?
    .trim()
    .to_ascii_lowercase();
    if sha.len() != 40 || !adlc_evidence::object_id(&sha) {
        return Err(not_clone("HEAD is not a commit.".into()));
    }
    let time = crate::git::git_read(&repo.top, &["show", "-s", "--format=%ct", &sha])
        .ok()
        .and_then(|text| text.trim().parse::<i64>().ok())
        .ok_or_else(|| not_clone("git cannot read the commit time.".into()))?;
    // Only a list for the page: no fsmonitor program of the clone's config runs.
    let status = crate::git::git(
        &repo.top,
        &[
            "-c",
            "core.fsmonitor=false",
            "status",
            "--porcelain",
            "--untracked-files=normal",
        ],
    )
    .map_err(|refusal| not_clone(refusal.message))?;
    let uncommitted: Vec<String> = status
        .lines()
        .filter_map(|line| line.get(3..))
        .map(one_line)
        .collect();
    let mut plan = commit_plan("local", "local", &Commit { sha, time });
    plan["path"] = json!(repo.top.to_string_lossy());
    // Cargo fetches from the shared git folder, which also serves a linked worktree.
    plan["source"] = json!(file_url(&repo.common_dir));
    plan["uncommitted"] = json!(
        uncommitted
            .iter()
            .take(UNCOMMITTED_SHOWN)
            .collect::<Vec<_>>()
    );
    plan["uncommittedMore"] = json!(uncommitted.len().saturating_sub(UNCOMMITTED_SHOWN));
    Ok(plan)
}

/// A `file://` URL for `path`, with every byte outside the unreserved set and `/` percent-encoded.
fn file_url(path: &Path) -> String {
    let text = path.to_string_lossy();
    let mut url = String::from("file://");
    for byte in text.bytes() {
        if byte.is_ascii_alphanumeric() || matches!(byte, b'/' | b'-' | b'.' | b'_' | b'~') {
            url.push(byte as char);
        } else {
            url.push_str(&format!("%{byte:02X}"));
        }
    }
    url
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
            if plan["older"].as_bool() == Some(true) {
                lines.push(format!(
                    "Warning: this release is older than the installed core ({}). It goes back to an older release.",
                    text("installedLine")?
                ));
                lines.push("While it runs, the guard lets tool calls through, with a warning, for runs that a newer core saved.".into());
            }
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
        "branch" => {
            lines.push(format!(
                "New core: a build of branch {} at commit {} ({})",
                text("branch")?,
                text("commit")?,
                text("timeShown")?
            ));
            lines.push(format!(
                "{UNREVIEWED} The install builds exactly this commit, even if the branch moves."
            ));
        }
        "pr" => {
            lines.push(format!(
                "New core: a build of pull request #{} (branch {}) at its head commit {} ({})",
                plan["pr"].as_u64()?,
                text("branch")?,
                text("commit")?,
                text("timeShown")?
            ));
            lines.push(format!("{UNREVIEWED} The install builds exactly this commit, even if the pull request gets new commits."));
        }
        "local" => {
            lines.push(format!(
                "New core: a build of the local clone {} at its HEAD commit {} ({})",
                text("path")?,
                text("commit")?,
                text("timeShown")?
            ));
            lines.push(format!(
                "{UNREVIEWED} The install builds exactly this commit, even if HEAD moves."
            ));
            let files: Vec<&str> = plan["uncommitted"]
                .as_array()?
                .iter()
                .map(Value::as_str)
                .collect::<Option<_>>()?;
            let more = plan["uncommittedMore"].as_u64()?;
            if files.is_empty() {
                lines.push("Uncommitted changes: none.".into());
            } else {
                let more = if more > 0 {
                    format!(", and {more} more")
                } else {
                    String::new()
                };
                lines.push(format!(
                    "Uncommitted changes that the build leaves out: {}{more}",
                    files.join(", ")
                ));
            }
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

/// The warning of a build of a branch, a pull request or a local clone.
const UNREVIEWED: &str = "Warning: this builds code that may not be reviewed. It is not a release, and it may not be tested like one.";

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
        target @ ("main" | "branch" | "pr" | "local") => {
            let sha = text("commit")?;
            let time = plan["time"]
                .as_i64()
                .ok_or_else(|| stale("The page has no commit time."))?;
            if sha.len() != 40 || !adlc_evidence::object_id(&sha) {
                return Err(stale("The page has no full commit."));
            }
            let label = text("branch")?;
            if !crate::build_info::valid_branch(&label) {
                return Err(stale("The page names no branch."));
            }
            let source = match target {
                "local" => text("source")?,
                _ => update::github_url(),
            };
            let commit = Commit { sha, time };
            let binary =
                update::build_commit_from(&source, &label, &commit, &folder.0, Some(BUILD_LIMIT))
                    .map_err(unchanged)?;
            // Hash the build output at once; the install copies only these bytes.
            let built = update::sha256_file(&binary).map_err(unchanged)?;
            let line = update::check_version(&binary, None).map_err(unchanged)?;
            if !line.contains(&format!("({label} {}", &commit.sha[..8])) {
                return Err(unchanged(Failure::new(
                    format!(
                        "The build reports {line:?}, not {label} at {}.",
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
    let built = commit.map(|commit| match plan["target"].as_str() {
        Some("branch") => format!(
            " Built from branch {} at commit {commit}.",
            plan["branch"].as_str().unwrap_or_default()
        ),
        Some("pr") => format!(
            " Built from pull request #{} at commit {commit}.",
            plan["pr"]
        ),
        Some("local") => format!(
            " Built from the local clone {} at commit {commit}.",
            plan["path"].as_str().unwrap_or_default()
        ),
        _ => format!(" Built from main at commit {commit}."),
    });
    installed(
        &executable,
        &line,
        commit,
        built.unwrap_or_default(),
        &folder.0,
    )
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
    built: String,
    folder: &Path,
) -> Result<Value, Refusal> {
    let (passed, output) = update::doctor_quiet(executable, folder, DOCTOR_LIMIT);
    if !passed {
        return Err(Refusal::new(
            "update-doctor-failed",
            format!(
                "The new core {line} is installed at {}.{built} But doctor reported a problem: {output}",
                executable.display()
            ),
            format!(
                "Run adlc-next doctor and fix what it reports. {}",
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

#[cfg(test)]
#[path = "core_update_tests.rs"]
mod tests;
