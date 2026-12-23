/// A partial set of reviewer answers is a wait: `done` refuses, names the reviewer that has
/// not answered and takes no answer.
pub fn waits_for(result: Result<adlc_review::step::Action, String>, id: &str) {
    let message = waiting_message(result);
    assert!(
        message.contains(&format!("reviewer.{id} has not answered")),
        "{message}"
    );
}
/// The refusal of a set of reviewer answers where only answers are missing.
pub fn waiting_message(result: Result<adlc_review::step::Action, String>) -> String {
    match result {
        Ok(adlc_review::step::Action::WaitingForReviewers { message, next }) => {
            assert!(message.ends_with(&next), "{message} / {next}");
            message
        }
        other => panic!("a partial set must wait for reviewers: {other:?}"),
    }
}
