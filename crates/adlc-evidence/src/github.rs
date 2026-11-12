//! Read-only GitHub commit verification. Authorization travels only on stdin.
use crate::{Error, HostVerification, HostVerifier};
use std::{
    fmt,
    io::Write,
    process::{Command, Stdio},
};

pub struct Secret(String);
impl Secret {
    pub fn new(value: String) -> Self {
        Self(value)
    }
    pub fn scrub(&self, text: &str) -> String {
        if self.0.is_empty() {
            text.into()
        } else {
            text.replace(&self.0, "***")
        }
    }
}
impl fmt::Debug for Secret {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("***")
    }
}

pub struct GitHub {
    api: String,
    repo: String,
    token: Secret,
}
impl fmt::Debug for GitHub {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("GitHub")
            .field("api", &self.token.scrub(&self.api))
            .field("repo", &self.token.scrub(&self.repo))
            .field("token", &self.token)
            .finish()
    }
}
fn invalid(message: &str) -> Error {
    Error::new(
        message,
        "Check the GitHub API URL, repository and contents: read token, then retry verification.",
    )
}
impl GitHub {
    pub fn new(api: String, repo: String, token: Secret) -> Result<Self, Error> {
        // Restrict the URL before handing it to curl: no credentials, URL options,
        // query strings, fragments, escapes or header-control characters.
        let (scheme, rest) = api
            .split_once("://")
            .ok_or_else(|| invalid("Invalid GitHub API URL."))?;
        let authority = rest.split('/').next().unwrap_or_default();
        let loopback = authority == "localhost"
            || authority == "127.0.0.1"
            || authority == "[::1]"
            || ["localhost:", "127.0.0.1:", "[::1]:"].iter().any(|prefix| {
                authority
                    .strip_prefix(prefix)
                    .is_some_and(|p| !p.is_empty() && p.bytes().all(|b| b.is_ascii_digit()))
            });
        if authority.is_empty()
            || !(scheme == "https" || scheme == "http" && loopback)
            || !api
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b"-._~:/[]".contains(&b))
        {
            return Err(invalid(
                "Use HTTPS for the GitHub API (HTTP is allowed only on loopback).",
            ));
        }
        let parts: Vec<_> = repo.split('/').collect();
        if parts.len() != 2
            || parts.iter().any(|p| {
                p.is_empty()
                    || *p == "."
                    || *p == ".."
                    || !p
                        .bytes()
                        .all(|b| b.is_ascii_alphanumeric() || b"-_.".contains(&b))
            })
        {
            return Err(invalid("Invalid GitHub repository; use owner/name."));
        }
        if token.0.is_empty() || token.0.bytes().any(|b| b.is_ascii_control()) {
            return Err(invalid(
                "The GitHub token is empty or contains a control character.",
            ));
        }
        Ok(Self {
            api: api.trim_end_matches('/').into(),
            repo,
            token,
        })
    }
}
impl HostVerifier for GitHub {
    fn verify(&self, sha: &str) -> Result<HostVerification, Error> {
        if !matches!(sha.len(), 40 | 64) || !sha.bytes().all(|b| b.is_ascii_hexdigit()) {
            return Err(invalid("Use the full statement commit SHA."));
        }
        let url = format!("{}/repos/{}/commits/{sha}", self.api, self.repo);
        let mut child = Command::new("curl")
            .args([
                "-q",
                "--silent",
                "--show-error",
                "--max-time",
                "30",
                "--max-filesize",
                "1048576",
                "--proto",
                "=https,http",
                "--header",
                "@-",
                "--write-out",
                "\n%{http_code}",
                "--url",
                &url,
            ])
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .map_err(|_| {
                invalid("Cannot run curl; install curl before checking GitHub signatures.")
            })?;
        let header = format!(
            "Authorization: Bearer {}\nAccept: application/vnd.github+json\nX-GitHub-Api-Version: 2022-11-28\n",
            self.token.0
        );
        let written = child
            .stdin
            .take()
            .expect("piped stdin")
            .write_all(header.as_bytes());
        let output = child
            .wait_with_output()
            .map_err(|_| invalid("Cannot read curl's result."))?;
        if !output.status.success() || written.is_err() {
            return Err(invalid(
                "GitHub request failed; no signature was certified.",
            ));
        }
        // Never return response bodies or curl stderr, even when a server echoes
        // Authorization. JSON parser diagnostics can quote the input too.
        let text = std::str::from_utf8(&output.stdout)
            .map_err(|_| invalid("GitHub returned non-UTF-8 data."))?;
        let (body, status) = text
            .rsplit_once('\n')
            .ok_or_else(|| invalid("GitHub returned no HTTP status."))?;
        if status != "200" {
            return Err(invalid(
                "GitHub returned an unexpected HTTP status; no signature was certified.",
            ));
        }
        let v: serde_json::Value =
            serde_json::from_str(body).map_err(|_| invalid("GitHub returned invalid JSON."))?;
        let parsed = || -> Option<HostVerification> {
            Some(HostVerification {
                sha: v["sha"].as_str()?.into(),
                verified: v["commit"]["verification"]["verified"].as_bool()?,
                reason: v["commit"]["verification"]["reason"].as_str()?.into(),
                committer_email: v["commit"]["committer"]["email"].as_str()?.into(),
            })
        };
        let result = parsed()
            .ok_or_else(|| invalid("GitHub returned missing or mistyped verification fields."))?;
        if result.sha != sha {
            return Err(invalid("GitHub returned a different commit SHA."));
        }
        if [&result.sha, &result.reason, &result.committer_email]
            .iter()
            .any(|s| s.contains(&self.token.0))
        {
            return Err(invalid(
                "GitHub returned authorization data in verification fields.",
            ));
        }
        Ok(result)
    }
}
