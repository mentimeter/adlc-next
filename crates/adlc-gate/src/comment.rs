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
pub trait Comments {
    fn author(&self) -> Result<Option<String>, Error>;
    fn list(&self, pr: u64) -> Result<Vec<Comment>, Error>;
    fn create(&self, pr: u64, body: &str) -> Result<(), Error>;
    fn edit(&self, id: u64, body: &str) -> Result<(), Error>;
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

fn comment_error(e: Error) -> Error {
    if e.message.starts_with("GitHub returned HTTP ")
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
        // assuming a fixed login. User tokens return their own login.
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
}

#[cfg(test)]
mod tests {
    use super::*;
    use adlc_evidence::Secret;
    use std::io::{BufRead, BufReader, Read, Write};
    use std::net::TcpListener;

    fn response(body: &str, status: &str, call: impl FnOnce(&GitHubComments) -> Error) -> Error {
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
