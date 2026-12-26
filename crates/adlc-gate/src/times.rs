//! The bounds on statement times that the gate relies on (contract §10, "Statement
//! times"). The run writes each statement's `time`. So before the gate checks an expiry
//! against such a time, it bounds the time with facts that the run does not write: the
//! order of the chain, the gate's own clock and the host's record of the pull request.
use crate::Comments;
use adlc_evidence::Statement;
use adlc_signals::remote::seconds;
use std::cell::OnceCell;

/// The most seconds that one clock may be ahead of another.
pub(crate) const SKEW_SECONDS: u64 = 5 * 60;

/// The most seconds that a relied-on statement time may be before the host's creation
/// time of the pull request: 30 days.
pub(crate) const BEFORE_PULL_REQUEST_SECONDS: u64 = 30 * 24 * 60 * 60;

/// The gate's clock and the host's creation time of the pull request.
pub(crate) struct Clock<'a> {
    now: String,
    comments: &'a dyn Comments,
    pr: u64,
    created: OnceCell<Result<String, String>>,
}

impl<'a> Clock<'a> {
    /// The gate's time, `YYYY-MM-DDTHH:MM:SSZ`.
    pub(crate) fn now(&self) -> &str {
        &self.now
    }

    /// The host's pull request API and the gated pull request.
    pub(crate) fn host(&self) -> crate::github_approval::Host<'a> {
        crate::github_approval::Host {
            comments: self.comments,
            pr: self.pr,
        }
    }

    /// The host's latest CI checks and commit statuses on `commit`.
    pub(crate) fn ci_checks(
        &self,
        commit: &str,
    ) -> Result<Vec<crate::CiCheck>, adlc_evidence::Error> {
        self.comments.ci_checks(commit)
    }

    /// A clock that reads `now` as the gate's time, `YYYY-MM-DDTHH:MM:SSZ`.
    pub(crate) fn at(now: String, comments: &'a dyn Comments, pr: u64) -> Self {
        Self {
            now,
            comments,
            pr,
            created: OnceCell::new(),
        }
    }

    /// The host's creation time of the pull request. The host is asked once.
    fn created(&self) -> Result<u64, String> {
        self.created
            .get_or_init(|| {
                self.comments
                    .created(self.pr)
                    .map_err(|error| error.message)
            })
            .as_ref()
            .ok()
            .and_then(|time| seconds(time))
            .ok_or_else(|| {
                "the host did not report when the pull request was opened, so the gate cannot place the statement's time; rerun the job.".to_string()
            })
    }

    /// Whether the gate may rely on the time of statement `index` of `statements`.
    /// Otherwise the reason, as the end of a sentence.
    pub(crate) fn relies(&self, statements: &[Statement], index: usize) -> Result<(), String> {
        let mut latest = 0;
        let mut relied = None;
        for (at, statement) in statements.iter().enumerate() {
            let time = &statement.predicate.time;
            let Some(stamp) = seconds(time) else {
                return Err(format!(
                    "statement {} of the chain has no valid UTC time.",
                    at + 1
                ));
            };
            if stamp + SKEW_SECONDS < latest {
                return Err(format!(
                    "the statement times go backwards in the chain: statement {} has the time {time}, before an earlier statement.",
                    at + 1
                ));
            }
            latest = latest.max(stamp);
            if at == index {
                relied = Some((stamp, time));
            }
        }
        let Some((stamp, time)) = relied else {
            return Err("the chain does not hold the statement.".into());
        };
        if seconds(&self.now).is_none_or(|now| latest > now + SKEW_SECONDS) {
            return Err(format!(
                "a statement time of the chain is later than the gate's clock ({}).",
                self.now
            ));
        }
        let created = self.created()?;
        if stamp + BEFORE_PULL_REQUEST_SECONDS < created {
            return Err(format!(
                "its statement has the time {time}, more than 30 days before the host opened the pull request."
            ));
        }
        Ok(())
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use adlc_evidence::Error;

    pub(crate) struct Opened(pub(crate) Option<&'static str>);
    impl Comments for Opened {
        fn author(&self) -> Result<Option<String>, Error> {
            Ok(None)
        }
        fn list(&self, _: u64) -> Result<Vec<crate::Comment>, Error> {
            Ok(vec![])
        }
        fn create(&self, _: u64, _: &str) -> Result<(), Error> {
            Ok(())
        }
        fn edit(&self, _: u64, _: &str) -> Result<(), Error> {
            Ok(())
        }
        fn created(&self, _: u64) -> Result<String, Error> {
            self.0
                .map(str::to_owned)
                .ok_or_else(|| crate::git::error("no host", "Rerun the job."))
        }
    }

    fn chain(times: &[&str]) -> Vec<Statement> {
        let base: Statement = serde_json::from_value(serde_json::json!({
            "_type": adlc_evidence::STATEMENT_TYPE,
            "predicateType": adlc_evidence::PREDICATE_TYPE,
            "subject": [{"name":"change","digest":{"gitCommit":"0".repeat(40),"gitTree":"0".repeat(40)}}],
            "predicate": {"ticket":"T-01M9ZK3V7Q4X8N2B6D0R5WJ1YH","step":"build","result":"pass",
                "signals":[],"reviewers":[],"missingCapabilities":[],"evidence":[],
                "tool":{"version":"1","policy":null},"previous":null,"time":"2026-12-01T00:00:00Z"}
        }))
        .expect("statement");
        times
            .iter()
            .map(|time| {
                let mut statement = base.clone();
                statement.predicate.time = (*time).into();
                statement
            })
            .collect()
    }

    const NOW: &str = "2026-12-04T12:00:00Z";
    const OPENED: &str = "2026-12-04T10:00:00Z";

    fn relies(times: &[&str], index: usize, opened: Option<&'static str>) -> Result<(), String> {
        let host = Opened(opened);
        Clock::at(NOW.into(), &host, 7).relies(&chain(times), index)
    }

    #[test]
    fn a_chain_in_order_before_the_gate_clock_and_near_the_pull_request_holds() {
        let times = [
            "2026-12-04T09:00:00Z",
            "2026-12-04T09:00:00Z",
            "2026-12-04T11:00:00Z",
        ];
        for index in 0..times.len() {
            assert_eq!(relies(&times, index, Some(OPENED)), Ok(()));
        }
        // One clock may be five minutes ahead of another.
        assert_eq!(
            relies(
                &["2026-12-04T09:05:00Z", "2026-12-04T09:00:00Z"],
                1,
                Some(OPENED)
            ),
            Ok(())
        );
        assert_eq!(relies(&["2026-12-04T12:05:00Z"], 0, Some(OPENED)), Ok(()));
        // 30 days before the pull request is the earliest time.
        assert_eq!(relies(&["2026-11-04T10:00:00Z"], 0, Some(OPENED)), Ok(()));
    }

    #[test]
    fn a_time_that_goes_backwards_fails() {
        let error = relies(
            &["2026-12-04T09:05:01Z", "2026-12-04T09:00:00Z"],
            1,
            Some(OPENED),
        )
        .unwrap_err();
        assert!(error.contains("go backwards"), "{error}");
        // The order holds for the whole chain, not only up to the relied-on statement.
        let error = relies(
            &[
                "2026-12-04T09:00:00Z",
                "2026-12-04T09:10:00Z",
                "2026-12-04T09:00:00Z",
            ],
            0,
            Some(OPENED),
        )
        .unwrap_err();
        assert!(error.contains("statement 3"), "{error}");
        // Small steps back do not add up: each time is held against the latest one.
        let error = relies(
            &[
                "2026-12-04T09:10:00Z",
                "2026-12-04T09:06:00Z",
                "2026-12-04T09:02:00Z",
            ],
            2,
            Some(OPENED),
        )
        .unwrap_err();
        assert!(error.contains("statement 3"), "{error}");
    }

    #[test]
    fn a_time_after_the_gate_clock_fails() {
        let error = relies(&["2026-12-04T12:05:01Z"], 0, Some(OPENED)).unwrap_err();
        assert!(error.contains("later than the gate's clock"), "{error}");
        // A later statement counts too.
        let error = relies(
            &["2026-12-04T11:00:00Z", "2999-01-01T00:00:00Z"],
            0,
            Some(OPENED),
        )
        .unwrap_err();
        assert!(error.contains("later than the gate's clock"), "{error}");
    }

    #[test]
    fn a_time_long_before_the_pull_request_fails() {
        let error = relies(&["2026-11-04T09:59:59Z"], 0, Some(OPENED)).unwrap_err();
        assert!(error.contains("more than 30 days before"), "{error}");
    }

    #[test]
    fn an_unknown_creation_time_or_an_invalid_time_fails() {
        let times = ["2026-12-04T09:00:00Z"];
        let error = relies(&times, 0, None).unwrap_err();
        assert!(error.contains("did not report"), "{error}");
        let error = relies(&times, 0, Some("2026-12-04 10:00")).unwrap_err();
        assert!(error.contains("did not report"), "{error}");
        for time in ["2026-99-04T09:00:00Z", "yesterday", ""] {
            let error = relies(&[time], 0, Some(OPENED)).unwrap_err();
            assert!(error.contains("no valid UTC time"), "{time}: {error}");
        }
        let error = relies(&times, 1, Some(OPENED)).unwrap_err();
        assert!(error.contains("does not hold the statement"), "{error}");
    }
}
