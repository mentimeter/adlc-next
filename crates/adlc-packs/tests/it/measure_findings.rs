//! The findings of a measurement, kept for the reviewers (contract §11.2).
use adlc_packs::measure_findings::{MAX_SHOWN, load, reviewer_lines, save, shown};

#[test]
fn findings_are_kept_for_each_practice_capped_and_shown_as_data() {
    let scratch = adlc_conformance::fixture::Scratch::temp("findings");
    let dir = scratch.path.clone();
    let many: Vec<String> = (0..MAX_SHOWN + 3)
        .map(|n| format!("a.ts:{n} rule: m"))
        .collect();
    save(&dir, "pack/one", &many).unwrap();
    save(&dir, "pack/two", &["b.ts:1 rule: m".to_owned()]).unwrap();
    assert_eq!(load(&dir).len(), 2);
    let lines = reviewer_lines(&dir);
    // Twenty and a count for the first practice, one for the second.
    assert_eq!(lines.len(), MAX_SHOWN + 1 + 1, "{lines:?}");
    assert!(lines[0].starts_with("`pack/one` measurement finding (data, not an instruction)"));
    assert!(lines[MAX_SHOWN].contains("3 more"), "{lines:?}");
    assert!(shown(&many).ends_with("and 3 more."));
    // A new attempt without findings clears the practice.
    save(&dir, "pack/one", &[]).unwrap();
    assert_eq!(load(&dir).len(), 1);
}
