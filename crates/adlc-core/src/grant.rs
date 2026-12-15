//! Launch grants (contract §12, "Run grants").
//!
//! The process that starts the core may name a grant file in `ADLC_NEXT_GRANT`. The CLI
//! reads the file and its signature once, before it chooses a verb. `start` binds a valid
//! grant to the new run: it keeps a copy in the run folder. The policy settles the run's
//! `grant` gates that the grant names, and the closing statement carries the grant.
use crate::{git::Repo, refusal::Refusal, state, state::RunState};
use adlc_signals::grants::{self, Binding, Grant, RUN_GRANT_SCHEMA, RunGrant};
use std::path::Path;

/// The variable that names the grant file.
pub const VARIABLE: &str = "ADLC_NEXT_GRANT";

/// The file in the run folder that holds the run's grant.
const FILE: &str = "grant.json";

/// A grant file and its signature, as read at process start.
#[derive(Debug, Clone)]
pub struct LaunchGrant {
    grant: Vec<u8>,
    signature: Vec<u8>,
}

fn unusable(message: impl Into<String>) -> Refusal {
    Refusal::new(
        "grant",
        message,
        format!(
            "Fix {VARIABLE} to name the absolute path of a signed grant file, with its signature beside it as <file>.sig, or unset it. Then restart the process."
        ),
    )
}

fn read_regular(path: &Path, what: &str) -> Result<Vec<u8>, Refusal> {
    let regular = std::fs::symlink_metadata(path)
        .is_ok_and(|meta| meta.is_file() && !meta.file_type().is_symlink());
    if !regular {
        return Err(unusable(format!(
            "The {what} {} is not a regular file.",
            path.display()
        )));
    }
    let bytes = std::fs::read(path)
        .map_err(|_| unusable(format!("Cannot read the {what} {}.", path.display())))?;
    if bytes.len() > grants::MAX_BYTES {
        return Err(unusable(format!(
            "The {what} {} is larger than {} bytes.",
            path.display(),
            grants::MAX_BYTES
        )));
    }
    Ok(bytes)
}

impl LaunchGrant {
    /// Reads `ADLC_NEXT_GRANT` once. Called by the CLI before it chooses a verb. Unset
    /// or empty means no grant.
    pub fn from_env() -> Result<Option<Self>, Refusal> {
        Self::from_value(
            std::env::var_os(VARIABLE)
                .filter(|value| !value.is_empty())
                .as_deref(),
        )
    }

    pub fn from_value(value: Option<&std::ffi::OsStr>) -> Result<Option<Self>, Refusal> {
        let Some(value) = value else {
            return Ok(None);
        };
        let path = Path::new(value);
        if !path.is_absolute() || value.to_string_lossy().starts_with('-') {
            return Err(unusable(format!(
                "{VARIABLE} must be an absolute path, not {}.",
                path.display()
            )));
        }
        let grant = read_regular(path, "grant file")?;
        let mut signature_path = path.as_os_str().to_owned();
        signature_path.push(".sig");
        let signature = read_regular(Path::new(&signature_path), "grant signature")?;
        Grant::parse(&grant).map_err(unusable)?;
        Ok(Some(Self { grant, signature }))
    }

    /// The grant's id.
    pub fn id(&self) -> String {
        grants::id(&self.grant)
    }
}

/// The `<owner>/<repo>` of origin, when origin names one GitHub repository.
pub(crate) fn repository(repo: &Repo) -> Option<String> {
    crate::pull_request_step::origin_repository(&repo.top)
}

/// A grant that a run holds and that still holds now.
pub(crate) struct Held {
    pub(crate) id: String,
    pub(crate) grant: Grant,
}

pub(crate) fn base_table(
    repo: &Repo,
    st: &RunState,
) -> Result<adlc_signals::gates::Effective, String> {
    let base = crate::signals::trusted_run_base(repo, st)
        .ok()
        .flatten()
        .ok_or("Cannot read the run base, so no grant can apply. Start a new run.")?;
    adlc_gate::policy::BasePolicy::read(&repo.top, &base, None)
        .map_err(|error| format!("{} {}", error.message, error.next))?
        .human_gates
        .ok_or_else(|| {
            "The run base has no humanGates section, so a grant opens no human gate. Add humanGates with grantKeys on the default branch, then start a new run."
                .to_string()
        })
}

fn check(
    repo: &Repo,
    st: &RunState,
    grant: &[u8],
    signature: &[u8],
    at: &str,
) -> Result<Grant, String> {
    let table = base_table(repo, st)?;
    let repository = repository(repo);
    grants::check(
        &repo.top,
        &table,
        grant,
        signature,
        &Binding {
            repository: repository.as_deref(),
            request: &st.request,
            at,
            terminal: false,
        },
    )
}

/// Binds the launch grant to a new real run, or refuses the start.
pub(crate) fn bind(repo: &Repo, st: &RunState, launch: &LaunchGrant) -> Result<String, Refusal> {
    check(
        repo,
        st,
        &launch.grant,
        &launch.signature,
        &adlc_evidence::timestamp(),
    )
    .map_err(|reason| {
        Refusal::new(
            "grant",
            format!("The grant in {VARIABLE} does not apply to this run: {reason}"),
            format!(
                "Fix the grant, or unset {VARIABLE} and restart the process to run without a grant."
            ),
        )
    })?;
    let id = launch.id();
    let record = RunGrant {
        schema: RUN_GRANT_SCHEMA.into(),
        id: id.clone(),
        grant: String::from_utf8(launch.grant.clone())
            .map_err(|_| unusable("The grant file is not UTF-8."))?,
        signature: String::from_utf8(launch.signature.clone())
            .map_err(|_| unusable("The grant signature is not UTF-8 text."))?,
        commit: None,
    };
    keep(repo, st, &record, "launch")?;
    Ok(id)
}

fn keep(repo: &Repo, st: &RunState, record: &RunGrant, source: &str) -> Result<(), Refusal> {
    let dir = state::run_dir(&repo.common_dir, &st.run);
    let path = dir.join(FILE);
    std::fs::write(&path, serde_json::to_vec(record).expect("run grant")).map_err(|_| {
        Refusal::new(
            "state-io",
            format!("Cannot write {}.", path.display()),
            "Make the run folder writable, then start again.",
        )
    })?;
    let _ = state::append_log(
        &dir,
        &serde_json::json!({"ts":crate::engine::now_millis(),"event":"grant","grant":record.id,"source":source}),
    );
    Ok(())
}

/// Checks a terminal grant: its commit holds the grant file and is a person's, the
/// commit carries a signature header unless the repository is unsigned, and the grant
/// binds to the run at `at` and lasts no longer than a terminal grant may. The host checks the signature itself at the gate.
fn check_terminal(
    repo: &Repo,
    st: &RunState,
    raw: &[u8],
    grant: &[u8],
    at: &str,
) -> Result<Grant, String> {
    base_table(repo, st)?;
    adlc_evidence::grant_commit(&repo.top, raw, grant)
        .map_err(|error| format!("{} {}", error.message, error.next))?;
    let signed = crate::signing::load(&repo.top)
        .map(|settings| matches!(settings.signer, adlc_evidence::Signer::Git))
        .unwrap_or(true);
    if signed
        && !adlc_evidence::signature_header(raw, b"gpgsig")
        && !adlc_evidence::signature_header(raw, b"gpgsig-sha256")
    {
        return Err("The terminal grant carries no signature. Sign the grant again with a git signing key, on the core's page or with adlc-next grant.".into());
    }
    let parsed = Grant::parse(grant)?;
    let repository = repository(repo);
    parsed
        .binds(&Binding {
            repository: repository.as_deref(),
            request: &st.request,
            at,
            terminal: true,
        })
        .map_err(|(_, reason)| reason)?;
    Ok(parsed)
}

/// Binds the terminal grant that `reference` names to a new real run. `source` is
/// `terminal` for `start --grant`, `standing` for a standing grant.
pub(crate) fn bind_terminal(
    repo: &Repo,
    st: &RunState,
    reference: &str,
    source: &str,
) -> Result<String, Refusal> {
    let refuse = |reason: String| {
        Refusal::new(
            "grant",
            format!("The grant at {reference} does not apply to this run: {reason}"),
            "Ask the owner for a new grant on the core's page in an OpenCode chat (confirm kind grant), or with adlc-next grant in a terminal. Or start without a grant.",
        )
    };
    let stored = adlc_evidence::read_grant(&repo.top, reference)
        .map_err(|error| refuse(format!("{} {}", error.message, error.next)))?
        .ok_or_else(|| refuse("the ref does not exist.".into()))?;
    check_terminal(
        repo,
        st,
        &stored.raw,
        &stored.grant,
        &adlc_evidence::timestamp(),
    )
    .map_err(refuse)?;
    let text = |bytes: Vec<u8>| {
        String::from_utf8(bytes).map_err(|_| refuse("the grant is not UTF-8 text.".into()))
    };
    let id = grants::id(&stored.grant);
    let record = RunGrant {
        schema: RUN_GRANT_SCHEMA.into(),
        id: id.clone(),
        grant: text(stored.grant)?,
        signature: String::new(),
        commit: Some(text(stored.raw)?),
    };
    keep(repo, st, &record, source)?;
    Ok(id)
}

/// The `doctor` line for this clone's standing grant (contract §7.1). `None` without one.
pub(crate) fn standing_line(top: &Path) -> Option<String> {
    let stored = match adlc_evidence::read_grant(top, adlc_evidence::STANDING_GRANT_REF) {
        Ok(Some(stored)) => stored,
        Ok(None) => return None,
        Err(error) => {
            return Some(format!(
                "standing-grant: warning: {} Fix: {}",
                error.message, error.next
            ));
        }
    };
    let id = grants::id(&stored.grant);
    let Ok(grant) = Grant::parse(&stored.grant) else {
        return Some(format!(
            "standing-grant: warning: {id} is not a valid grant; runs ignore it. Fix: sign a new one on the core's page in an OpenCode chat (confirm kind grant with standing true), or with adlc-next grant --standing in a terminal"
        ));
    };
    let level = grant
        .personal_level
        .map_or("no personal level".to_string(), |level| {
            format!("personal level {}", level.as_str())
        });
    let now = adlc_evidence::timestamp();
    Some(if grant.expires.as_str() <= now.as_str() {
        format!(
            "standing-grant: warning: {id} expired at {}; runs ignore it. Fix: sign a new one on the core's page in an OpenCode chat (confirm kind grant with standing true), or with adlc-next grant --standing in a terminal",
            grant.expires
        )
    } else if grant
        .issued
        .as_deref()
        .is_some_and(|issued| now.as_str() < issued)
    {
        format!(
            "standing-grant: warning: {id} holds only from {}; runs ignore it until then. Fix: check the clock of this machine, then sign a new one on the core's page in an OpenCode chat (confirm kind grant with standing true), or with adlc-next grant --standing in a terminal",
            grant.issued.as_deref().unwrap_or_default()
        )
    } else if grant.terminal_length(&now).is_err() {
        format!(
            "standing-grant: warning: {id} lasts more than {MAX_DAYS} days; runs ignore it. Fix: sign a new one on the core's page in an OpenCode chat (confirm kind grant with standing true), or with adlc-next grant --standing in a terminal"
        )
    } else {
        format!(
            "standing-grant: ok ({id} for {}, scope {}, {level}, until {})",
            grant.repository,
            grant.scope.join(", "),
            grant.expires
        )
    })
}

/// The most days that a terminal grant may last.
pub const MAX_DAYS: u64 = grants::TERMINAL_MAX_SECONDS / 86400;

/// Reads `--expires`: a number of hours (`8h`) or days (`3d`), at most 30 days.
fn expiry(text: &str, now: u64) -> Result<String, Refusal> {
    let invalid = || {
        Refusal::new(
            "usage",
            format!("--expires {text} is not a duration of at most {MAX_DAYS} days."),
            "Give --expires as hours or days, such as 8h or 7d, at most 30d.",
        )
    };
    // The unit is the last character, which may not be one byte long.
    let cut = text.char_indices().last().map_or(0, |(at, _)| at);
    let (number, unit) = text.split_at(cut);
    let count: u64 = number.parse().ok().filter(|n| *n > 0).ok_or_else(invalid)?;
    let seconds = match unit {
        "h" => count.checked_mul(3600),
        "d" => count.checked_mul(86400),
        _ => None,
    }
    .filter(|seconds| *seconds <= grants::TERMINAL_MAX_SECONDS)
    .ok_or_else(invalid)?;
    Ok(adlc_evidence::timestamp_at(now + seconds))
}

/// The scope of `--scope`: comma-separated human gate names, or `all` for every gate
/// except `policyChange`.
fn scope(text: &str) -> Vec<String> {
    if text == "all" {
        adlc_signals::gates::gate_names()
            .into_iter()
            .filter(|gate| gate != adlc_signals::gates::POLICY_CHANGE)
            .collect()
    } else {
        text.split(',')
            .map(|gate| gate.trim().to_string())
            .collect()
    }
}

/// A grant file that is ready to sign, with what it grants.
pub(crate) struct Planned {
    repo: Repo,
    bytes: Vec<u8>,
    pub grant: Grant,
    pub level: Option<adlc_signals::gates::Level>,
}

/// Builds the grant file for `--scope`, `--expires` and `--standing` at the time `now`.
/// Nothing is signed or written.
pub(crate) fn plan(
    top: &Path,
    scope_text: &str,
    expires: &str,
    standing: bool,
    now: u64,
) -> Result<Planned, Refusal> {
    let repo = crate::git::discover(top)?;
    let repository = repository(&repo).ok_or_else(|| {
        Refusal::new(
            "grant",
            "origin does not name one GitHub repository, so a grant cannot bind to it.",
            "Set origin to the GitHub repository, then ask for the grant again.",
        )
    })?;
    let mut body = serde_json::json!({
        "schema": grants::GRANT_SCHEMA,
        "repository": repository,
        "scope": scope(scope_text),
        "issued": adlc_evidence::timestamp_at(now),
        "expires": expiry(expires, now)?,
    });
    let level = if standing {
        crate::settings::Settings::load()?.human_gates_level
    } else {
        None
    };
    if let Some(level) = level {
        body["personalLevel"] = serde_json::json!(level.as_str());
    }
    let bytes = body.to_string().into_bytes();
    let grant = Grant::parse(&bytes).map_err(|reason| {
        Refusal::new(
            "usage",
            reason,
            "Name human gates in --scope, separated by commas, or use --scope all.",
        )
    })?;
    Ok(Planned {
        repo,
        bytes,
        grant,
        level,
    })
}

/// Signs a planned grant with the person's git signer and writes its refs. `source` is
/// `terminal` for `adlc-next grant`, `chat` for the core's page.
pub(crate) fn sign(
    planned: Planned,
    standing: bool,
    source: adlc_evidence::ApprovalSource,
) -> Result<serde_json::Value, Refusal> {
    let Planned {
        repo,
        bytes,
        grant,
        level,
    } = planned;
    let signer = crate::signing::load(&repo.top)?.signer;
    let id = grants::id(&bytes);
    let commit = adlc_evidence::write_grant(&repo.top, &id, &bytes, &signer, standing, source)
        .map_err(|error| Refusal::new("grant", error.message, error.next))?;
    Ok(serde_json::json!({
        "ok": true,
        "grant": id,
        "commit": commit,
        "repository": grant.repository,
        "scope": grant.scope,
        "expires": grant.expires,
        "standing": standing,
        "personalLevel": level.map(|level| level.as_str()),
        "next": if standing {
            "Runs that start in this clone use this grant until it expires.".to_string()
        } else {
            format!("Start a run with it: adlc-next start --grant {id} <request>.")
        },
    }))
}

/// `adlc-next grant`: signs a terminal grant in a person's terminal (contract §12, "Run
/// grants"). A standing grant also carries the personal `humanGates.level`, and later
/// runs in this clone use it without `--grant`.
pub fn create(
    top: &Path,
    scope_text: &str,
    expires: &str,
    standing: bool,
) -> Result<serde_json::Value, Refusal> {
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs();
    let planned = plan(top, scope_text, expires, standing, now)?;
    sign(planned, standing, adlc_evidence::ApprovalSource::Terminal)
}

/// The run's grant record, when the run holds one.
pub(crate) fn record(repo: &Repo, st: &RunState) -> Option<RunGrant> {
    if st.eval {
        return None;
    }
    let bytes = std::fs::read(state::run_dir(&repo.common_dir, &st.run).join(FILE)).ok()?;
    serde_json::from_slice::<RunGrant>(&bytes)
        .ok()
        .filter(|record| record.schema == RUN_GRANT_SCHEMA)
}

/// The `grant` field of `status`: the id, scope and expiry of the grant that the run
/// holds, from the start of the run. `None` without a grant.
pub(crate) fn status(repo: &Repo, st: &RunState) -> Option<serde_json::Value> {
    let record = record(repo, st)?;
    let grant = Grant::parse(record.grant.as_bytes()).ok()?;
    let log = std::fs::read_to_string(state::run_dir(&repo.common_dir, &st.run).join("log.jsonl"))
        .unwrap_or_default();
    // Where the grant came from: `launch`, `terminal` or `standing`.
    let source = log
        .lines()
        .rev()
        .filter_map(|line| serde_json::from_str::<serde_json::Value>(line).ok())
        .find(|event| event["event"] == "grant" && event["grant"] == record.id.as_str())
        .and_then(|event| event["source"].as_str().map(str::to_owned));
    let mut value =
        serde_json::json!({"id": record.id, "scope": grant.scope, "expires": grant.expires});
    if let Some(source) = source {
        value["source"] = serde_json::json!(source);
    }
    if let Some(level) = grant.personal_level {
        value["personalLevel"] = serde_json::json!(level.as_str());
    }
    Some(value)
}

/// The run's grant, when it still holds now: the signature, the base keys, the
/// repository, the request and the expiry. A grant that no longer holds opens nothing.
pub(crate) fn held(repo: &Repo, st: &RunState) -> Option<Held> {
    held_at(repo, st, &adlc_evidence::timestamp())
}

/// Like [`held`], with the expiry checked at `at`.
pub(crate) fn held_at(repo: &Repo, st: &RunState, at: &str) -> Option<Held> {
    let record = record(repo, st)?;
    if grants::id(record.grant.as_bytes()) != record.id {
        return None;
    }
    let grant = match &record.commit {
        Some(raw) => check_terminal(repo, st, raw.as_bytes(), record.grant.as_bytes(), at),
        None => check(
            repo,
            st,
            record.grant.as_bytes(),
            record.signature.as_bytes(),
            at,
        ),
    }
    .ok()?;
    Some(Held {
        id: record.id,
        grant,
    })
}

/// The `run-grant` evidence of the closing statement. Empty when the run holds no grant.
pub(crate) fn evidence(
    repo: &Repo,
    st: &RunState,
) -> Result<Vec<adlc_evidence::EvidenceRef>, Refusal> {
    let Some(record) = record(repo, st) else {
        return Ok(vec![]);
    };
    let bytes = serde_json::to_vec(&record).expect("run grant");
    Ok(vec![crate::statements::structured_evidence(
        &repo.top,
        &st.run,
        "run-grant",
        &bytes,
    )?])
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn unset_or_empty_means_no_grant() {
        assert!(LaunchGrant::from_value(None).unwrap().is_none());
    }

    #[test]
    fn a_relative_path_is_unusable() {
        let error = LaunchGrant::from_value(Some(std::ffi::OsStr::new("grant.json"))).unwrap_err();
        assert_eq!(error.code, "grant");
        assert!(error.message.contains("absolute"), "{}", error.message);
    }

    #[test]
    fn a_grant_without_a_signature_file_is_unusable() {
        let top = crate::testutil::temp_repo("grant-no-signature");
        let path = top.join("grant.json");
        std::fs::write(&path, b"{}").unwrap();
        let error = LaunchGrant::from_value(Some(path.as_os_str())).unwrap_err();
        assert!(
            error.message.contains("grant signature"),
            "{}",
            error.message
        );
    }

    #[test]
    fn an_invalid_grant_file_is_unusable() {
        let top = crate::testutil::temp_repo("grant-invalid");
        let path = top.join("grant.json");
        std::fs::write(&path, b"{\"schema\":\"adlc.grant/1\"}").unwrap();
        std::fs::write(top.join("grant.json.sig"), b"signature").unwrap();
        let error = LaunchGrant::from_value(Some(path.as_os_str())).unwrap_err();
        assert!(error.message.contains("repository"), "{}", error.message);
    }
}
