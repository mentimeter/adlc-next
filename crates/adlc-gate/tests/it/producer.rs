//! Producer disclosure for listed builders (contract §10, "Producer disclosure and tool
//! versions").
use crate::gate::Fixture;
use adlc_gate::{Mode, Verdict};

const GATE_REQUIRES_RELEASE: &str = r#"{"signing":{"mode":"git","emailDomain":"example.org"},"gate":{"requireOfficialBuild":true}}"#;
const GATE_WARNS: &str = r#"{"signing":{"mode":"git","emailDomain":"example.org"}}"#;

fn visible_comment(body: &str) -> &str {
    body.split_once("<details><summary>Disclosures</summary>")
        .map_or(body, |(visible, _)| visible)
}

#[test]
fn local_builds_of_listed_builders_go_to_disclosures() {
    // A listed builder's local build is allowed even where release builds are required, and
    // its line appears only in the folded disclosures.
    let mut f = Fixture::new(GATE_REQUIRES_RELEASE);
    f.comments.verified_committer = Some("Builder-Login".into());
    f.chain(None, None, true);
    let report = f.report_builders(Mode::Enforce, Some("['builder-login']"));
    assert_eq!(report.verdict, Verdict::Pass, "{}", report.text);
    assert!(
        report.text.contains("Producer disclosure"),
        "{}",
        report.text
    );
    let body = f.comments.body();
    let (visible, folded) = body
        .split_once("<details><summary>Disclosures</summary>")
        .expect("folded disclosures");
    assert!(!visible.contains("Producer disclosure"), "{body}");
    assert!(folded.contains("Producer disclosure"), "{body}");
    assert!(folded.contains("</details>"), "{body}");

    // A comma list matches too and logins compare case-insensitively.
    let mut comma = Fixture::new(GATE_WARNS);
    comma.comments.verified_committer = Some("builder-login".into());
    comma.chain(None, None, true);
    let report = comma.report_builders(Mode::Enforce, Some("other, Builder-Login"));
    assert_eq!(report.verdict, Verdict::Pass, "{}", report.text);
    assert!(
        report.text.contains("Producer disclosure"),
        "{}",
        report.text
    );

    // Another login keeps the visible warning.
    let mut other = Fixture::new(GATE_WARNS);
    other.comments.verified_committer = Some("someone-else".into());
    other.chain(None, None, true);
    let report = other.report_builders(Mode::Enforce, Some("['builder-login']"));
    assert_eq!(report.verdict, Verdict::Pass, "{}", report.text);
    assert!(
        report.text.contains("Producer disclosure"),
        "{}",
        report.text
    );
    let body = other.comments.body();
    assert!(
        visible_comment(&body).contains("Producer disclosure"),
        "{body}"
    );
    assert!(
        !body.contains("<details><summary>Disclosures</summary>"),
        "{body}"
    );

    // Unsigned and unverified statements never count as a listed builder's.
    for (signed, committer) in [(false, Some("builder-login".to_owned())), (true, None)] {
        let mut f = Fixture::new(GATE_REQUIRES_RELEASE);
        f.comments.verified_committer = committer;
        f.chain(None, None, signed);
        let report = f.report_builders(Mode::Enforce, Some("['builder-login']"));
        assert_eq!(report.verdict, Verdict::Fail, "{}", report.text);
        assert!(
            !f.comments
                .body()
                .contains("<details><summary>Disclosures</summary>"),
            "{}",
            f.comments.body()
        );
    }

    // A delegated run-key signature never counts as a listed builder's.
    if let Some((report, body)) =
        crate::gate::delegated_builder_report("builder-login", "['builder-login']")
    {
        assert_eq!(report.verdict, Verdict::Fail, "{}", report.text);
        assert!(
            report.text.contains("gate.requireOfficialBuild"),
            "{}",
            report.text
        );
        assert!(
            !body.contains("<details><summary>Disclosures</summary>"),
            "{body}"
        );
        assert!(
            visible_comment(&body).contains("An unofficial adlc-next build wrote statements"),
            "{body}"
        );
    }

    // A value that does not parse lists no builder and adds one visible warning naming the
    // variable.
    let mut invalid = Fixture::new(GATE_WARNS);
    invalid.comments.verified_committer = Some("builder-login".into());
    invalid.chain(None, None, true);
    let report = invalid.report_builders(Mode::Enforce, Some("not a login!"));
    assert_eq!(report.verdict, Verdict::Pass, "{}", report.text);
    assert_eq!(
        report.text.matches("ADLC_BUILDERS is not a list").count(),
        1,
        "{}",
        report.text
    );
    assert!(
        visible_comment(&invalid.comments.body()).contains("ADLC_BUILDERS"),
        "{}",
        invalid.comments.body()
    );
}

#[test]
fn listed_builders_pass_where_release_builds_are_required() {
    let fixture = || {
        let mut f = Fixture::new(GATE_REQUIRES_RELEASE);
        f.comments.verified_committer = Some("builder-login".into());
        f.chain(None, None, true);
        f
    };

    // Without ADLC_BUILDERS the same local build fails in enforce mode.
    let unlisted = fixture();
    let report = unlisted.report(Mode::Enforce);
    assert_eq!(report.verdict, Verdict::Fail, "{}", report.text);
    assert!(
        report.text.contains("gate.requireOfficialBuild"),
        "{}",
        report.text
    );

    // A listed builder's local build passes with the disclosure folded.
    let listed = fixture();
    let report = listed.report_builders(Mode::Enforce, Some("['builder-login']"));
    assert_eq!(report.verdict, Verdict::Pass, "{}", report.text);
    let body = listed.comments.body();
    let (visible, folded) = body
        .split_once("<details><summary>Disclosures</summary>")
        .expect("folded disclosures");
    assert!(!visible.contains("Producer disclosure"), "{body}");
    assert!(folded.contains("Producer disclosure"), "{body}");

    // A version below gate.minToolVersion keeps today's rule and fails.
    let mut old = Fixture::new(
        r#"{"signing":{"mode":"git","emailDomain":"example.org"},"gate":{"requireOfficialBuild":true,"minToolVersion":"9.0.0"}}"#,
    );
    old.comments.verified_committer = Some("builder-login".into());
    old.chain(None, None, true);
    let report = old.report_builders(Mode::Enforce, Some("['builder-login']"));
    assert_eq!(report.verdict, Verdict::Fail, "{}", report.text);
    assert!(
        report.text.contains("below gate.minToolVersion"),
        "{}",
        report.text
    );
}
