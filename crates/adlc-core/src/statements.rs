#[cfg(test)]
mod tests {
    #[test]
    fn only_checked_steps_get_run_statements() {
        for step in [
            "test-first",
            "build",
            "static-checks",
            "mutation",
            "review",
            "second-opinion",
        ] {
            assert!(super::checked(step), "{step}");
        }
        for step in [
            "plan",
            "questions",
            "plan-approval",
            "certificate",
            "minimal",
            "custom",
        ] {
            assert!(!super::checked(step), "{step}");
        }
    }
}

#[cfg(test)]
fn checked(_: &str) -> bool {
    todo!("Record checked steps before advancing the run")
}
