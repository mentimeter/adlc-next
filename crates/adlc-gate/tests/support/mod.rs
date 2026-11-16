use adlc_evidence::*;

#[path = "../../../adlc-evidence/tests/support/repo.rs"]
pub mod repo;

pub const ID: &str = "T-01M9ZK3V7Q4X8N2B6D0R5WJ1YH";

pub fn subject(repo: &std::path::Path, head: &str, base: Option<&str>) -> Result<Digest, Error> {
    adlc_evidence::subject(repo, head, base.map(|base| Change { base, run: ID }))
}

pub struct Host(pub &'static str);
impl HostVerifier for Host {
    fn verify(&self, sha: &str) -> Result<HostVerification, Error> {
        Ok(HostVerification {
            sha: sha.into(),
            verified: true,
            reason: "valid".into(),
            committer_email: self.0.into(),
        })
    }
}
