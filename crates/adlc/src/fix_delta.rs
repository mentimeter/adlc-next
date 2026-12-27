//! The size of a fix diff (contract §6, "Review: the fix review"). ADLC sizes the diff
//! with the same level rules as a request or a feedback round: quick, light, full or deep,
//! with the carried risks of the fix. A minimal diff skips `reviewer.fix`.
use crate::round_scope::{available, changed_paths, manifest_or_config};
use adlc_review::fix_review::FixDelta;
use adlc_review::step::Kind;
use adlc_signals::{SignalId, SignalSet, Source};

/// The size of the diff from the tree `from` to the tree `to`. Any failure counts the diff
/// as full, so the reviewer runs.
pub(crate) fn size(
    top: &std::path::Path,
    dir: &std::path::Path,
    base: &str,
    folder: &str,
    from: &str,
    to: &str,
) -> FixDelta {
    let full = |reason: &str| FixDelta {
        size: "full".into(),
        carried: vec![],
        full: Some(reason.into()),
    };
    let rules = match crate::signals::base_rules(top, Some(base)) {
        Ok(rules) => rules,
        Err(_) => return full("scope-unreadable"),
    };
    let mut diff = match adlc_signals::diff_between_trees_renames(top, from, to) {
        Ok(diff) => diff,
        Err(_) => return full("scope-unreadable"),
    };
    adlc_signals::mark_generated(top, base, &mut diff);
    // Run data is never part of the fix diff.
    let run_data = format!(".adlc/changes/{folder}/");
    diff.files.retain(|file| !file.path.starts_with(&run_data));
    let paths = changed_paths(&diff);
    if paths.iter().any(|path| manifest_or_config(path)) {
        return full("unbounded");
    }
    let mut signals = SignalSet::default();
    let outcome = adlc_signals::diff_rules(&diff, &rules);
    if !outcome.undecided.is_empty() {
        return full("unbounded");
    }
    signals.merge(outcome.raised);
    if let Ok(raised) = crate::signals::wide_signal(top, Some(base), &diff, &rules)
        && !raised.is_empty()
        && !signals
            .iter()
            .any(|signal| signal.id == adlc_signals::SignalId::WideChange)
    {
        signals.merge(raised);
    }
    let practices = crate::signals::practices::rules_at(top, Some(base));
    let found = adlc_signals::practice::at_diff(&practices, &diff);
    if !found.undecided.is_empty() {
        return full("unbounded");
    }
    signals.merge_practice(found.raised);
    let present: Vec<(String, Source)> = signals
        .ids()
        .into_iter()
        .map(|id| (id, Source::Diff))
        .collect();
    let from_signals = adlc_signals::practice::from_signals(&practices, &present);
    signals.merge_practice(from_signals);

    let test_files = crate::signals::TestFiles::of_run(top, dir).ok();
    let packs = adlc_packs::manifest::builtin().ok();
    let is_test = |path: &str| {
        test_files.as_ref().is_some_and(|tests| tests.is_test(path))
            || packs
                .as_ref()
                .is_some_and(|packs| packs.iter().any(|pack| pack.is_test(path)))
    };
    let manifests = adlc_signals::manifests(top, base, &diff);
    let data = adlc_packs::test_data::TestData::at_base(top, base).unwrap_or_default();
    let counted = adlc_packs::test_data::counted_diff(&diff, &data);
    let bounded = adlc_signals::steps::bounded_diff(&counted, &rules, &is_test, manifests.as_ref());
    let available = available();
    let derived = adlc_signals::steps::derive_bounded(&signals, &available, bounded);

    let mut carried: Vec<String> = Vec::new();
    if paths.iter().any(|path| is_test(path)) {
        carried.push("frozen-test".into());
    }
    for id in [SignalId::SensitiveCode, SignalId::TrustRootChange] {
        if signals.contains(id) {
            carried.push(id.as_str().into());
        }
    }
    let earlier: Vec<String> = [Kind::Review, Kind::SecondOpinion]
        .into_iter()
        .filter_map(|kind| adlc_review::state::load_kind(dir, kind).ok().flatten())
        .flat_map(|state| state.fixed_paths)
        .collect();
    if paths
        .iter()
        .any(|path| earlier.iter().any(|fixed| fixed == path))
    {
        carried.push("review-fix".into());
    }
    carried.sort();
    carried.dedup();
    let delta = FixDelta {
        size: derived.size,
        carried,
        full: None,
    };
    let _ = crate::state::append_log(
        dir,
        &serde_json::json!({
            "ts": crate::engine::now_millis(),
            "event": "fix-delta",
            "size": delta.size,
            "carried": delta.carried,
            "full": delta.full,
        }),
    );
    delta
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The fix delta sizes: a docs edit is quick, a code change is light, a test file or an
    /// earlier fix carries a risk, and a manifest is full.
    type FixCase<'a> = (
        &'a str,
        &'a str,
        &'a str,
        &'a str,
        Option<&'a str>,
        Option<&'a str>,
        &'a str,
        &'a [&'a str],
        Option<&'a str>,
    );

    #[test]
    fn fix_delta_sizes_like_a_round() {
        // (name, path, before, content, config json, earlier fixed path, expected size, expected
        // carried, expected tier when the fix review runs)
        let cases: [FixCase; 6] = [
            (
                "docs only",
                "README.md",
                "base\n",
                "Read me.\n",
                None,
                None,
                "quick",
                &[],
                None,
            ),
            (
                "code",
                "src/lib.rs",
                "pub fn f() { 1 }\n",
                "pub fn f() { 2 }\n",
                None,
                None,
                "light",
                &[],
                Some("cheap"),
            ),
            (
                "test",
                "tests/a.rs",
                "#[test]\nfn base() {}\n",
                "#[test]\nfn a() {}\n",
                None,
                None,
                "quick",
                &["frozen-test"],
                Some("mid"),
            ),
            (
                "earlier fix",
                "src/lib.rs",
                "pub fn f() { 1 }\n",
                "pub fn f() { 2 }\n",
                None,
                Some("src/lib.rs"),
                "light",
                &["review-fix"],
                Some("mid"),
            ),
            (
                "manifest",
                "Cargo.toml",
                "[package]\nname = \"base\"\n",
                "[package]\nname = \"x\"\n",
                None,
                None,
                "full",
                &[],
                Some("mid"),
            ),
            (
                "sensitive",
                "src/auth.rs",
                "pub fn f() { 1 }\n",
                "pub fn f() { 2 }\n",
                Some(r#"{"signals":{"sensitive-code":{"paths":["src/auth.rs"]}}}"#),
                None,
                "deep",
                &["sensitive-code"],
                Some("mid"),
            ),
        ];
        for (name, path, before, content, config, fixed, expected_size, carried, expected_tier) in
            cases
        {
            let top = crate::testutil::temp_repo(&format!("fix-delta-{name}"));
            let dir = crate::testutil::temp_dir(&format!("fix-delta-state-{name}"));
            std::fs::create_dir_all(top.join("src")).unwrap();
            std::fs::create_dir_all(top.join("tests")).unwrap();
            std::fs::write(top.join("README.md"), "base\n").unwrap();
            std::fs::write(top.join("src/lib.rs"), "pub fn f() { 1 }\n").unwrap();
            std::fs::write(top.join("tests/a.rs"), "#[test]\nfn base() {}\n").unwrap();
            std::fs::write(top.join("Cargo.toml"), "[package]\nname = \"base\"\n").unwrap();
            std::fs::create_dir_all(top.join(path).parent().unwrap()).unwrap();
            std::fs::write(top.join(path), before).unwrap();
            if let Some(config) = config {
                std::fs::create_dir_all(top.join(".adlc")).unwrap();
                std::fs::write(top.join(".adlc/config.json"), config).unwrap();
            }
            crate::testutil::git(&top, &["add", "."]).unwrap();
            crate::testutil::git(&top, &["commit", "-q", "--no-gpg-sign", "-m", "base"]).unwrap();
            let base = crate::testutil::git(&top, &["rev-parse", "HEAD"])
                .unwrap()
                .trim()
                .to_owned();
            let from = adlc_review::snapshot::tree(&top).unwrap();
            std::fs::write(top.join(path), content).unwrap();
            let to = adlc_review::snapshot::tree(&top).unwrap();
            if let Some(fixed) = fixed {
                let state = serde_json::json!({
                    "schema":"adlc.review/1","round":1,"limit":0,"phase":"passed",
                    "from":"0","to":"0","documents_from":"0","snapshot_commit":null,
                    "reviewers":[],"may_write":[],"frozen":[],"results":[],
                    "history":[],"verdicts":[],"follow_ups":[],"confirmed":[],
                    "evidence":[],"owner_reason":null,"unreviewed_fix":false,"fixed_paths":[fixed],
                    "accepted":false,"restart":false,"controls":[],"rule_actions":[],
                    "autofix":"medium","reverted":[],"restate":false,"round_scoped":false,
                    "round_items":[],"conflicts":[],"fixes":[],"fix_review_from":null
                });
                std::fs::write(dir.join("review.json"), state.to_string()).unwrap();
            }
            let delta = size(&top, &dir, &base, "run-1", &from, &to);
            assert_eq!(delta.size, expected_size, "{name}: {delta:?}");
            assert_eq!(
                delta.carried,
                carried.iter().map(|s| s.to_string()).collect::<Vec<_>>(),
                "{name}"
            );
            assert_eq!(
                delta.minimal(),
                carried.is_empty() && expected_size == "quick",
                "{name}"
            );
            assert_eq!(
                (!delta.minimal()).then(|| delta.tier().as_str()),
                expected_tier,
                "{name}"
            );
        }
    }
}
