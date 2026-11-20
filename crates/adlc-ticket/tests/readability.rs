use adlc_ticket::{
    approval,
    plan::{self, CheckError, Stage},
    program::Lookup,
    spec,
};
use std::sync::atomic::{AtomicUsize, Ordering};

fn check(intent: &str, existing: bool) -> Vec<adlc_ticket::Problem> {
    let mut text =
        include_str!("fixtures/specs/good.md").replace("Keep exported rows readable.", intent);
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
    let base = include_str!("fixtures/specs/good.md");
    let long = format!("{}.", words(26));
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
    assert!(check(&format!("{}.", words(25)), false).is_empty());
    let problems = check(&format!("{}.", words(26)), false);
    assert!(
        problems.iter().any(|p| p.line == Some(4)
            && p.message.contains("Intent")
            && p.message.contains("word word word word word word…")
            && p.next.contains("sentence")),
        "{problems:?}"
    );
    assert!(!check(&format!("e.g. {}.", words(25)), false).is_empty());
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
    assert!(check(&paragraph(10), false).is_empty());
    let problems = check(&paragraph(11), false);
    assert!(
        problems.iter().any(|p| p.next.contains("paragraph")),
        "{problems:?}"
    );
}

#[test]
fn list_item_limit_includes_indented_continuations() {
    let item = |count| format!("- {}.\n  {}.", words(20), words(count));
    assert!(check(&item(19), false).is_empty());
    let problems = check(&item(20), false);
    assert!(
        problems.iter().any(|p| p.next.contains("item")),
        "{problems:?}"
    );
}

#[test]
fn hash_prefixed_prose_is_not_a_heading() {
    let problems = check(&format!("#tag {}.", words(25)), false);
    assert!(
        problems.iter().any(|p| p.next.contains("sentence")),
        "{problems:?}"
    );
}

#[test]
fn empty_marker_starts_a_list_item() {
    let item = format!("-\n  {}.\n  {}.", words(20), words(20));
    let problems = check(&item, false);
    assert!(
        problems.iter().any(|p| p.next.contains("item")),
        "{problems:?}"
    );
}

#[test]
fn list_item_includes_continuation_after_blank_line() {
    let item = format!("- {}.\n\n  {}.", words(20), words(20));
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
fn existing_work_quote_exemption_does_not_apply_to_normal_runs() {
    let quote = format!("> {}.", words(30));
    assert!(check(&quote, true).is_empty());
    assert!(!check(&quote, false).is_empty());
}

#[test]
fn code_spans_and_links_count_as_words_while_fences_and_tables_are_skipped() {
    let content = format!("{} `two words` [three words](path).", words(22));
    assert!(!check(&content, false).is_empty());
    let ignored = format!("```\n{}\n```\n| {} |\n\nShort.", words(60), words(60));
    assert!(check(&ignored, false).is_empty());
    assert!(!check(&format!("{}.", words(26)), false).is_empty());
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
    let text = include_str!("fixtures/specs/good.md")
        .replace("Keep exported rows readable.", &format!("{}.", words(26)));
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
