//! The pull request status comment (contract §10, "The status comment").
use crate::gate::{Fixture, STEPS};
use adlc_gate::{Mode, Verdict};
use serde_json::json;

fn cause_rows(body: &str) -> Vec<String> {
    let mut lines = body
        .lines()
        .skip_while(|line| *line != "| Root cause | What to do |");
    assert!(lines.next().is_some(), "no root cause table: {body}");
    assert_eq!(
        lines.next(),
        Some("| --- | --- |"),
        "no root cause table separator: {body}"
    );
    lines
        .take_while(|line| line.starts_with("| "))
        .map(str::to_owned)
        .collect()
}

#[test]
fn comment_without_problems_shows_one_nothing_row() {
    let f = Fixture::standard();
    f.chain(None, None, true);
    let report = f.report(Mode::Enforce);
    assert_eq!(report.verdict, Verdict::Pass, "{}", report.text);
    let body = f.comments.body();
    assert_eq!(
        cause_rows(&body),
        ["| No problems found | Nothing |"],
        "{body}"
    );
    assert!(body.contains("| `build` | ✅ | Passed |"), "{body}");
}

#[test]
fn comment_shows_one_row_per_root_cause() {
    let config = json!({
        "signing": {"mode": "git", "emailDomain": "example.org"},
        "gate": {"requireOfficialBuild": true},
    })
    .to_string();
    let f = Fixture::new(&config);
    // No test-first statement is omitted; mutation and review are both missing, which
    // share one root cause. The local build adds a second root cause. The build statement
    // still passes, but its wrong patch id names `build` in the missing-step cause.
    let mut steps: Vec<&str> = STEPS.to_vec();
    steps.retain(|step| !matches!(*step, "mutation" | "review"));
    f.chain_steps(&steps, true, |_, st| {
        if st.predicate.step == "build" {
            st.subject[0].digest.patch_id = Some("0".repeat(40));
        }
    });
    let report = f.report(Mode::Enforce);
    assert_eq!(report.verdict, Verdict::Fail, "{}", report.text);
    let body = f.comments.body();
    let rows = cause_rows(&body);
    assert_eq!(rows.len(), 2, "{body}");
    assert!(
        rows[0].contains("An unofficial adlc-next build wrote statements"),
        "{body}"
    );
    assert!(
        rows[1].contains("The ADLC run is missing a required step or does not match the change"),
        "{body}"
    );
    // A cause that names a step never lets that step show a pass.
    let build = body
        .lines()
        .find(|line| line.starts_with("| `build` |"))
        .expect("build row");
    assert!(!build.contains('✅'), "{build}\n{body}");

    // Disclosure lines are folded after the step table.
    let mut builder = Fixture::new(&config);
    builder.comments.verified_committer = Some("builder-login".into());
    builder.chain(None, None, true);
    let report = builder.report_builders(Mode::Enforce, Some("['builder-login']"));
    assert_eq!(report.verdict, Verdict::Pass, "{}", report.text);
    let body = builder.comments.body();
    let (visible, folded) = body
        .split_once("<details><summary>Disclosures</summary>")
        .expect("disclosures section");
    assert!(!visible.contains("Producer disclosure"), "{body}");
    assert!(folded.contains("Producer disclosure"), "{body}");
    assert!(folded.contains("</details>"), "{body}");
    assert!(
        body.find("| Check | Result | Details |")
            < body.find("<details><summary>Disclosures</summary>")
    );

    // A bad ADLC_BUILDERS value is a visible warning about the repository setting, not
    // an unofficial-build cause, even for an official release build.
    let mut invalid = Fixture::new(
        &json!({"signing": {"mode": "git", "emailDomain": "example.org"}}).to_string(),
    );
    let sha = "a".repeat(40);
    invalid.comments.release_lookup = Some(Ok(Some(sha.clone())));
    invalid.chain_steps(STEPS, true, |_, st| {
        st.predicate.tool.version = "1.2.3".into();
        st.predicate.tool.build = Some(format!("1.2.3+commit.{sha}"));
    });
    let report = invalid.report_builders(Mode::Enforce, Some("not a login!"));
    assert_eq!(report.verdict, Verdict::Pass, "{}", report.text);
    let body = invalid.comments.body();
    assert_eq!(
        cause_rows(&body),
        ["| No problems found | Nothing |"],
        "{body}"
    );
    let visible = body
        .split_once("<details><summary>Disclosures</summary>")
        .map_or(body.as_str(), |(visible, _)| visible);
    assert!(
        visible.contains("ADLC_BUILDERS is not a list of GitHub logins"),
        "{body}"
    );
    assert!(
        !body.contains("An unofficial adlc-next build wrote statements"),
        "{body}"
    );
}
