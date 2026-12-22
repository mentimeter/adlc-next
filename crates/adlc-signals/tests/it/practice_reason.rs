//! The reason of a practice signal names the paths of every scan of the run (contract §5,
//! "Practice signals").
use adlc_signals::{PracticeSignal, SignalSet, Source};

fn raise(set: &mut SignalSet, from: Source, reason: &str) {
    set.merge_practice([PracticeSignal::new("repository/sample/proof", from, reason).unwrap()]);
}

fn reason(set: &SignalSet) -> String {
    set.practices().next().unwrap().reason.clone()
}

#[test]
fn each_scan_adds_its_part_and_a_repeated_scan_replaces_its_own() {
    let mut set = SignalSet::default();
    let request = "The request names `src/a.ts`, which matches `when.paths` `src/**`.";
    let spec = "The spec names `src/b.ts`, which matches `when.paths` `src/**`.";
    let diff = "The build changed `src/c.ts`, which matches `when.paths` `src/**`.";
    let newer_diff = "The build changed `src/d.ts`, which matches `when.paths` `src/**`. A changed line of `lib/x.ts` matches `when.changedLines` `tool`.";
    // (the scan that raises the signal, its reason, the reason that the signal then has)
    let rows: Vec<(Source, &str, String)> = vec![
        (Source::Request, request, request.to_owned()),
        (Source::Request, spec, format!("{request} {spec}")),
        (Source::Diff, diff, format!("{request} {spec} {diff}")),
        // The same scan again, a later round: its part is the new one.
        (
            Source::Diff,
            newer_diff,
            format!("{request} {spec} {newer_diff}"),
        ),
        // The same reason again changes nothing.
        (
            Source::Diff,
            newer_diff,
            format!("{request} {spec} {newer_diff}"),
        ),
    ];
    for (from, text, expected) in rows {
        raise(&mut set, from, text);
        assert_eq!(reason(&set), expected);
    }
    assert_eq!(set.practices().count(), 1);
}

#[test]
fn a_reason_that_the_chain_kept_is_not_a_scan() {
    let mut set = SignalSet::default();
    let diff = "The build changed `src/c.ts`, which matches `when.paths` `src/**`.";
    raise(&mut set, Source::Diff, diff);
    raise(&mut set, Source::Chain, "kept from the statement chain");
    assert_eq!(reason(&set), diff);
}
