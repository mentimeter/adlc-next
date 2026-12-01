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

fn base_table(repo: &Repo, st: &RunState) -> Result<adlc_signals::gates::Effective, String> {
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
    };
    let dir = state::run_dir(&repo.common_dir, &st.run);
    let path = dir.join(FILE);
    std::fs::write(&path, serde_json::to_vec(&record).expect("run grant")).map_err(|_| {
        Refusal::new(
            "state-io",
            format!("Cannot write {}.", path.display()),
            "Make the run folder writable, then start again.",
        )
    })?;
    let _ = state::append_log(
        &dir,
        &serde_json::json!({"ts":crate::engine::now_millis(),"event":"grant","grant":id,"source":"launch"}),
    );
    Ok(id)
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
    Some(serde_json::json!({"id": record.id, "scope": grant.scope, "expires": grant.expires}))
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
    let grant = check(
        repo,
        st,
        record.grant.as_bytes(),
        record.signature.as_bytes(),
        at,
    )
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
