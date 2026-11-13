use crate::steps::{CheckCtx, Outcome, Step};
use adlc_models::Provider;

pub fn step() -> Step {
    Step {
        id: "second-opinion",
        ..crate::review_step::step()
    }
}
pub fn check_with_provider(ctx: &CheckCtx, provider: Option<&dyn Provider>) -> Outcome {
    crate::review_step::check_with_provider(ctx, provider)
}
