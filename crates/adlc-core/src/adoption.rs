//! Durable adoption blocks, separate from the run state lock.

use crate::refusal::Refusal;
use crate::state::{self, RunState};
use serde::{Deserialize, Deserializer, Serialize, de};
use std::collections::{BTreeMap, BTreeSet};
use std::fs::{File, OpenOptions};
use std::io::{self, Read};
use std::path::Path;

const POLICY_FILE: &str = "adoption-policy.json";
const LOCK_FILE: &str = "adoption-policy.lock";
const MAX_POLICY_BYTES: u64 = 4 * 1024 * 1024;

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Policy {
    #[serde(deserialize_with = "deserialize_blocks")]
    pub blocked: BTreeMap<String, Block>,
    pub granted: BTreeSet<String>,
    revision: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Block {
    pub prior_members: BTreeSet<String>,
}

// A repeated key must not silently replace an earlier block.
fn deserialize_blocks<'de, D>(deserializer: D) -> Result<BTreeMap<String, Block>, D::Error>
where
    D: Deserializer<'de>,
{
    struct Blocks;
    impl<'de> de::Visitor<'de> for Blocks {
        type Value = BTreeMap<String, Block>;

        fn expecting(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
            formatter.write_str("a map of blocked sessions")
        }

        fn visit_map<M: de::MapAccess<'de>>(self, mut map: M) -> Result<Self::Value, M::Error> {
            let mut blocks = BTreeMap::new();
            while let Some((session, block)) = map.next_entry::<String, Block>()? {
                if blocks.insert(session, block).is_some() {
                    return Err(de::Error::custom("duplicate blocked session"));
                }
            }
            Ok(blocks)
        }
    }
    deserializer.deserialize_map(Blocks)
}

fn valid_session(session: &str) -> bool {
    session.len() <= 512
        && !session.trim().is_empty()
        && !session.chars().any(char::is_control)
        && !session.contains(['/', '\\'])
        && !Path::new(session)
            .components()
            .any(|component| component == std::path::Component::ParentDir)
}

fn policy_error(message: impl Into<String>) -> Refusal {
    Refusal::new(
        "state-unreadable",
        message,
        "Ask the owner to inspect the run folder before repeating the request.",
    )
}

fn io_error(path: &Path, error: impl std::fmt::Display) -> Refusal {
    policy_error(format!(
        "Cannot use adoption policy at {}: {error}.",
        path.display()
    ))
}

fn verify_file(file: &File, path: &Path) -> io::Result<()> {
    let opened = file.metadata()?;
    let current = std::fs::symlink_metadata(path)?;
    if !opened.is_file() || !current.file_type().is_file() {
        return Err(io::Error::other("not a regular file"));
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        if (opened.dev(), opened.ino()) != (current.dev(), current.ino()) {
            return Err(io::Error::other("file changed while opening"));
        }
    }
    Ok(())
}

fn open_checked(path: &Path, options: &mut OpenOptions) -> io::Result<File> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK);
    }
    let file = options.open(path)?;
    verify_file(&file, path)?;
    Ok(file)
}

/// Holds the short, independent policy lock until dropped.
pub struct PolicyLock {
    _file: File,
}

pub fn lock(dir: &Path) -> Result<PolicyLock, Refusal> {
    let path = dir.join(LOCK_FILE);
    let file = open_checked(
        &path,
        OpenOptions::new()
            .read(true)
            .write(true)
            .create(true)
            .truncate(false),
    )
    .map_err(|error| io_error(&path, error))?;
    file.lock().map_err(|error| io_error(&path, error))?;
    verify_file(&file, &path).map_err(|error| io_error(&path, error))?;
    Ok(PolicyLock { _file: file })
}

impl Policy {
    fn validate(&self) -> Result<(), Refusal> {
        let malformed = self.blocked.iter().any(|(session, block)| {
            !valid_session(session)
                || block.prior_members.is_empty()
                || block
                    .prior_members
                    .iter()
                    .any(|member| !valid_session(member))
                || self.granted.contains(session)
        }) || self.granted.iter().any(|session| !valid_session(session));
        if malformed {
            return Err(policy_error(
                "The adoption policy contains invalid session data.",
            ));
        }
        Ok(())
    }

    /// A missing policy is empty; damaged or unreadable policies fail closed.
    pub fn load(dir: &Path) -> Result<Self, Refusal> {
        let path = dir.join(POLICY_FILE);
        match std::fs::symlink_metadata(&path) {
            Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(Self::default()),
            Err(error) => return Err(io_error(&path, error)),
            Ok(metadata) if !metadata.file_type().is_file() => {
                return Err(io_error(&path, "not a regular file"));
            }
            Ok(_) => {}
        }
        let file = open_checked(&path, OpenOptions::new().read(true))
            .map_err(|error| io_error(&path, error))?;
        let mut bytes = Vec::new();
        (&file)
            .take(MAX_POLICY_BYTES + 1)
            .read_to_end(&mut bytes)
            .map_err(|error| io_error(&path, error))?;
        verify_file(&file, &path).map_err(|error| io_error(&path, error))?;
        if bytes.len() as u64 > MAX_POLICY_BYTES {
            return Err(io_error(&path, "file is too large"));
        }
        let policy: Self =
            serde_json::from_slice(&bytes).map_err(|error| io_error(&path, error))?;
        policy.validate()?;
        Ok(policy)
    }

    /// The caller holds the policy lock across load, update and save.
    pub fn save(&self, dir: &Path) -> Result<(), Refusal> {
        self.validate()?;
        let path = dir.join(POLICY_FILE);
        let bytes = serde_json::to_vec_pretty(self).map_err(|error| io_error(&path, error))?;
        if bytes.len() as u64 + 1 > MAX_POLICY_BYTES {
            return Err(io_error(&path, "file would be too large"));
        }
        // The atomic writer creates this temporary file; do not follow a pre-existing link.
        for candidate in [&path, &dir.join(format!("{POLICY_FILE}.tmp"))] {
            match std::fs::symlink_metadata(candidate) {
                Ok(metadata) if !metadata.file_type().is_file() => {
                    return Err(io_error(candidate, "not a regular file"));
                }
                Err(error) if error.kind() != io::ErrorKind::NotFound => {
                    return Err(io_error(candidate, error));
                }
                _ => {}
            }
        }
        state::save_json_atomic(dir, POLICY_FILE, self).map_err(|error| io_error(&path, error))
    }

    pub fn record(&mut self, st: &RunState, session: &str) -> Result<(), Refusal> {
        self.validate()?;
        let revision = self
            .revision
            .checked_add(1)
            .ok_or_else(|| policy_error("The adoption policy revision cannot be advanced."))?;
        if !valid_session(session)
            || !valid_session(&st.session)
            || st.sessions.iter().any(|member| !valid_session(member))
        {
            return Err(policy_error(
                "Cannot record invalid session data in the adoption policy.",
            ));
        }
        self.blocked.entry(session.to_owned()).or_insert_with(|| {
            let mut prior_members = st.sessions.clone();
            prior_members.insert(st.session.clone());
            Block { prior_members }
        });
        self.granted.remove(session);
        self.revision = revision;
        Ok(())
    }

    pub fn confirm(&mut self, session: &str) -> Result<(), Refusal> {
        self.validate()?;
        if !self.blocked.contains_key(session) {
            return Err(Refusal::new(
                "resume-confirmation-required",
                "This session has no blocked resume for the run.",
                "Request confirmation in the session whose start was refused.",
            ));
        }
        let revision = self
            .revision
            .checked_add(1)
            .ok_or_else(|| policy_error("The adoption policy revision cannot be advanced."))?;
        self.blocked.remove(session);
        self.granted.insert(session.to_owned());
        self.revision = revision;
        Ok(())
    }

    pub fn blocks_session(
        &self,
        common: &Path,
        st: &RunState,
        session: &str,
    ) -> Result<bool, Refusal> {
        self.validate()?;
        if self.blocked.is_empty() || session == st.session {
            return Ok(false);
        }
        let caller = checked_chain(common, session)?;
        for identity in &caller {
            if self.blocked.contains_key(identity) {
                return Ok(true);
            }
            if self.granted.contains(identity)
                || identity == &st.session
                || st.sessions.contains(identity)
            {
                return Ok(false);
            }
        }
        for blocked in self.blocked.keys() {
            if checked_chain(common, blocked)?
                .iter()
                .any(|id| caller.contains(id))
            {
                return Ok(true);
            }
        }
        Ok(false)
    }

    pub fn snapshot(&self, common: &Path, st: &RunState, session: &str) -> Result<String, Refusal> {
        self.validate()?;
        let caller = checked_chain(common, session)?;
        let mut blocked_chains = BTreeMap::new();
        for blocked in self.blocked.keys() {
            blocked_chains.insert(blocked, checked_chain(common, blocked)?);
        }
        let bytes = serde_json::to_vec(&(st, self, caller, blocked_chains)).map_err(|error| {
            policy_error(format!("Cannot snapshot the adoption policy: {error}."))
        })?;
        Ok(adlc_evidence::sha256(&bytes))
    }
}

/// Read the complete recorded chain, refusing invalid links, loops and excess depth.
pub fn checked_chain(common: &Path, session: &str) -> Result<Vec<String>, Refusal> {
    let mut current = session.to_owned();
    let mut seen = BTreeSet::new();
    let mut chain = Vec::new();
    for _ in 0..=adlc_paths::decide::MAX_SESSION_DEPTH {
        if !valid_session(&current) || !seen.insert(current.clone()) {
            return Err(policy_error(
                "The session ancestry is invalid or contains a loop.",
            ));
        }
        chain.push(current.clone());
        match state::parent_checked(common, &current) {
            Ok(Some(parent)) => current = parent,
            Ok(None) => return Ok(chain),
            Err(error) => {
                return Err(policy_error(format!(
                    "Cannot read session ancestry: {error}."
                )));
            }
        }
    }
    Err(policy_error(
        "The session ancestry exceeds the depth limit.",
    ))
}

pub fn related(common: &Path, st: &RunState, session: &str) -> Result<bool, Refusal> {
    let caller = checked_chain(common, session)?;
    for member in st.sessions.iter().chain(std::iter::once(&st.session)) {
        if checked_chain(common, member)?
            .iter()
            .any(|id| caller.contains(id))
        {
            return Ok(true);
        }
    }
    Ok(false)
}
