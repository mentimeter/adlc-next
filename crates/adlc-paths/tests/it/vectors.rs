//! The conformance vectors of the path rules, run against the library itself.
//! The binary is checked by `adlc-conformance`; this checks the code that the
//! binary will call, on every `cargo test`.

use adlc_conformance::fixture::{materialise_paths, needs_symlinks};
use adlc_conformance::vectors::{self, Case};
use adlc_paths::conformance::{glob_reply, tool_before_reply};
use serde_json::{Map, Value, json};
use std::time::{Duration, Instant};

const FULL_ENV: &str = "ADLC_EXHAUSTIVE_FULL";

/// Whether the run uses the full exhaustive glob bound. Every other value, including no value,
/// is the small one.
fn full_bound() -> bool {
    std::env::var(FULL_ENV).is_ok_and(|value| value == "1")
}

fn cases(file: &str) -> Vec<Case> {
    vectors::load(file).unwrap_or_else(|e| panic!("{e}"))
}

/// The vector's fields minus the ones that only describe it or hold the
/// expected answer: the input the binary gets.
fn input_of(case: &Case, drop: &[&str]) -> Value {
    let mut object: Map<String, Value> = case.value.as_object().cloned().unwrap_or_default();
    for key in ["section", "issue", "note"].iter().chain(drop) {
        object.remove(*key);
    }
    Value::Object(object)
}

fn report(failures: Vec<String>, total: usize) {
    assert!(
        failures.is_empty(),
        "{} of {total} vectors failed:\n{}",
        failures.len(),
        failures.join("\n")
    );
}

#[test]
fn glob_vectors_pass() {
    let cases = cases("path-rules/glob.jsonl");
    let mut failures = Vec::new();
    for case in &cases {
        let reply = glob_reply(&input_of(case, &["match"]));
        if reply["id"].as_str() != Some(case.id()) {
            failures.push(format!("{}: wrong id in {reply}", case.at()));
        } else if reply["match"] != *case.get("match") {
            failures.push(format!(
                "{}: match should be {}. Reply: {reply}",
                case.at(),
                case.get("match")
            ));
        }
    }
    let exhaustive = self::cases("path-rules/glob-exhaustive.jsonl");
    let full = full_bound();
    for case in &exhaustive {
        failures.extend(exhaustive_glob_failures(case, full));
    }
    report(failures, cases.len() + exhaustive.len());
}

/// Every string over `alphabet` with 0 to `max` characters, the empty string first.
fn strings_up_to(alphabet: &str, max: usize) -> Vec<String> {
    let mut all = vec![String::new()];
    let mut last = vec![String::new()];
    for _ in 0..max {
        last = last
            .iter()
            .flat_map(|prefix| alphabet.chars().map(move |c| format!("{prefix}{c}")))
            .collect();
        all.extend(last.iter().cloned());
    }
    all
}

/// Runs one exhaustive glob vector: the core matcher, the reference matcher and the naive
/// matcher must agree on every pattern and path of the space, and the counts must be the pinned
/// ones. A count catches a change that makes all three matchers wrong in the same way.
///
/// The full bound runs in the nightly job (`ADLC_EXHAUSTIVE_FULL=1`). The small bound uses
/// `smallMaxPattern`, `smallMaxPath` and `expectSmall`, and runs on every push.
fn exhaustive_glob_failures(case: &Case, full: bool) -> Vec<String> {
    const MAX_SHOWN: usize = 20;
    let alphabet = case.str("alphabet");
    let length = |full_key: &str, small_key: &str| {
        let key = if full { full_key } else { small_key };
        case.get(key).as_u64().unwrap_or(0) as usize
    };
    let patterns = strings_up_to(alphabet, length("maxPattern", "smallMaxPattern"));
    let paths = strings_up_to(alphabet, length("maxPath", "smallMaxPath"));
    let mut failures = Vec::new();
    let mut mismatches = 0;
    let (mut pairs, mut matched) = (0u64, 0u64);
    for pattern in &patterns {
        for path in &paths {
            pairs += 1;
            let core = adlc_paths::glob::matches(pattern, path);
            let reference = adlc_conformance::glob::matches(pattern, path);
            let naive = adlc_conformance::glob::matches_naive(pattern, path);
            matched += u64::from(core);
            if core != reference || core != naive {
                mismatches += 1;
                if mismatches <= MAX_SHOWN {
                    failures.push(format!(
                        "{}: pattern {pattern:?}, path {path:?}: core {core}, reference {reference}, naive {naive}",
                        case.at()
                    ));
                }
            }
        }
    }
    if mismatches > MAX_SHOWN {
        failures.push(format!(
            "{}: {} more mismatches not shown",
            case.at(),
            mismatches - MAX_SHOWN
        ));
    }
    let expect = if full {
        case.get("expect")
    } else {
        case.get("expectSmall")
    };
    for (key, got) in [("pairs", pairs), ("matches", matched)] {
        if expect[key].as_u64() != Some(got) {
            failures.push(format!(
                "{}: {}.{key} is {}, but the space gives {got}",
                case.at(),
                if full { "expect" } else { "expectSmall" },
                expect[key]
            ));
        }
    }
    failures
}

#[test]
fn tool_before_vectors_pass() {
    let base = adlc_conformance::target_scratch!("tool-before");
    let cases = cases("path-rules/tool-before.jsonl");
    let mut failures = Vec::new();
    for case in &cases {
        if !cfg!(unix) && needs_symlinks(&case.value) {
            eprintln!(
                "skipped: {} needs Unix symlinks (fixture.symlinks)",
                case.id()
            );
            continue;
        }
        let mut input = input_of(case, &["expect"]);
        let _fixture =
            materialise_paths(&base, &mut input).unwrap_or_else(|e| panic!("{}: {e}", case.at()));
        let reply = tool_before_reply(&input);
        let expect = case.platform_expect();
        let want = expect["decision"].as_str().unwrap_or("");
        if reply["id"].as_str() != Some(case.id()) {
            failures.push(format!("{}: wrong id in {reply}", case.at()));
        } else if reply["decision"].as_str() != Some(want) {
            failures.push(format!(
                "{}: decision should be {want:?}. Reply: {reply}",
                case.at()
            ));
        } else if want == "deny" {
            for key in ["reason", "next"] {
                if reply[key].as_str().is_none_or(str::is_empty) {
                    failures.push(format!(
                        "{}: a denial needs a {key}. Reply: {reply}",
                        case.at()
                    ));
                }
            }
        }
        for (key, field) in [("reason", "reasonContains"), ("next", "nextContains")] {
            if let Some(expected) = expect[field].as_str()
                && !reply[key]
                    .as_str()
                    .is_some_and(|text| text.contains(expected))
            {
                failures.push(format!(
                    "{}: {key} should contain {expected:?}. Reply: {reply}",
                    case.at()
                ));
            }
        }
    }
    report(failures, cases.len());
}

#[test]
fn isolated_copy_check_vectors_name_the_protected_descendant() {
    let base = adlc_conformance::target_scratch!("isolated-copy");
    let mut matched = 0;
    for case in cases("path-rules/tool-before.jsonl") {
        if ![
            "tool-before.copy-hard-link-folder-protected-check",
            "tool-before.copy-hard-link-long-folder-protected-check",
            "tool-before.install-file-into-folder-protected-check",
            "tool-before.copy-into-folder-logical-cd-check",
        ]
        .contains(&case.id())
        {
            continue;
        }
        matched += 1;
        if !cfg!(unix) && needs_symlinks(&case.value) {
            eprintln!(
                "skipped: {} needs Unix symlinks (fixture.symlinks)",
                case.id()
            );
            continue;
        }
        let mut input = input_of(&case, &["expect"]);
        let fixture = materialise_paths(&base, &mut input).unwrap().unwrap();
        let root = fixture.path.canonicalize().unwrap().join("repo");
        input["context"]["root"] = json!(root.to_str().unwrap());
        let result = tool_before_reply(&input);
        assert_eq!(result["decision"], "deny", "{}: {result}", case.id());
        let reason = result["reason"].as_str().unwrap();
        assert!(
            reason.contains("tests/unit/fee_test.rs"),
            "{}: {result}",
            case.id()
        );
        if case.id().contains("hard-link") {
            assert!(reason.contains("may hold protected"), "{result}");
        } else {
            assert!(reason.contains("is protected"), "{result}");
        }
    }
    assert_eq!(matched, 4);
}

#[test]
fn file_copy_folder_vectors_name_the_protected_file_in_denials() {
    let base = adlc_conformance::target_scratch!("file-copy-folder");
    let mut matched = 0;
    for case in cases("path-rules/tool-before.jsonl") {
        if ![
            "tool-before.copy-file-into-folder-protected-denied",
            "tool-before.move-file-into-folder-protected-denied",
            "tool-before.copy-file-into-folder-option-denied",
            "tool-before.copy-file-into-folder-cd-denied",
            "tool-before.copy-file-into-folder-link-denied",
            "tool-before.copy-file-into-new-folder-earlier-denied",
        ]
        .contains(&case.id())
        {
            continue;
        }
        matched += 1;
        if !cfg!(unix) && needs_symlinks(&case.value) {
            eprintln!(
                "skipped: {} needs Unix symlinks (fixture.symlinks)",
                case.id()
            );
            continue;
        }
        let mut input = input_of(&case, &["expect"]);
        let fixture = materialise_paths(&base, &mut input).unwrap().unwrap();
        let root = fixture.path.canonicalize().unwrap().join("repo");
        input["context"]["root"] = json!(root.to_str().unwrap());
        let reply = tool_before_reply(&input);
        let protected = input["context"]["protected"][0].as_str().unwrap();
        assert_eq!(reply["decision"], "deny", "{}: {reply}", case.id());
        let reason = reply["reason"].as_str().unwrap();
        assert!(reason.contains(protected), "{}: {reply}", case.id());
        assert!(reason.contains("is protected"), "{}: {reply}", case.id());
        assert!(
            reply["next"].as_str().unwrap().contains("unchanged"),
            "{}: {reply}",
            case.id()
        );
    }
    assert_eq!(matched, 6);
}

#[test]
fn file_copy_folder_review_vectors_give_the_rule_specific_denial() {
    let base = adlc_conformance::target_scratch!("copy-folder-review");
    let mut matched = 0;
    for case in cases("path-rules/tool-before.jsonl") {
        if !case.id().starts_with("tool-before.copy-folder-review-") {
            continue;
        }
        matched += 1;
        let mut input = input_of(&case, &["expect"]);
        let fixture = materialise_paths(&base, &mut input).unwrap().unwrap();
        let root = fixture.path.canonicalize().unwrap().join("repo");
        input["context"]["root"] = json!(root.to_str().unwrap());
        let reply = tool_before_reply(&input);
        assert_eq!(
            reply["decision"],
            case.get("expect")["decision"],
            "{}: {reply}",
            case.id()
        );
        if case.get("expect")["decision"] != "deny" {
            continue;
        }
        let reason = reply["reason"].as_str().unwrap();
        let next = reply["next"].as_str().unwrap();
        if case.id() == "tool-before.copy-folder-review-earlier-rename-denied" {
            assert!(reason.contains("src/new.rs/other.rs"), "{reply}");
            assert!(next.contains("src/new.rs, src/a/other.rs"), "{reply}");
        } else if case.id() == "tool-before.copy-folder-review-leading-no-target-denied" {
            // `-T` names the folder itself, which holds a protected file.
            assert!(
                reason.contains("`tests/unit` holds protected"),
                "{}: {reply}",
                case.id()
            );
        } else {
            assert!(
                reason.contains("may hold protected"),
                "{}: {reply}",
                case.id()
            );
            assert!(reason.contains("tests/unit"), "{}: {reply}", case.id());
            assert!(next.contains("copy single files"), "{}: {reply}", case.id());
        }
    }
    assert_eq!(matched, 13);
}

#[test]
fn late_dash_folder_vectors_check_the_protected_subtree() {
    let base = adlc_conformance::target_scratch!("late-dash-folder");
    let mut matched = 0;
    for case in cases("path-rules/tool-before.jsonl") {
        if !case.id().starts_with("tool-before.copy-folder-dash-") {
            continue;
        }
        matched += 1;
        let mut input = input_of(&case, &["expect"]);
        let fixture = materialise_paths(&base, &mut input).unwrap().unwrap();
        let root = fixture.path.canonicalize().unwrap().join("repo");
        input["context"]["root"] = json!(root.to_str().unwrap());
        let reply = tool_before_reply(&input);
        assert_eq!(
            reply["decision"],
            case.get("expect")["decision"],
            "{}: {reply}",
            case.id()
        );
        if case.get("expect")["decision"] == "deny" {
            let folder = input["context"]["protected"][0]
                .as_str()
                .unwrap()
                .split('/')
                .next()
                .unwrap();
            let reason = reply["reason"].as_str().unwrap();
            assert!(reason.contains(folder), "{}: {reply}", case.id());
            if case.id() == "tool-before.copy-folder-dash-leading-no-target-denied" {
                // `-T` names the folder itself, which holds a protected file.
                assert!(reason.contains("holds protected"), "{}: {reply}", case.id());
                continue;
            }
            assert!(
                reason.contains("may hold protected"),
                "{}: {reply}",
                case.id()
            );
            assert!(
                reply["next"]
                    .as_str()
                    .unwrap()
                    .contains("copy single files"),
                "{}: {reply}",
                case.id()
            );
        }
    }
    assert_eq!(matched, 11);
}

/// Times one `glob_reply` for `stars` segments of `**/` against a path of
/// `stars * 10` bytes that cannot match, and checks the answer.
fn time_double_stars(stars: usize) -> Duration {
    let pattern = format!("{}x", "**/".repeat(stars));
    let path = format!("{}y", "a/".repeat(stars * 5 - 1) + "a");
    assert_eq!(path.len(), stars * 10);
    let start = Instant::now();
    let reply = glob_reply(&json!({"id": "perf", "pattern": pattern, "path": path}));
    let took = start.elapsed();
    assert_eq!(reply["match"], json!(false));
    took
}

/// The matcher does tokens times path bytes of work. The large input is 10
/// times the small one in both, so linear work gives a ratio near 100. Work
/// that is quadratic in either gives a ratio near 1,000, and a backtracking
/// matcher does not finish. Both inputs run on the same machine in the same
/// moment, so runner load moves them together; the best of several small
/// runs keeps a noisy baseline from hiding a slow large run. The best of three
/// large runs keeps one preempted run from failing the test: a matcher that
/// backtracks is slow in every run.
#[test]
fn many_double_stars_answer_at_once() {
    let small = (0..7).map(|_| time_double_stars(200)).min().unwrap();
    let large = (0..3).map(|_| time_double_stars(2_000)).min().unwrap();
    let ratio = large.as_secs_f64() / small.as_secs_f64().max(1e-6);
    assert!(
        ratio < 400.0,
        "2,000 segments took {large:?} against {small:?} for 200 ({ratio:.0} times); \
         the work must grow in step with the input, so the matcher must not backtrack"
    );
}

#[test]
fn glob_reply_names_the_missing_field() {
    let reply = glob_reply(&json!({"id": "g1", "pattern": "*"}));
    assert_eq!(reply["id"], json!("g1"));
    assert!(reply["error"].as_str().unwrap().contains("path"), "{reply}");
    assert!(reply.get("match").is_none());

    let reply = glob_reply(&json!({"id": "g2", "path": "a"}));
    assert!(
        reply["error"].as_str().unwrap().contains("pattern"),
        "{reply}"
    );

    let reply = glob_reply(&json!({"id": "g3", "pattern": 1, "path": "a"}));
    assert!(
        reply["error"].as_str().unwrap().contains("pattern"),
        "{reply}"
    );

    let reply = glob_reply(&json!({"pattern": "*", "path": "a"}));
    assert_eq!(reply["id"], Value::Null);
    assert!(reply["error"].as_str().unwrap().contains("id"), "{reply}");
}

fn good_input() -> Value {
    json!({
        "id": "t1",
        "context": {
            "harness": "opencode", "step": "build", "root": "/work/repo",
            "mayWrite": ["src/**"], "protected": [], "harnessOwned": []
        },
        "request": {"tool": "write", "args": {"filePath": "src/a.rs", "content": ""}}
    })
}

#[test]
fn tool_before_reply_shapes() {
    let reply = tool_before_reply(&good_input());
    assert_eq!(reply, json!({"id": "t1", "decision": "allow"}));

    let mut input = good_input();
    input["request"]["args"]["filePath"] = json!("docs/a.md");
    let reply = tool_before_reply(&input);
    assert_eq!(reply["id"], json!("t1"));
    assert_eq!(reply["decision"], json!("deny"));
    assert!(
        reply["reason"].as_str().unwrap().contains("docs/a.md"),
        "{reply}"
    );
    assert!(!reply["next"].as_str().unwrap().is_empty(), "{reply}");
}

#[test]
fn tool_before_repair_mode_requires_a_boolean() {
    let mut input = good_input();
    input["context"]["testConfigRepair"] = json!("true");
    let reply = tool_before_reply(&input);
    assert!(
        reply["error"]
            .as_str()
            .unwrap_or_default()
            .contains("testConfigRepair"),
        "{reply}"
    );
    assert!(reply.get("decision").is_none(), "{reply}");
}

#[test]
fn tool_before_reply_names_the_missing_field() {
    let cases: [(&[&str], &str); 8] = [
        (&["context"], "context"),
        (&["request"], "request"),
        (&["context", "harness"], "harness"),
        (&["context", "step"], "step"),
        (&["context", "root"], "root"),
        (&["context", "mayWrite"], "mayWrite"),
        (&["context", "protected"], "protected"),
        (&["context", "harnessOwned"], "harnessOwned"),
    ];
    for (path, name) in cases {
        let mut input = good_input();
        if path.len() == 1 {
            input.as_object_mut().unwrap().remove(path[0]);
        } else {
            input[path[0]].as_object_mut().unwrap().remove(path[1]);
        }
        let reply = tool_before_reply(&input);
        assert_eq!(reply["id"], json!("t1"), "{path:?}");
        let error = reply["error"].as_str().unwrap_or_default();
        assert!(error.contains(name), "{path:?}: {reply}");
        assert!(reply.get("decision").is_none(), "{path:?}: {reply}");
    }

    for (key, name) in [("tool", "tool"), ("args", "args")] {
        let mut input = good_input();
        input["request"].as_object_mut().unwrap().remove(key);
        let error = tool_before_reply(&input)["error"]
            .as_str()
            .unwrap_or_default()
            .to_string();
        assert!(error.contains(name), "{key}: {error}");
    }

    let mut input = good_input();
    input["context"]["mayWrite"] = json!("src/**");
    let error = tool_before_reply(&input)["error"]
        .as_str()
        .unwrap_or_default()
        .to_string();
    assert!(error.contains("mayWrite"), "{error}");
}
