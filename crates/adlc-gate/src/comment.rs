use crate::git::error;
use adlc_evidence::{Error, GitHub};
use serde_json::json;
pub const MARKER: &str = "<!-- adlc-next:verify -->";
pub struct Comment {
    pub id: u64,
    pub author: String,
    pub bot: bool,
    pub body: String,
}
/// The host's pull request API: status comments, and the facts that the bot account
/// rule reads (contract §10, "Bot accounts").
pub trait Comments {
    fn author(&self) -> Result<Option<String>, Error>;
    fn list(&self, pr: u64) -> Result<Vec<Comment>, Error>;
    fn create(&self, pr: u64, body: &str) -> Result<(), Error>;
    fn edit(&self, id: u64, body: &str) -> Result<(), Error>;
    /// The web address of the file `path` at the full commit id `commit`, for a link in the
    /// comment. A host that has no web address for files gets a comment without the link.
    fn file_url(&self, _commit: &str, _path: &str) -> Option<String> {
        None
    }
    /// The web address of the commit `commit`, for a link in the comment. A host that has no
    /// web address for commits keeps the commit id as plain text.
    fn commit_url(&self, _commit: &str) -> Option<String> {
        None
    }
    /// The author, head and commits of the pull request, as the host reports them.
    /// A host that cannot report them keeps the normal rules.
    fn pull_request(&self, _pr: u64) -> Result<crate::bots::PullRequest, Error> {
        Err(error(
            "The host did not report the pull request author.",
            crate::bots::HOST_NEXT,
        ))
    }
    /// The host's creation time of the pull request, `YYYY-MM-DDTHH:MM:SSZ`. The run
    /// cannot write it. A host that cannot report it fails each check that relies on a
    /// statement time (contract §10, "Statement times").
    fn created(&self, _pr: u64) -> Result<String, Error> {
        Err(error(
            "The host did not report when the pull request was opened.",
            crate::bots::HOST_NEXT,
        ))
    }
    /// The latest result of each CI check and commit status on `commit`, a full commit
    /// id. A host that cannot report them fails each broad tests check (contract §10,
    /// "Broad tests in CI at the gate").
    fn ci_checks(&self, _commit: &str) -> Result<Vec<crate::CiCheck>, Error> {
        Err(error(
            "The host did not report CI checks.",
            "Run the gate with a host that reports CI checks, then rerun the job.",
        ))
    }
    /// The commit that the published release tag `v<version>` points at, or `None` when
    /// no published installable release has that tag. A host that cannot look it up
    /// returns an error (contract §10, "Producer disclosure and tool versions").
    fn release_tag_commit(&self, _version: &str) -> Result<Option<String>, Error> {
        Err(error(
            "The host did not look up the adlc-next release.",
            "Run the gate with a host that can read the adlc-next releases, then rerun the job.",
        ))
    }
    /// The GitHub login of the verified committer of the statement commit `commit`. The host
    /// returns an error when the commit is not verified or it cannot report the login, so a
    /// host without this lookup keeps the visible producer warning.
    fn verified_committer(&self, _commit: &str) -> Result<String, Error> {
        Err(error(
            "The host did not report the verified committer of a statement commit.",
            "Run the gate with a host that reports GitHub commit verification, then rerun the job.",
        ))
    }
}
pub fn upsert(comments: &dyn Comments, pr: u64, body: &str) -> Result<(), Error> {
    let author = comments.author()?;
    let entries = comments.list(pr)?;
    let mut eligible = entries.iter().rev().filter(|c| {
        let matches_author = match &author {
            Some(author) => c.author == *author,
            None => c.bot && c.author.ends_with("[bot]"),
        };
        matches_author && c.body.lines().any(|line| line == MARKER)
    });
    if author.is_some() {
        return match eligible.next() {
            Some(comment) => comments.edit(comment.id, body),
            None => comments.create(pr, body),
        };
    }
    let ordered = eligible
        .clone()
        .filter(|c| c.author == "github-actions[bot]")
        .chain(eligible.filter(|c| c.author != "github-actions[bot]"));
    for comment in ordered {
        match comments.edit(comment.id, body) {
            Err(e)
                if matches!(
                    e.message.as_str(),
                    "GitHub returned HTTP 403; check access and retry."
                        | "GitHub returned HTTP 404; check access and retry."
                ) => {}
            result => return result,
        }
    }
    comments.create(pr, body)
}
const COMMENT_NEXT: &str =
    "Check that the job token can read and write pull request comments, then rerun the job.";
const INVALID_COMMENT_NEXT: &str =
    "Rerun the job; if it fails again, check the GitHub API response.";
const RATE_LIMIT_NEXT: &str = "Wait for the GitHub API rate limit to reset, then rerun the job.";
const MAX_COMMENT_PAGES: u32 = 1000;

fn comment_error(e: Error) -> Error {
    if e.message.starts_with(adlc_evidence::RATE_LIMIT_MESSAGE) {
        error(e.message, RATE_LIMIT_NEXT)
    } else if e.message.starts_with("GitHub returned HTTP ")
        || e.message == "GitHub request failed; check access and retry."
    {
        error(e.message, COMMENT_NEXT)
    } else {
        e
    }
}

/// A link holds only plain path characters, so untrusted text cannot break out of it.
fn plain_link_part(text: &str) -> bool {
    !text.is_empty()
        && text
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || "._-/".contains(c))
}

/// Whether `login` has the shape of a GitHub login, with an optional `[bot]` suffix.
pub(crate) fn valid_login(login: &str) -> bool {
    let name = login.strip_suffix("[bot]").unwrap_or(login);
    !name.is_empty()
        && name.len() <= 39
        && !name.starts_with('-')
        && !name.ends_with('-')
        && name.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-')
}

pub struct GitHubComments(pub GitHub);
impl GitHubComments {
    fn list_with_cap(&self, pr: u64, max_pages: u32) -> Result<Vec<Comment>, Error> {
        let mut comments = vec![];
        for page in 1..=max_pages {
            let value = self
                .0
                .api_call(
                    "GET",
                    &format!(
                        "/repos/{}/issues/{pr}/comments?per_page=100&page={page}",
                        self.0.repository()
                    ),
                    None,
                )
                .map_err(comment_error)?;
            let entries = value.as_array().ok_or_else(|| {
                error(
                    "GitHub returned invalid comments; retry the job.",
                    COMMENT_NEXT,
                )
            })?;
            for v in entries {
                comments.push(Comment {
                    bot: v["user"]["type"] == "Bot",
                    id: v["id"]
                        .as_u64()
                        .ok_or_else(|| error("Invalid comment id; retry.", INVALID_COMMENT_NEXT))?,
                    author: v["user"]["login"]
                        .as_str()
                        .ok_or_else(|| {
                            error("Invalid comment author; retry.", INVALID_COMMENT_NEXT)
                        })?
                        .into(),
                    body: v["body"]
                        .as_str()
                        .ok_or_else(|| error("Invalid comment body; retry.", INVALID_COMMENT_NEXT))?
                        .into(),
                });
            }
            if entries.len() < 100 {
                return Ok(comments);
            }
        }
        Err(error(
            "Too many comments to locate the status safely; remove old status comments and retry.",
            "Remove old status comments, then rerun the job.",
        ))
    }
}
impl Comments for GitHubComments {
    fn author(&self) -> Result<Option<String>, Error> {
        // Job tokens may not call /user. Comment metadata identifies bots without
        // assuming a fixed login. User tokens return their own login. A rate
        // limit is also HTTP 403, but it says nothing about the token, so it
        // stays an error instead of turning on the bot fallback.
        match self.0.api_call("GET", "/user", None) {
            Ok(user) => user["login"]
                .as_str()
                .filter(|s| !s.is_empty())
                .map(str::to_string)
                .map(Some)
                .ok_or_else(|| {
                    error(
                        "GitHub returned no comment author; check the job token.",
                        COMMENT_NEXT,
                    )
                }),
            Err(e) if e.message == "GitHub returned HTTP 403; check access and retry." => Ok(None),
            Err(e) => Err(comment_error(e)),
        }
    }
    fn list(&self, pr: u64) -> Result<Vec<Comment>, Error> {
        self.list_with_cap(pr, MAX_COMMENT_PAGES)
    }
    fn create(&self, pr: u64, body: &str) -> Result<(), Error> {
        self.0
            .api_call(
                "POST",
                &format!("/repos/{}/issues/{pr}/comments", self.0.repository()),
                Some(&json!({"body":body})),
            )
            .map_err(comment_error)?;
        Ok(())
    }
    fn edit(&self, id: u64, body: &str) -> Result<(), Error> {
        self.0
            .api_call(
                "PATCH",
                &format!("/repos/{}/issues/comments/{id}", self.0.repository()),
                Some(&json!({"body":body})),
            )
            .map_err(comment_error)?;
        Ok(())
    }
    fn file_url(&self, commit: &str, path: &str) -> Option<String> {
        if !plain_link_part(path)
            || !adlc_evidence::object_id(commit)
            || !plain_link_part(self.0.repository())
        {
            return None;
        }
        Some(format!(
            "{}/{}/blob/{commit}/{path}",
            self.0.web_url()?,
            self.0.repository()
        ))
    }
    fn commit_url(&self, commit: &str) -> Option<String> {
        if !adlc_evidence::object_id(commit) || !plain_link_part(self.0.repository()) {
            return None;
        }
        Some(format!(
            "{}/{}/commit/{commit}",
            self.0.web_url()?,
            self.0.repository()
        ))
    }
    fn pull_request(&self, pr: u64) -> Result<crate::bots::PullRequest, Error> {
        crate::bots::read_github(&self.0, pr)
    }
    fn ci_checks(&self, commit: &str) -> Result<Vec<crate::CiCheck>, Error> {
        crate::broad_tests::read_github(&self.0, commit)
    }
    fn release_tag_commit(&self, version: &str) -> Result<Option<String>, Error> {
        crate::producer::release_tag_commit(&self.0, version)
    }
    fn verified_committer(&self, commit: &str) -> Result<String, Error> {
        if !adlc_evidence::object_id(commit) {
            return Err(error(
                "The statement commit id is not a full commit id.",
                "Restore the certificate ref, then retry verify.",
            ));
        }
        let value = self
            .0
            .api_call(
                "GET",
                &format!("/repos/{}/commits/{commit}", self.0.repository()),
                None,
            )
            .map_err(comment_error)?;
        let verified = value["commit"]["verification"]["verified"]
            .as_bool()
            .unwrap_or(false)
            && value["commit"]["verification"]["reason"].as_str() == Some("valid");
        let login = value["committer"]["login"]
            .as_str()
            .filter(|login| valid_login(login));
        match (verified, login) {
            (true, Some(login)) => Ok(login.to_owned()),
            _ => Err(error(
                "The statement commit is not verified by a GitHub committer.",
                "Sign each statement with a listed builder's GitHub key, then rerun the job.",
            )),
        }
    }
    fn created(&self, pr: u64) -> Result<String, Error> {
        let pull = self
            .0
            .api_call(
                "GET",
                &format!("/repos/{}/pulls/{pr}", self.0.repository()),
                None,
            )
            .map_err(comment_error)?;
        pull["created_at"]
            .as_str()
            .filter(|time| adlc_signals::remote::seconds(time).is_some())
            .map(str::to_owned)
            .ok_or_else(|| {
                error(
                    "GitHub returned a pull request without a creation time; rerun the job.",
                    crate::bots::HOST_NEXT,
                )
            })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use adlc_evidence::Secret;
    use std::io::{BufRead, BufReader, Read, Write};
    use std::net::TcpListener;

    fn response(body: &str, status: &str, call: impl FnOnce(&GitHubComments) -> Error) -> Error {
        serve(body, status, call)
    }

    fn serve<T>(body: &str, status: &str, call: impl FnOnce(&GitHubComments) -> T) -> T {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        let body = body.to_owned();
        let status = status.to_owned();
        let server = std::thread::spawn(move || {
            let (mut stream, _) = listener.accept().unwrap();
            let mut request = [0; 4096];
            let _ = stream.read(&mut request).unwrap();
            write!(
                stream,
                "HTTP/1.1 {status}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                body.len()
            )
            .unwrap();
        });
        let token = ["synthetic", "-value"].concat();
        let client = GitHubComments(
            GitHub::new(
                format!("http://{addr}"),
                "example/synthetic".into(),
                Secret::new(token),
            )
            .unwrap(),
        );
        let error = call(&client);
        server.join().unwrap();
        error
    }

    #[test]
    fn file_links_name_the_web_page_of_the_host() {
        let token = ["synthetic", "-value"].concat();
        let comments = |api: &str, repo: &str| {
            GitHubComments(
                GitHub::new(api.into(), repo.into(), Secret::new(token.clone())).unwrap(),
            )
        };
        let sha = "0ae00ea0ae00ea0ae00ea0ae00ea0ae00ea0ae00";
        let spec = ".adlc/changes/one/spec.md";
        for (api, path, expected) in [
            (
                "https://api.github.com",
                spec,
                Some(format!(
                    "https://github.com/example/synthetic/blob/{sha}/{spec}"
                )),
            ),
            (
                "https://git.example.org/api/v3",
                spec,
                Some(format!(
                    "https://git.example.org/example/synthetic/blob/{sha}/{spec}"
                )),
            ),
            // A path with a character that could end the link gives no link.
            ("https://api.github.com", "a b)/spec.md", None),
            // A loopback test server has no web page.
            ("http://127.0.0.1:1", spec, None),
        ] {
            assert_eq!(
                comments(api, "example/synthetic").file_url(sha, path),
                expected,
                "{api} {path}"
            );
        }
        for (api, commit, expected) in [
            (
                "https://api.github.com",
                sha,
                Some(format!("https://github.com/example/synthetic/commit/{sha}")),
            ),
            (
                "https://git.example.org/api/v3",
                sha,
                Some(format!(
                    "https://git.example.org/example/synthetic/commit/{sha}"
                )),
            ),
            ("https://api.github.com", "0ae 0ea", None),
            ("https://api.github.com", "../other", None),
            (
                "https://api.github.com",
                &format!("{}/../other", "a".repeat(40)),
                None,
            ),
            ("http://127.0.0.1:1", sha, None),
        ] {
            assert_eq!(
                comments(api, "example/synthetic").commit_url(commit),
                expected,
                "{api} {commit}"
            );
        }
    }

    #[test]
    fn verified_committer_requires_a_valid_verified_signature_and_login() {
        let sha = "a".repeat(40);
        let verified = json!({
            "sha": sha,
            "committer": {"login": "builder-login"},
            "commit": {"verification": {"verified": true, "reason": "valid"}},
        });
        let login = serve(&verified.to_string(), "200 OK", |client| {
            client.verified_committer(&sha).unwrap()
        });
        assert_eq!(login, "builder-login");
        let bot = json!({
            "sha": sha,
            "committer": {"login": "builder-login[bot]"},
            "commit": {"verification": {"verified": true, "reason": "valid"}},
        });
        let login = serve(&bot.to_string(), "200 OK", |client| {
            client.verified_committer(&sha).unwrap()
        });
        assert_eq!(login, "builder-login[bot]");
        for (verified, reason, login) in [
            (false, "unsigned", "builder-login"),
            (true, "unknown_key", "builder-login"),
            (true, "valid", ""),
            (true, "valid", "-"),
            (true, "valid", "--"),
            (true, "valid", "-builder"),
            (true, "valid", "builder-"),
        ] {
            let body = json!({
                "sha": sha,
                "committer": {"login": login},
                "commit": {"verification": {"verified": verified, "reason": reason}},
            });
            let error = serve(&body.to_string(), "200 OK", |client| {
                client.verified_committer(&sha).unwrap_err()
            });
            assert_eq!(
                error.message, "The statement commit is not verified by a GitHub committer.",
                "{verified} {reason} {login:?}"
            );
            assert_eq!(
                error.next,
                "Sign each statement with a listed builder's GitHub key, then rerun the job."
            );
        }
    }

    #[test]
    fn next_action_comment_responses() {
        let next = "Check that the job token can read and write pull request comments, then rerun the job.";
        let error = response("{}", "200 OK", |client| client.list(7).err().unwrap());
        assert_eq!(
            error.message,
            "GitHub returned invalid comments; retry the job."
        );
        assert_eq!(error.next, next);
        for (body, message) in [
            ("[{}]", "Invalid comment id; retry."),
            ("[{\"id\":1}]", "Invalid comment author; retry."),
            (
                "[{\"id\":1,\"user\":{\"login\":\"bot\"}}]",
                "Invalid comment body; retry.",
            ),
        ] {
            let error = response(body, "200 OK", |client| client.list(7).err().unwrap());
            assert_eq!(error.message, message);
            assert_eq!(
                error.next,
                "Rerun the job; if it fails again, check the GitHub API response."
            );
        }
        let error = response("{}", "200 OK", |client| client.author().unwrap_err());
        assert_eq!(
            error.message,
            "GitHub returned no comment author; check the job token."
        );
        assert_eq!(error.next, next);
    }

    #[test]
    fn rate_limited_user_lookup_is_an_error_not_the_bot_fallback() {
        for (status, body) in [
            (
                "403 Forbidden",
                r#"{"message":"API rate limit exceeded for installation ID 1."}"#,
            ),
            (
                "429 Too Many Requests",
                r#"{"message":"You have exceeded a secondary rate limit."}"#,
            ),
        ] {
            let error = serve(body, status, |client| client.author().unwrap_err());
            assert!(
                error.message.starts_with(adlc_evidence::RATE_LIMIT_MESSAGE),
                "{}",
                error.message
            );
            assert_eq!(
                error.next,
                "Wait for the GitHub API rate limit to reset, then rerun the job."
            );
        }
        let author = serve(
            r#"{"message":"Resource not accessible by integration"}"#,
            "403 Forbidden",
            |client| client.author(),
        );
        assert!(author.unwrap().is_none());
    }

    #[test]
    fn rate_limited_comment_edit_is_not_skipped() {
        struct RateLimited;
        impl Comments for RateLimited {
            fn author(&self) -> Result<Option<String>, Error> {
                Ok(None)
            }
            fn list(&self, _: u64) -> Result<Vec<Comment>, Error> {
                Ok(vec![Comment {
                    id: 1,
                    author: "github-actions[bot]".into(),
                    bot: true,
                    body: MARKER.into(),
                }])
            }
            fn create(&self, _: u64, _: &str) -> Result<(), Error> {
                panic!("a rate limit must not create a second comment")
            }
            fn edit(&self, _: u64, _: &str) -> Result<(), Error> {
                Err(error(
                    format!("{} (HTTP 403).", adlc_evidence::RATE_LIMIT_MESSAGE),
                    RATE_LIMIT_NEXT,
                ))
            }
        }
        let error = upsert(&RateLimited, 7, "status").unwrap_err();
        assert_eq!(error.next, RATE_LIMIT_NEXT);
    }

    #[test]
    fn next_action_too_many_comments() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        let server = std::thread::spawn(move || {
            let body = serde_json::to_string(&vec![
                json!({"id": 1, "user": {"login": "bot"}, "body": "status"});
                100
            ])
            .unwrap();
            for page in 1..=2 {
                let (mut stream, _) = listener.accept().unwrap();
                let mut request = String::new();
                BufReader::new(&stream).read_line(&mut request).unwrap();
                assert!(request.contains(&format!("page={page} ")));
                write!(
                    stream,
                    "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                    body.len()
                )
                .unwrap();
            }
        });
        let client = GitHubComments(
            GitHub::new(
                format!("http://{addr}"),
                "example/synthetic".into(),
                Secret::new(["synthetic", "-value"].concat()),
            )
            .unwrap(),
        );
        let error = client.list_with_cap(7, 2).err().unwrap();
        assert_eq!(
            error.message,
            "Too many comments to locate the status safely; remove old status comments and retry."
        );
        assert_eq!(
            error.next,
            "Remove old status comments, then rerun the job."
        );
        server.join().unwrap();
    }

    #[test]
    fn next_action_comment_request_failed() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        let server = std::thread::spawn(move || {
            let (mut stream, _) = listener.accept().unwrap();
            let mut request = [0; 4096];
            let _ = stream.read(&mut request).unwrap();
        });
        let client = GitHubComments(
            GitHub::new(
                format!("http://{addr}"),
                "example/synthetic".into(),
                Secret::new(["synthetic", "-value"].concat()),
            )
            .unwrap(),
        );
        let error = client.list(7).err().unwrap();
        server.join().unwrap();
        assert_eq!(
            error.message,
            "GitHub request failed; check access and retry."
        );
        assert_eq!(
            error.next,
            "Check that the job token can read and write pull request comments, then rerun the job."
        );
    }

    #[test]
    fn next_action_comment_transport() {
        let error = response("{}", "500 Internal Server Error", |client| {
            client.create(7, "status").unwrap_err()
        });
        assert_eq!(
            error.message,
            "GitHub returned HTTP 500; check access and retry."
        );
        assert_eq!(
            error.next,
            "Check that the job token can read and write pull request comments, then rerun the job."
        );
    }
}
