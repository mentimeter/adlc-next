use adlc_evidence::{Error, HostVerifier, Secret};
use std::path::{Path, PathBuf};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Mode {
    Off,
    Warn,
    Enforce,
}
#[derive(Debug, PartialEq, Eq)]
pub enum Verdict {
    Pass,
    Warn,
    Fail,
    Off,
    Refused,
}
pub struct Input<'a> {
    pub base: &'a str,
    pub head: &'a str,
    pub pr: u64,
    pub mode: Option<Mode>,
    pub secret: &'a Secret,
}
pub struct Report {
    pub verdict: Verdict,
    pub text: String,
}
impl Report {
    pub fn exit_code(&self) -> i32 {
        if matches!(self.verdict, Verdict::Fail | Verdict::Refused) {
            1
        } else {
            0
        }
    }
}
pub trait GitRead {
    fn repo(&self) -> &Path;
}
pub struct SafeGit(pub PathBuf);
impl GitRead for SafeGit {
    fn repo(&self) -> &Path {
        &self.0
    }
}
pub struct Comment {
    pub id: u64,
    pub author: String,
    pub body: String,
}
pub trait Comments {
    fn author(&self) -> Result<String, Error>;
    fn list(&self, pr: u64) -> Result<Vec<Comment>, Error>;
    fn create(&self, pr: u64, body: &str) -> Result<(), Error>;
    fn edit(&self, id: u64, body: &str) -> Result<(), Error>;
}
pub fn verify(
    _input: Input<'_>,
    _git: &dyn GitRead,
    _host: &dyn HostVerifier,
    _comments: &dyn Comments,
) -> Report {
    unimplemented!("pull request gate is not implemented")
}
