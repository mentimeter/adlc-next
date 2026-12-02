//! Without a judge, `outside-dependency` comes from the code facts in scope (contract §5).
use adlc_signals::{
    RepoRules, ScopeFacts, SignalId, Source, request_paths, request_rules, retract, without_judge,
};

fn outside(request: &str, scope: &ScopeFacts) -> Option<adlc_signals::Signal> {
    let mut outcome = request_rules(request, &RepoRules::default());
    assert!(
        outcome
            .undecided
            .iter()
            .any(|u| u.id == SignalId::OutsideDependency),
        "the request must hold a weak word"
    );
    let left_out = without_judge(request, &mut outcome, scope);
    let facts = matches!(scope, ScopeFacts::Read(files) if !files.is_empty());
    assert_eq!(
        outcome
            .undecided
            .iter()
            .any(|u| u.id == SignalId::OutsideDependency),
        !facts,
        "code facts settle outside-dependency; without them the missing judgment adds it"
    );
    assert!(
        outcome
            .undecided
            .iter()
            .any(|u| u.id == SignalId::BehaviorChange),
        "behavior-change stays the conservative default"
    );
    let signal = outcome
        .raised
        .into_iter()
        .find(|s| s.id == SignalId::OutsideDependency);
    assert_eq!(
        left_out.is_some(),
        signal.is_none(),
        "a reason is recorded exactly when the signal is left out"
    );
    signal
}

fn read(files: &[(&str, &str)]) -> ScopeFacts {
    ScopeFacts::Read(
        files
            .iter()
            .map(|(path, text)| (path.to_string(), text.to_string()))
            .collect(),
    )
}

#[test]
fn a_left_out_signal_records_why() {
    let request = "Sort the list in src/ and web/";
    let mut outcome = request_rules(request, &RepoRules::default());
    let scope = read(&[("src/a.rs", "fn a() {}\n"), ("web/b.js", "let b = 1;\n")]);
    assert_eq!(
        without_judge(request, &mut outcome, &scope).as_deref(),
        Some("no judge: scope read (2 files), no outside dependency found.")
    );
}

#[test]
fn local_code_in_scope_leaves_the_signal_out() {
    let scope = read(&[("src/list.rs", "pub fn rows() -> Vec<u8> { vec![] }\n")]);
    assert_eq!(outside("Sort the list in src/list.rs", &scope), None);
}

#[test]
fn a_network_client_in_scope_raises_the_signal_as_a_rule() {
    let scope = read(&[
        ("src/list.rs", "fn rows() {}\n"),
        ("web/list.js", "const rows = await fetch(url);\n"),
    ]);
    let signal = outside("Sort the list in src/ and web/", &scope).expect("raised");
    assert_eq!(signal.from, Source::Request);
    assert_eq!(
        signal.reason,
        "no judge: web/list.js names an outside dependency."
    );
    assert!(
        !retract::from_judgment(&signal),
        "a code fact is a rule, so the planner cannot retract it"
    );
}

#[test]
fn a_manifest_that_declares_a_client_raises_the_signal() {
    let scope = read(&[("Cargo.toml", "[dependencies]\nreqwest = \"0.12\"\n")]);
    let signal = outside("Sync the records in Cargo.toml", &scope).expect("raised");
    assert!(signal.reason.contains("Cargo.toml"), "{}", signal.reason);
}

#[test]
fn an_empty_scope_fails_closed_and_the_planner_can_still_retract() {
    let signal = outside("Show an empty list", &read(&[])).expect("added");
    assert!(
        signal
            .reason
            .starts_with("judge not configured (unavailable);")
    );
    assert!(
        signal.reason.contains("no file in scope"),
        "{}",
        signal.reason
    );
    assert!(retract::from_judgment(&signal));
}

#[test]
fn an_unreadable_scope_fails_closed_and_records_the_cause() {
    let scope = ScopeFacts::Unreadable("src/list.rs: permission denied\n".into());
    let signal = outside("Sort the list in src/list.rs", &scope).expect("added");
    assert_eq!(
        signal.reason,
        "judge not configured (unavailable); cannot read the scope (src/list.rs: permission denied); add conservatively"
    );
    assert!(retract::from_judgment(&signal));
}

#[test]
fn a_strong_word_still_raises_the_signal_whatever_the_scope() {
    let request = "Cache the list in src/list.rs";
    let mut outcome = request_rules(request, &RepoRules::default());
    without_judge(
        request,
        &mut outcome,
        &read(&[("src/list.rs", "fn a() {}\n")]),
    );
    let raised: Vec<_> = outcome
        .raised
        .iter()
        .filter(|s| s.id == SignalId::OutsideDependency)
        .collect();
    assert_eq!(raised.len(), 1);
    assert!(
        raised[0]
            .reason
            .contains("request names an outside dependency")
    );
}

#[test]
fn without_a_weak_word_the_scope_adds_nothing() {
    let request = "Rename a variable in web/list.js";
    let mut outcome = request_rules(request, &RepoRules::default());
    without_judge(
        request,
        &mut outcome,
        &read(&[("web/list.js", "fetch(url);\n")]),
    );
    assert!(
        outcome
            .raised
            .iter()
            .all(|s| s.id != SignalId::OutsideDependency)
    );
}

#[test]
fn request_paths_are_relative_named_paths_without_repeats() {
    let text = "Sort the list in `src/list.rs`, then ./web/list.js and src/list.rs.\n\
                See https://example.com/a.b, /etc/passwd, ../up.rs, a//b.rs and .adlc/changes/r1/ticket.json. Docs: docs/";
    assert_eq!(
        request_paths(text),
        vec!["src/list.rs", "web/list.js", "docs"]
    );
}
