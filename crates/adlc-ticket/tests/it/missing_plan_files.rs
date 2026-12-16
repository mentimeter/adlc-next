//! A planner dispatch can end without a report and without writing the plan files. The
//! refusal then names the next action: dispatch the planner again (contract §4).
use adlc_conformance::fixture::Scratch;
use adlc_ticket::{plan, program::Lookup};

const RUN: &str = "T-01M9ZK3V7Q4X8N2B6D0R5WJ1YH";

fn problems(top: &Scratch) -> Vec<adlc_ticket::Problem> {
    plan::check_plan(top, RUN, RUN, &Lookup::from_env(top))
        .err()
        .unwrap()
}

#[test]
fn missing_plan_files_ask_to_dispatch_the_planner_again() {
    let top = Scratch::temp("missing-plan-files");
    let dir = top.join(".adlc/changes").join(RUN);
    std::fs::create_dir_all(&dir).unwrap();
    let found = problems(&top);
    for file in ["ticket.json", "spec.md"] {
        let problem = found
            .iter()
            .find(|problem| problem.file == file)
            .unwrap_or_else(|| panic!("no problem for {file}: {found:?}"));
        assert_eq!(problem.message, format!("{file} is missing."));
        assert!(
            problem
                .next
                .contains("dispatch the planner again with that brief, then call done"),
            "{}",
            problem.next
        );
    }

    // A spec that exists but is not readable keeps the file-system next action.
    std::fs::create_dir_all(dir.join("spec.md")).unwrap();
    let found = problems(&top);
    let spec = found
        .iter()
        .find(|problem| problem.file == "spec.md")
        .unwrap();
    assert!(
        spec.message.starts_with("Cannot read or write spec.md"),
        "{}",
        spec.message
    );
}
