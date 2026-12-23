//! Trusted Git writes and publication. The trusted lookup and hardened reader live in adlc-base.
use crate::Error;
#[cfg(any(not(unix), test))]
pub use adlc_base::program::bundled_ssh_keygen;
pub use adlc_base::program::{
    TrustedProgram, append_config, base_read_command, git_read_command, null_device, os_string,
    owner_only_group, trusted_program, trusted_program_on_path,
};
pub use adlc_base::{CheckoutSettings, GitReader};
use std::{
    path::{Path, PathBuf},
    process::Command,
};

/// Config keys that local evidence writes take from every config scope: identity, signing and
/// config-defined hooks. Git matches the lowercase section and key, and the subsection as written.
const WRITE_KEYS: &str = "^(user\\.(name|email|signingkey|useconfigonly)|author\\.(name|email)|committer\\.(name|email)|gpg\\.(format|program|[^.]+\\.program|ssh\\.defaultkeycommand)|hook\\..*\\.(command|event))$";

/// Environment that identity and the person's signing program need. Everything else is cleared.
const WRITE_ENV: &[&str] = &[
    "HOME",
    "USERPROFILE",
    "HOMEDRIVE",
    "HOMEPATH",
    "APPDATA",
    "LOCALAPPDATA",
    "TMPDIR",
    "TEMP",
    "TMP",
    "GNUPGHOME",
    "GPG_AGENT_INFO",
    "GPG_TTY",
    "SSH_AUTH_SOCK",
    "TERM",
    "DISPLAY",
    "WAYLAND_DISPLAY",
    "XDG_RUNTIME_DIR",
    "DBUS_SESSION_BUS_ADDRESS",
    "EMAIL",
    "GIT_AUTHOR_NAME",
    "GIT_AUTHOR_EMAIL",
    "GIT_AUTHOR_DATE",
    "GIT_COMMITTER_NAME",
    "GIT_COMMITTER_EMAIL",
    "GIT_COMMITTER_DATE",
];

/// Trusted git for local evidence writes: `hash-object -w`, `mktree`, `commit-tree`, `update-ref`
/// and the other evidence commands that are not object reads or publication.
pub(crate) struct Writer {
    repo: PathBuf,
    trusted: TrustedProgram,
    config: Vec<(std::ffi::OsString, std::ffi::OsString)>,
    /// The first clone-local or worktree signing program key that a signed write refuses.
    clone_program: Option<(String, bool)>,
}

/// A clone-local signing program key runs a program during a signed write. A program path or any
/// `gpg.ssh.defaultKeyCommand` is refused. A bare program name resolves on the filtered PATH.
fn clone_signing_program(
    scope: &[u8],
    name: &[u8],
    value: Option<&[u8]>,
) -> Option<(String, bool)> {
    if !matches!(scope, b"local" | b"worktree") || !name.starts_with(b"gpg.") {
        return None;
    }
    let name = String::from_utf8_lossy(name).into_owned();
    if name == "gpg.ssh.defaultkeycommand" {
        return Some((name, false));
    }
    let program =
        name == "gpg.program" || (name.ends_with(".program") && name.matches('.').count() == 2);
    let path = value.is_some_and(|value| value.iter().any(|b| matches!(b, b'/' | b'\\')));
    (program && path).then_some((name, true))
}

#[cfg(test)]
thread_local! {
    /// How many times this thread read the identity and signing settings for a write.
    pub(crate) static WRITER_READS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

impl Writer {
    pub(crate) fn new(repo: &Path) -> Result<Self, Error> {
        #[cfg(test)]
        WRITER_READS.set(WRITER_READS.get() + 1);
        let trusted = trusted_program_on_path(
            "git",
            repo,
            std::env::split_paths(&std::env::var_os("PATH").unwrap_or_default()),
            true,
            None,
        )?;
        // The publisher's config scan holds the write keys and values when `GIT_CONFIG` does
        // not point at another file. A write ignores the `command` scope from
        // `GIT_CONFIG_PARAMETERS` or `GIT_CONFIG_COUNT`, as its own config read does.
        let reusable = std::env::var_os("GIT_CONFIG").is_none();
        if reusable {
            let scan = crate::memo::config_scan(repo, || read_config(repo, &trusted)).map_err(
                |error| match error
                    .message
                    .strip_prefix("Cannot read publication settings: ")
                {
                    Some(why) => write_error(why.trim_end_matches('.')),
                    None => error,
                },
            )?;
            return Ok(Self {
                repo: repo.to_path_buf(),
                trusted,
                config: scan.write_config.clone(),
                clone_program: scan.clone_program.clone(),
            });
        }
        let mut command = base_read_command(repo, &trusted);
        command
            .env_remove("GIT_CONFIG_GLOBAL")
            .env_remove("GIT_CONFIG_NOSYSTEM");
        for key in [
            "HOME",
            "USERPROFILE",
            "XDG_CONFIG_HOME",
            "GIT_CONFIG_SYSTEM",
            "GIT_CONFIG_GLOBAL",
            "GIT_CONFIG_NOSYSTEM",
        ] {
            if let Some(value) = std::env::var_os(key) {
                command.env(key, value);
            }
        }
        command.args([
            "config",
            "--includes",
            "--null",
            "--show-scope",
            "--get-regexp",
            WRITE_KEYS,
        ]);
        let output =
            crate::git_output(&mut command, &[]).map_err(|e| write_error(&e.to_string()))?;
        if !output.status.success() && output.status.code() != Some(1) {
            return Err(write_error(&String::from_utf8_lossy(&output.stderr)));
        }
        let fields: Vec<_> = output.stdout.split(|b| *b == 0).collect();
        let mut config = Vec::new();
        let mut hooks = std::collections::BTreeSet::new();
        let mut clone_program = None;
        for entry in fields[..fields.len().saturating_sub(1)].chunks_exact(2) {
            let (name, value) = match entry[1].iter().position(|b| *b == b'\n') {
                Some(newline) => (&entry[1][..newline], Some(&entry[1][newline + 1..])),
                None => (entry[1], None),
            };
            if clone_program.is_none() {
                clone_program = clone_signing_program(entry[0], name, value);
            }
            if name.starts_with(b"hook.") {
                if let Some(dot) = name.iter().rposition(|b| *b == b'.') {
                    let mut key = name[..dot].to_vec();
                    key.extend_from_slice(b".enabled");
                    hooks.insert(key);
                }
                continue;
            }
            let Some(value) = value else {
                continue;
            };
            // Keep every scope in git's order, so clone config still overrides global config.
            config.push((os_string(name)?, os_string(value)?));
        }
        for key in hooks {
            config.push((os_string(&key)?, "false".into()));
        }
        Ok(Self {
            repo: repo.to_path_buf(),
            trusted,
            config,
            clone_program,
        })
    }

    /// Refuse a signed write when clone-local or worktree config names a signing program.
    pub(crate) fn signing_programs(&self) -> Result<(), Error> {
        let Some((key, path)) = &self.clone_program else {
            return Ok(());
        };
        let what = if *path {
            "to a program path"
        } else {
            ", which runs a program"
        };
        Err(Error::new(
            format!(
                "Cannot sign the evidence: this clone's git config sets {key}{}{what}.",
                if *path { " " } else { "" }
            ),
            format!(
                "Move {key} to your global git config (git config --global, optionally under [includeIf \"gitdir:<clone>/\"]) or remove it with `git config --local --unset-all {key}`, then retry."
            ),
        ))
    }

    pub(crate) fn command(&self) -> Command {
        let mut command = base_read_command(&self.repo, &self.trusted);
        for key in WRITE_ENV {
            if let Some(value) = std::env::var_os(key) {
                command.env(key, value);
            }
        }
        append_config(&mut command, &self.config);
        command
    }
}

fn write_error(stderr: &str) -> Error {
    Error::new(
        format!(
            "Cannot read the identity and signing settings: {}.",
            stderr
                .lines()
                .next()
                .unwrap_or("git config failed")
                .trim_end_matches('.')
        ),
        "Repair the git config file named above so that git config --list succeeds, then retry.",
    )
}

/// Build trusted git for local evidence writes. It runs no clone hooks and no program from the
/// clone. A signed write refuses a signing program path from clone config. It keeps the person's
/// identity and signing settings from every config scope.
///
/// Inside a request or one local write, the writes share one read of those settings.
pub fn git_write_command(repo: &Path) -> Result<Command, Error> {
    Ok(crate::memo::writer(repo, || Writer::new(repo))?.command())
}

/// Refuse a signed evidence write when clone-local or worktree config names a signing program
/// path or `gpg.ssh.defaultKeyCommand`. A build can write `.git/config`, so the check reads the
/// settings of the write itself: one read for the request's read phase, as
/// [`git_write_command`] shares it. A check boundary reads them again.
pub fn signing_programs(repo: &Path) -> Result<(), Error> {
    crate::memo::writer(repo, || Writer::new(repo))?.signing_programs()
}

/// Resolve the host CLI with the same checkout exclusions as other inspection tools.
/// An explicit absolute executable is used as selected, without a PATH lookup.
pub fn gh_read_command(repo: &Path, explicit: Option<&Path>) -> Result<Command, Error> {
    gh_command(repo, explicit, false)
}

/// Build a gh authentication command with trusted helper directories on PATH.
/// An explicit absolute executable is used as selected, without a PATH lookup.
pub fn gh_auth_command(repo: &Path, explicit: Option<&Path>) -> Result<Command, Error> {
    gh_command(repo, explicit, true)
}

fn gh_command(repo: &Path, explicit: Option<&Path>, keep_tools: bool) -> Result<Command, Error> {
    if explicit.is_some_and(|path| !path.is_absolute()) {
        return Err(Error::new(
            "The gh override is not an absolute path.",
            "Set ADLC_NEXT_GH to an absolute path, then retry.",
        ));
    }
    let trusted = trusted_program_on_path(
        "gh",
        repo,
        std::env::split_paths(&std::env::var_os("PATH").unwrap_or_default()),
        keep_tools,
        explicit,
    )?;
    let mut command = Command::new(&trusted.executable);
    // An empty Unix PATH searches the current directory, so use a non-directory instead.
    let path = if trusted.path.is_empty() {
        if cfg!(windows) { "NUL" } else { "/dev/null" }.into()
    } else {
        trusted.path
    };
    command.current_dir(repo).env("PATH", path);
    Ok(command)
}

fn publish_base(repo: &Path, trusted: &TrustedProgram) -> (Command, PathBuf) {
    let mut command = Command::new(&trusted.executable);
    command
        .current_dir(repo)
        .env("PATH", &trusted.path)
        .env("GIT_ALLOW_PROTOCOL", "file:git:http:https:ssh")
        .env("GIT_TERMINAL_PROMPT", "0")
        .env("GCM_INTERACTIVE", "never")
        // Replace refs, grafts and fsmonitor come from the clone, which a step can write. A
        // replace ref would make git read one commit's tree in place of another's.
        .env("GIT_NO_REPLACE_OBJECTS", "1")
        .env("GIT_GRAFT_FILE", null_device(cfg!(windows)))
        .env_remove("GIT_REPLACE_REF_BASE")
        .args([
            "-c",
            "core.fsmonitor=false",
            "-c",
            "protocol.ext.allow=never",
            "-c",
            "protocol.fd.allow=never",
            "-c",
            if cfg!(windows) {
                "core.hooksPath=NUL"
            } else {
                "core.hooksPath=/dev/null"
            },
            "-c",
            "push.gpgSign=false",
        ]);
    (command, trusted.executable.clone())
}

/// Match Git's local URL and path rules, including drive paths understood by its shell.
pub fn local_url(url: &str) -> bool {
    if url.starts_with("file://") {
        return true;
    }
    if url.contains("://") {
        return false;
    }
    let Some(colon) = url.find(':') else {
        return true;
    };
    url[..colon].contains('/')
        || colon == 1
            && url.as_bytes()[0].is_ascii_alphabetic()
            && matches!(url.as_bytes().get(2), Some(b'/' | b'\\'))
}

fn local_pack(executable: &Path, pack: &str, hooks: &std::collections::BTreeSet<String>) -> String {
    let path = executable.to_string_lossy();
    let path = if cfg!(windows) {
        path.replace('\\', "/")
    } else {
        path.into_owned()
    };
    let path = path.replace('\'', "'\\''");
    let null = if cfg!(windows) { "NUL" } else { "/dev/null" };
    let hooks: String = hooks
        .iter()
        .map(|key| format!(" -c '{}=false'", key.replace('\'', "'\\''")))
        .collect();
    format!(
        "'{path}' -c core.hooksPath={null} -c core.alternateRefsCommand= -c receive.denyCurrentBranch=refuse -c receive.autogc=false{hooks} {pack}"
    )
}

fn hook_pin(key: &str) -> Result<Option<String>, Error> {
    let Some((hook, name)) = key.rsplit_once('.') else {
        return Ok(None);
    };
    if !hook
        .get(..5)
        .is_some_and(|section| section.eq_ignore_ascii_case("hook."))
        || !matches!(name.to_ascii_lowercase().as_str(), "command" | "event")
    {
        return Ok(None);
    }
    if hook.contains(['=', '\0']) {
        return Err(Error::new(
            format!("Cannot disable the config-defined hook key {key}."),
            "Rename or remove the hook key so its name contains no equals sign or NUL, then retry publication.",
        ));
    }
    Ok(Some(format!("{hook}.enabled")))
}

fn local_path(url: &str) -> Result<std::ffi::OsString, Error> {
    let Some(rest) = url.strip_prefix("file://") else {
        return Ok(url.into());
    };
    // On Unix, Git ignores the file URL's host. It decodes percent escapes in the path.
    let path = rest.find('/').map_or("", |start| &rest[start..]);
    let mut decoded = Vec::new();
    let mut bytes = path.as_bytes().iter().copied();
    while let Some(byte) = bytes.next() {
        if byte == b'%' {
            let mut lookahead = bytes.clone();
            if let Some(value) = lookahead.next().and_then(|a| {
                lookahead
                    .next()
                    .and_then(|b| (a as char).to_digit(16).zip((b as char).to_digit(16)))
            }) {
                decoded.push((value.0 * 16 + value.1) as u8);
                bytes = lookahead;
                continue;
            }
        }
        decoded.push(byte);
    }
    #[cfg(windows)]
    {
        let host = rest.split('/').next().unwrap_or("");
        if !host.is_empty() {
            let mut unc = format!("//{host}").into_bytes();
            unc.extend_from_slice(&decoded);
            return os_string(&unc);
        }
    }
    #[cfg(windows)]
    if decoded.first() == Some(&b'/') && decoded.get(2) == Some(&b':') {
        decoded.remove(0);
    }
    os_string(&decoded)
}

#[cfg(all(windows, test))]
mod local_path_tests {
    use super::*;

    #[test]
    fn file_url_host_preserves_unc_destination() {
        assert_eq!(
            local_path("file://localhost/C:/second%20destination.git").unwrap(),
            std::ffi::OsString::from("//localhost/C:/second destination.git")
        );
    }
}

#[cfg(test)]
thread_local! {
    static PUBLICATION_SCANS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

/// The config of one read phase, from one `git config --list` read: the keys that
/// publication checks, the identity and signing settings of local evidence writes, and the
/// write refusal for a clone-local signing program.
pub(crate) struct ConfigScan {
    pub(crate) keys: Vec<String>,
    pub(crate) write_config: Vec<(std::ffi::OsString, std::ffi::OsString)>,
    pub(crate) clone_program: Option<(String, bool)>,
    pub(crate) publication_error: Option<(String, String)>,
    /// The `remote.<name>.url` and `remote.<name>.pushurl` entries, or `None` when an
    /// `insteadOf` rule or a value that is not UTF-8 makes them no answer for `get-url`.
    pub(crate) remote_urls: Option<Vec<(String, String)>>,
}

fn write_key(key: &str) -> bool {
    let lower = key.to_ascii_lowercase();
    if matches!(
        lower.as_str(),
        "user.name"
            | "user.email"
            | "user.signingkey"
            | "user.useconfigonly"
            | "author.name"
            | "author.email"
            | "committer.name"
            | "committer.email"
            | "gpg.format"
            | "gpg.program"
            | "gpg.ssh.defaultkeycommand"
    ) {
        return true;
    }
    if let Some(subject) = lower
        .strip_prefix("gpg.")
        .and_then(|rest| rest.strip_suffix(".program"))
        && !subject.is_empty()
        && !subject.contains('.')
    {
        return true;
    }
    lower.starts_with("hook.")
        && lower.matches('.').count() >= 2
        && (lower.ends_with(".command") || lower.ends_with(".event"))
}

/// Reads the person's config scopes once for one read phase. The `command` scope of
/// `GIT_CONFIG_COUNT` or `GIT_CONFIG_PARAMETERS` is in the scan for publication, but not in
/// the write config, because a local write clears the environment.
fn read_config(repo: &Path, trusted: &TrustedProgram) -> Result<ConfigScan, Error> {
    #[cfg(test)]
    PUBLICATION_SCANS.set(PUBLICATION_SCANS.get() + 1);
    let output = crate::git_output(
        publish_base(repo, trusted).0.args([
            "config",
            "--includes",
            "--list",
            "--show-scope",
            "--null",
        ]),
        &[],
    )
    .map_err(|e| {
        Error::new(
            format!("Cannot read publication settings: {e}."),
            "Repair the git configuration, then retry publication.",
        )
    })?;
    if !output.status.success() {
        return Err(Error::new(
            format!(
                "Cannot read publication settings: {}",
                String::from_utf8_lossy(&output.stderr).trim()
            ),
            "Repair the git configuration, then retry publication.",
        ));
    }
    let mut scan = ConfigScan {
        keys: Vec::new(),
        write_config: Vec::new(),
        clone_program: None,
        publication_error: None,
        remote_urls: Some(Vec::new()),
    };
    let mut hooks: std::collections::BTreeSet<Vec<u8>> = std::collections::BTreeSet::new();
    let fields: Vec<_> = output.stdout.split(|b| *b == 0).collect();
    for pair in fields.chunks_exact(2) {
        let (key_bytes, value) = match pair[1].iter().position(|b| *b == b'\n') {
            Some(newline) => (&pair[1][..newline], Some(&pair[1][newline + 1..])),
            None => (pair[1], None),
        };
        if key_bytes.starts_with(b"hook.") && std::str::from_utf8(key_bytes).is_err() {
            scan.publication_error.get_or_insert_with(|| {
                (
                    "Cannot pin a non-UTF-8 publication hook key.".into(),
                    "Rename or remove the hook key using UTF-8, then retry publication.".into(),
                )
            });
        }
        let key = String::from_utf8_lossy(key_bytes).into_owned();
        let is_write = write_key(&key);
        let lower = key.to_ascii_lowercase();
        if lower.ends_with(".insteadof") || lower.ends_with(".pushinsteadof") {
            scan.remote_urls = None;
        } else if scan.remote_urls.is_some()
            && lower.starts_with("remote.")
            && (lower.ends_with(".url") || lower.ends_with(".pushurl"))
        {
            let url = match (std::str::from_utf8(key_bytes), value) {
                (Ok(_), Some(bytes)) => std::str::from_utf8(bytes).ok().filter(|url| {
                    !url.is_empty() && url.trim() == *url && !url.contains(['\n', '\r'])
                }),
                _ => None,
            };
            match url {
                Some(url) => scan
                    .remote_urls
                    .as_mut()
                    .expect("a kept URL list")
                    .push((key.clone(), url.to_string())),
                None => scan.remote_urls = None,
            }
        }
        let section = key.split('.').next().unwrap_or("").to_ascii_lowercase();
        let name_part = key.rsplit('.').next().unwrap_or("").to_ascii_lowercase();
        let program = match section.as_str() {
            "credential" => name_part == "helper",
            "core" => {
                !key[5..].contains('.')
                    && matches!(name_part.as_str(), "sshcommand" | "gitproxy" | "askpass")
            }
            "remote" => {
                key.matches('.').count() >= 2
                    && matches!(name_part.as_str(), "uploadpack" | "receivepack" | "vcs")
            }
            _ => false,
        };
        let transport = (section == "http"
            && matches!(
                name_part.as_str(),
                "sslverify" | "sslcainfo" | "sslcapath" | "proxy" | "curloptresolve"
            ))
            || (section == "remote" && key.matches('.').count() >= 2 && name_part == "proxy");
        if (program || transport) && matches!(pair[0], b"local" | b"worktree") {
            let reason = if transport {
                "changes TLS or proxy handling for your credentials"
            } else {
                "runs a program"
            };
            scan.publication_error.get_or_insert_with(|| {
                (
                    format!("Cannot publish: this clone's git config sets {key}, which {reason}."),
                    format!(
                        "Move {key} to your global git config (git config --global, optionally under [includeIf \"gitdir:<clone>/\"]) or remove it with `git config --local --unset-all {key}`, then retry."
                    ),
                )
            });
        }
        scan.keys.push(key);
        // A local write clears the environment: command-line config is not its config.
        if pair[0] == b"command" {
            continue;
        }
        if scan.clone_program.is_none() {
            scan.clone_program = clone_signing_program(pair[0], key_bytes, value);
        }
        if !is_write {
            continue;
        }
        if key_bytes.starts_with(b"hook.") {
            if let Some(dot) = key_bytes.iter().rposition(|b| *b == b'.') {
                let mut pin = key_bytes[..dot].to_vec();
                pin.extend_from_slice(b".enabled");
                hooks.insert(pin);
            }
            continue;
        }
        let Some(value) = value else {
            continue;
        };
        scan.write_config
            .push((os_string(key_bytes)?, os_string(value)?));
    }
    for pin in hooks {
        scan.write_config.push((os_string(&pin)?, "false".into()));
    }
    Ok(scan)
}

/// Refuse clone-local program settings before any publication operation.
pub fn publication_programs(repo: &Path) -> Result<(), Error> {
    Publisher::new(repo).map(|_| ())
}

/// Publication keeps the person's config and environment, not clone programs.
pub fn git_publish_command(repo: &Path) -> Result<Command, Error> {
    Ok(Publisher::new(repo)?.command())
}

/// Like [`git_publish_command`], for a command that writes files in a checkout, such as
/// `reset --keep`. Filter drivers from clone or worktree config are blanked, as the working-tree
/// reader blanks them, so a checkout runs no clone program. The global and system attributes
/// files are not read, as the trusted reader reads neither: a written file is then its blob as
/// that reader sees it, on every computer.
pub fn git_checkout_command(repo: &Path) -> Result<Command, Error> {
    let mut config = GitReader::open(repo)?.filters().to_vec();
    config.push((
        "core.attributesFile".into(),
        null_device(cfg!(windows)).into(),
    ));
    let mut command = git_publish_command(repo)?;
    command.env("GIT_ATTR_NOSYSTEM", "1");
    append_config(&mut command, &config);
    Ok(command)
}

/// The `git remote get-url` answer from the scan's URL entries. `None` when the arguments
/// need git's own handling, when the remote has no such URL, or when one URL is asked for
/// and the remote holds several.
fn configured_url(urls: &[(String, String)], args: &[&str]) -> Option<String> {
    let [first, second, rest @ ..] = args else {
        return None;
    };
    if *first != "remote" || *second != "get-url" {
        return None;
    }
    let (mut push, mut all, mut name) = (false, false, None);
    for arg in rest {
        match *arg {
            "--push" if !push => push = true,
            "--all" if !all => all = true,
            arg if name.is_none() && !arg.starts_with('-') => name = Some(arg),
            _ => return None,
        }
    }
    let name = name?;
    let list = |key: String| -> Vec<String> {
        urls.iter()
            .filter(|(entry, _)| *entry == key)
            .map(|(_, url)| url.clone())
            .collect()
    };
    let mut found = if push {
        let push_urls = list(format!("remote.{name}.pushurl"));
        if push_urls.is_empty() {
            list(format!("remote.{name}.url"))
        } else {
            push_urls
        }
    } else {
        list(format!("remote.{name}.url"))
    };
    if found.is_empty() || !all && found.len() != 1 {
        return None;
    }
    if all {
        Some(found.join("\n"))
    } else {
        found.pop()
    }
}

pub(crate) struct Publisher {
    repo: PathBuf,
    trusted: TrustedProgram,
    default_ssh: bool,
    hooks: std::collections::BTreeSet<String>,
    remote_urls: Option<Vec<(String, String)>>,
    /// The answers of `git remote get-url`, for each argument list. A publisher is a config
    /// snapshot for one read phase ([`crate::memo::publisher`]), and the core writes no
    /// remote config, so the URLs stay true while the publisher lives.
    urls: std::cell::RefCell<std::collections::HashMap<Vec<String>, String>>,
    /// The hook keys of each local destination that [`Self::pack`] scanned. Like `urls`,
    /// they last as long as the publisher. A failed scan is not kept.
    destination_hooks: std::cell::RefCell<std::collections::HashMap<String, Vec<u8>>>,
}

impl Publisher {
    pub(crate) fn new(repo: &Path) -> Result<std::rc::Rc<Self>, Error> {
        crate::memo::publisher(repo, || Self::build(repo))
    }

    fn build(repo: &Path) -> Result<Self, Error> {
        crate::batch::trace(serde_json::json!({"event":"adlc_publisher_build"}));
        let trusted = trusted_program_on_path(
            "git",
            repo,
            std::env::split_paths(&std::env::var_os("PATH").unwrap_or_default()),
            true,
            None,
        )?;
        let scan = crate::memo::config_scan(repo, || read_config(repo, &trusted))?;
        if let Some((message, next)) = &scan.publication_error {
            return Err(Error::new(message.clone(), next.clone()));
        }
        let keys = &scan.keys;
        let mut hooks = std::collections::BTreeSet::new();
        for key in keys {
            if let Some(pin) = hook_pin(key)? {
                hooks.insert(pin);
            }
        }
        let default_ssh = std::env::var_os("GIT_SSH_COMMAND").is_none()
            && std::env::var_os("GIT_SSH").is_none()
            && !keys
                .iter()
                .any(|key| key.eq_ignore_ascii_case("core.sshCommand"));
        Ok(Self {
            repo: repo.to_path_buf(),
            trusted,
            default_ssh,
            hooks,
            remote_urls: scan.remote_urls.clone(),
            urls: Default::default(),
            destination_hooks: Default::default(),
        })
    }

    fn command(&self) -> Command {
        let mut command = publish_base(&self.repo, &self.trusted).0;
        for key in &self.hooks {
            command.args(["-c", &format!("{key}=false")]);
        }
        if self.default_ssh {
            command.env("GIT_SSH_COMMAND", "ssh -o BatchMode=yes");
        }
        command
    }

    pub(crate) fn pack(&self, pack: &str, destinations: &str) -> Result<String, Error> {
        let mut hooks = self.hooks.clone();
        for destination in destinations.lines().filter(|url| local_url(url)) {
            let kept = self.destination_hooks.borrow().get(destination).cloned();
            let stdout = match kept {
                Some(stdout) => stdout,
                None => {
                    let mut command = publish_base(&self.repo, &self.trusted).0;
                    command.arg("-C").arg(local_path(destination)?).args([
                        "config",
                        "--includes",
                        "--null",
                        "--name-only",
                        "--get-regexp",
                        "^hook\\..*\\.(command|event)$",
                    ]);
                    let output = crate::git_output(&mut command, &[]);
                    // Missing or invalid destinations still get git's normal transport error.
                    let Ok(output) = output else { continue };
                    // Git exits 1 when no key matches: the destination has no hook keys.
                    if output.status.code() == Some(1) {
                        self.destination_hooks
                            .borrow_mut()
                            .insert(destination.to_string(), Vec::new());
                    }
                    if !output.status.success() {
                        continue;
                    }
                    self.destination_hooks
                        .borrow_mut()
                        .insert(destination.to_string(), output.stdout.clone());
                    output.stdout
                }
            };
            for key in stdout.split(|b| *b == 0).filter(|key| !key.is_empty()) {
                let key = std::str::from_utf8(key).map_err(|_| {
                    Error::new(
                        "Cannot quote a non-UTF-8 destination hook key.",
                        "Rename or remove the hook key using UTF-8, then retry publication.",
                    )
                })?;
                if let Some(pin) = hook_pin(key)? {
                    hooks.insert(pin);
                }
            }
        }
        Ok(local_pack(&self.trusted.executable, pack, &hooks))
    }

    /// Runs git like `text`, but kills and reaps it when `limit` passes.
    /// Returns `Ok(None)` on timeout.
    pub(crate) fn bounded_text(
        &self,
        args: &[&str],
        limit: std::time::Duration,
    ) -> Result<Option<String>, Error> {
        let mut command = self.command();
        command.args(args);
        let deadline = std::time::Instant::now() + limit;
        let output =
            crate::with_git_deadline(Some(deadline), || crate::git_output(&mut command, &[]));
        let output = match output {
            Ok(output) => output,
            Err(e) if e.kind() == std::io::ErrorKind::TimedOut => return Ok(None),
            Err(e) => {
                return Err(Error::new(
                    format!("Cannot run git: {e}."),
                    "Check that git is installed, then retry publication.",
                ));
            }
        };
        if !output.status.success() {
            return Err(Error::new(
                format!(
                    "git {} failed: {}",
                    args.first().copied().unwrap_or(""),
                    String::from_utf8_lossy(&output.stderr).trim()
                ),
                "Fix the git error above, then retry the operation.",
            ));
        }
        Ok(Some(
            String::from_utf8_lossy(&output.stdout).trim().to_owned(),
        ))
    }

    /// Whether the clone has a remote named `origin`, from the remote list of this read
    /// phase ([`crate::reuse_remotes`]).
    pub(crate) fn has_origin(&self) -> Result<bool, Error> {
        Ok(crate::reuse_remotes(&self.repo, || self.text(&["remote"]))?
            .iter()
            .any(|remote| remote == "origin"))
    }

    pub(crate) fn text(&self, args: &[&str]) -> Result<String, Error> {
        if !matches!(args, ["remote", "get-url", ..]) {
            return self.run_text(args);
        }
        let key: Vec<String> = args.iter().map(|arg| arg.to_string()).collect();
        if let Some(kept) = self.urls.borrow().get(&key) {
            return Ok(kept.clone());
        }
        if let Some(url) = self
            .remote_urls
            .as_deref()
            .and_then(|urls| configured_url(urls, args))
        {
            self.urls.borrow_mut().insert(key, url.clone());
            return Ok(url);
        }
        let text = self.run_text(args)?;
        self.urls.borrow_mut().insert(key, text.clone());
        Ok(text)
    }

    fn run_text(&self, args: &[&str]) -> Result<String, Error> {
        let mut command = self.command();
        command.args(args);
        let output = if matches!(args.first(), Some(&"remote" | &"symbolic-ref")) {
            crate::git_output(&mut command, &[])
        } else {
            let _refs = crate::git_runs(&command);
            command.output()
        }
        .map_err(|e| {
            Error::new(
                format!("Cannot run git: {e}."),
                "Check that git is installed, then retry publication.",
            )
        })?;
        if !output.status.success() {
            return Err(Error::new(
                format!(
                    "git {} failed: {}",
                    args.first().copied().unwrap_or(""),
                    String::from_utf8_lossy(&output.stderr).trim()
                ),
                "Fix the git error above, then retry the operation.",
            ));
        }
        String::from_utf8(output.stdout)
            .map(|text| text.trim().to_owned())
            .map_err(|e| {
                Error::new(
                    format!("Git returned non-UTF-8 data: {e}."),
                    "Rename the remote or URL to UTF-8, then retry publication.",
                )
            })
    }
}

#[cfg(test)]
mod bundled_tests {
    use super::*;
    use crate::git::fixtures as fixture;

    #[test]
    fn publication_failures_are_not_kept_and_new_requests_recheck_config() {
        let repo = fixture::Repo::new();
        fixture::git(
            &repo.0,
            &["config", "credential.helper", "synthetic-helper"],
        );
        crate::reuse_object_reads(|| {
            assert!(Publisher::new(&repo.0).is_err());
            fixture::git(&repo.0, &["config", "--unset", "credential.helper"]);
            Publisher::new(&repo.0).unwrap();
        });
        fixture::git(
            &repo.0,
            &["config", "credential.helper", "synthetic-helper"],
        );
        crate::reuse_object_reads(|| {
            assert!(Publisher::new(&repo.0).is_err());
        });
        assert!(Publisher::new(&repo.0).is_err());
    }

    /// A publisher keeps the remote URLs and the hook keys of each local destination for one
    /// read phase. Another process's change shows after a check boundary and in a new request.
    #[test]
    fn remote_urls_and_destination_hooks_last_one_read_phase() {
        let repo = fixture::Repo::new();
        let first = fixture::Repo::new();
        let second = fixture::Repo::new();
        let first_url = first.0.to_str().unwrap();
        let second_url = second.0.to_str().unwrap();
        fixture::git(&repo.0, &["remote", "add", "origin", first_url]);
        let urls = ["remote", "get-url", "--push", "--all", "origin"];
        let pack = |publisher: &Publisher| publisher.pack("receive-pack", first_url).unwrap();
        let (kept_url, kept_pack) = crate::reuse_object_reads(|| {
            let publisher = Publisher::new(&repo.0).unwrap();
            let url = publisher.text(&urls).unwrap();
            let packed = pack(&publisher);
            fixture::git(&repo.0, &["remote", "set-url", "origin", second_url]);
            fixture::git(&first.0, &["config", "hook.synthetic.event", "pre-receive"]);
            assert_eq!(publisher.text(&urls).unwrap(), url, "one read phase");
            assert_eq!(pack(&publisher), packed, "one read phase");
            crate::reset_request_reads();
            let publisher = Publisher::new(&repo.0).unwrap();
            assert_eq!(publisher.text(&urls).unwrap(), second_url, "check boundary");
            assert_ne!(pack(&publisher), packed, "check boundary");
            (url, packed)
        });
        assert_eq!(kept_url, first_url);
        fixture::git(&repo.0, &["remote", "set-url", "origin", first_url]);
        fixture::git(&first.0, &["config", "--unset", "hook.synthetic.event"]);
        crate::reuse_object_reads(|| {
            let publisher = Publisher::new(&repo.0).unwrap();
            assert_eq!(publisher.text(&urls).unwrap(), first_url, "new request");
            assert_eq!(pack(&publisher), kept_pack, "new request");
        });
    }

    #[test]
    fn a_remote_url_comes_from_the_shared_config_scan() {
        let urls: Vec<(String, String)> = [
            ("remote.origin.url", "https://example.invalid/fetch.git"),
            ("remote.origin.pushurl", "https://example.invalid/one.git"),
            ("remote.origin.pushurl", "https://example.invalid/two.git"),
        ]
        .into_iter()
        .map(|(key, url)| (key.to_string(), url.to_string()))
        .collect();
        assert_eq!(
            configured_url(&urls, &["remote", "get-url", "origin"]).as_deref(),
            Some("https://example.invalid/fetch.git")
        );
        assert_eq!(
            configured_url(&urls, &["remote", "get-url", "--push", "--all", "origin"]).as_deref(),
            Some("https://example.invalid/one.git\nhttps://example.invalid/two.git")
        );
        // Two push URLs without `--all`, an unknown remote and a single URL among several
        // need git's own answer.
        assert_eq!(
            configured_url(&urls, &["remote", "get-url", "--push", "origin"]),
            None
        );
        assert_eq!(
            configured_url(&urls, &["remote", "get-url", "missing"]),
            None
        );
        let two = [
            ("remote.origin.url".to_string(), "one".to_string()),
            ("remote.origin.url".to_string(), "two".to_string()),
        ];
        assert_eq!(configured_url(&two, &["remote", "get-url", "origin"]), None);
        assert_eq!(
            configured_url(&two, &["remote", "get-url", "--all", "origin"]).as_deref(),
            Some("one\ntwo")
        );
    }

    #[test]
    fn publication_settings_are_read_once_in_one_request_scope() {
        let repo = fixture::Repo::new();
        PUBLICATION_SCANS.set(0);
        crate::reuse_object_reads(|| {
            for _ in 0..3 {
                super::git_publish_command(&repo.0).unwrap();
            }
            assert_eq!(
                PUBLICATION_SCANS.get(),
                1,
                "one request must run config --list once"
            );
        });
        crate::reuse_object_reads(|| {
            super::git_publish_command(&repo.0).unwrap();
        });
        assert_eq!(
            PUBLICATION_SCANS.get(),
            2,
            "a new request must read settings again"
        );
    }

    fn verifier(root: &Path) -> PathBuf {
        let bin = root.join("usr/bin");
        std::fs::create_dir_all(&bin).unwrap();
        let program = bin.join(if cfg!(windows) {
            "ssh-keygen.exe"
        } else {
            "ssh-keygen"
        });
        std::fs::write(&program, "synthetic executable\n").unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&program, std::fs::Permissions::from_mode(0o755)).unwrap();
        }
        program
    }

    #[test]
    fn bundled_ssh_keygen_supports_git_for_windows_layouts() {
        let repo = fixture::Repo::new();
        let tools = fixture::Repo::empty();
        let root = tools.0.join("Git installation");
        let expected = verifier(&root).canonicalize().unwrap();
        for layout in ["cmd", "bin", "mingw64/bin", "mingw32/bin", "usr/bin"] {
            let git = root.join(layout).join("git.exe");
            assert_eq!(
                bundled_ssh_keygen(&repo.0, &git).unwrap().executable,
                expected,
                "{layout}"
            );
        }
    }

    #[test]
    fn bundled_ssh_keygen_rejects_programs_in_the_clone() {
        let repo = fixture::Repo::new();
        let root = repo.0.join("Git installation");
        verifier(&root);
        assert!(bundled_ssh_keygen(&repo.0, &root.join("cmd/git.exe")).is_none());
    }

    #[test]
    fn missing_bundled_ssh_keygen_allows_the_trusted_fallback() {
        let repo = fixture::Repo::new();
        let tools = fixture::Repo::empty();
        assert!(bundled_ssh_keygen(&repo.0, &tools.0.join("cmd/git.exe")).is_none());
        assert!(bundled_ssh_keygen(&repo.0, &tools.0.join("unknown/git.exe")).is_none());
    }

    #[cfg(unix)]
    #[test]
    fn bundled_ssh_keygen_rejects_a_link_into_the_clone() {
        let repo = fixture::Repo::new();
        let tools = fixture::Repo::empty();
        let target = verifier(&repo.0);
        let bin = tools.0.join("usr/bin");
        std::fs::create_dir_all(&bin).unwrap();
        std::os::unix::fs::symlink(target, bin.join("ssh-keygen")).unwrap();
        assert!(bundled_ssh_keygen(&repo.0, &tools.0.join("cmd/git.exe")).is_none());
    }
}

#[cfg(test)]
mod sparse_setting_tests {
    use super::*;

    /// The checkout scan reads `core.sparseCheckout` as `git config --bool --get` reads it with
    /// the hardened reader, or names no answer, so that the caller asks git. Each row is the
    /// clone's config text for the key.
    #[test]
    fn the_checkout_scan_reads_sparse_checkout_like_git() {
        let rows: &[(&str, Option<bool>)] = &[
            ("", Some(false)),
            ("\tsparseCheckout = true\n", Some(true)),
            ("\tsparseCheckout = false\n", Some(false)),
            ("\tsparseCheckout = Yes\n", Some(true)),
            ("\tsparseCheckout = off\n", Some(false)),
            ("\tsparseCheckout = 0\n", Some(false)),
            ("\tsparseCheckout = 2\n", Some(true)),
            ("\tsparseCheckout =\n", Some(false)),
            ("\tsparseCheckout\n", Some(true)),
            (
                "\tsparseCheckout = true\n\tsparseCheckout = false\n",
                Some(false),
            ),
            ("\tsparseCheckout = 1k\n", None),
        ];
        for (text, expected) in rows {
            let repo = crate::git::fixtures::Repo::new();
            let config = repo.0.join(".git/config");
            let mut bytes = std::fs::read_to_string(&config).unwrap();
            bytes.push_str(&format!("[core]\n{text}"));
            std::fs::write(&config, bytes).unwrap();
            let (_, settings) = GitReader::open_with_settings(&repo.0).unwrap();
            assert_eq!(settings.sparse_checkout, *expected, "{text:?}");
            let mut command = crate::git_read_command(&repo.0).unwrap();
            command.args(["config", "--bool", "--get", "core.sparseCheckout"]);
            let git = crate::git_output(&mut command, &[]).unwrap();
            let git = git.status.success() && git.stdout == b"true\n";
            if let Some(expected) = expected {
                assert_eq!(*expected, git, "{text:?} as git reads it");
            }
        }
    }
}
