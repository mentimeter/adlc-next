//! `adlc-next update`: install a release, or build a branch in a person's terminal, in place of the running
//! binary. Then run the new binary's `doctor`, so the OpenCode plugin matches it.
//!
//! - `update` picks one of the three newest releases on a terminal, or installs the newest one elsewhere.
//! - `update v<version>` installs that release.
//! - `update <branch>` asks first, then builds the commit it showed with `cargo install`.

// Update refuses on Windows, so the picker and download steps go unused there; their unit tests still run.
#![cfg_attr(not(unix), allow(dead_code))]

use crate::build_info::{self, Build, REPOSITORY};
use crate::dashboard::keys::Key;
use serde_json::Value;
use std::cmp::Ordering;
use std::fs;
use std::io::{self, BufRead, IsTerminal, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

/// How many releases the picker shows.
const PICKER_RELEASES: usize = 3;

const USAGE: &str = "Use adlc-next update [--yes], adlc-next update v<version> [--yes] or adlc-next update <branch> [--yes].";

#[derive(Debug, PartialEq, Eq)]
pub(crate) enum Target {
    /// No argument: pick on a terminal, else the newest release.
    Newest,
    Release(String),
    Branch(String),
}

/// A refusal: what went wrong and the next action. Nothing was replaced.
#[derive(Debug)]
pub(crate) struct Failure {
    /// A refusal code that the output names, for a refusal that the agent must tell apart.
    pub(crate) code: Option<&'static str>,
    pub(crate) message: String,
    pub(crate) next: String,
}

impl Failure {
    pub(crate) fn new(message: impl Into<String>, next: impl Into<String>) -> Self {
        Self {
            code: None,
            message: message.into(),
            next: next.into(),
        }
    }

    fn coded(code: &'static str, message: impl Into<String>, next: impl Into<String>) -> Self {
        Self {
            code: Some(code),
            ..Self::new(message, next)
        }
    }
}

/// Runs `update` and returns the exit code, or a usage message.
pub fn main(args: &[String], yes: bool) -> Result<i32, &'static str> {
    let target = parse(args)?;
    Ok(match run(target, yes) {
        Ok(code) => code,
        Err(failure) => {
            let code = failure
                .code
                .map(|code| format!("{code}: "))
                .unwrap_or_default();
            eprintln!("adlc-next: {code}{} {}", failure.message, failure.next);
            1
        }
    })
}

pub(crate) fn parse(args: &[String]) -> Result<Target, &'static str> {
    match args {
        [] => Ok(Target::Newest),
        [tag] if is_release_tag(tag) => Ok(Target::Release(tag.clone())),
        [branch] if build_info::valid_branch(branch) => Ok(Target::Branch(branch.clone())),
        _ => Err(USAGE),
    }
}

/// `v` and a digit start a release tag; any other argument names a branch.
pub(crate) fn is_release_tag(text: &str) -> bool {
    text.strip_prefix('v').is_some_and(|rest| {
        rest.starts_with(|c: char| c.is_ascii_digit())
            && rest.len() <= 64
            && rest
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'-' | b'+'))
    })
}

/// The Rust target of the release asset for this computer.
pub(crate) fn platform() -> Option<&'static str> {
    if cfg!(all(target_os = "macos", target_arch = "aarch64")) {
        Some("aarch64-apple-darwin")
    } else if cfg!(all(target_os = "macos", target_arch = "x86_64")) {
        Some("x86_64-apple-darwin")
    } else if cfg!(all(target_os = "linux", target_arch = "aarch64")) {
        Some("aarch64-unknown-linux-musl")
    } else if cfg!(all(target_os = "linux", target_arch = "x86_64")) {
        Some("x86_64-unknown-linux-musl")
    } else {
        None
    }
}

struct Installed {
    path: PathBuf,
    version: &'static str,
    /// A branch build is never "already installed", so update always replaces it.
    release: bool,
}

impl Installed {
    fn current() -> Result<Self, Failure> {
        let path = running_exe().map_err(|error| {
            Failure::new(
                format!("Cannot find the running adlc-next: {error}."),
                "Run adlc-next update from an installed adlc-next, then retry.",
            )
        })?;
        Ok(Self {
            path,
            version: crate::version(),
            release: Build::current().is_none(),
        })
    }

    fn installed_by_npm(&self) -> bool {
        installed_by_npm(&self.path)
    }
}

/// The npm platform packages put the binary at `@mentimeter/adlc-next-<platform>/bin/adlc-next`.
pub(crate) fn installed_by_npm(path: &Path) -> bool {
    let name = |path: Option<&Path>| {
        path.and_then(Path::file_name)
            .map(|name| name.to_string_lossy().into_owned())
    };
    let bin = path.parent();
    let package = bin.and_then(Path::parent);
    name(bin).as_deref() == Some("bin")
        && name(package).is_some_and(|name| name.starts_with("adlc-next-"))
        && name(package.and_then(Path::parent)).as_deref() == Some("@mentimeter")
}

/// The canonical path of the running executable: the program the adapter or the terminal started.
/// Linux names a replaced or removed program `<path> (deleted)`; that is no install target.
pub(crate) fn running_exe() -> io::Result<PathBuf> {
    #[cfg(test)]
    if let Some(path) = test_hooks::exe() {
        return Ok(path);
    }
    let path = std::env::current_exe()?;
    if path.to_string_lossy().ends_with(" (deleted)") {
        return Err(io::Error::other(
            "the running program was replaced or removed",
        ));
    }
    path.canonicalize()
}

/// The npm refusal's next action for a target.
pub(crate) fn npm_next(target: &Target) -> String {
    match target {
        Target::Newest => "Run npm install -g @mentimeter/adlc-next@next instead.".to_owned(),
        Target::Release(tag) => format!(
            "Run npm install -g @mentimeter/adlc-next@{} instead.",
            tag.trim_start_matches('v')
        ),
        Target::Branch(_) => "Branch builds need a binary outside npm: run npm uninstall -g @mentimeter/adlc-next, install a release binary as docs/getting-started.md shows, then retry.".to_owned(),
    }
}

fn run(target: Target, yes: bool) -> Result<i32, Failure> {
    // An eval measures the adlc-next binary that it started with, so nothing replaces it during the eval.
    if crate::eval::process_env().is_some() {
        return Err(Failure::new(
            "An eval process cannot update adlc-next. Nothing changed.",
            "Update ADLC outside the eval, then start the eval again.",
        ));
    }
    if !cfg!(unix) {
        return Err(Failure::new(
            "adlc-next update works on macOS and Linux only.",
            "Build from source on this computer: see docs/getting-started.md.",
        ));
    }
    let installed = Installed::current()?;
    if installed.installed_by_npm() {
        let next = npm_next(&target);
        return Err(Failure::new(
            format!(
                "This adlc-next came from npm: {}.",
                installed.path.display()
            ),
            next,
        ));
    }
    // Without a terminal, such as in the agent's shell, the command asks nothing: the target that it names is
    // the decision. A branch build installs too, without a time limit. A core older than the running one
    // refuses instead (`refuse_older`). With `--yes`, a terminal counts as absent.
    let terminal = !yes && io::stdin().is_terminal() && io::stdout().is_terminal();
    if !started_as_core() {
        return Err(Failure::new(
            "adlc-next update runs only under the name adlc-next. Nothing changed.",
            "Run adlc-next update by its own name.",
        ));
    }
    match target {
        Target::Branch(branch) => install_branch(&installed, &branch, terminal, yes),
        Target::Release(tag) => {
            let release = release_by_tag(&tag)?;
            // The installed release asks its own question below.
            let again = installed.release && release.version == installed.version;
            if terminal && !again && !confirm_release(&installed, &release) {
                println!("Nothing changed.");
                return Ok(0);
            }
            install_release(&installed, &release, terminal)
        }
        Target::Newest => {
            let releases = list_releases()?;
            let Some(newest) = releases.first() else {
                return Err(Failure::new(
                    format!("No releases found in {REPOSITORY}."),
                    "Check gh auth status, then retry.",
                ));
            };
            if !terminal {
                return install_release(&installed, newest, terminal);
            }
            let interactive = std::env::var("TERM").map_or(true, |term| term != "dumb");
            if !interactive {
                if !confirm_release(&installed, newest) {
                    println!("Nothing changed.");
                    return Ok(0);
                }
                return install_release(&installed, newest, terminal);
            }
            let shown = &releases[..releases.len().min(PICKER_RELEASES)];
            let warning = newest_release_warning(newest);
            match pick(shown, &installed, warning.as_deref())? {
                Pick::Release(index) => install_release(&installed, &shown[index], terminal),
                Pick::Branch(branch) => install_branch(&installed, &branch, terminal, false),
                Pick::Cancel => {
                    println!("Cancelled. Nothing changed.");
                    Ok(0)
                }
            }
        }
    }
}

/// Whether this program was started under the name `adlc-next`, so the command names ADLC.
pub(crate) fn started_as_core() -> bool {
    std::env::args_os()
        .next()
        .and_then(|first| {
            Path::new(&first)
                .file_name()
                .map(|name| name.to_string_lossy().into_owned())
        })
        .is_some_and(|name| matches!(name.as_str(), "adlc-next" | "adlc-next.exe"))
}

/// Ask before a release that the person named or did not pick.
fn confirm_release(installed: &Installed, release: &Release) -> bool {
    let question = format!(
        "Install adlc-next {} into {}? [Y/n] ",
        release.tag,
        installed.path.display()
    );
    ask_person(&question)
}

// --- Releases ---

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Release {
    pub tag: String,
    pub version: String,
    pub prerelease: bool,
    /// The publish time, in seconds since the Unix epoch.
    pub published: Option<i64>,
    pub assets: Vec<String>,
}

impl Release {
    fn from_json(value: &Value) -> Option<Self> {
        if value["draft"].as_bool() == Some(true) {
            return None;
        }
        let tag = value["tag_name"].as_str()?;
        if !is_release_tag(tag) {
            return None;
        }
        Some(Self {
            tag: tag.to_owned(),
            version: tag[1..].to_owned(),
            prerelease: value["prerelease"].as_bool().unwrap_or(false),
            published: value["published_at"]
                .as_str()
                .and_then(|text| text.parse::<jiff::Timestamp>().ok())
                .map(|time| time.as_second()),
            assets: value["assets"]
                .as_array()
                .map(|assets| {
                    assets
                        .iter()
                        .filter_map(|asset| asset["name"].as_str().map(str::to_owned))
                        .collect()
                })
                .unwrap_or_default(),
        })
    }
}

/// Releases newest first, pre-releases included, drafts left out.
pub(crate) fn releases_from_json(bytes: &[u8]) -> Option<Vec<Release>> {
    let value: Value = serde_json::from_slice(bytes).ok()?;
    Some(
        value
            .as_array()?
            .iter()
            .filter_map(Release::from_json)
            .collect(),
    )
}

pub(crate) fn list_releases() -> Result<Vec<Release>, Failure> {
    let path = format!("repos/{REPOSITORY}/releases?per_page=20");
    let bytes = gh(&["api", &path]).map_err(GhError::into_failure)?;
    releases_from_json(&bytes).ok_or_else(|| {
        Failure::new(
            "gh returned a release list that is not valid JSON.",
            "Update gh, then retry.",
        )
    })
}

pub(crate) fn release_by_tag(tag: &str) -> Result<Release, Failure> {
    let path = format!("repos/{REPOSITORY}/releases/tags/{tag}");
    let bytes = gh(&["api", &path]).map_err(|error| {
        if error.not_found() {
            Failure::new(
                format!("No release {tag} in {REPOSITORY}."),
                "Run adlc-next update on a terminal to pick from the newest releases, or check the tag on the releases page.",
            )
        } else {
            error.into_failure()
        }
    })?;
    serde_json::from_slice::<Value>(&bytes)
        .ok()
        .as_ref()
        .and_then(Release::from_json)
        .ok_or_else(|| {
            Failure::new(
                format!("gh returned release {tag} in a form update cannot read."),
                "Update gh, then retry.",
            )
        })
}

/// `a` against `b` by semantic-version precedence: pre-releases sort before their release, and numeric
/// identifiers compare as numbers, so `alpha.10` is newer than `alpha.9`.
pub(crate) fn compare_versions(a: &str, b: &str) -> Option<Ordering> {
    fn parts(version: &str) -> Option<([u64; 3], Vec<&str>)> {
        let version = version.split('+').next()?;
        let (core, pre) = match version.split_once('-') {
            Some((core, pre)) => (core, pre.split('.').collect()),
            None => (version, Vec::new()),
        };
        let mut numbers = core.split('.').map(|n| n.parse::<u64>().ok());
        let core = [numbers.next()??, numbers.next()??, numbers.next()??];
        numbers.next().is_none().then_some((core, pre))
    }
    let (a_core, a_pre) = parts(a)?;
    let (b_core, b_pre) = parts(b)?;
    Some(
        a_core
            .cmp(&b_core)
            .then_with(|| match (a_pre.is_empty(), b_pre.is_empty()) {
                (true, true) => Ordering::Equal,
                (true, false) => Ordering::Greater,
                (false, true) => Ordering::Less,
                (false, false) => {
                    for (x, y) in a_pre.iter().zip(&b_pre) {
                        let order = match (x.parse::<u64>(), y.parse::<u64>()) {
                            (Ok(x), Ok(y)) => x.cmp(&y),
                            (Ok(_), Err(_)) => Ordering::Less,
                            (Err(_), Ok(_)) => Ordering::Greater,
                            (Err(_), Err(_)) => x.cmp(y),
                        };
                        if order != Ordering::Equal {
                            return order;
                        }
                    }
                    a_pre.len().cmp(&b_pre.len())
                }
            }),
    )
}

fn install_release(
    installed: &Installed,
    release: &Release,
    terminal: bool,
) -> Result<i32, Failure> {
    let version = release.version.as_str();
    // A build without build info looks like the release of its version, so a person may install it again.
    if installed.release && version == installed.version {
        if !terminal {
            println!("adlc-next {version} is already installed. Nothing changed.");
            return Ok(0);
        }
        let question =
            format!("adlc-next {version} is already installed. Install it again? [Y/n] ");
        if !ask_person(&question) {
            println!("Nothing changed.");
            return Ok(0);
        }
    }
    let own = crate::writer::Writer::current();
    let time = release_commit_time_for(&own, release);
    let new = release_writer(release, time);
    refuse_older_with(
        &own,
        &new,
        terminal,
        &format!("Release {}", release.tag),
        &format!("release {}", release.tag),
        &release.tag,
    )?;
    let lock = UpdateLock::take(&installed.path)?;
    let folder = TempFolder::new()?;
    let fetched = fetch_release(release, &folder.0, &mut |line| println!("{line}"))?;
    let line = check_version(&fetched.binary, Some(version))?;
    crate::update_preview::warn(&fetched.binary);
    say_all(swap(&fetched.binary, &installed.path)?);
    let code = finish(&installed.path, &line);
    drop(lock);
    code
}

/// The writer of a release, with its tag's commit time when the update read it.
fn release_writer(release: &Release, commit_time: Option<i64>) -> crate::writer::Writer {
    crate::writer::Writer {
        version: release.version.clone(),
        build: release.version.clone(),
        commit_time,
    }
}

/// The commit time of a release's tag through `gh`, when this build can be ordered with it:
/// the running writer has a commit time and the release has the same version. Otherwise
/// there is no read.
fn release_commit_time_for(own: &crate::writer::Writer, release: &Release) -> Option<i64> {
    if own.commit_time.is_none()
        || compare_versions(&release.version, &own.version) != Some(Ordering::Equal)
    {
        return None;
    }
    let path = format!("repos/{REPOSITORY}/commits/{}", release.tag);
    let bytes = gh(&["api", &path]).ok()?;
    commit_from_json(&bytes).map(|(_, time)| time)
}

/// Whether the release is older than the running build. A release without a commit time is
/// older only when its version is lower.
fn release_older(own: &crate::writer::Writer, release: &Release, commit_time: Option<i64>) -> bool {
    own.newer_than(&release_writer(release, commit_time))
}

/// The picker warning when the newest release is older than the running build.
fn newest_release_warning(release: &Release) -> Option<String> {
    let own = crate::writer::Writer::current();
    let time = release_commit_time_for(&own, release);
    release_older(&own, release, time).then(|| {
        format!(
            "The newest release, {}, is older than this build. Press Enter on the branch field below to build main instead.",
            release.tag
        )
    })
}

/// Whether `refuses_older` refuses a target, by the order of the run's writer (§13) and the
/// terminal's answer.
fn refuses_older(own: &crate::writer::Writer, new: &crate::writer::Writer, terminal: bool) -> bool {
    !terminal && own.newer_than(new)
}

/// Without a terminal, nobody confirms a step back, so update refuses a core older than the running one with
/// `update-older`. "Older" follows the order of the run's writer (§13). The guard lets tool calls through, with
/// a warning, for runs that a newer core saved, so a silent step back would turn that on. This is defense in
/// depth, not a boundary: removing or replacing ADLC falls under the outage rule anyway. On a terminal the
/// person's yes or no decides, and the owner's click on the update page is the confirmation there.
fn refuse_older(
    new: &crate::writer::Writer,
    terminal: bool,
    what: &str,
    command: &str,
    argument: &str,
) -> Result<(), Failure> {
    refuse_older_with(
        &crate::writer::Writer::current(),
        new,
        terminal,
        what,
        command,
        argument,
    )
}

fn refuse_older_with(
    own: &crate::writer::Writer,
    new: &crate::writer::Writer,
    terminal: bool,
    what: &str,
    command: &str,
    argument: &str,
) -> Result<(), Failure> {
    if !refuses_older(own, new, terminal) {
        return Ok(());
    }
    let running = build_info::version_line(
        crate::version(),
        Build::current().as_ref(),
        &build_info::local_zone(),
        false,
    );
    // The line without its commit URL, which ends a sentence badly.
    let running = running.split(" https://").next().unwrap_or_default();
    Err(Failure::coded(
        "update-older",
        format!("{what} is older than the running core, {running}."),
        format!(
            "The installed core did not change. Ask the owner to type `/adlc-next-update {command}`, or to run `adlc-next update {argument}` in a terminal."
        ),
    ))
}

/// The release page, for next actions.
fn release_page(release: &Release) -> String {
    format!(
        "https://github.com/{REPOSITORY}/releases/tag/{}",
        release.tag
    )
}

/// The download for this computer and the checksum files of a release.
pub(crate) fn release_asset(release: &Release) -> Result<(String, Vec<String>), Failure> {
    let Some(platform) = platform() else {
        return Err(Failure::new(
            "No release download exists for this kind of computer.",
            "Build from source: see docs/getting-started.md.",
        ));
    };
    release_asset_for(release, platform)
}

/// The download for the Rust target `platform` and the checksum files of a release.
pub(crate) fn release_asset_for(
    release: &Release,
    platform: &str,
) -> Result<(String, Vec<String>), Failure> {
    let page = release_page(release);
    let version = release.version.as_str();
    let archive = format!("adlc-next-{version}-{platform}.tar.gz");
    let raw = format!("adlc-next-{version}-{platform}");
    let asset = if release.assets.contains(&archive) {
        archive
    } else if release.assets.contains(&raw) {
        raw
    } else {
        return Err(Failure::new(
            format!(
                "{} has no download for this computer ({platform}).",
                release.tag
            ),
            format!("Pick another release, or build from source; the files are listed at {page}."),
        ));
    };
    let sums: Vec<String> = release
        .assets
        .iter()
        .filter(|name| name.starts_with("SHA256SUMS"))
        .cloned()
        .collect();
    if sums.is_empty() {
        return Err(Failure::new(
            format!(
                "{} has no checksum file, so its download cannot be checked.",
                release.tag
            ),
            format!("Pick another release; the files are listed at {page}."),
        ));
    }
    Ok((asset, sums))
}

fn download(release: &Release, dir: &Path, patterns: &[&str]) -> Result<(), Failure> {
    let dir = dir.to_string_lossy().into_owned();
    let mut args = vec![
        "release",
        "download",
        release.tag.as_str(),
        "--repo",
        REPOSITORY,
        "--dir",
        &dir,
    ];
    for name in patterns {
        args.extend(["--pattern", name]);
    }
    gh(&args).map(drop).map_err(GhError::into_failure)
}

/// The SHA-256 that the release's checksum files list for `asset`, read from the files in `dir`.
fn listed_checksum(
    release: &Release,
    dir: &Path,
    sums: &[String],
    asset: &str,
) -> Result<String, Failure> {
    sums.iter()
        .filter_map(|name| fs::read_to_string(dir.join(name)).ok())
        .find_map(|text| checksum_for(&text, asset))
        .ok_or_else(|| {
            Failure::new(
                format!("The checksum files of {} do not list {asset}.", release.tag),
                format!(
                    "Nothing changed. Pick another release; the files are listed at {}.",
                    release_page(release)
                ),
            )
        })
}

/// The SHA-256 that a release lists for this computer's download, without the download itself.
pub(crate) fn release_checksum(release: &Release) -> Result<(String, String), Failure> {
    let (asset, sums) = release_asset(release)?;
    let folder = TempFolder::new()?;
    let patterns: Vec<&str> = sums.iter().map(String::as_str).collect();
    download(release, &folder.0, &patterns)?;
    let sum = listed_checksum(release, &folder.0, &sums, &asset)?;
    Ok((asset, sum))
}

/// A checked release download, ready to replace the installed binary.
pub(crate) struct Fetched {
    pub binary: PathBuf,
    pub asset: String,
    /// The download's SHA-256, checked against the release's checksum files.
    pub sha256: String,
    /// The SHA-256 of the binary to install: the download itself, or the file unpacked from it.
    pub binary_sha256: String,
}

/// Download a release's binary for this computer into `folder`, check it against the release's checksum
/// files, and unpack it. Nothing is replaced.
pub(crate) fn fetch_release(
    release: &Release,
    folder: &Path,
    say: &mut dyn FnMut(&str),
) -> Result<Fetched, Failure> {
    let (asset, sums) = release_asset(release)?;
    fetch_asset(release, folder, asset, sums, say)
}

/// [`fetch_release`] for the Rust target `platform`, which may be another computer's. The owner's machine
/// uses it to read the SHA-256 of the executable that a remote update-core decision names.
pub(crate) fn fetch_release_for(
    release: &Release,
    folder: &Path,
    platform: &str,
) -> Result<Fetched, Failure> {
    let (asset, sums) = release_asset_for(release, platform)?;
    fetch_asset(release, folder, asset, sums, &mut |_| {})
}

fn fetch_asset(
    release: &Release,
    folder: &Path,
    asset: String,
    sums: Vec<String>,
    say: &mut dyn FnMut(&str),
) -> Result<Fetched, Failure> {
    let version = release.version.as_str();
    say(&format!("Downloading adlc-next {version} ({asset})."));
    let mut patterns = vec![asset.as_str()];
    patterns.extend(sums.iter().map(String::as_str));
    download(release, folder, &patterns)?;
    let downloaded = folder.join(&asset);
    let expected = listed_checksum(release, folder, &sums, &asset)?;
    let actual = sha256_file(&downloaded)?;
    if actual != expected {
        return Err(Failure::new(
            format!("The download of {asset} does not match its checksum."),
            "Nothing changed. Retry; if it fails again, report it with the release name.",
        ));
    }
    let (binary, binary_sha256) = if asset.ends_with(".tar.gz") {
        let binary = extract(&downloaded, &folder.join("unpacked"))?;
        let sum = sha256_file(&binary)?;
        (binary, sum)
    } else {
        (downloaded, actual.clone())
    };
    // A raw download arrives without the execute bit; the version check must run it.
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(&binary, fs::Permissions::from_mode(0o755)).map_err(|error| {
            Failure::new(
                format!("Cannot make the download runnable: {error}."),
                "Nothing changed. Check the temporary folder, then retry.",
            )
        })?;
    }
    Ok(Fetched {
        binary,
        asset,
        sha256: actual,
        binary_sha256,
    })
}

/// The SHA-256 that a `SHA256SUMS` text lists for `name`, in lowercase hex.
pub(crate) fn checksum_for(text: &str, name: &str) -> Option<String> {
    text.lines().find_map(|line| {
        let (sum, file) = line.split_once(char::is_whitespace)?;
        let file = file.trim_start().trim_start_matches('*');
        (file == name && sum.len() == 64 && sum.bytes().all(|b| b.is_ascii_hexdigit()))
            .then(|| sum.to_ascii_lowercase())
    })
}

pub(crate) fn sha256_file(path: &Path) -> Result<String, Failure> {
    use sha2::{Digest, Sha256};
    let bytes = fs::read(path).map_err(|error| {
        Failure::new(
            format!("Cannot read the download {}: {error}.", path.display()),
            "Nothing changed. Check the temporary folder's free space, then retry.",
        )
    })?;
    Ok(Sha256::digest(&bytes)
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect())
}

/// Unpack a release archive that holds exactly one regular file, `adlc-next`.
fn extract(archive: &Path, into: &Path) -> Result<PathBuf, Failure> {
    let refuse = |why: String| {
        Failure::new(
            format!(
                "The release archive {} is not as expected: {why}.",
                archive.display()
            ),
            "Nothing changed. Report this with the release name.",
        )
    };
    let tar = |args: &[&std::ffi::OsStr]| {
        let mut command = Command::new(program("tar"));
        command.args(args).stdin(Stdio::null());
        output_within_limit(&mut command).map_err(|error| {
            Failure::new(
                format!("Cannot run tar: {error}."),
                "Install tar and put it on PATH, then retry.",
            )
        })
    };
    let listing = tar(&["-tzf".as_ref(), archive.as_os_str()])?;
    if !listing.status.success() {
        return Err(refuse("tar cannot list it".into()));
    }
    let entries: Vec<String> = String::from_utf8_lossy(&listing.stdout)
        .lines()
        .map(|line| line.trim_start_matches("./").to_owned())
        .filter(|line| !line.is_empty())
        .collect();
    if entries != ["adlc-next"] {
        return Err(refuse(format!("it holds {entries:?}, not only adlc-next")));
    }
    fs::create_dir(into)
        .map_err(|error| refuse(format!("cannot create {}: {error}", into.display())))?;
    let unpacked = tar(&[
        "-xzf".as_ref(),
        archive.as_os_str(),
        "-C".as_ref(),
        into.as_os_str(),
    ])?;
    let binary = into.join("adlc-next");
    if !unpacked.status.success() || !binary.symlink_metadata().is_ok_and(|meta| meta.is_file()) {
        return Err(refuse("adlc-next is not a regular file in it".into()));
    }
    Ok(binary)
}

// --- Branches ---

pub(crate) struct Commit {
    pub sha: String,
    pub time: i64,
}

pub(crate) fn commit_from_json(bytes: &[u8]) -> Option<(String, i64)> {
    let value: Value = serde_json::from_slice(bytes).ok()?;
    let sha = value["sha"].as_str()?;
    if sha.len() != 40 || !sha.bytes().all(|b| b.is_ascii_hexdigit()) {
        return None;
    }
    let time = value["commit"]["committer"]["date"]
        .as_str()?
        .parse::<jiff::Timestamp>()
        .ok()?
        .as_second();
    Some((sha.to_ascii_lowercase(), time))
}

pub(crate) fn branch_commit(branch: &str) -> Result<Commit, Failure> {
    let path = format!("repos/{REPOSITORY}/commits/{branch}");
    let bytes = gh(&["api", &path]).map_err(|error| {
        if error.not_found() {
            Failure::new(
                format!("No branch {branch} in {REPOSITORY}."),
                "Check the branch name, push the branch if it is only local, then retry.",
            )
        } else {
            error.into_failure()
        }
    })?;
    let (sha, time) = commit_from_json(&bytes).ok_or_else(|| {
        Failure::new(
            format!("gh returned the commit of {branch} in a form update cannot read."),
            "Update gh, then retry.",
        )
    })?;
    Ok(Commit { sha, time })
}

/// The head of a pull request of this repository.
pub(crate) struct PullHead {
    /// The full head commit, in lowercase.
    pub sha: String,
    /// The head branch's name.
    pub branch: String,
    /// The repository that holds the head branch, `owner/name`, or `None` when it is gone.
    pub repository: Option<String>,
}

/// Read the head of pull request `number` through `gh`. The caller checks the head repository before it reads
/// anything of the head commit.
pub(crate) fn pull_request_head(number: u64) -> Result<PullHead, Failure> {
    let path = format!("repos/{REPOSITORY}/pulls/{number}");
    let bytes = gh(&["api", &path]).map_err(|error| {
        if error.not_found() {
            Failure::new(
                format!("No pull request #{number} in {REPOSITORY}."),
                "Check the pull request number, then retry.",
            )
        } else {
            error.into_failure()
        }
    })?;
    let unreadable = || {
        Failure::new(
            format!("gh returned pull request #{number} in a form update cannot read."),
            "Update gh, then retry.",
        )
    };
    let value: Value = serde_json::from_slice(&bytes).map_err(|_| unreadable())?;
    let head = &value["head"];
    let sha = head["sha"]
        .as_str()
        .filter(|sha| sha.len() == 40 && sha.bytes().all(|b| b.is_ascii_hexdigit()))
        .ok_or_else(unreadable)?
        .to_ascii_lowercase();
    Ok(PullHead {
        sha,
        branch: head["ref"].as_str().ok_or_else(unreadable)?.to_owned(),
        repository: head["repo"]["full_name"].as_str().map(str::to_owned),
    })
}

/// Ask the person at the controlling terminal, `/dev/tty`, not stdin: piped input does not answer. Without a
/// controlling terminal the answer is no.
fn ask_person(question: &str) -> bool {
    let Ok(tty) = fs::OpenOptions::new()
        .read(true)
        .write(true)
        .open("/dev/tty")
    else {
        return false;
    };
    let Ok(mut output) = tty.try_clone() else {
        return false;
    };
    ask(&mut io::BufReader::new(tty), &mut output, question).unwrap_or(false)
}

/// Ask until the answer is yes or no. `y`, `yes`, `n` and `no` count in any case; Enter means yes, and end of
/// input means no. The questions show `[Y/n]`.
pub(crate) fn ask(
    input: &mut impl BufRead,
    output: &mut impl Write,
    question: &str,
) -> io::Result<bool> {
    loop {
        write!(output, "{question}")?;
        output.flush()?;
        let mut line = String::new();
        if input.read_line(&mut line)? == 0 {
            writeln!(output)?;
            return Ok(false);
        }
        match line.trim().to_ascii_lowercase().as_str() {
            "" | "y" | "yes" => return Ok(true),
            "n" | "no" => return Ok(false),
            _ => writeln!(output, "Answer y or n.")?,
        }
    }
}

fn install_branch(
    installed: &Installed,
    branch: &str,
    terminal: bool,
    yes: bool,
) -> Result<i32, Failure> {
    cargo_ready()?;
    let commit = branch_commit(branch)?;
    let time = build_info::local_time(commit.time, &build_info::local_zone());
    if terminal {
        let question = format!(
            "Install adlc-next from branch {branch} at {} ({time})?\nThis builds code that may not be reviewed. [Y/n] ",
            &commit.sha[..8]
        );
        if !ask_person(&question) {
            println!("Nothing changed.");
            return Ok(0);
        }
    } else {
        println!(
            "Building adlc-next from branch {branch} at {} ({time}). This builds code that may not be reviewed.",
            &commit.sha[..8]
        );
    }
    let lock = UpdateLock::take(&installed.path)?;
    let folder = TempFolder::new()?;
    let binary = build_commit(branch, &commit, &folder.0, None)?;
    let line = check_version(&binary, None)?;
    // Only the build knows its version.
    let version = line
        .strip_prefix("adlc-next ")
        .and_then(|rest| rest.split(' ').next())
        .unwrap_or_default();
    let new = crate::writer::Writer {
        version: version.to_owned(),
        build: line.clone(),
        commit_time: Some(commit.time),
    };
    let command = if branch == "main" {
        "main".to_owned()
    } else {
        format!("branch {branch}")
    };
    // Only `main --yes` steps back to an older build without a person's answer.
    refuse_older(
        &new,
        terminal || (yes && branch == "main"),
        &format!(
            "The build of branch {branch} at {} ({time}), adlc-next {version},",
            &commit.sha[..8]
        ),
        &command,
        branch,
    )?;
    crate::update_preview::warn(&binary);
    say_all(swap(&binary, &installed.path)?);
    let code = finish(&installed.path, &line);
    drop(lock);
    code
}

/// Refuse when cargo, which builds a branch, does not run.
pub(crate) fn cargo_ready() -> Result<(), Failure> {
    let cargo = Command::new(program("cargo"))
        .arg("--version")
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status();
    if !cargo.is_ok_and(|status| status.success()) {
        return Err(Failure::new(
            "Cannot run cargo, which builds a branch.",
            "Install Rust with rustup (https://rustup.rs), then retry.",
        ));
    }
    Ok(())
}

/// Build exactly `commit` of ADLC into `folder` and return the new binary. A push after the commit was
/// read changes nothing. With a `limit`, the build's output goes to a file in `folder` instead of the
/// terminal, and a build that runs longer is stopped.
pub(crate) fn build_commit(
    branch: &str,
    commit: &Commit,
    folder: &Path,
    limit: Option<std::time::Duration>,
) -> Result<PathBuf, Failure> {
    build_commit_from(&github_url(), branch, commit, folder, limit)
}

/// The URL that releases and branch builds come from.
pub(crate) fn github_url() -> String {
    format!("https://github.com/{REPOSITORY}")
}

/// Like [`build_commit`], from the git repository at `source`, such as a local clone's `file://` URL. Cargo
/// fetches only committed objects, so uncommitted changes in a clone are never built.
pub(crate) fn build_commit_from(
    source: &str,
    branch: &str,
    commit: &Commit,
    folder: &Path,
    limit: Option<std::time::Duration>,
) -> Result<PathBuf, Failure> {
    let mut command = Command::new(program("cargo"));
    if limit.is_some() {
        // A build from the owner's page must not take its toolchain, cargo config, wrappers or cached
        // checkouts from places that an agent can write: the agent's worktree and the user's cargo home.
        let home = folder.join("cargo-home");
        fs::create_dir_all(&home).map_err(|error| {
            Failure::new(
                format!("Cannot create {}: {error}.", home.display()),
                "Nothing changed. Set TMPDIR to a writable folder, then retry.",
            )
        })?;
        command
            .current_dir(folder)
            .env("CARGO_HOME", &home)
            .env("RUSTUP_TOOLCHAIN", "stable");
        for name in [
            "RUSTC",
            "RUSTC_WRAPPER",
            "RUSTC_WORKSPACE_WRAPPER",
            "RUSTDOC",
            "RUSTFLAGS",
            "RUSTDOCFLAGS",
            "CARGO_ENCODED_RUSTFLAGS",
            "CARGO_TARGET_DIR",
            "CARGO_BUILD_TARGET_DIR",
            "CARGO_BUILD_RUSTC",
            "CARGO_BUILD_RUSTC_WRAPPER",
            "CARGO_BUILD_RUSTC_WORKSPACE_WRAPPER",
            "CARGO_BUILD_RUSTFLAGS",
            "CARGO_INSTALL_ROOT",
        ] {
            command.env_remove(name);
        }
    }
    command
        .args(["install", "--locked", "--git", source])
        .args(["--rev", &commit.sha, "--root"])
        .arg(folder)
        .arg("adlc-next")
        .env("CARGO_NET_GIT_FETCH_WITH_CLI", "true")
        .env("ADLC_BUILD_BRANCH", branch)
        .env("ADLC_BUILD_COMMIT", &commit.sha)
        .env("ADLC_BUILD_COMMIT_TIME", commit.time.to_string())
        .stdin(Stdio::null());
    // cargo warns when the install root's bin folder is not on PATH. The binary moves into place later, so
    // the folder goes last on cargo's PATH only to keep that warning out of the person's output.
    let bin = folder.join("bin");
    let path = std::env::var_os("PATH").unwrap_or_default();
    if let Ok(joined) = std::env::join_paths(std::env::split_paths(&path).chain([bin])) {
        command.env("PATH", joined);
    }
    let cannot = |error: io::Error| {
        Failure::new(
            format!("Cannot run cargo: {error}."),
            "Install Rust with rustup (https://rustup.rs), then retry.",
        )
    };
    let short = &commit.sha[..8];
    let status = match limit {
        None => command.status().map_err(cannot)?,
        Some(limit) => {
            let output = folder.join("build.log");
            match run_limited(&mut command, &output, limit).map_err(cannot)? {
                Some(status) => {
                    if !status.success() {
                        return Err(Failure::new(
                            format!(
                                "The build of {branch} at {short} failed. Nothing changed. Last cargo output: {}",
                                output_tail(&output)
                            ),
                            "Fix the branch or the toolchain, then ask again.",
                        ));
                    }
                    status
                }
                None => {
                    return Err(Failure::new(
                        format!(
                            "The build of {branch} at {short} did not finish within {} minutes. Nothing changed.",
                            limit.as_secs() / 60
                        ),
                        if source == github_url() {
                            format!(
                                "Run adlc-next update {branch} in the shell, which has no time limit. A long build can run in the background."
                            )
                        } else {
                            format!(
                                "Build it in the shell, which has no time limit: cargo install --locked --git {source} --rev {} adlc-next. Then run adlc-next doctor.",
                                commit.sha
                            )
                        },
                    ));
                }
            }
        }
    };
    if !status.success() {
        return Err(Failure::new(
            format!("The build of {branch} at {short} failed. Nothing changed."),
            "Read the cargo output above, fix the branch or the toolchain, then retry.",
        ));
    }
    Ok(folder.join("bin").join("adlc-next"))
}

/// How many times [`retry_busy`] starts a program that is busy, and how long it waits between tries.
const BUSY_TRIES: u32 = 50;
const BUSY_WAIT: std::time::Duration = std::time::Duration::from_millis(20);

/// Start a program with `start`, and start it again while the start fails with "Text file busy" (ETXTBSY).
///
/// Linux refuses to run a file that some process holds open for writing. [`replace`] closes its handle
/// before the rename, but a process that another thread forks at that moment holds a copy of the handle
/// until it runs its own program. That copy goes away within milliseconds, so a short bounded retry
/// starts the new binary. Any other error, or a file still busy after the last try, is returned.
pub(crate) fn retry_busy<T>(mut start: impl FnMut() -> io::Result<T>) -> io::Result<T> {
    let mut tries = 1;
    loop {
        match start() {
            Err(error)
                if error.kind() == io::ErrorKind::ExecutableFileBusy && tries < BUSY_TRIES =>
            {
                tries += 1;
                std::thread::sleep(BUSY_WAIT);
            }
            result => return result,
        }
    }
}

/// Run `command` with its output in `output`, and stop it after `limit`. `None` means it was stopped.
fn run_limited(
    command: &mut Command,
    output: &Path,
    limit: std::time::Duration,
) -> io::Result<Option<std::process::ExitStatus>> {
    // The log is new in the install's own private folder; create_new refuses a planted file or link.
    let file = fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(output)?;
    command.stdout(file.try_clone()?).stderr(file);
    let mut child = retry_busy(|| command.spawn())?;
    let deadline = adlc_base::clock::now() + limit;
    loop {
        if let Some(status) = child.try_wait()? {
            return Ok(Some(status));
        }
        let remaining = deadline.saturating_duration_since(adlc_base::clock::now());
        if remaining.is_zero() {
            let _ = child.kill();
            let _ = child.wait();
            return Ok(None);
        }
        std::thread::sleep(adlc_base::clock::poll_slice(
            std::time::Duration::from_millis(100).min(remaining),
        ));
    }
}

/// The last lines of a command's output file, without control characters, for a refusal.
fn output_tail(path: &Path) -> String {
    let text = fs::read_to_string(path).unwrap_or_default();
    let lines: Vec<&str> = text
        .lines()
        .filter(|line| !line.trim().is_empty())
        .collect();
    let tail = lines[lines.len().saturating_sub(5)..].join(" | ");
    let clean: String = tail.chars().filter(|c| !c.is_control()).collect();
    let count = clean.chars().count();
    if count > 600 {
        clean.chars().skip(count - 600).collect()
    } else if clean.is_empty() {
        "none".into()
    } else {
        clean
    }
}

// --- Picker ---

#[derive(Debug, PartialEq, Eq)]
pub(crate) enum Pick {
    Release(usize),
    Branch(String),
    Cancel,
}

/// The picker's state, apart from the terminal. The rows are the releases, then a field for a branch name.
pub(crate) struct Picker {
    pub index: usize,
    releases: usize,
    pub branch: String,
    /// A hint under the rows, such as after Enter on an empty branch field.
    pub hint: &'static str,
}

impl Picker {
    pub(crate) fn new(releases: usize) -> Self {
        Self {
            index: 0,
            releases,
            branch: String::new(),
            hint: "",
        }
    }

    /// A picker that starts on the branch field with `branch` typed in.
    pub(crate) fn offering(releases: usize, branch: &str) -> Self {
        Self {
            index: releases,
            releases,
            branch: branch.to_owned(),
            hint: "",
        }
    }

    pub(crate) fn on_branch(&self) -> bool {
        self.index == self.releases
    }

    /// Characters a branch name may hold, as `valid_branch` allows.
    fn branch_char(c: char) -> bool {
        c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '/' | '-')
    }

    pub(crate) fn handle(&mut self, key: Key) -> Option<Pick> {
        self.hint = "";
        if self.on_branch() {
            match key {
                Key::Up => self.index = self.index.saturating_sub(1),
                Key::Backspace => {
                    self.branch.pop();
                }
                Key::Char(c) if Self::branch_char(c) && self.branch.len() < 200 => {
                    self.branch.push(c)
                }
                Key::Enter if build_info::valid_branch(&self.branch) => {
                    return Some(Pick::Branch(self.branch.clone()));
                }
                Key::Enter => self.hint = "Type a branch name, such as main, then press Enter.",
                Key::Escape | Key::Interrupt => return Some(Pick::Cancel),
                _ => {}
            }
            return None;
        }
        match key {
            Key::Up | Key::Char('k') => self.index = self.index.saturating_sub(1),
            Key::Down | Key::Char('j') => self.index += 1,
            Key::Enter => return Some(Pick::Release(self.index)),
            Key::Escape | Key::Interrupt | Key::Char('q' | 'Q') => return Some(Pick::Cancel),
            // Typing on a release row starts a branch name.
            Key::Char(c) if Self::branch_char(c) => {
                self.index = self.releases;
                self.branch.push(c);
            }
            _ => {}
        }
        None
    }
}

/// The picker's rows: one per release with its tag, kind, publish date and the installed mark, a blank line,
/// the branch field, and the hint line. The count stays the same, so a redraw can move up over them.
pub(crate) fn picker_rows(
    releases: &[Release],
    installed: Option<&str>,
    warning: Option<&str>,
    picker: &Picker,
    zone: &jiff::tz::TimeZone,
) -> Vec<String> {
    let width = releases.iter().map(|r| r.tag.len()).max().unwrap_or(0);
    let mut rows: Vec<String> = releases
        .iter()
        .enumerate()
        .map(|(index, release)| {
            let marker = if index == picker.index { ">" } else { " " };
            let kind = if release.prerelease {
                "pre-release"
            } else {
                "stable"
            };
            let date = release
                .published
                .map(|time| build_info::local_time(time, zone)[..10].to_owned())
                .unwrap_or_else(|| "unpublished".into());
            let mark = if installed == Some(release.version.as_str()) {
                "  (installed)"
            } else {
                ""
            };
            format!("{marker} {:width$}  {kind:<11}  {date}{mark}", release.tag)
        })
        .collect();
    if let Some(warning) = warning {
        rows.push(warning.to_owned());
    }
    rows.push(String::new());
    let (marker, cursor) = if picker.on_branch() {
        (">", "_")
    } else {
        (" ", "")
    };
    rows.push(format!(
        "{marker} Build from a branch: {}{cursor}",
        picker.branch
    ));
    rows.push(picker.hint.to_owned());
    rows
}

#[cfg(unix)]
fn pick(
    releases: &[Release],
    installed: &Installed,
    warning: Option<&str>,
) -> Result<Pick, Failure> {
    use crate::dashboard::keys::Decoder;
    use std::io::Read;
    let failure = |error: io::Error| {
        Failure::new(
            format!("Cannot read keys from the terminal: {error}."),
            "Run adlc-next update v<version> to install a named release instead.",
        )
    };
    let raw = RawTerminal::enter().map_err(failure)?;
    let zone = build_info::local_zone();
    let installed = installed.release.then_some(installed.version);
    let mut picker = match warning {
        Some(_) => Picker::offering(releases.len(), "main"),
        None => Picker::new(releases.len()),
    };
    let mut out = io::stdout().lock();
    let draw = |out: &mut io::StdoutLock<'_>, picker: &Picker, again: bool| -> io::Result<()> {
        let rows = picker_rows(releases, installed, warning, picker, &zone);
        if again {
            write!(out, "\x1b[{}A", rows.len())?;
        }
        for row in rows {
            write!(out, "\r\x1b[2K{row}\r\n")?;
        }
        out.flush()
    };
    (|| {
        write!(out, "Pick a release:\r\n\x1b[?25l")?;
        draw(&mut out, &picker, false)
    })()
    .map_err(failure)?;
    let mut decoder = Decoder::default();
    let mut input = io::stdin().lock();
    let result = loop {
        let mut byte = [0];
        let key = match input.read(&mut byte) {
            Ok(0) => decoder.timeout(),
            Ok(_) => decoder.push(byte[0]),
            Err(error) if error.kind() == io::ErrorKind::Interrupted => continue,
            Err(error) => break Err(failure(error)),
        };
        let mut done = None;
        for key in key.into_iter().chain(decoder.queued()) {
            if let Some(pick) = picker.handle(key) {
                done = Some(pick);
                break;
            }
        }
        match done {
            Some(pick) => break Ok(pick),
            None => {
                if let Err(error) = draw(&mut out, &picker, true) {
                    break Err(failure(error));
                }
            }
        }
    };
    let _ = write!(out, "\x1b[?25h");
    let _ = out.flush();
    drop(raw);
    result
}

#[cfg(not(unix))]
fn pick(
    _releases: &[Release],
    _installed: &Installed,
    _warning: Option<&str>,
) -> Result<Pick, Failure> {
    Err(Failure::new(
        "The release picker needs a Unix terminal.",
        "Run adlc-next update v<version> to install a named release instead.",
    ))
}

/// Raw key input for the picker; the saved terminal mode comes back on drop.
#[cfg(unix)]
struct RawTerminal {
    saved: String,
}

#[cfg(unix)]
impl RawTerminal {
    fn stty(args: &[&str]) -> io::Result<String> {
        let out = Command::new("stty")
            .args(args)
            .stdin(Stdio::inherit())
            .output()?;
        if !out.status.success() {
            return Err(io::Error::other(format!(
                "stty failed: {}",
                String::from_utf8_lossy(&out.stderr).trim()
            )));
        }
        Ok(String::from_utf8_lossy(&out.stdout).trim().to_owned())
    }

    fn enter() -> io::Result<Self> {
        let saved = Self::stty(&["-g"])?;
        let raw = Self { saved };
        // Restore even if stty changes the mode and then reports an error.
        Self::stty(&["raw", "-echo", "min", "0", "time", "2"])?;
        Ok(raw)
    }
}

#[cfg(unix)]
impl Drop for RawTerminal {
    fn drop(&mut self) {
        let _ = Self::stty(&[&self.saved]);
    }
}

// --- Shared steps ---

/// Run the new binary's `--version` before it replaces anything. A release must report its own version.
pub(crate) fn check_version(binary: &Path, expected: Option<&str>) -> Result<String, Failure> {
    let mut command = Command::new(binary);
    command.arg("--version").stdin(Stdio::null());
    let output = retry_busy(|| command.output()).map_err(|error| {
        Failure::new(
            format!("The new adlc-next does not start: {error}."),
            "Nothing changed. Report this with the release or branch name.",
        )
    })?;
    let line = String::from_utf8_lossy(&output.stdout)
        .lines()
        .next()
        .unwrap_or_default()
        .to_owned();
    let fits = match expected {
        Some(version) => line == format!("adlc-next {version}"),
        None => line.starts_with("adlc-next "),
    };
    if !output.status.success() || !fits {
        return Err(Failure::new(
            format!(
                "The new adlc-next reports {:?}{}.",
                line.chars().filter(|c| !c.is_control()).collect::<String>(),
                expected
                    .map(|v| format!(", not adlc-next {v}"))
                    .unwrap_or_default()
            ),
            "Nothing changed. Report this with the release or branch name.",
        ));
    }
    Ok(line)
}

/// Copy the new binary beside the installed one, then rename it over the installed one. The rename is atomic,
/// so the installed path always holds a whole program, and doctor's pin stays valid.
///
/// Before the rename, the replaced build is kept for the open runs that it started (contract §13, "The kept
/// build"). The answer holds the lines to print when that failed: the update goes on without a copy.
pub(crate) fn swap(new: &Path, target: &Path) -> Result<Vec<String>, Failure> {
    let cwd = std::env::current_dir().ok();
    replace(new, target, None, Some(cwd.as_deref()))
}

/// [`swap`], but only when the new binary's bytes have the SHA-256 `expected`. The bytes are read once:
/// the hash and the staged copy come from the same read, so a file changed after its check is not installed.
pub(crate) fn swap_checked(new: &Path, target: &Path, expected: &str) -> Result<(), Failure> {
    let cwd = std::env::current_dir().ok();
    replace(new, target, Some(expected), Some(cwd.as_deref())).map(|_| ())
}

/// [`swap_checked`], with the kept build recording the open runs of the repository that holds
/// `cwd`, not of the process's working folder.
pub(crate) fn swap_checked_for(
    new: &Path,
    target: &Path,
    expected: &str,
    cwd: &Path,
) -> Result<(), Failure> {
    replace(new, target, Some(expected), Some(Some(cwd))).map(|_| ())
}

/// Put the build that a failed automatic update replaced back in place, with the same atomic
/// rename. It keeps no copy: the build that it replaces never ran a request.
pub(crate) fn put_back(old: &Path, target: &Path) -> Result<(), Failure> {
    replace(old, target, None, None).map(|_| ())
}

/// `keep` is `None` to keep no copy of the replaced build, or the folder whose repository's open
/// runs the kept copy records.
fn replace(
    new: &Path,
    target: &Path,
    expected: Option<&str>,
    keep: Option<Option<&Path>>,
) -> Result<Vec<String>, Failure> {
    use sha2::{Digest, Sha256};
    let folder = target.parent().unwrap_or(Path::new("."));
    let bytes = fs::read(new).map_err(|error| {
        Failure::new(
            format!("Cannot read the new adlc-next {}: {error}.", new.display()),
            "Nothing changed. Retry.",
        )
    })?;
    if let Some(expected) = expected {
        let actual: String = Sha256::digest(&bytes)
            .iter()
            .map(|byte| format!("{byte:02x}"))
            .collect();
        if actual != expected {
            return Err(Failure::new(
                format!(
                    "The new adlc-next changed after it was checked: SHA-256 {actual}, not {expected}."
                ),
                "Nothing changed. Check what else writes to the temporary folder, then retry.",
            ));
        }
    }
    // Keep the build that this rename replaces, then clean up the folder of kept builds.
    let notes = match keep {
        Some(cwd) => crate::kept_build::keep_replaced(target, cwd, crate::worktree::now_secs()),
        None => Vec::new(),
    };
    let nanos = adlc_base::clock::system_now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |time| time.as_nanos());
    // A new file with an unpredictable name: create_new refuses an existing file or link.
    let staged = folder.join(format!(
        ".adlc-next.update-{}-{nanos:x}",
        std::process::id()
    ));
    let result = (|| {
        let mut options = fs::OpenOptions::new();
        options.write(true).create_new(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            options.mode(0o755);
        }
        let mut file = options.open(&staged)?;
        file.write_all(&bytes)?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            file.set_permissions(fs::Permissions::from_mode(0o755))?;
        }
        file.sync_all()?;
        drop(file);
        fs::rename(&staged, target)
    })();
    if let Err(error) = result {
        let _ = fs::remove_file(&staged);
        return Err(Failure::new(
            format!("Cannot replace {}: {error}.", target.display()),
            format!(
                "Nothing changed. Make {} writable for you, or install adlc-next in a folder you own, then retry.",
                folder.display()
            ),
        ));
    }
    Ok(notes)
}

fn say_all(lines: Vec<String>) {
    for line in lines {
        println!("{line}");
    }
}

/// What every successful install says: which running sessions switch to the new core, and which need a restart.
pub(crate) const RESTART_NOTICE: &str = "Running OpenCode sessions with a plugin that reloads switch to the new core and plugin code at their next adlc-next request. A session that started before the first plugin install, or with an older plugin that cannot reload, needs one OpenCode restart.";

/// Run the new binary's `doctor` with its output in a file, and stop it after `limit`. Returns whether it
/// passed, and the last lines of its output.
pub(crate) fn doctor_quiet(
    target: &Path,
    folder: &Path,
    limit: std::time::Duration,
) -> (bool, String) {
    let output = folder.join("doctor.log");
    let mut command = Command::new(target);
    command.arg("doctor").stdin(Stdio::null());
    match run_limited(&mut command, &output, limit) {
        Ok(Some(status)) => (status.success(), output_tail(&output)),
        Ok(None) => (
            false,
            format!("doctor did not finish within {} s", limit.as_secs()),
        ),
        Err(error) => (false, format!("doctor did not start: {error}")),
    }
}

fn finish(target: &Path, line: &str) -> Result<i32, Failure> {
    // On a terminal each line gets a mark, bold and space around it. Elsewhere the lines stay plain.
    let terminal = io::stdout().is_terminal();
    let style = crate::dashboard::render::Style::from_env(terminal, false);
    let say = |emoji: &str, text: &str| {
        if terminal {
            let mark = if style.emoji {
                format!("{emoji} ")
            } else {
                String::new()
            };
            println!("\n{mark}{}", style.strong(text));
        } else {
            println!("{text}");
        }
    };
    say("✅", &format!("Installed {line} at {}.", target.display()));
    // ADLC made these worktrees, so it removes the idle ones. Doctor then shows what is left.
    if let Ok(cwd) = std::env::current_dir() {
        let pruned = crate::worktree::prune_idle(&cwd, crate::worktree::now_secs());
        for text in crate::worktree::prune_report(&pruned) {
            say("🧹", &text);
        }
    }
    say("🩺", "Running adlc-next doctor:");
    if terminal {
        println!();
    }
    let _ = io::stdout().flush();
    let mut command = Command::new(target);
    command.arg("doctor");
    match retry_busy(|| command.status()) {
        Ok(status) if status.success() => {
            if terminal {
                let (first, rest) = RESTART_NOTICE
                    .split_once(". ")
                    .unwrap_or((RESTART_NOTICE, ""));
                say("🔄", &format!("{first}."));
                let cols = crate::dashboard::render::terminal_columns(true).max(40);
                for part in crate::dashboard::width::wrap(rest, cols - 3, usize::MAX, '…') {
                    println!("   {part}");
                }
            } else {
                println!("{RESTART_NOTICE}");
            }
            Ok(0)
        }
        result => {
            let why = match result {
                Err(error) => format!(" ({error})"),
                Ok(_) => String::new(),
            };
            eprintln!(
                "adlc-next: The new adlc-next is installed, but doctor reported a problem{why}. Read the doctor output above, fix it, then run adlc-next doctor again."
            );
            Ok(1)
        }
    }
}

/// A private temporary folder, removed on drop.
pub(crate) struct TempFolder(pub(crate) PathBuf);

impl TempFolder {
    pub(crate) fn new() -> Result<Self, Failure> {
        // scratch: allow: production code; TempFolder removes its folder on drop.
        let base = std::env::temp_dir();
        let nanos = adlc_base::clock::system_now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |time| time.subsec_nanos());
        let mut last = None;
        for attempt in 0..100 {
            let path = base.join(format!(
                "adlc-next-update-{}-{nanos}-{attempt}",
                std::process::id()
            ));
            #[cfg_attr(not(unix), allow(unused_mut))]
            let mut builder = fs::DirBuilder::new();
            #[cfg(unix)]
            {
                use std::os::unix::fs::DirBuilderExt;
                builder.mode(0o700);
            }
            match builder.create(&path) {
                Ok(()) => return Ok(Self(path)),
                Err(error) if error.kind() == io::ErrorKind::AlreadyExists => last = Some(error),
                Err(error) => {
                    last = Some(error);
                    break;
                }
            }
        }
        Err(Failure::new(
            format!(
                "Cannot create a temporary folder in {}: {}.",
                base.display(),
                last.map_or_else(|| "unknown error".into(), |e| e.to_string())
            ),
            "Set TMPDIR to a writable folder, then retry.",
        ))
    }
}

impl Drop for TempFolder {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

// --- Serializing updates ---

/// An exclusive lock beside the installed binary. Every update of that binary holds it from the first
/// download or build to the end of doctor, so two updates never run at once. A second update refuses and
/// changes nothing.
pub(crate) struct UpdateLock(#[allow(dead_code)] crate::file_lock::Held);

impl UpdateLock {
    pub(crate) fn take(target: &Path) -> Result<Self, Failure> {
        Self::try_take(target)?.ok_or_else(|| {
            Failure::new(
                format!(
                    "Another install of adlc-next into {} is running.",
                    target.display()
                ),
                "Nothing changed. Wait for it to finish, check adlc-next --version, then retry if needed.",
            )
        })
    }

    /// The lock, or `None` when another install holds it.
    pub(crate) fn try_take(target: &Path) -> Result<Option<Self>, Failure> {
        let folder = target.parent().unwrap_or(Path::new("."));
        let path = folder.join(".adlc-next.update.lock");
        let cannot = |error: io::Error| {
            Failure::new(
                format!("Cannot lock {} for the install: {error}.", path.display()),
                format!(
                    "Nothing changed. Make {} writable for you, then retry.",
                    folder.display()
                ),
            )
        };
        // A link could point the lock at another file.
        if fs::symlink_metadata(&path).is_ok_and(|meta| !meta.file_type().is_file()) {
            return Err(cannot(io::Error::other("it is not a regular file")));
        }
        let mut options = fs::OpenOptions::new();
        options.read(true).write(true).create(true).truncate(false);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            options.mode(0o600).custom_flags(libc::O_NOFOLLOW);
        }
        let file = options.open(&path).map_err(cannot)?;
        if !file.metadata().map_err(cannot)?.is_file() {
            return Err(cannot(io::Error::other("it is not a regular file")));
        }
        match file.try_lock() {
            Ok(()) => Ok(Some(Self(crate::file_lock::Held::new(file)))),
            Err(fs::TryLockError::WouldBlock) => Ok(None),
            Err(fs::TryLockError::Error(error)) => Err(cannot(error)),
        }
    }
}

thread_local! {
    static PINNED: std::cell::RefCell<std::collections::BTreeMap<&'static str, PathBuf>> =
        const { std::cell::RefCell::new(std::collections::BTreeMap::new()) };
    static LIMIT: std::cell::Cell<Option<std::time::Duration>> = const { std::cell::Cell::new(None) };
}

/// A time limit for each `gh` and `tar` that this thread runs while the guard lives. An install
/// that nobody watches, such as an automatic update, sets one, so a program that hangs cannot
/// hold the install lock forever. The previous limit comes back on drop.
pub(crate) struct Limited(Option<std::time::Duration>);

impl Limited {
    pub(crate) fn new(limit: std::time::Duration) -> Self {
        Self(LIMIT.with(|cell| cell.replace(Some(limit))))
    }
}

impl Drop for Limited {
    fn drop(&mut self) {
        LIMIT.with(|cell| cell.set(self.0));
    }
}

/// The command's output, within the thread's [`Limited`] limit when one is set. At the limit,
/// the program is killed and the answer is a `TimedOut` error.
fn output_within_limit(command: &mut Command) -> io::Result<std::process::Output> {
    let Some(limit) = LIMIT.with(std::cell::Cell::get) else {
        return retry_busy(|| command.output());
    };
    command.stdout(Stdio::piped()).stderr(Stdio::piped());
    let mut child = retry_busy(|| command.spawn())?;
    let read = |pipe: Option<Box<dyn io::Read + Send>>| {
        let (send, receive) = std::sync::mpsc::channel();
        if let Some(mut pipe) = pipe {
            let _ = std::thread::Builder::new().spawn(move || {
                let mut bytes = Vec::new();
                let _ = pipe.read_to_end(&mut bytes);
                let _ = send.send(bytes);
            });
        }
        receive
    };
    let stdout = read(child.stdout.take().map(|pipe| Box::new(pipe) as _));
    let stderr = read(child.stderr.take().map(|pipe| Box::new(pipe) as _));
    let deadline = adlc_base::clock::now() + limit;
    let status = loop {
        if let Some(status) = child.try_wait()? {
            break status;
        }
        let remaining = deadline.saturating_duration_since(adlc_base::clock::now());
        if remaining.is_zero() {
            let _ = child.kill();
            let _ = child.wait();
            return Err(io::Error::new(
                io::ErrorKind::TimedOut,
                format!("it did not finish within {} s", limit.as_secs()),
            ));
        }
        std::thread::sleep(adlc_base::clock::poll_slice(
            std::time::Duration::from_millis(20).min(remaining),
        ));
    };
    // A child of the program may keep a pipe open; wait for the output only until the limit.
    let take = |receive: std::sync::mpsc::Receiver<Vec<u8>>| {
        let remaining = deadline.saturating_duration_since(adlc_base::clock::now());
        receive.recv_timeout(remaining).unwrap_or_default()
    };
    Ok(std::process::Output {
        status,
        stdout: take(stdout),
        stderr: take(stderr),
    })
}

/// Programs that this thread must run by an exact path while the guard lives: the ones that an owner's
/// confirmation page named. The previous paths come back on drop.
pub(crate) struct Pinned(Vec<(&'static str, Option<PathBuf>)>);

impl Pinned {
    pub(crate) fn new(programs: &[(&'static str, PathBuf)]) -> Self {
        PINNED.with(|pinned| {
            let mut pinned = pinned.borrow_mut();
            Self(
                programs
                    .iter()
                    .map(|(name, path)| (*name, pinned.insert(name, path.clone())))
                    .collect(),
            )
        })
    }
}

impl Drop for Pinned {
    fn drop(&mut self) {
        PINNED.with(|pinned| {
            let mut pinned = pinned.borrow_mut();
            for (name, old) in self.0.drain(..).rev() {
                match old {
                    Some(path) => pinned.insert(name, path),
                    None => pinned.remove(name),
                };
            }
        });
    }
}

/// The program to run for `gh`, `cargo` or `tar`: a pinned path, else the name for PATH. Tests replace
/// them with scripts.
fn program(name: &'static str) -> PathBuf {
    if let Some(path) = PINNED.with(|pinned| pinned.borrow().get(name).cloned()) {
        return path;
    }
    #[cfg(test)]
    if let Some(path) = test_hooks::program(name) {
        return path;
    }
    PathBuf::from(name)
}

/// The path of the program that PATH finds for `name`. It is not resolved: a rustup proxy or a BusyBox tool
/// chooses what it does by the name it was started with. Its content is bound by hash elsewhere.
pub(crate) fn find_program(name: &'static str) -> Result<PathBuf, Failure> {
    let missing = || {
        Failure::new(
            format!("Cannot find {name} on PATH."),
            match name {
                "gh" => "Install gh from https://cli.github.com, run gh auth login, then retry.",
                "cargo" => "Install Rust with rustup (https://rustup.rs), then retry.",
                _ => "Install it and put it on PATH, then retry.",
            },
        )
    };
    #[cfg(test)]
    if let Some(path) = test_hooks::program(name) {
        return path.is_file().then_some(path).ok_or_else(missing);
    }
    let search = std::env::var_os("PATH").ok_or_else(missing)?;
    std::env::split_paths(&search)
        .filter(|folder| folder.is_absolute())
        .map(|folder| folder.join(name))
        .find(|path| {
            #[cfg(unix)]
            {
                use std::os::unix::fs::PermissionsExt;
                fs::metadata(path)
                    .is_ok_and(|meta| meta.is_file() && meta.permissions().mode() & 0o111 != 0)
            }
            #[cfg(not(unix))]
            {
                path.is_file()
            }
        })
        .ok_or_else(missing)
}

#[cfg(test)]
pub(crate) mod test_hooks {
    use std::cell::RefCell;
    use std::collections::BTreeMap;
    use std::path::PathBuf;

    thread_local! {
        static PROGRAMS: RefCell<BTreeMap<&'static str, PathBuf>> = const { RefCell::new(BTreeMap::new()) };
        static EXE: RefCell<Option<PathBuf>> = const { RefCell::new(None) };
    }

    /// Replace `gh` or `cargo` on this thread.
    pub(crate) fn set_program(name: &'static str, path: PathBuf) {
        PROGRAMS.with(|programs| programs.borrow_mut().insert(name, path));
    }

    pub(super) fn program(name: &'static str) -> Option<PathBuf> {
        PROGRAMS.with(|programs| programs.borrow().get(name).cloned())
    }

    /// Replace the running executable on this thread.
    pub(crate) fn set_exe(path: Option<PathBuf>) {
        EXE.with(|exe| *exe.borrow_mut() = path);
    }

    pub(super) fn exe() -> Option<PathBuf> {
        EXE.with(|exe| exe.borrow().clone())
    }
}

// --- gh ---

struct GhError {
    action: String,
    stderr: String,
    missing: bool,
}

impl GhError {
    fn not_found(&self) -> bool {
        self.stderr.contains("HTTP 404")
            || self.stderr.contains("HTTP 422")
            || self.stderr.contains("Not Found")
    }

    fn into_failure(self) -> Failure {
        if self.missing {
            return Failure::new(
                "Cannot run gh, the GitHub CLI.",
                "Install gh from https://cli.github.com, run gh auth login, then retry.",
            );
        }
        let detail: String = self
            .stderr
            .lines()
            .map(str::trim)
            .find(|line| !line.is_empty())
            .unwrap_or("no error output")
            .chars()
            .filter(|c| !c.is_control())
            .take(300)
            .collect();
        let next = if self.stderr.contains("auth login") || self.stderr.contains("not logged") {
            "Run gh auth login, then retry."
        } else {
            "Check gh auth status and your network, then retry."
        };
        Failure::new(format!("gh {} failed: {detail}", self.action), next)
    }
}

fn gh(args: &[&str]) -> Result<Vec<u8>, GhError> {
    let action = args.iter().take(2).copied().collect::<Vec<_>>().join(" ");
    let mut command = Command::new(program("gh"));
    command
        .args(args)
        .env("GH_HOST", "github.com")
        .env("GH_PROMPT_DISABLED", "1")
        .stdin(Stdio::null());
    let output = output_within_limit(&mut command).map_err(|error| GhError {
        action: action.clone(),
        stderr: error.to_string(),
        missing: error.kind() == io::ErrorKind::NotFound,
    })?;
    if output.status.success() {
        Ok(output.stdout)
    } else {
        Err(GhError {
            action,
            stderr: String::from_utf8_lossy(&output.stderr).into_owned(),
            missing: false,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn strings(args: &[&str]) -> Vec<String> {
        args.iter().map(|arg| (*arg).to_owned()).collect()
    }

    fn busy() -> io::Error {
        io::Error::from(io::ErrorKind::ExecutableFileBusy)
    }

    #[test]
    fn a_busy_program_starts_on_a_later_try() {
        let mut tries = 0;
        let result = retry_busy(|| {
            tries += 1;
            if tries < 3 { Err(busy()) } else { Ok(tries) }
        });
        assert_eq!(result.ok(), Some(3));
    }

    #[test]
    fn other_start_errors_return_at_once() {
        let mut tries = 0;
        let result: io::Result<()> = retry_busy(|| {
            tries += 1;
            Err(io::Error::from(io::ErrorKind::NotFound))
        });
        assert_eq!(result.unwrap_err().kind(), io::ErrorKind::NotFound);
        assert_eq!(tries, 1);
    }

    #[test]
    fn a_program_busy_on_every_try_returns_the_busy_error() {
        let mut tries = 0;
        let result: io::Result<()> = retry_busy(|| {
            tries += 1;
            Err(busy())
        });
        assert_eq!(
            result.unwrap_err().kind(),
            io::ErrorKind::ExecutableFileBusy
        );
        assert_eq!(tries, BUSY_TRIES);
    }

    #[test]
    fn arguments_pick_a_release_a_tag_or_a_branch() {
        assert_eq!(parse(&[]), Ok(Target::Newest));
        assert_eq!(
            parse(&strings(&["v0.1.0-alpha.6"])),
            Ok(Target::Release("v0.1.0-alpha.6".into()))
        );
        assert_eq!(
            parse(&strings(&["main"])),
            Ok(Target::Branch("main".into()))
        );
        assert_eq!(
            parse(&strings(&["feat/652-update-verb"])),
            Ok(Target::Branch("feat/652-update-verb".into()))
        );
        assert_eq!(
            parse(&strings(&["vnext"])),
            Ok(Target::Branch("vnext".into()))
        );
    }

    #[test]
    fn bad_arguments_are_usage_errors() {
        for args in [
            vec!["a", "b"],
            vec![""],
            vec!["-x"],
            vec!["--help"],
            vec!["a b"],
            vec!["v1.0;rm"],
        ] {
            assert_eq!(parse(&strings(&args)), Err(USAGE), "{args:?}");
        }
    }

    #[test]
    fn versions_order_pre_releases_by_number() {
        use Ordering::*;
        for (a, b, order) in [
            ("0.1.0-alpha.10", "0.1.0-alpha.9", Greater),
            ("0.1.0-alpha.6", "0.1.0-alpha.6", Equal),
            ("0.1.0-alpha.5", "0.1.0-alpha.6", Less),
            ("0.1.0", "0.1.0-alpha.6", Greater),
            ("0.1.0-beta.1", "0.1.0-alpha.9", Greater),
            ("0.1.0-alpha", "0.1.0-alpha.1", Less),
            ("0.2.0-alpha.1", "0.1.9", Greater),
            ("1.0.0", "0.99.99", Greater),
        ] {
            assert_eq!(compare_versions(a, b), Some(order), "{a} vs {b}");
        }
        assert_eq!(compare_versions("1.0", "1.0.0"), None);
    }

    #[test]
    fn a_release_older_than_a_branch_build_refuses_without_a_terminal() {
        use crate::writer::Writer;
        let writer = |version: &str, commit_time| Writer {
            version: version.into(),
            build: version.into(),
            commit_time,
        };
        let release = |version: &str| Release {
            tag: format!("v{version}"),
            version: version.into(),
            prerelease: false,
            published: None,
            assets: vec![],
        };
        // (own version, own commit time, release version, release commit time, terminal, refused)
        let rows = [
            (
                "0.1.0-alpha.6",
                Some(200),
                "0.1.0-alpha.6",
                Some(100),
                false,
                true,
            ),
            (
                "0.1.0-alpha.6",
                Some(200),
                "0.1.0-alpha.6",
                Some(100),
                true,
                false,
            ),
            (
                "0.1.0-alpha.6",
                Some(200),
                "0.1.0-alpha.6",
                Some(300),
                false,
                false,
            ),
            (
                "0.1.0-alpha.6",
                Some(200),
                "0.1.0-alpha.6",
                None,
                false,
                false,
            ),
            (
                "0.1.0-alpha.6",
                Some(200),
                "0.1.0-alpha.5",
                Some(900),
                false,
                true,
            ),
            (
                "0.1.0-alpha.6",
                Some(200),
                "0.1.0-alpha.7",
                Some(1),
                false,
                false,
            ),
        ];
        for (own_version, own_time, release_version, release_time, terminal, refused) in rows {
            let own = writer(own_version, own_time);
            let new = release_writer(&release(release_version), release_time);
            assert_eq!(
                refuses_older(&own, &new, terminal),
                refused,
                "{own_version} {own_time:?} {release_version} {release_time:?} {terminal}"
            );
        }
    }

    #[test]
    fn yes_and_no_count_in_any_case_and_enter_means_yes() {
        for (input, expected) in [
            ("y\n", true),
            ("Y\n", true),
            ("yes\n", true),
            ("YeS\n", true),
            ("n\n", false),
            ("NO\n", false),
            ("\n", true),
            ("", false),
            ("maybe\nyes\n", true),
            ("ok\nsure\nN\n", false),
        ] {
            let mut output = Vec::new();
            let answer = ask(&mut input.as_bytes(), &mut output, "Go? [Y/n] ").unwrap();
            assert_eq!(answer, expected, "{input:?}");
            let shown = String::from_utf8(output).unwrap();
            let retries = input.lines().count().saturating_sub(1);
            assert_eq!(
                shown.matches("Answer y or n.").count(),
                retries,
                "{input:?}: {shown}"
            );
        }
    }

    #[test]
    fn picker_keys_move_choose_and_cancel() {
        let mut picker = Picker::new(3);
        assert_eq!(picker.handle(Key::Up), None);
        assert_eq!(picker.index, 0);
        assert_eq!(picker.handle(Key::Down), None);
        assert_eq!(picker.handle(Key::Char('j')), None);
        assert_eq!(picker.index, 2);
        assert_eq!(picker.handle(Key::Char('k')), None);
        assert_eq!(picker.handle(Key::Enter), Some(Pick::Release(1)));
        for cancel in [Key::Escape, Key::Interrupt, Key::Char('q'), Key::Char('Q')] {
            assert_eq!(Picker::new(3).handle(cancel), Some(Pick::Cancel));
        }
    }

    #[test]
    fn the_branch_field_takes_a_name_below_the_releases() {
        let mut picker = Picker::new(2);
        for _ in 0..5 {
            picker.handle(Key::Down);
        }
        assert!(picker.on_branch());
        assert_eq!(picker.handle(Key::Enter), None);
        assert!(!picker.hint.is_empty());
        for c in "feat/q-1 x".chars() {
            picker.handle(Key::Char(c));
        }
        // On the field, q and j type letters; a space is not a branch character.
        assert_eq!(picker.branch, "feat/q-1x");
        assert!(picker.hint.is_empty());
        picker.handle(Key::Backspace);
        assert_eq!(
            picker.handle(Key::Enter),
            Some(Pick::Branch("feat/q-1".into()))
        );
        picker.handle(Key::Up);
        assert_eq!(picker.index, 1);
        assert_eq!(picker.handle(Key::Enter), Some(Pick::Release(1)));
        let mut typing = Picker::new(3);
        typing.handle(Key::Char('m'));
        assert!(typing.on_branch());
        assert_eq!(typing.branch, "m");
        assert_eq!(typing.handle(Key::Escape), Some(Pick::Cancel));
        let mut invalid = Picker::new(1);
        for c in "a..b".chars() {
            invalid.handle(Key::Char(c));
        }
        assert_eq!(invalid.handle(Key::Enter), None);
    }

    #[test]
    fn picker_rows_show_tag_kind_date_and_installed() {
        let release = |tag: &str, prerelease, published| Release {
            tag: tag.into(),
            version: tag[1..].into(),
            prerelease,
            published,
            assets: vec![],
        };
        let releases = [
            release("v0.2.0", false, Some(1_795_375_982)),
            release("v0.1.0-alpha.6", true, Some(1_795_375_982 - 86_400)),
        ];
        let mut picker = Picker::new(2);
        picker.handle(Key::Down);
        let rows = picker_rows(
            &releases,
            Some("0.1.0-alpha.6"),
            None,
            &picker,
            &jiff::tz::TimeZone::UTC,
        );
        assert_eq!(
            rows,
            [
                "  v0.2.0          stable       2026-11-22",
                "> v0.1.0-alpha.6  pre-release  2026-11-21  (installed)",
                "",
                "  Build from a branch: ",
                "",
            ]
        );
        picker.handle(Key::Down);
        for c in "main".chars() {
            picker.handle(Key::Char(c));
        }
        let rows = picker_rows(&releases, None, None, &picker, &jiff::tz::TimeZone::UTC);
        assert_eq!(rows[0], "  v0.2.0          stable       2026-11-22");
        assert_eq!(rows[3], "> Build from a branch: main_");
        let warning = "The newest release, v0.2.0, is older than this build. Press Enter to build main instead.";
        let picker = Picker::offering(2, "main");
        let rows = picker_rows(
            &releases,
            Some("0.1.0-alpha.6"),
            Some(warning),
            &picker,
            &jiff::tz::TimeZone::UTC,
        );
        assert_eq!(
            rows,
            [
                "  v0.2.0          stable       2026-11-22",
                "  v0.1.0-alpha.6  pre-release  2026-11-21  (installed)",
                warning,
                "",
                "> Build from a branch: main_",
                "",
            ]
        );
    }

    #[test]
    fn releases_skip_drafts_and_keep_order() {
        let json = br#"[
            {"tag_name":"v0.2.0","draft":true,"prerelease":false,"published_at":null,"assets":[]},
            {"tag_name":"v0.1.0-alpha.6","draft":false,"prerelease":true,"published_at":"2026-11-22T04:07:50Z","assets":[{"name":"SHA256SUMS"}]},
            {"tag_name":"nightly","draft":false,"prerelease":true,"published_at":null,"assets":[]},
            {"tag_name":"v0.1.0-alpha.5","draft":false,"prerelease":true,"published_at":"2026-11-20T07:08:35Z","assets":[]}
        ]"#;
        let releases = releases_from_json(json).unwrap();
        let tags: Vec<_> = releases.iter().map(|r| r.tag.as_str()).collect();
        assert_eq!(tags, ["v0.1.0-alpha.6", "v0.1.0-alpha.5"]);
        assert_eq!(releases[0].version, "0.1.0-alpha.6");
        assert_eq!(releases[0].assets, ["SHA256SUMS"]);
        assert!(releases[0].published.is_some());
    }

    #[test]
    fn checksums_match_exact_names_only() {
        let sum = "a".repeat(64);
        let text = format!(
            "{sum}  adlc-next-1-x.tar.gz\n{}  adlc-next-1-x\n",
            "B".repeat(64)
        );
        assert_eq!(checksum_for(&text, "adlc-next-1-x.tar.gz"), Some(sum));
        assert_eq!(checksum_for(&text, "adlc-next-1-x"), Some("b".repeat(64)));
        assert_eq!(checksum_for(&text, "adlc-next-1"), None);
        assert_eq!(
            checksum_for(
                &format!("{}  *adlc-next-1-x\n", "c".repeat(64)),
                "adlc-next-1-x"
            ),
            Some("c".repeat(64))
        );
        assert_eq!(
            checksum_for("short  adlc-next-1-x\n", "adlc-next-1-x"),
            None
        );
    }

    #[test]
    fn commits_read_sha_and_committer_time() {
        let json = br#"{"sha":"B8B4016F0123456789ABCDEF0123456789ABCDEF","commit":{"committer":{"date":"2026-11-22T19:33:02Z"}}}"#;
        assert_eq!(
            commit_from_json(json),
            Some((
                "b8b4016f0123456789abcdef0123456789abcdef".into(),
                1_795_375_982
            ))
        );
        assert_eq!(
            commit_from_json(
                br#"{"sha":"short","commit":{"committer":{"date":"2026-11-22T19:33:02Z"}}}"#
            ),
            None
        );
    }
}
