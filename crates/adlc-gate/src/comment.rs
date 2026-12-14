use crate::git::error;
use adlc_evidence::{Error, GitHub};
use serde_json::json;
pub const MARKER: &str = "<!-- adlc-next:verify -->";
/// The latest check run of one name on one commit, as the host reports it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CheckRun {
    /// `queued`, `in_progress` or `completed`, for example.
    pub status: String,
    /// `success` or `failure`, for example. `None` until the check run completes.
    pub conclusion: Option<String>,
}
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
    /// The check run named `name` with the highest id on commit `sha`, or `None` when
    /// the host has none. A host that cannot report check runs fails each CI check that
    /// the gate requires (contract §10, "Broad tests in CI").
    fn check_run(&self, _sha: &str, _name: &str) -> Result<Option<CheckRun>, Error> {
        Err(error(
            "The host did not report the CI check runs.",
            CHECKS_NEXT,
        ))
    }
}
const CHECKS_NEXT: &str = "Give the job token checks: read, then rerun the job.";

/// `text` as one URL query value: every byte other than an ASCII letter, digit, `-`, `_`
/// or `.` becomes `%XX`.
fn query_value(text: &str) -> String {
    text.bytes()
        .map(|b| {
            if b.is_ascii_alphanumeric() || b"-_.".contains(&b) {
                (b as char).to_string()
            } else {
                format!("%{b:02X}")
            }
        })
        .collect()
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

pub struct GitHubComments(pub GitHub);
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
        let mut comments = vec![];
        for page in 1..=1000 {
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
    fn pull_request(&self, pr: u64) -> Result<crate::bots::PullRequest, Error> {
        crate::bots::read_github(&self.0, pr)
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
    fn check_run(&self, sha: &str, name: &str) -> Result<Option<CheckRun>, Error> {
        if !adlc_evidence::object_id(sha) {
            return Err(error(
                "The pull request head is not a commit id.",
                CHECKS_NEXT,
            ));
        }
        let value = self
            .0
            .api_call(
                "GET",
                &format!(
                    "/repos/{}/commits/{sha}/check-runs?check_name={}&filter=latest&per_page=100",
                    self.0.repository(),
                    query_value(name)
                ),
                None,
            )
            .map_err(|e| {
                if e.message.starts_with(adlc_evidence::RATE_LIMIT_MESSAGE) {
                    error(e.message, RATE_LIMIT_NEXT)
                } else {
                    error(e.message, CHECKS_NEXT)
                }
            })?;
        let invalid = || {
            error(
                "GitHub returned unreadable check runs.",
                INVALID_COMMENT_NEXT,
            )
        };
        let runs = value["check_runs"].as_array().ok_or_else(invalid)?;
        let mut latest: Option<(u64, CheckRun)> = None;
        for run in runs {
            if run["name"].as_str() != Some(name) {
                continue;
            }
            let id = run["id"].as_u64().ok_or_else(invalid)?;
            let status = run["status"].as_str().ok_or_else(invalid)?.to_string();
            let conclusion = run["conclusion"].as_str().map(str::to_string);
            if latest.as_ref().is_none_or(|(known, _)| id > *known) {
                latest = Some((id, CheckRun { status, conclusion }));
            }
        }
        Ok(latest.map(|(_, run)| run))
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
            for page in 1..=1000 {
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
        let error = client.list(7).err().unwrap();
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
