//! Screenshots that a run's request or spec asks for (contract §6, "`pull-request`:
//! screenshots"). The core never takes one. The repository's own screenshot tool does, when
//! `screenshots.comment` in the run base's `.adlc/config.json` names the comment that starts it.

use super::{guide, host_error};
use crate::refusal::Refusal;
use adlc_evidence::GitHub;
use regex::Regex;
use serde_json::{Value, json};
use std::path::Path;
use std::sync::LazyLock;

/// The run-folder file that holds the comment, for a post by hand.
pub(crate) const COMMENT_FILE: &str = "screenshots-comment.md";

/// A word that names a screenshot or a screen recording.
static ARTIFACT: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?i)\b(?:screen[\s-]?shots?|screen[\s-]?(?:recordings?|captures?|casts?)|gifs?)\b")
        .expect("valid pattern")
});
/// A word after the artifact word that makes it name a feature or a file, not an image.
static FEATURE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?i)^(?:\.\w|\s+(?:block|tool|comment|key|script|step|line|config|setting|feature|code|file|folder|test)s?\b)")
        .expect("valid pattern")
});
/// Text that carries the word without asking for an image: an embedded image, a link target,
/// a code span or a fence.
static NOT_ASKING: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?s)!\[[^\]]*\]\([^)]*\)|<img\b[^>]*>|https?://\S+|```.*?```|~~~.*?~~~|`[^`\n]*`")
        .expect("valid pattern")
});

/// Whether `text` asks for a screenshot or a screen recording.
pub(crate) fn asks(text: &str) -> bool {
    let text = NOT_ASKING.replace_all(text, " ");
    ARTIFACT
        .find_iter(&text)
        .any(|found| !FEATURE.is_match(&text[found.end()..]))
}

/// What the run does about a screenshot.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Screenshot {
    /// Neither the request nor the spec's Done when asks for one.
    NotAsked,
    /// One is asked for, and the run base declares no screenshot tool.
    NoTool,
    /// One is asked for, and the core posts this comment to start the repository's tool.
    Comment(String),
}

impl Screenshot {
    /// The decision for the run in `dir`, from the request, the spec at the certified commit
    /// and the config of the run base.
    pub(crate) fn read(
        top: &Path,
        dir: &Path,
        run: &str,
        base: Option<&Value>,
    ) -> Result<Self, Refusal> {
        let request = std::fs::read_to_string(dir.join("request.txt")).unwrap_or_default();
        let spec = super::certified_commit(top, run)
            .and_then(|commit| {
                let folder = crate::state::folder_in_dir(dir, run);
                show(top, &commit, &guide::spec_path(&folder))
            })
            .unwrap_or_default();
        Self::decide(&request, &spec, base)
    }

    pub(crate) fn decide(request: &str, spec: &str, base: Option<&Value>) -> Result<Self, Refusal> {
        let done_when = adlc_ticket::spec::parse(spec)
            .map(|spec| {
                spec.done_when()
                    .into_iter()
                    .map(|line| line.text)
                    .collect::<Vec<_>>()
            })
            .unwrap_or_default();
        if !asks(request) && !done_when.iter().any(|line| asks(line)) {
            return Ok(Self::NotAsked);
        }
        let comment = match base {
            Some(config) => {
                adlc_paths::config::screenshots_comment(config).map_err(super::config_refusal)?
            }
            None => None,
        };
        Ok(comment.map_or(Self::NoTool, Self::Comment))
    }

    /// The fact line of the guide file, when one is asked for and a tool takes it.
    pub(crate) fn fact(&self) -> Option<String> {
        match self {
            Self::Comment(comment) => Some(format!(
                "- Screenshot: the request or the spec asks for one. After done passes, the core comments `{comment}` on the pull request, and the repository's screenshot tool adds it. Do not take a screenshot, and do not build a page, a server or a browser script for one.\n"
            )),
            _ => None,
        }
    }

    /// The caveat line of the guide file, when one is asked for and no tool takes it.
    pub(crate) fn caveat(&self) -> Option<String> {
        (*self == Self::NoTool).then(|| {
            "The request or the spec asks for a screenshot, and this repository declares no screenshot tool, so the run took none. A reviewer attaches it.".into()
        })
    }
}

/// The text of `path` at `commit`, when it exists.
fn show(top: &Path, commit: &str, path: &str) -> Option<String> {
    let output = adlc_evidence::git_read_command(top)
        .ok()?
        .args(["show", &format!("{commit}:{path}")])
        .stdin(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .output()
        .ok()?;
    output
        .status
        .success()
        .then(|| String::from_utf8(output.stdout).ok())
        .flatten()
}

/// The most pages of 100 comments that the core reads to find an earlier post.
const COMMENT_PAGES: u8 = 3;

/// The bodies of the comments on pull request `number`.
pub(super) fn comment_bodies(host: &GitHub, number: u64) -> Result<Vec<String>, Refusal> {
    let mut bodies = Vec::new();
    for page in 1..=COMMENT_PAGES {
        let list = host
            .api_call(
                "GET",
                &format!(
                    "/repos/{}/issues/{number}/comments?per_page=100&page={page}",
                    host.repository()
                ),
                None,
            )
            .map_err(|_| host_error("GitHub comment lookup failed."))?;
        let comments = list
            .as_array()
            .ok_or_else(|| host_error("GitHub returned an invalid comment list."))?;
        bodies.extend(
            comments
                .iter()
                .filter_map(|comment| comment["body"].as_str().map(str::to_owned)),
        );
        if comments.len() < 100 {
            return Ok(bodies);
        }
    }
    Err(host_error(
        "The pull request has too many comments for the core to find an earlier screenshot comment.",
    ))
}

/// Post `body` as a comment on pull request `number`.
pub(super) fn post_comment(host: &GitHub, number: u64, body: &str) -> Result<(), Refusal> {
    host.api_call(
        "POST",
        &format!("/repos/{}/issues/{number}/comments", host.repository()),
        Some(&json!({ "body": body })),
    )
    .map_err(|_| host_error("GitHub did not accept the screenshot comment."))?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_request_names_the_image_and_a_mention_of_a_feature_or_file_does_not() {
        for (text, asked) in [
            (
                "Done when: a screenshot of the badge is in the pull request.",
                true,
            ),
            ("Attach screenshots of the menu.", true),
            ("Add a screen recording of the flow.", true),
            ("Include a GIF of the animation.", true),
            ("Add a screen-shot.", true),
            ("Keep the badge on one menu item.", false),
            ("Fix the screenshot tool.", false),
            ("Rename screenshots.ts.", false),
            ("Add the Screenshot block.", false),
            ("Read the screenshot comment key.", false),
            (
                "See ![Screenshot 2026-12-11](https://example.com/a.png) for the bug.",
                false,
            ),
            (
                "See <img alt=\"screenshot\" src=\"a.png\"> for the bug.",
                false,
            ),
            ("See https://example.com/screenshot/1 for the bug.", false),
            ("Rename the `screenshot` field.", false),
            ("```\nscreenshot\n```", false),
        ] {
            assert_eq!(asks(text), asked, "{text}");
        }
    }

    #[test]
    fn the_decision_reads_the_request_the_done_when_and_the_base_config() {
        let spec = |done: &str| {
            format!(
                "# Badge\n\n## Intent\n\nShow a screenshot in the intent only.\n\n## Done when\n\n{done}\n\n## Out of scope\n\n---\n\n## Appendix\n\n### Checks\n\nCheck 1: `true`\n"
            )
        };
        let tool = serde_json::json!({"screenshots":{"comment":"[agent screenshots]"}});
        let comment = Screenshot::Comment("[agent screenshots]".into());
        for (name, request, done, base, expected) in [
            (
                "nothing asked",
                "Add a badge.",
                "- The badge shows.",
                Some(&tool),
                Screenshot::NotAsked,
            ),
            (
                "request asks",
                "Add a badge. Attach a screenshot.",
                "- The badge shows.",
                Some(&tool),
                comment.clone(),
            ),
            (
                "done when asks",
                "Add a badge.",
                "- A screenshot shows the badge.",
                Some(&tool),
                comment.clone(),
            ),
            (
                "no tool",
                "Attach a screenshot.",
                "- The badge shows.",
                Some(&serde_json::json!({})),
                Screenshot::NoTool,
            ),
            (
                "no base",
                "Attach a screenshot.",
                "- The badge shows.",
                None,
                Screenshot::NoTool,
            ),
        ] {
            assert_eq!(
                Screenshot::decide(request, &spec(done), base).unwrap(),
                expected,
                "{name}"
            );
        }
        let bad = serde_json::json!({"screenshots":{"comment":"a\nb"}});
        let refusal = Screenshot::decide("Attach a screenshot.", "", Some(&bad)).unwrap_err();
        assert_eq!(refusal.code, "config");
        assert!(
            refusal.message.contains("screenshots.comment"),
            "{}",
            refusal.message
        );
        // A bad key is not read when nothing asks for a screenshot.
        assert_eq!(
            Screenshot::decide("Add a badge.", "", Some(&bad)).unwrap(),
            Screenshot::NotAsked
        );
    }
}
