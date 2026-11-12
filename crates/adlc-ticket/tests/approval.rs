use adlc_ticket::{
    approval::{self, Covered},
    spec,
    ticket::Decision,
};
const SPEC: &str = include_str!("fixtures/specs/good.md");
fn decisions() -> Vec<Decision> {
    vec![Decision {
        id: "D1".into(),
        question: "Format?".into(),
        answer: "CSV".into(),
        by: "owner".into(),
        spec_section: Some("Behavior".into()),
        no_change: false,
    }]
}
fn covered(text: &str) -> Covered {
    approval::covered(&spec::parse(text).unwrap(), &decisions())
}
#[test]
fn uncovered_edits_keep_hash() {
    for (old, new) in [
        ("# Export rows", "# Save rows"),
        ("Keep exported rows readable.", "New intent."),
        ("Use plain text.", "New behavior."),
        ("cargo test", "cargo check"),
    ] {
        assert_eq!(
            covered(SPEC).hash(),
            covered(&SPEC.replace(old, new)).hash()
        );
    }
}
#[test]
fn covered_edits_change_hash() {
    let before = covered(SPEC);
    assert_ne!(
        before.hash(),
        covered(&SPEC.replace("Rows are exported.", "Rows are saved.")).hash()
    );
    assert_ne!(
        before.hash(),
        covered(&SPEC.replace("Remote storage.", "Local storage.")).hash()
    );
    let mut changed = before.clone();
    changed.decisions[0].1 = "TSV".into();
    assert_ne!(before.hash(), changed.hash());
}
#[test]
fn line_endings_do_not_change_hash() {
    let lf = SPEC.replace("\r\n", "\n");
    assert_eq!(
        covered(&lf).hash(),
        covered(&lf.replace('\n', "  \r\n")).hash()
    );
}
#[test]
fn hash_is_pinned() {
    let value = Covered {
        done_when: "Rows work.".into(),
        out_of_scope: "".into(),
        decisions: vec![("D1".into(), "CSV".into())],
    };
    assert_eq!(
        value.hash(),
        "sha256:0236a312911e61eedbc6e29ec5cb6ec25e4243ad5d5bdd63135fac0c34405111"
    );
}
#[test]
fn diff_shows_only_the_changed_section() {
    let text = approval::diff(
        &covered(SPEC),
        &covered(&SPEC.replace("Rows are exported.", "Rows are saved.")),
    );
    assert!(text.contains("## Done when"), "{text}");
    assert!(text.contains("- Rows are exported."), "{text}");
    assert!(text.contains("+ Rows are saved."), "{text}");
    for excluded in [
        "Remote storage.",
        "Keep exported rows readable.",
        "Use plain text.",
        "CSV",
    ] {
        assert!(!text.contains(excluded), "{text}");
    }
}
