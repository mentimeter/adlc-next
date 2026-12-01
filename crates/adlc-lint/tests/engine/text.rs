use super::support::*;
use adlc_lint::{Limits, Linter};
use serde_json::json;
use std::collections::BTreeSet;

#[test]
fn line_patterns_arrays_and_multiline_groups() {
    assert_eq!(
        lines(&run(
            vec![rule(json!({"pattern":"hit"}))],
            "miss\nhit",
            false
        )),
        vec![2]
    );
    assert_eq!(
        lines(&run(
            vec![rule(json!({"pattern":["hit", "other"]}))],
            "hit\nother",
            false
        )),
        vec![1, 2]
    );
    assert_eq!(
        lines(&run(
            vec![rule(
                json!({"pattern":"^start:\\n +(?P<finding>hit)","multiline":true})
            )],
            "start:\n  hit",
            false
        )),
        vec![2]
    );
}

#[test]
fn crlf_line_endings_work_for_line_and_multiline_patterns() {
    for multiline in [false, true] {
        let r = rule(json!({"pattern":"hit$", "multiline":multiline}));
        assert_eq!(lines(&run(vec![r], "hit\r\nhit", false)), vec![1, 2]);
    }
}

#[test]
fn line_patterns_can_match_a_lone_carriage_return() {
    let r = rule(json!({"pattern":"a..$"}));
    assert_eq!(lines(&run(vec![r], "a\rx", false)), vec![1]);
}

#[test]
fn crlf_block_headers_and_line_exclusions_trim_carriage_returns() {
    let r = rule(json!({"pattern":"hit$", "block":"^run:$", "unlessLine":"allowed$"}));
    assert_eq!(
        lines(&run(
            vec![r],
            "run:\r\n  allowed hit\r\n  hit\r\nnext: hit",
            false
        )),
        vec![2, 3]
    );
    let r = rule(json!({"pattern":"hit", "unlessLine":"allowed$"}));
    assert!(run(vec![r], "hit allowed\r\n", false).findings.is_empty());
}

#[test]
fn overlapping_patterns_report_each_start_byte_once() {
    let r = rule(json!({"pattern":["hit", "h.t"]}));
    assert_eq!(lines(&run(vec![r], "hit", false)), vec![1]);
}

#[test]
fn nested_blocks_report_each_start_byte_once() {
    let r = rule(json!({"pattern":"hit", "block":"^\\s*run:"}));
    assert_eq!(lines(&run(vec![r], "run: |\n  run: hit", false)), vec![2]);
}

#[test]
fn blocks_include_header_tail_and_deeper_lines_not_siblings() {
    let r = rule(json!({"pattern":"hit", "block":"^\\s*run:"}));
    assert_eq!(
        lines(&run(
            vec![r],
            "run: hit\nrun: |\n  hit\n\n  hit\nnext: hit",
            false
        )),
        vec![1, 3, 5]
    );
}

#[test]
fn list_item_block_ends_before_a_sibling_key() {
    let r = rule(json!({"pattern":"hit", "block":"^\\s*(-\\s+)?run:"}));
    assert_eq!(
        lines(&run(
            vec![r],
            "- run: |\n    hit\n  env: hit\n- run: hit",
            false
        )),
        vec![2, 4]
    );
}

#[test]
fn block_patterns_keep_line_semantics_and_arrays_allow_group_reordering() {
    let r = rule(json!({"pattern":"^ *hit$", "block":"^run:"}));
    assert_eq!(
        lines(&run(vec![r], "run: |\n  hit\nnext: hit", false)),
        vec![2]
    );
    let r = rule(json!({"pattern":["(?P<value>a)(?P<finding>b)","(?P<finding>x)(?P<value>y)"]}));
    assert_eq!(lines(&run(vec![r], "ab\nxy", false)), vec![1, 2]);
}

#[test]
fn exclusions() {
    let r = rule(json!({"pattern":"hit", "unlessLine":"allowed"}));
    assert_eq!(lines(&run(vec![r], "hit allowed\nhit", false)), vec![2]);
    let r = rule(json!({"pattern":"hit", "unlessFile":"allowed"}));
    assert!(run(vec![r], "hit\nallowed", false).findings.is_empty());
}

#[test]
fn text_rules_inspect_non_utf8_bytes() {
    let d = doc(vec![rule(json!({"pattern":"(?-u:\\xFF)"}))], false);
    let mut i = input("");
    i.bytes = vec![255];
    assert_eq!(lines(&lint(vec![d], i, &Limits::default())), vec![1]);
}

#[test]
fn each_value_condition() {
    for (condition, yes, no) in [
        (json!({"minLength":5}), "abcdef", "abc"),
        (json!({"minEntropy":2.5}), "abcdefgh", "aaaaaaaa"),
        (json!({"minLength":3}), "ééé", "éé"),
        (json!({"minEntropy":0.5}), "éö", "éé"),
        (json!({"letterAndDigit":true}), "abc123", "abcdef"),
        (json!({"notMatch":"^placeholder$"}), "actual", "placeholder"),
    ] {
        let mut value = json!({"capture":"value"});
        value
            .as_object_mut()
            .unwrap()
            .extend(condition.as_object().unwrap().clone());
        let r = rule(json!({"pattern":"=(?P<value>\\w+)", "value":value}));
        assert_eq!(
            run(vec![r.clone()], &format!("={yes}"), false)
                .findings
                .len(),
            1
        );
        assert!(run(vec![r], &format!("={no}"), false).findings.is_empty());
    }
}

#[test]
fn unless_same_drops_only_equal_values_in_matching_places() {
    let r = rule(json!({
        "pattern":"(?P<user>\\w*):(?P<value>\\w+)@(?P<host>\\w*)",
        "value":{"capture":"value","unlessSame":{"capture":"user","where":"host","match":"^local$"}}
    }));
    for (text, found) in [
        ("a:a@local", 0),
        ("a:b@local", 1),
        ("a:a@remote", 1),
        (":a@local", 1),
    ] {
        assert_eq!(
            run(vec![r.clone()], text, false).findings.len(),
            found,
            "{text}"
        );
    }
    for missing in ["capture", "where"] {
        let mut same = json!({"capture":"user","where":"host","match":"x"});
        same[missing] = json!("absent");
        let r = rule(json!({
            "pattern":"(?P<user>\\w*):(?P<value>\\w+)@(?P<host>\\w*)",
            "value":{"capture":"value","unlessSame":same}
        }));
        assert!(
            Linter::load(vec![doc(vec![r], false)]).is_err(),
            "{missing}"
        );
    }
}

#[test]
fn file_name_counts_on_any_changed_line() {
    let d = doc(vec![rule(json!({"fileName":true}))], false);
    let mut i = input("one\ntwo");
    i.changed = Some(BTreeSet::new());
    assert!(
        lint(vec![d.clone()], i.clone(), &Limits::default())
            .findings
            .is_empty()
    );
    i.changed = Some([2].into());
    assert_eq!(
        lines(&lint(vec![d.clone()], i.clone(), &Limits::default())),
        vec![1]
    );
    i.changed = Some([1].into());
    assert_eq!(
        lines(&lint(vec![d.clone()], i.clone(), &Limits::default())),
        vec![1]
    );
    i.changed = None;
    assert_eq!(lines(&lint(vec![d], i, &Limits::default())), vec![1]);
}

#[test]
fn doc_and_rule_files_excludes_and_test_modes() {
    for (extra, path, test, expected) in [
        (json!({"files":["src/**"]}), "other/a", false, 0),
        (json!({"exclude":["src/**"]}), "src/a", false, 0),
        (json!({"tests":"skip"}), "src/a", true, 0),
        (json!({"tests":"only"}), "src/a", false, 0),
        (json!({"tests":"only"}), "src/a", true, 1),
        (json!({"tests":"include"}), "src/a", true, 1),
    ] {
        let mut r = rule(json!({"pattern":"hit"}));
        r.as_object_mut()
            .unwrap()
            .extend(extra.as_object().unwrap().clone());
        let mut i = input("hit");
        i.path = path.into();
        i.test = test;
        assert_eq!(
            lint(vec![doc(vec![r], false)], i, &Limits::default())
                .findings
                .len(),
            expected
        );
    }
    let mut d = doc(vec![rule(json!({"pattern":"hit"}))], false);
    d.files = vec!["other/**".into()];
    assert!(
        lint(vec![d], input("hit"), &Limits::default())
            .findings
            .is_empty()
    );
}
