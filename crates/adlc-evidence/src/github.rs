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
fn contains_secret(value: &serde_json::Value, secret: &str) -> bool {
    if secret.is_empty() {
        return false;
    }
    match value {
        serde_json::Value::String(text) => text.contains(secret),
        serde_json::Value::Array(values) => {
            values.iter().any(|value| contains_secret(value, secret))
        }
        serde_json::Value::Object(values) => values
            .iter()
            .any(|(key, value)| key.contains(secret) || contains_secret(value, secret)),
        _ => false,
    }
}

/// The start of the error message for a GitHub rate limit.
pub const RATE_LIMIT_MESSAGE: &str = "GitHub refused the request for its API rate limit";

/// GitHub answers a primary or secondary rate limit with HTTP 403 or 429 and a
/// JSON `message` that names the rate limit. A token that lacks access gets a
/// 403 with another message. Only this classification reads the body.
fn rate_limited(body: &str) -> bool {
    serde_json::from_str::<serde_json::Value>(body)
        .ok()
        .and_then(|value| value["message"].as_str().map(str::to_ascii_lowercase))
        .is_some_and(|message| message.contains("rate limit"))
}

/// The REST API version of every call except pull request artifacts.
const API_VERSION: &str = "2022-11-28";
/// The REST API version of the pull request artifact endpoints, which are in preview.
const ARTIFACT_API_VERSION: &str = "2026-03-10";
/// The most bytes of an answer.
const MAX_RESPONSE_BYTES: usize = 1024 * 1024;
/// The most bytes of an artifact answer, which echoes the artifact's content.
const MAX_ARTIFACT_RESPONSE_BYTES: usize = 16 * 1024 * 1024;

/// Whether `name` is an artifact name that ADLC may put in a request path: 1 to 64 ASCII
/// letters, digits, `-` and single spaces, starting with a letter and ending with a letter or a
/// digit, such as `Visual code tour`. GitHub accepts more, and reads a name of digits only as an
/// artifact number.
pub fn valid_artifact_name(name: &str) -> bool {
    (1..=64).contains(&name.len())
        && name.starts_with(|c: char| c.is_ascii_alphabetic())
        && name.ends_with(|c: char| c.is_ascii_alphanumeric())
        && !name.contains("  ")
        && name
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b' ')
}

/// `name` as one segment of a request path: a space is `%20`. A valid name holds no other byte
/// that needs it.
pub fn artifact_path_segment(name: &str) -> String {
    name.replace(' ', "%20")
}

/// The stem of the local file that holds the page of artifact `name`: lowercase, with `-` in
/// place of each space, such as `visual-code-tour`.
pub fn artifact_file_stem(name: &str) -> String {
    name.to_ascii_lowercase().replace(' ', "-")
}

fn invalid(message: &str) -> Error {
    Error::new(
        message,
        "Check the GitHub API URL, repository and contents: read token, then retry verification.",
    )
}
impl GitHub {
    pub fn repository(&self) -> &str {
        &self.repo
    }
    /// The address of the host's web pages, derived from the API address: `api.github.com`
    /// serves `github.com`, and an enterprise `host/api/v3` serves `host`. `None` for an
    /// address that has no such page, such as a loopback test server.
    pub fn web_url(&self) -> Option<String> {
        let (scheme, rest) = self.api.split_once("://")?;
        let host = rest.split('/').next()?;
        let host = host.strip_prefix("api.").unwrap_or(host);
        (scheme == "https" && host.contains('.')).then(|| format!("https://{host}"))
    }
    /// Shared GitHub transport. Credentials and JSON travel only over stdin. A `DELETE`
    /// answers `null`.
    pub fn api_call(
        &self,
        method: &str,
        path: &str,
        body: Option<&serde_json::Value>,
    ) -> Result<serde_json::Value, Error> {
        if method == "PUT" {
            return Err(invalid("Invalid GitHub API operation."));
        }
        self.send(method, path, body, API_VERSION, MAX_RESPONSE_BYTES)
    }

    /// Create or update the caller's pull request artifact `name` on pull request `number`
    /// (`PUT /repos/{repo}/pulls/{number}/artifacts/{name}`). `body` is the JSON request:
    /// `type`, `body` and `commit_oid`. The answer echoes the content, so it may be larger
    /// than other answers. GitHub answers 201 for a new artifact and 200 for an update.
    pub fn put_pull_request_artifact(
        &self,
        number: u64,
        name: &str,
        body: &serde_json::Value,
    ) -> Result<serde_json::Value, Error> {
        if number == 0 || !valid_artifact_name(name) {
            return Err(invalid("Invalid pull request artifact."));
        }
        self.send(
            "PUT",
            &format!(
                "/repos/{}/pulls/{number}/artifacts/{}",
                self.repo,
                artifact_path_segment(name)
            ),
            Some(body),
            ARTIFACT_API_VERSION,
            MAX_ARTIFACT_RESPONSE_BYTES,
        )
    }

    fn send(
        &self,
        method: &str,
        path: &str,
        body: Option<&serde_json::Value>,
        version: &str,
        max_bytes: usize,
    ) -> Result<serde_json::Value, Error> {
        if !["GET", "POST", "PATCH", "DELETE", "PUT"].contains(&method)
            || !path.starts_with('/')
            || !path
                .split('?')
                .next()
                .unwrap_or_default()
                // A space of an artifact name is `%20`.
                .replace("%20", "-")
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b"/-_.".contains(&b))
            || path.split_once('?').is_some_and(|(_, query)| {
                !query
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b"-_.=&%".contains(&b))
            })
        {
            return Err(invalid("Invalid GitHub API operation."));
        }
        let url = format!("{}{path}", self.api);
        let quote = |text: &str| serde_json::to_string(text).expect("JSON string");
        let mut config = format!(
            "header = {}\nheader = \"Accept: application/vnd.github+json\"\nheader = \"X-GitHub-Api-Version: {version}\"\n",
            quote(&format!("Authorization: Bearer {}", self.token.0))
        );
        if let Some(body) = body {
            config.push_str(&format!(
                "header = \"Content-Type: application/json\"\ndata-binary = {}\n",
                quote(&body.to_string())
            ));
        } else {
            config = format!(
                "Authorization: Bearer {}\nAccept: application/vnd.github+json\nX-GitHub-Api-Version: {version}\n",
                self.token.0
            );
        }
        // curl's personal config is disabled. A relative PATH or a shim in the
        // current checkout is not allowed to intercept the authorization data.
        let cwd = adlc_base::program::effective_working_directory()
            .map_err(|_| invalid("Cannot locate the working directory; run from the clone."))?;
        let executable = crate::program::trusted_program("curl", &cwd)?;
        let max_bytes = max_bytes.to_string();
        let mut child = Command::new(executable.executable)
            .args([
                "-q",
                "--silent",
                "--show-error",
                "--max-time",
                "30",
                "--max-filesize",
                &max_bytes,
                "--proto",
                "=https,http",
                if body.is_some() {
                    "--config"
                } else {
                    "--header"
                },
                if body.is_some() { "-" } else { "@-" },
                "--request",
                method,
                "--write-out",
                "\n%{http_code}",
                "--url",
                &url,
            ])
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .map_err(|_| invalid("Cannot run curl; install curl before checking GitHub."))?;
        let written = child
            .stdin
            .take()
            .expect("piped stdin")
            .write_all(config.as_bytes());
        let output = child
            .wait_with_output()
            .map_err(|_| invalid("Cannot read curl's result."))?;
        if !output.status.success() || written.is_err() {
            return Err(invalid("GitHub request failed; check access and retry."));
        }
        let text = std::str::from_utf8(&output.stdout)
            .map_err(|_| invalid("GitHub returned non-UTF-8 data."))?;
        let (body, status) = text
            .rsplit_once('\n')
            .ok_or_else(|| invalid("GitHub returned no HTTP status."))?;
        let expected: &[&str] = match method {
            "POST" => &["201"],
            // A delete answers 204 with no body.
            "DELETE" => &["204"],
            // A put creates (201) or replaces (200).
            "PUT" => &["200", "201"],
            _ => &["200"],
        };
        if !expected.contains(&status) {
            // Keep only numeric status, never an untrusted body excerpt.
            let status = status.parse::<u16>().unwrap_or_default();
            if matches!(status, 403 | 429) && rate_limited(body) {
                return Err(Error::new(
                    format!("{RATE_LIMIT_MESSAGE} (HTTP {status})."),
                    "Wait for the GitHub API rate limit to reset, then retry.",
                ));
            }
            return Err(invalid(&format!(
                "GitHub returned HTTP {status}; check access and retry."
            )));
        }
        if method == "DELETE" {
            return Ok(serde_json::Value::Null);
        }
        if !self.token.0.is_empty() && body.contains(&self.token.0) {
            return Err(invalid(
                "GitHub returned authorization data; no result was accepted.",
            ));
        }
        let value: serde_json::Value =
            serde_json::from_str(body).map_err(|_| invalid("GitHub returned invalid JSON."))?;
        if contains_secret(&value, &self.token.0) {
            return Err(invalid(
                "GitHub returned authorization data; no result was accepted.",
            ));
        }
        Ok(value)
    }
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
        if !crate::object_id(sha) {
            return Err(invalid("Use the full statement commit SHA."));
        }
        let v = self.api_call("GET", &format!("/repos/{}/commits/{sha}", self.repo), None)?;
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

#[cfg(test)]
mod tests {
    use super::{contains_secret, rate_limited, valid_artifact_name};

    #[test]
    fn an_artifact_name_is_plain_enough_for_a_request_path() {
        for (name, valid) in [
            ("adlc-run-report", true),
            ("ADLC run report", true),
            ("Visual code tour", true),
            ("a1", true),
            ("", false),
            ("123", false),
            ("-report", false),
            ("report-", false),
            ("run  report", false),
            (" run report", false),
            ("run report ", false),
            ("run/report", false),
            ("run%2freport", false),
        ] {
            assert_eq!(valid_artifact_name(name), valid, "{name}");
        }
        assert!(!valid_artifact_name(&"a".repeat(65)));
    }

    #[test]
    fn only_a_rate_limit_message_is_a_rate_limit() {
        for body in [
            r#"{"message":"API rate limit exceeded for installation ID 1."}"#,
            r#"{"message":"You have exceeded a secondary rate limit. Please wait."}"#,
        ] {
            assert!(rate_limited(body), "{body}");
        }
        for body in [
            r#"{"message":"Resource not accessible by integration"}"#,
            r#"{"message":"Bad credentials"}"#,
            r#"{"error":"rate limit"}"#,
            "rate limit",
            "",
        ] {
            assert!(!rate_limited(body), "{body}");
        }
    }

    #[test]
    fn decoded_json_cannot_hide_the_credential() {
        let secret = ["synthetic", "value"].join("-");
        let body = r#"{"nested":[{"synthetic\u002dvalue":"unrelated"},"synthetic\u002dvalue"]}"#;
        assert!(!body.contains(&secret));
        let value = serde_json::from_str(body).unwrap();
        assert!(contains_secret(&value, &secret));
        assert!(!contains_secret(&value, ""));
    }
}
