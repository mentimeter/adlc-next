use adlc_ticket::{
    approval,
    plan::{self, CheckError, Stage},
    program::Lookup,
    spec,
};
use std::sync::atomic::{AtomicUsize, Ordering};

fn check(intent: &str, existing: bool) -> Vec<adlc_ticket::Problem> {
    let mut text =
        include_str!("fixtures/specs/listed.md").replace("Keep exported rows readable.", intent);
    if existing {
        text = text.replace("\n---", "\n## Known gaps\nNone.\n\n---");
    }
    check_document(&text, existing)
}

fn check_document(text: &str, existing: bool) -> Vec<adlc_ticket::Problem> {
    static NEXT: AtomicUsize = AtomicUsize::new(0);
    let top = std::env::temp_dir().join(format!(
        "readability-{}-{}",
        std::process::id(),
        NEXT.fetch_add(1, Ordering::Relaxed)
    ));
    let mut ticket: serde_json::Value =
        serde_json::from_str(include_str!("fixtures/tickets/good/basic.json")).unwrap();
    ticket["decisions"] = serde_json::json!([]);
    if existing {
        ticket["existingWork"] = serde_json::json!({
            "base":"a".repeat(40), "baseRef":"refs/remotes/origin/HEAD",
            "head":"b".repeat(40), "patchId":"c".repeat(40), "commitCount":1,
            "commits":[], "owner":{"kind":"runner", "reason":"no-token",
                "head":"b".repeat(40), "readAt":"2026-11-16T10:00:00Z"},
            "intent":{"source":"commits"}
        });
    }
    let run = ticket["id"].as_str().unwrap();
    let dir = top.join(".adlc/changes").join(run);
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("ticket.json"), ticket.to_string()).unwrap();
    std::fs::write(dir.join("spec.md"), text).unwrap();
    let parsed = spec::parse(text).unwrap();
    let digest = approval::covered_ticket(&parsed, &ticket).hash();
    let checked = plan::check_plan(&top, run, &Lookup::from_env(&top)).unwrap();
    assert_eq!(
        approval::covered_ticket(&checked.spec, &checked.ticket).hash(),
        digest
    );
    let result = plan::check_step(
        &top,
        run,
        &dir,
        &[],
        &Lookup::from_env(&top),
        Stage::Plan,
        &mut |_| Ok(None),
    );
    let problems = match result {
        Err(CheckError::Problems(problems)) => problems,
        Ok(_) => vec![],
        Err(_) => panic!("unexpected write error"),
    };
    std::fs::remove_dir_all(top).unwrap();
    problems
}

fn words(n: usize) -> String {
    vec!["word"; n].join(" ")
}

#[test]
fn each_covered_section_reports_its_own_line() {
    let base = include_str!("fixtures/specs/listed.md");
    let long = format!("{}.", words(28));
    let cases = [
        (
            "Done when",
            base.replace("Rows are exported.", &long),
            false,
        ),
        (
            "Behavior choices",
            base.replace("- Rows export as plain text.", &format!("- {long}")),
            false,
        ),
        (
            "Out of scope",
            base.replace("Remote storage.", &long),
            false,
        ),
        (
            "Known gaps",
            base.replace("\n---", &format!("\n## Known gaps\n{long}\n\n---")),
            true,
        ),
        (
            "Changed tests",
            base.replace(
                "\n---",
                &format!("\n## Changed tests\n- `tests/example.rs`: {long}\n\n---"),
            ),
            false,
        ),
    ];
    let mut failures = Vec::new();
    for (section, text, existing) in cases {
        let line = text.lines().position(|line| line.contains(&long)).unwrap() + 1;
        let problems = check_document(&text, existing);
        if !problems.iter().any(|p| {
            p.line == Some(line)
                && p.message.contains(&format!("## {section}"))
                && p.next.contains("sentence")
        }) {
            failures.push(format!("{section}: {problems:?}"));
        }
    }
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}

#[test]
fn sentence_limit_and_abbreviations() {
    // The target is 25 words; the core refuses only above 27.
    for count in [25, 26, 27] {
        assert!(
            check(&format!("{}.", words(count)), false).is_empty(),
            "{count}"
        );
    }
    let problems = check(&format!("{}.", words(28)), false);
    assert!(
        problems.iter().any(|p| p.line == Some(4)
            && p.message.contains("Intent")
            && p.message.contains("word word word word word word…")
            && p.message.contains("over 25 words")
            && !p.message.contains("28")
            && p.next.contains("sentence")),
        "{problems:?}"
    );
    assert!(!check(&format!("e.g. {}.", words(27)), false).is_empty());
}

#[test]
fn abbreviation_suffix_inside_another_word_still_ends_a_sentence() {
    let text = format!("{} longvs. {}.", words(19), words(20));
    assert!(check(&text, false).is_empty());
    assert!(!check(&format!("{} vs. {}.", words(19), words(20)), false).is_empty());
}

#[test]
fn paragraph_limit() {
    let paragraph = |count| format!("{}. {}. {}.", words(20), words(20), words(count));
    assert!(check(&paragraph(15), false).is_empty());
    let problems = check(&paragraph(16), false);
    assert!(
        problems.iter().any(|p| p.next.contains("paragraph")),
        "{problems:?}"
    );
}

#[test]
fn markers_do_not_count_as_words_in_items_or_sentences() {
    for marker in ["-", "*", "+", "1.", "1)"] {
        let sentence = format!("{marker} {}.", words(25));
        assert!(check(&sentence, false).is_empty(), "{marker}");
        let item = format!("{marker} {}.\n  {}.", words(20), words(20));
        assert!(check(&item, false).is_empty(), "{marker}");
        let over = format!("{marker} {}.\n  {}.", words(20), words(25));
        assert!(
            check(&over, false)
                .iter()
                .any(|p| p.next == "Split the list item."),
            "{marker}"
        );
    }
}

#[test]
fn parent_continuation_after_nested_item_counts_toward_parent() {
    let text = format!("- {}.\n  - Small item.\n  {}.", words(20), words(25));
    let problems = check(&text, false);
    assert!(
        problems
            .iter()
            .any(|p| p.line == Some(4) && p.next == "Split the list item."),
        "{problems:?}"
    );
}

#[test]
fn quoted_refusal_does_not_break_code_formatting() {
    let text = format!("- `sample` {}.\n  {}.", words(20), words(24));
    let problems = check(&text, false);
    let item = problems
        .iter()
        .find(|p| p.next == "Split the list item.")
        .expect("long item");
    assert_eq!(item.message.matches('`').count(), 2, "{}", item.message);
    assert!(item.message.contains("sample"));
}

#[test]
fn list_item_limit_includes_indented_continuations() {
    let item = |count| format!("- {}.\n  {}.", words(20), words(count));
    assert!(check(&item(24), false).is_empty());
    let problems = check(&item(25), false);
    assert!(
        problems.iter().any(|p| p.next.contains("item")),
        "{problems:?}"
    );
}

#[test]
fn hash_prefixed_prose_is_not_a_heading() {
    let problems = check(&format!("#tag {}.", words(27)), false);
    assert!(
        problems.iter().any(|p| p.next.contains("sentence")),
        "{problems:?}"
    );
}

#[test]
fn empty_marker_starts_a_list_item() {
    let item = format!("-\n  {}.\n  {}.", words(20), words(25));
    let problems = check(&item, false);
    assert!(
        problems.iter().any(|p| p.next.contains("item")),
        "{problems:?}"
    );
}

#[test]
fn list_item_includes_continuation_after_blank_line() {
    let item = format!("- {}.\n\n  {}.", words(20), words(25));
    let problems = check(&item, false);
    assert!(
        problems.iter().any(|p| p.next.contains("item")),
        "{problems:?}"
    );
}

#[test]
fn parenthetical_list_requires_sublist() {
    let problems = check("Read (one, two, three) now.", false);
    assert!(
        problems.iter().any(|p| p.next.contains("sub-list")),
        "{problems:?}"
    );
}

#[test]
fn changed_tests_sublist_follows_parenthetical_advice() {
    let base = include_str!("fixtures/specs/listed.md");
    let before = base.replace(
        "\n---",
        "\n## Changed tests\n- `tests/rows.rs`: Cover rows (empty, long, escaped).\n\n---",
    );
    let problems = check_document(&before, false);
    assert!(
        problems
            .iter()
            .any(|p| p.next == "Move the items into a sub-list."),
        "{problems:?}"
    );
    let after = base.replace(
        "\n---",
        "\n## Changed tests\n- `tests/rows.rs`: Cover rows.\n  - Empty.\n  - Long.\n  - Escaped.\n\n---",
    );
    let problems = check_document(&after, false);
    assert!(problems.is_empty(), "{problems:?}");
}

#[test]
fn existing_work_quote_exemption_does_not_apply_to_normal_runs() {
    let quote = format!("> {}.", words(30));
    assert!(check(&quote, true).is_empty());
    assert!(!check(&quote, false).is_empty());
}

#[test]
fn code_spans_and_links_count_as_words_while_fences_and_tables_are_skipped() {
    let content = format!("{} `two words` [three words](path).", words(24));
    assert!(!check(&content, false).is_empty());
    let ignored = format!("```\n{}\n```\n| {} |\n\nShort.", words(60), words(60));
    assert!(check(&ignored, false).is_empty());
    assert!(!check(&format!("{}.", words(28)), false).is_empty());
}

#[test]
fn stale_approved_digest_does_not_exempt_changed_spec() {
    let top = std::env::temp_dir().join(format!("readability-stale-{}", std::process::id()));
    let mut ticket: serde_json::Value =
        serde_json::from_str(include_str!("fixtures/tickets/good/basic.json")).unwrap();
    ticket["decisions"] = serde_json::json!([]);
    let run = ticket["id"].as_str().unwrap();
    let dir = top.join(".adlc/changes").join(run);
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("ticket.json"), ticket.to_string()).unwrap();
    let original = include_str!("fixtures/specs/listed.md");
    let digest = approval::covered_ticket(&spec::parse(original).unwrap(), &ticket).hash();
    let changed = original.replace("Keep exported rows readable.", &format!("{}.", words(28)));
    std::fs::write(dir.join("spec.md"), changed).unwrap();
    let result = plan::check_step_with_coverage(
        &top,
        run,
        &dir,
        &[],
        &Lookup::from_env(&top),
        (Stage::Plan, Some(&digest)),
        &mut |_| Ok(None),
    );
    match result {
        Err(CheckError::Problems(problems)) => assert!(
            problems.iter().any(|p| p.next.contains("sentence")),
            "{problems:?}"
        ),
        _ => panic!("stale approval must not exempt the changed plan"),
    }
    std::fs::remove_dir_all(top).unwrap();
}

#[test]
fn answer_recording_revokes_readability_exemption_when_digest_changes() {
    let top = std::env::temp_dir().join(format!("readability-answer-{}", std::process::id()));
    let mut ticket: serde_json::Value =
        serde_json::from_str(include_str!("fixtures/tickets/good/basic.json")).unwrap();
    ticket["decisions"] = serde_json::json!([]);
    let run = ticket["id"].as_str().unwrap();
    let dir = top.join(".adlc/changes").join(run);
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("ticket.json"), ticket.to_string()).unwrap();
    let text = include_str!("fixtures/specs/listed.md")
        .replace("Keep exported rows readable.", &format!("{}.", words(28)));
    std::fs::write(dir.join("spec.md"), &text).unwrap();
    std::fs::write(dir.join("questions.json"), r#"[{"id":"D1","text":"Which format?","options":["CSV"],"recommended":"CSV","reason":"Portable."}]"#).unwrap();
    let digest = approval::covered_ticket(&spec::parse(&text).unwrap(), &ticket).hash();
    let result = plan::check_step_with_coverage(
        &top,
        run,
        &dir,
        &[("D1", "CSV")],
        &Lookup::from_env(&top),
        (Stage::Questions, Some(&digest)),
        &mut |_| Ok(None),
    );
    match result {
        Err(CheckError::Problems(problems)) => assert!(
            problems.iter().any(|p| p.next.contains("sentence")),
            "{problems:?}"
        ),
        _ => panic!("new covered answer must lose the exemption"),
    }
    std::fs::remove_dir_all(top).unwrap();
}

#[test]
fn all_planning_stages_refuse_long_text() {
    // The stage-specific entry point, not the covered-plan check, owns this rule.
    let top = std::env::temp_dir().join(format!("readability-stages-{}", std::process::id()));
    let mut ticket: serde_json::Value =
        serde_json::from_str(include_str!("fixtures/tickets/good/basic.json")).unwrap();
    ticket["decisions"] = serde_json::json!([]);
    let run = ticket["id"].as_str().unwrap();
    let dir = top.join(".adlc/changes").join(run);
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("ticket.json"), ticket.to_string()).unwrap();
    let text = include_str!("fixtures/specs/listed.md")
        .replace("Keep exported rows readable.", &format!("{}.", words(28)));
    std::fs::write(dir.join("spec.md"), &text).unwrap();
    assert!(plan::check_plan(&top, run, &Lookup::from_env(&top)).is_ok());
    for stage in [Stage::Plan, Stage::Questions, Stage::Approval] {
        let result = plan::check_step(
            &top,
            run,
            &dir,
            &[],
            &Lookup::from_env(&top),
            stage,
            &mut |_| Ok(None),
        );
        assert!(matches!(result, Err(CheckError::Problems(_))));
    }
    std::fs::remove_dir_all(top).unwrap();
}

#[test]
fn one_refusal_lists_ticket_structure_and_readability_problems() {
    let top = std::env::temp_dir().join(format!("readability-all-{}", std::process::id()));
    let mut ticket: serde_json::Value =
        serde_json::from_str(include_str!("fixtures/tickets/good/basic.json")).unwrap();
    let run = ticket["id"].as_str().unwrap().to_string();
    ticket["links"]["pr"] = serde_json::json!(null);
    let dir = top.join(".adlc/changes").join(&run);
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("ticket.json"), ticket.to_string()).unwrap();
    let text = include_str!("fixtures/specs/listed.md")
        .replace("Keep exported rows readable.", &format!("{}.", words(28)))
        .replace("## Out of scope", "## Bogus\n\n## Out of scope");
    std::fs::write(dir.join("spec.md"), &text).unwrap();
    let result = plan::check_step(
        &top,
        &run,
        &dir,
        &[],
        &Lookup::from_env(&top),
        Stage::Plan,
        &mut |_| Ok(None),
    );
    let Err(CheckError::Problems(problems)) = result else {
        panic!("a broken plan must refuse");
    };
    let kinds = [
        problems.iter().position(|p| {
            p.file == "ticket.json"
                && p.message.contains("/links/pr")
                && p.message.contains("Allowed fields: issue, stack.")
        }),
        problems
            .iter()
            .position(|p| p.file == "spec.md" && p.message.contains("## Bogus")),
        problems
            .iter()
            .position(|p| p.file == "spec.md" && p.next == "Split the sentence."),
    ];
    assert!(
        kinds.iter().all(Option::is_some) && kinds.is_sorted(),
        "{problems:?}"
    );
    std::fs::remove_dir_all(top).unwrap();
}

/// `n` words in sentences of at most 20 words and paragraphs of at most 40.
fn prose(n: usize) -> String {
    let mut paragraphs = vec![];
    let mut left = n;
    while left > 0 {
        let size = left.min(40);
        let mut sentences = vec![];
        let mut rest = size;
        while rest > 0 {
            let len = rest.min(20);
            sentences.push(format!("{}.", words(len)));
            rest -= len;
        }
        paragraphs.push(sentences.join(" "));
        left -= size;
    }
    paragraphs.join("\n\n")
}

/// One Done-when outcome of `n` words: a 3-word first line and sub-items of at most 20 words.
fn outcome(number: usize, n: usize) -> String {
    let mut text = format!("Outcome {number} holds:");
    let mut left = n - 3;
    while left > 0 {
        let len = left.min(20);
        text.push_str(&format!("\n  - {}.", words(len)));
        left -= len;
    }
    text
}

fn document(intent: &str, outcomes: &[String]) -> String {
    let checks: Vec<_> = (1..=outcomes.len())
        .map(|n| format!("Check {n}: `cargo test`"))
        .collect();
    format!(
        "# Export rows\n\n## Intent\n{intent}\n\n## Done when\n{}\n\n## Out of scope\n- Remote storage.\n\n---\n\n## Appendix\n\n### Checks\n{}\n",
        outcomes.join("\n"),
        checks.join("\n")
    )
}

fn length_problems(problems: &[adlc_ticket::Problem]) -> Vec<String> {
    problems
        .iter()
        .filter(|p| p.message.contains("over the limit"))
        .map(|p| format!("{} {}", p.message, p.next))
        .collect()
}

#[test]
fn intent_is_refused_only_above_its_margin() {
    assert!(length_problems(&check(&prose(110), false)).is_empty());
    let problems = length_problems(&check(&prose(111), false));
    assert_eq!(problems.len(), 1, "{problems:?}");
    assert!(
        problems[0].starts_with(
            "## Intent has 111 words, over the limit of 110. Aim for 100 words or fewer"
        ),
        "{problems:?}"
    );
    // The owner's quoted words in an existing-work Intent are not counted.
    let quoted = format!("> {}\n\n{}", words(200), prose(20));
    assert!(length_problems(&check(&quoted, true)).is_empty());
}

#[test]
fn each_outcome_counts_its_sub_list() {
    let ok = document(&prose(10), &[outcome(1, 66), outcome(2, 5)]);
    assert!(length_problems(&check_document(&ok, false)).is_empty());
    let long = document(&prose(10), &[outcome(1, 5), outcome(2, 67)]);
    let problems = check_document(&long, false);
    let found = length_problems(&problems);
    assert_eq!(found.len(), 1, "{found:?}");
    assert!(found[0].starts_with("## Done when outcome 2 has 67 words, over the limit of 66."));
    let problem = problems
        .iter()
        .find(|p| p.message.contains("outcome 2"))
        .unwrap();
    assert_eq!(problem.line, Some(9));
}

#[test]
fn outcomes_and_the_whole_approved_text_have_limits() {
    let eleven: Vec<_> = (1..=11).map(|n| outcome(n, 5)).collect();
    assert!(length_problems(&check_document(&document(&prose(10), &eleven), false)).is_empty());
    let twelve: Vec<_> = (1..=12).map(|n| outcome(n, 5)).collect();
    let found = length_problems(&check_document(&document(&prose(10), &twelve), false));
    assert_eq!(found.len(), 1, "{found:?}");
    assert!(found[0].starts_with("## Done when has 12 outcomes, over the limit of 11. Aim for 10"));
    // 100 + 10 x 55 + 2 = 652 words, then 662 with a longer Intent.
    let outcomes: Vec<_> = (1..=10).map(|n| outcome(n, 55)).collect();
    assert!(length_problems(&check_document(&document(&prose(100), &outcomes), false)).is_empty());
    let found = length_problems(&check_document(&document(&prose(110), &outcomes), false));
    assert_eq!(found.len(), 1, "{found:?}");
    assert!(
        found[0]
            .starts_with("The text above --- has 662 words, over the limit of 660. Aim for 600"),
        "{found:?}"
    );
}

#[test]
fn choices_and_exclusions_are_one_list_item_each() {
    let base = include_str!("fixtures/specs/listed.md");
    let choices = "## Behavior choices\n- Rows export as plain text.\n";
    let scope = "## Out of scope\n- Remote storage.\n";
    let cases = [
        (choices, "## Behavior choices\nNone.\n", None),
        (scope, "## Out of scope\nNone.\n", None),
        (scope, "## Out of scope\n", None),
        (
            scope,
            "## Out of scope\n- Remote storage.\n  It needs a server.\n- Scheduled exports.\n",
            None,
        ),
        (
            scope,
            "## Out of scope\nRemote storage.\n",
            Some("list item"),
        ),
        (
            scope,
            "## Out of scope\n- Remote storage.\n\nNo scheduled exports.\n",
            Some("list item"),
        ),
        (
            scope,
            "## Out of scope\nNone.\n- Remote storage.\n",
            Some("list item"),
        ),
        (
            choices,
            "## Behavior choices\nRows export as plain text.\n",
            Some("list item"),
        ),
        (
            scope,
            "## Out of scope\n- Storage:\n  - Remote storage.\n",
            Some("nested"),
        ),
        (
            choices,
            "## Behavior choices\n- Rows export:\n  1. As plain text.\n",
            Some("nested"),
        ),
    ];
    let mut failures = Vec::new();
    for (old, new, expected) in cases {
        let section = new.lines().next().unwrap();
        let problems = check_document(&base.replace(old, new), false);
        let hit = |word: &str| {
            problems.iter().any(|p| {
                p.line.is_some() && p.message.starts_with(section) && p.next.contains(word)
            })
        };
        let ok = match expected {
            None => problems.is_empty(),
            Some(word) => hit(word) && problems.len() == 1,
        };
        if !ok {
            failures.push(format!("{new:?}: {problems:?}"));
        }
    }
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}

#[test]
fn a_covered_plan_keeps_its_sentence_out_of_scope() {
    let top = std::env::temp_dir().join(format!("readability-covered-{}", std::process::id()));
    let mut ticket: serde_json::Value =
        serde_json::from_str(include_str!("fixtures/tickets/good/basic.json")).unwrap();
    ticket["decisions"] = serde_json::json!([]);
    let run = ticket["id"].as_str().unwrap();
    let dir = top.join(".adlc/changes").join(run);
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("ticket.json"), ticket.to_string()).unwrap();
    let text = include_str!("fixtures/specs/good.md");
    std::fs::write(dir.join("spec.md"), text).unwrap();
    let digest = approval::covered_ticket(&spec::parse(text).unwrap(), &ticket).hash();
    let check = |digest: Option<&str>| {
        plan::check_step_with_coverage(
            &top,
            run,
            &dir,
            &[],
            &Lookup::from_env(&top),
            (Stage::Plan, digest),
            &mut |_| Ok(None),
        )
    };
    assert!(check(Some(&digest)).is_ok());
    match check(None) {
        Err(CheckError::Problems(problems)) => assert!(
            problems
                .iter()
                .any(|p| p.message.starts_with("## Out of scope") && p.next.contains("list item")),
            "{problems:?}"
        ),
        _ => panic!("an uncovered plan must write its exclusions as list items"),
    }
    std::fs::remove_dir_all(top).unwrap();
}
