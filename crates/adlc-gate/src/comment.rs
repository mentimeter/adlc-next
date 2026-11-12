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
                .ok_or_else(|| error("GitHub returned no comment author; check the job token.")),
            Err(e) if e.message == "GitHub returned HTTP 403; check access and retry." => Ok(None),
            Err(e) => Err(e),
        }
    }
    fn list(&self, pr: u64) -> Result<Vec<Comment>, Error> {
        let mut comments = vec![];
        for page in 1..=1000 {
            let value = self.0.api_call(
                "GET",
                &format!(
                    "/repos/{}/issues/{pr}/comments?per_page=100&page={page}",
                    self.0.repository()
                ),
                None,
            )?;
            let entries = value
                .as_array()
                .ok_or_else(|| error("GitHub returned invalid comments; retry the job."))?;
            for v in entries {
                comments.push(Comment {
                    bot: v["user"]["type"] == "Bot",
                    id: v["id"]
                        .as_u64()
                        .ok_or_else(|| error("Invalid comment id; retry."))?,
                    author: v["user"]["login"]
                        .as_str()
                        .ok_or_else(|| error("Invalid comment author; retry."))?
                        .into(),
                    body: v["body"]
                        .as_str()
                        .ok_or_else(|| error("Invalid comment body; retry."))?
                        .into(),
                });
            }
            if entries.len() < 100 {
                return Ok(comments);
            }
        }
        Err(error(
            "Too many comments to locate the status safely; remove old status comments and retry.",
        ))
    }
    fn create(&self, pr: u64, body: &str) -> Result<(), Error> {
        self.0.api_call(
            "POST",
            &format!("/repos/{}/issues/{pr}/comments", self.0.repository()),
            Some(&json!({"body":body})),
        )?;
        Ok(())
    }
    fn edit(&self, id: u64, body: &str) -> Result<(), Error> {
        self.0.api_call(
            "PATCH",
            &format!("/repos/{}/issues/comments/{id}", self.0.repository()),
            Some(&json!({"body":body})),
        )?;
        Ok(())
    }
}
