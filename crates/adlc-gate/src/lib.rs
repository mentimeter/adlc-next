//! Pull request verification using only trusted-base policy and git objects.
use adlc_evidence::{HostVerifier, Secret};
mod checks;
pub mod cli;
pub mod comment;
pub mod git;
mod mode;
pub mod policy;
mod report;
mod ticket;
pub use comment::{Comment, Comments, GitHubComments};
pub use git::{GitRead, SafeGit};
pub use mode::Mode;
pub use report::{Report, Verdict};
pub struct Input<'a> {
    pub base: &'a str,
    pub head: &'a str,
    pub pr: u64,
    pub mode: Option<Mode>,
    pub secret: &'a Secret,
}
pub fn verify(
    input: Input<'_>,
    git: &dyn GitRead,
    host: &dyn HostVerifier,
    comments: &dyn Comments,
) -> Report {
    let refusal = |e: adlc_evidence::Error| Report {
        verdict: Verdict::Refused,
        text: input.secret.scrub(&e.to_string()),
    };
    let view = match git::View::new(git.repo(), input.base, input.head) {
        Ok(v) => v,
        Err(e) => return refusal(e),
    };
    let policy = match policy::BasePolicy::read(&view.path, &view.base, input.mode) {
        Ok(p) => p,
        Err(e) => return refusal(e),
    };
    if policy.mode == Mode::Off {
        return Report {
            verdict: Verdict::Off,
            text: "adlc-next verify: off".into(),
        };
    }
    let checked = (|| {
        let merge = git::text(&view.path, &["merge-base", &view.base, &view.head])?;
        let diff = adlc_signals::diff_between(&view.path, &merge, &view.head).map_err(|_| {
            git::error("Cannot read the committed diff; fetch base and head objects.")
        })?;
        let (id, ticket) = ticket::find(&view.path, &view.head, &diff)?;
        git.certificate(&view.path, &id).map_err(|_| {
            git::error("Missing certificate ref; publish refs/adlc/cert for this ticket and check the remote and job token.")
        })?;
        checks::check(&view, &id, &ticket, &policy, host, &diff, input.secret)
    })();
    let findings = checked.unwrap_or_else(|e| vec![e.to_string()]);
    let verdict = if findings.is_empty() {
        Verdict::Pass
    } else if policy.mode == Mode::Warn {
        Verdict::Warn
    } else {
        Verdict::Fail
    };
    let mut text = format!("{}\nadlc-next verify: {:?}\n", comment::MARKER, verdict);
    if matches!(policy.signing.signer, adlc_evidence::Signer::Unsigned) {
        text.push_str("Signing mode: unsigned (not certified).\n");
    }
    for finding in findings {
        text.push_str(&format!("- {finding}\n"));
    }
    text.push_str("Statement removal protection (9.5): not-checked.\n");
    text = input.secret.scrub(&text);
    if let Err(e) = comment::upsert(comments, input.pr, &text) {
        text.push_str(
            &input
                .secret
                .scrub(&format!("Cannot update status comment: {e}")),
        );
        return Report {
            verdict: if policy.mode == Mode::Warn {
                Verdict::Warn
            } else {
                Verdict::Refused
            },
            text,
        };
    }
    Report { verdict, text }
}
