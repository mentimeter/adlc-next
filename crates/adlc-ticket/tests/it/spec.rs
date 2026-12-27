use adlc_conformance::fixture::Scratch;
use adlc_ticket::{program::Lookup, spec};
use std::path::{Path, PathBuf};

fn fixture(name: &str) -> String {
    std::fs::read_to_string(
        PathBuf::from(env!("CARGO_MANIFEST_DIR")).join(format!("tests/fixtures/specs/{name}.md")),
    )
    .unwrap()
}
fn scratch() -> Scratch {
    Scratch::temp("adlc-ticket")
}
fn lookup(top: &Path) -> Lookup<'_> {
    Lookup::from_env(top)
}
#[test]
fn good_spec_passes() {
    assert!(
        spec::parse(&fixture("good"))
            .unwrap()
            .check(&lookup(Path::new(".")))
            .is_empty()
    );
}

#[test]
fn check_lines_accept_plain_and_bulleted_forms() {
    for (first, second) in [
        (
            "Check 1: `cargo test`",
            "Check 2: `EMPTY_INPUT=1 cargo test`",
        ),
        (
            "- Check 1: `cargo test`",
            "- Check 2: `EMPTY_INPUT=1 cargo test`",
        ),
        (
            "Check 1: `cargo test`",
            "- Check 2: `EMPTY_INPUT=1 cargo test`",
        ),
        (
            "- Check 1: `cargo test`",
            "Check 2: `EMPTY_INPUT=1 cargo test`",
        ),
    ] {
        let text = fixture("good")
            .replace("Check 1: `cargo test`", first)
            .replace("Check 2: `EMPTY_INPUT=1 cargo test`", second);
        let spec = spec::parse(&text).unwrap();
        let checks = spec.checks();
        assert_eq!(checks.len(), 2, "{first}, {second}: {checks:?}");
        assert_eq!((checks[0].number, checks[0].line), (1, 30));
        assert_eq!((checks[1].number, checks[1].line), (2, 31));
        assert_eq!(checks[0].command, "cargo test");
        assert_eq!(checks[1].command, "EMPTY_INPUT=1 cargo test");
        let problems = spec.check(&lookup(Path::new(".")));
        assert!(problems.is_empty(), "{first}, {second}: {problems:?}");
    }
}

#[test]
fn check_lines_keep_scope_and_validate_bulleted_commands() {
    let text = format!(
        "{HUMAN}\n---\n\n## Appendix\n### Test plan\n- Check 1: `cargo test`\n### Checks\n```\n- Check 1: `cargo test`\n```\n- Check 1: `checker | other`\n"
    );
    let spec = spec::parse(&text).unwrap();
    let checks = spec.checks();
    assert_eq!(checks.len(), 1, "{checks:?}");
    assert_eq!(checks[0].command, "checker | other");
    let problems = spec.check(&lookup(Path::new(".")));
    assert_eq!(problems.len(), 1, "{problems:?}");
    assert_eq!(problems[0].line, Some(checks[0].line));
    assert!(problems[0].message.contains("shell character '|'"));
}

#[test]
fn check_lines_refuse_duplicates_and_show_the_form() {
    let text = fixture("good").replace(
        "Check 2: `EMPTY_INPUT=1 cargo test`",
        "Check 2: `EMPTY_INPUT=1 cargo test`\n- Check 2: `EMPTY_INPUT=1 cargo test`",
    );
    let problems = spec::parse(&text).unwrap().check(&lookup(Path::new(".")));
    assert_eq!(problems.len(), 1, "{problems:?}");
    assert_eq!(problems[0].line, Some(8));
    assert!(problems[0].message.contains("needs exactly one check."));
    assert!(problems[0].message.contains("Check 2: `<command>`"));
    assert!(problems[0].next.contains("exactly one"));
}

/// Run C keys on this mark, so a doubtful form still counts as planned extra work.
#[test]
fn plans_extra_work_reads_not_built_yet_done_when_lines() {
    let text = fixture("good");
    for (line, expected) in [
        ("Not built yet: rows export as CSV.", true),
        ("- Not built yet: rows export as CSV.", true),
        ("* Not built yet: rows export as CSV.", true),
        ("2. Not built yet: rows export as CSV.", true),
        ("```\nNot built yet: an example.\n```", true),
        ("Rows export as CSV; this is not built yet.", false),
        ("not built yet: rows export as CSV.", false),
        ("Not built yet rows export as CSV.", false),
    ] {
        let plan = text.replace("Empty input works.", &format!("Empty input works.\n{line}"));
        assert_eq!(
            spec::parse(&plan).unwrap().plans_extra_work(),
            expected,
            "{line:?}"
        );
    }
    assert!(!spec::parse(&text).unwrap().plans_extra_work());
    let elsewhere = text.replace(
        "Remote storage.",
        "Remote storage.\nNot built yet: wrong section.",
    );
    assert!(!spec::parse(&elsewhere).unwrap().plans_extra_work());
}

#[test]
fn config_no_test_reason_requires_one_explicit_behavior_choice() {
    let text = fixture("good");
    let with = |body: &str| {
        text.replace(
            "- Rows export as plain text.",
            &format!("- Rows export as plain text.\n{body}"),
        )
    };
    for (body, expected) in [
        (
            "- No new test: Existing checks cover the configuration.",
            Some("Existing checks cover the configuration."),
        ),
        (
            "- No new test:  Existing checks cover it.  ",
            Some("Existing checks cover it."),
        ),
        (
            "- No new test:\tExisting checks cover it.",
            Some("Existing checks cover it."),
        ),
        ("- No new test:", None),
        ("- No new test:   ", None),
        ("- No new test:No space", None),
        ("- No new test: One.\n- No new test: Two.", None),
        ("- No new test: One.\n- No new test:", None),
        ("- No new test: One.\n  - No new test: Two.", None),
        ("- No new test: One.\n* No new test: Two.", None),
        ("- No new test: Covered.\n  But not in CI.", None),
        ("- No new test: Covered.\nBut not in CI.", None),
        (
            "- No new test: Covered.\n- Another choice.",
            Some("Covered."),
        ),
        ("- No new tests: Not an entry.", None),
        ("  - No new test: Nested item.", None),
        ("> - No new test: Quoted item.", None),
        ("```md\n- No new test: An example.\n```", None),
        (
            "~~~\n- No new test: An example.\n~~~\n- No new test: Covered.",
            Some("Covered."),
        ),
        (
            "- No new test: Covered.\n```\n- No new test: An example.\n```",
            Some("Covered."),
        ),
        ("<!--\n- No new test: Hidden.\n-->", None),
        ("<div>\n- No new test: Not a list.\n</div>", None),
        ("- No new test: <!-- hidden -->", None),
    ] {
        let plan = with(body);
        assert_eq!(
            spec::parse(&plan).unwrap().config_no_test_reason(),
            expected,
            "{body:?}"
        );
    }
    let crlf = with("- No new test: Covered.").replace('\n', "\r\n");
    assert_eq!(
        spec::parse(&crlf).unwrap().config_no_test_reason(),
        Some("Covered.")
    );
    assert_eq!(spec::parse(&text).unwrap().config_no_test_reason(), None);
    let without_choices = text.replace("## Behavior choices\n- Rows export as plain text.\n\n", "");
    assert_eq!(
        spec::parse(&without_choices)
            .unwrap()
            .config_no_test_reason(),
        None
    );
    let elsewhere = text
        .replace(
            "Remote storage.",
            "Remote storage.\n- No new test: Wrong section.",
        )
        .replace(
            "One test per outcome.",
            "One test per outcome.\n- No new test: Not approved.",
        );
    assert_eq!(
        spec::parse(&elsewhere).unwrap().config_no_test_reason(),
        None
    );

    let plan = with("- No new test: Existing checks cover it.");
    let parsed = spec::parse(&plan).unwrap();
    let covered = adlc_ticket::approval::covered(&parsed, &[]);
    assert!(
        covered
            .text()
            .contains("- No new test: Existing checks cover it.")
    );
    let changed = spec::parse(&plan.replace("Existing checks", "Other checks")).unwrap();
    assert_ne!(
        covered.hash(),
        adlc_ticket::approval::covered(&changed, &[]).hash()
    );

    for (body, expected) in [
        (
            "- Keeps: The answer returns 42.",
            vec!["The answer returns 42."],
        ),
        (
            "- Keeps: The answer returns 42.\n- Keeps: Bad input is rejected.",
            vec!["The answer returns 42.", "Bad input is rejected."],
        ),
        (
            "- Keeps: The answer returns 42.\n- Keeps: The answer returns 42.",
            vec!["The answer returns 42."],
        ),
        ("- Keeps:", vec![]),
        ("- Keeps:   ", vec![]),
        ("- Keeps:No space", vec![]),
        ("  - Keeps: Nested.", vec![]),
        ("* Keeps: Star.", vec![]),
        ("- Keeps: One.\n- Keeps:", vec![]),
        ("```md\n- Keeps: An example.\n```", vec![]),
        ("<!--\n- Keeps: Hidden.\n-->", vec![]),
        ("<div>\n- Keeps: HTML.\n</div>", vec![]),
    ] {
        let plan = with(&format!(
            "- No new test: The change keeps behavior.\n{body}"
        ));
        assert_eq!(
            spec::parse(&plan).unwrap().kept_behaviours(),
            expected,
            "{body:?}"
        );
    }
    let route = with("- No new test: The change keeps behavior.\n- Keeps: The answer returns 42.");
    let spec = spec::parse(&route).unwrap();
    assert_eq!(
        spec.no_new_test_route(),
        Some(("The change keeps behavior.", vec!["The answer returns 42."]))
    );
    let reason_only = with("- No new test: The change keeps behavior.");
    assert_eq!(spec::parse(&reason_only).unwrap().no_new_test_route(), None);
}

#[test]
fn changed_tests_requires_a_covered_path_and_reason() {
    let text = fixture("good");
    let plan =
        |section: &str| text.replace("\n---", &format!("\n## Changed tests\n{section}\n\n---"));
    let valid = plan("- `tests/player scores.rs`: Use the selected score source.");
    assert!(
        check_run_spec(&valid, false).is_empty(),
        "{:?}",
        check_run_spec(&valid, false)
    );
    for bad in [
        "",
        "- `tests/player scores.rs`:",
        "- tests/player scores.rs: Explanation.",
        "```\n- `tests/player scores.rs`: Explanation.\n```",
    ] {
        assert!(
            check_run_spec(&plan(bad), false)
                .iter()
                .any(|p| p.message.contains("Changed tests")),
            "{bad}"
        );
    }
    let digest =
        |text: &str| adlc_ticket::approval::covered(&spec::parse(text).unwrap(), &[]).hash();
    let rename = plan("- `tests/player scores.rs`: Rename the test without changing its behavior.");
    assert!(check_run_spec(&rename, false).is_empty());
    let errors = spec::parse(&plan("- `tests/player scores.rs`:")).unwrap_err();
    assert!(
        errors
            .iter()
            .any(|problem| problem.next.contains("<why it changes>"))
    );
    assert_ne!(digest(&text), digest(&valid));
    assert_ne!(
        digest(&valid),
        digest(&valid.replace("selected", "default"))
    );
}

#[test]
fn changed_tests_accepts_sublists_only_after_a_valid_entry() {
    let text = fixture("good");
    let plan =
        |section: &str| text.replace("\n---", &format!("\n## Changed tests\n{section}\n\n---"));
    let section = "- `tests/rows.rs`: Cover these cases.\n  - Empty rows.\n  * Long rows.\n\n\t+ Escaped rows.\n    1. Ordered detail.\n  - `tests/nested.rs`: A detail, not a new entry.\n- `tests/export.rs`: Cover output.\n  - Plain text.";
    let valid = plan(section);
    let problems = check_run_spec(&valid, false);
    assert!(problems.is_empty(), "{problems:?}");
    assert!(spec::parse(&valid.replace('\n', "\r\n")).is_ok());
    let covered = adlc_ticket::approval::covered(&spec::parse(&valid).unwrap(), &[]);
    assert_eq!(
        covered.changed_test_paths().collect::<Vec<_>>(),
        ["tests/rows.rs", "tests/export.rs"]
    );
    assert!(covered.text().contains("  - Empty rows."));
    let changed = plan(&section.replace("Empty rows.", "Missing rows."));
    assert_ne!(
        covered.hash(),
        adlc_ticket::approval::covered(&spec::parse(&changed).unwrap(), &[]).hash()
    );

    // An indented line that is not a list item continues the line above it: a
    // wrapped reason or a wrapped nested item. The approval covers it.
    let wrapped = plan(
        "- `tests/rows.rs`: Rows now have a header, so the\n  expected output changes.\n  - Empty rows keep\n    no header.\n- `tests/export.rs`: Cover output.",
    );
    let problems = check_run_spec(&wrapped, false);
    assert!(problems.is_empty(), "{problems:?}");
    let covered = adlc_ticket::approval::covered(&spec::parse(&wrapped).unwrap(), &[]);
    assert_eq!(
        covered.changed_test_paths().collect::<Vec<_>>(),
        ["tests/rows.rs", "tests/export.rs"]
    );
    assert!(covered.text().contains("  expected output changes."));
    let rewrapped = wrapped.replace("expected output changes.", "expected output stays.");
    assert_ne!(
        covered.hash(),
        adlc_ticket::approval::covered(&spec::parse(&rewrapped).unwrap(), &[]).hash()
    );

    for section in [
        "  - Orphan.",
        "  - `tests/nested.rs`: Orphan.",
        "- `tests/rows.rs`:\n  - Orphan.",
        "- `tests/rows.rs`: Valid.\nInvalid entry.\n  - Orphan.",
        "  Orphan. A continuation without an entry.",
        "- `tests/rows.rs`:\n  Orphan. The reason is not on the first line.",
        "- `tests/rows.rs`: Valid.\nOrphan. An unindented line is a new entry.",
    ] {
        let plan = plan(section);
        let problems = spec::parse(&plan).unwrap_err();
        let line = plan
            .lines()
            .position(|line| line.contains("Orphan."))
            .unwrap()
            + 1;
        assert!(
            problems.iter().any(|p| p.line == Some(line)
                && p.message == "## Changed tests needs a test path and a reason."),
            "{section}: {problems:?}"
        );
    }
}

#[test]
fn outside_states_requires_a_behavior_and_a_test_or_reason() {
    let text = fixture("good");
    let with = |lines: &str| text.replace("\n---", &format!("\n## Outside states\n{lines}\n\n---"));
    let valid = with(
        "- Live connection — offline: Show a retry. Test: `test/retry.test.mjs`\n- Live connection - closed: Leave the page unchanged. Cannot happen: The listener is removed on close.",
    );
    let parsed = spec::parse(&valid).unwrap();
    assert!(check_run_spec(&valid, false).is_empty());
    assert_eq!(
        parsed.uncovered_outside_states(|_| false),
        ["Live connection — offline"]
    );
    assert!(
        parsed
            .uncovered_outside_states(|path| path == "test/retry.test.mjs")
            .is_empty()
    );
    for bad in [
        "",
        "- Live connection — offline: Show a retry.",
        "- Live connection — offline: Test: `test/retry.test.mjs`",
        "- Live connection — offline: Show a retry. Test: ` `",
        "- Live connection — offline: Show a retry. Test: `../retry.test.mjs`",
        "- Live connection — closed: Leave the page unchanged. Cannot happen:",
        "- Live connection — offline: Call `retry()`. Test: `test/retry.test.mjs`",
    ] {
        assert!(
            check_run_spec(&with(bad), false)
                .iter()
                .any(|p| p.message.contains("Outside states")),
            "{bad}"
        );
    }
}

fn check_run_spec(text: &str, retroactive: bool) -> Vec<adlc_ticket::Problem> {
    let top = scratch();
    let mut ticket: serde_json::Value =
        serde_json::from_str(include_str!("../fixtures/tickets/good/basic.json")).unwrap();
    if retroactive {
        ticket["retroactive"] = serde_json::json!({
            "base":"a".repeat(40), "baseRef":"refs/remotes/origin/HEAD",
            "head":"b".repeat(40), "patchId":"c".repeat(40), "commitCount":1,
            "commits":[], "owner":{"kind":"runner", "reason":"no-token",
                "head":"b".repeat(40), "readAt":"2026-11-16T10:00:00Z"},
            "intent":{"source":"commits"}
        });
    }
    let run = ticket["id"].as_str().unwrap();
    let change = top.join(".adlc/changes").join(run);
    std::fs::create_dir_all(&change).unwrap();
    std::fs::write(change.join("ticket.json"), ticket.to_string()).unwrap();
    std::fs::write(change.join("spec.md"), text).unwrap();
    match adlc_ticket::plan::check_plan(&top, run, run, &lookup(&top)) {
        Ok(_) => vec![],
        Err(problems) => problems,
    }
}

#[test]
fn known_gaps_is_required_in_retroactive_specs_and_refused_elsewhere() {
    let normal = format!("{HUMAN}\n---\n\n{APPENDIX}");
    let gaps_only = format!(
        "{HUMAN}\n## Known gaps\nScheduled exports are not built in this run.\n\n---\n\n{APPENDIX}"
    );
    let existing = format!(
        "{HUMAN}\n## Known gaps\nScheduled exports are not built in this run.\n\n## Quality repairs\nNone.\n\n---\n\n{APPENDIX}"
    );
    assert!(check_run_spec(&normal, false).is_empty());
    let missing = check_run_spec(&normal, true);
    assert!(
        says(
            &missing,
            "The spec of a retroactive run needs a `## Known gaps` section after `## Out of scope`. Write what the intent asks for and the commits do not do, or `None.`"
        ),
        "{missing:?}"
    );
    assert!(
        says(
            &missing,
            "The spec of a retroactive run needs a `## Quality repairs` section after `## Known gaps`. List the planned repairs, or `None.`"
        ),
        "{missing:?}"
    );
    let missing_repairs = check_run_spec(&gaps_only, true);
    assert!(
        says(
            &missing_repairs,
            "The spec of a retroactive run needs a `## Quality repairs` section after `## Known gaps`. List the planned repairs, or `None.`"
        ),
        "{missing_repairs:?}"
    );
    assert!(check_run_spec(&existing, true).is_empty());
    let unexpected = check_run_spec(&existing, false);
    assert!(
        says(
            &unexpected,
            "`## Known gaps` is only for a retroactive run. Remove it, or move its lines to `## Out of scope`."
        ),
        "{unexpected:?}"
    );
    assert!(
        says(
            &unexpected,
            "`## Quality repairs` is only for a retroactive run. Remove it, or move its lines to `## Out of scope`."
        ),
        "{unexpected:?}"
    );
    for misplaced in [
        format!("{HUMAN}\n---\n\n## Known gaps\nNone.\n\n{APPENDIX}"),
        normal.replace("## Out of scope", "## Known gaps\nNone.\n\n## Out of scope"),
        existing.replace("## Known gaps", "## Known gaps\nNone.\n\n## Known gaps"),
        existing.replace(
            "## Quality repairs",
            "## Quality repairs\nNone.\n\n## Quality repairs",
        ),
        gaps_only.replace(
            "## Known gaps",
            "## Quality repairs\nNone.\n\n## Known gaps",
        ),
    ] {
        assert!(says(
            &check_run_spec(&misplaced, true),
            "unknown, repeated or out of order"
        ));
    }
}

#[test]
fn known_gaps_none_is_valid() {
    let text =
        format!("{HUMAN}\n## Known gaps\nNone.\n\n## Quality repairs\nNone.\n\n---\n\n{APPENDIX}");
    let problems = check_run_spec(&text, true);
    assert!(problems.is_empty(), "{problems:?}");
}

#[test]
fn done_when_line_without_check_is_refused_with_its_line() {
    let problems = spec::parse(&fixture("missing-check"))
        .unwrap()
        .check(&lookup(Path::new(".")));
    assert_eq!(problems.len(), 1, "{problems:?}");
    assert_eq!(problems[0].line, Some(6));
    assert!(problems[0].message.contains("Empty input works."));
    assert!(problems[0].next.contains("Check 2:"));
}
#[test]
fn headings_out_of_order_refused() {
    assert!(spec::parse(&fixture("out-of-order")).is_err());
}
#[test]
fn unknown_h2_is_a_practice_section_that_only_a_declared_practice_allows() {
    let spec = spec::parse(&fixture("unknown-heading")).unwrap();
    let sections = spec.practice_sections();
    assert_eq!(sections.len(), 1);
    assert_eq!(sections[0].heading, "Surprise");
    // (name, the headings that active practices declare, whether the spec is refused)
    for (name, declared, refused) in [
        ("no practice", vec![], true),
        ("another practice", vec!["Evals".to_owned()], true),
        ("the practice", vec!["Surprise".to_owned()], false),
        ("another letter case", vec!["SURPRISE".to_owned()], false),
    ] {
        assert_eq!(
            !spec.check_practice_sections(&declared).is_empty(),
            refused,
            "{name}"
        );
    }
}
#[test]
fn fenced_heading_ignored() {
    assert!(spec::parse(&fixture("fenced-heading")).is_ok());
}

#[test]
fn shorter_fence_does_not_expose_an_example_check() {
    let text = "# Rows\n## Intent\nExport rows.\n## Done when\nRows work.\n## Out of scope\n\n---\n\n## Appendix\n### Checks\n````markdown\n```\nCheck 1: `cargo test`\n```\n````\n";
    let problems = spec::parse(text).unwrap().check(&lookup(Path::new(".")));
    assert_eq!(problems.len(), 1, "{problems:?}");
    assert_eq!(problems[0].line, Some(5));
    assert!(problems[0].message.contains("line 1") && problems[0].message.contains("Rows work."));
    assert!(problems[0].next.contains("Check 1:"));
}

const HUMAN: &str =
    "# Rows\n\n## Intent\nExport rows.\n\n## Done when\nRows work.\n\n## Out of scope\nNothing.\n";
const APPENDIX: &str = "## Appendix\n### Checks\nCheck 1: `cargo test`\n";

fn refusal(text: &str) -> Vec<adlc_ticket::Problem> {
    spec::parse(text).expect_err("the spec should be refused")
}
fn says(problems: &[adlc_ticket::Problem], words: &str) -> bool {
    problems
        .iter()
        .any(|p| format!("{} {}", p.message, p.next).contains(words))
}

#[test]
fn appendix_without_divider_is_refused() {
    let problems = refusal(&format!("{HUMAN}\n{APPENDIX}"));
    assert_eq!(problems.len(), 1, "{problems:?}");
    assert_eq!(problems[0].line, Some(12));
    assert!(problems[0].message.contains("no --- line"), "{problems:?}");
}
#[test]
fn divider_needs_a_blank_line_above_it() {
    let problems = refusal(&format!("{HUMAN}---\n\n{APPENDIX}"));
    assert_eq!(problems.len(), 1, "{problems:?}");
    assert_eq!(problems[0].line, Some(11));
    assert!(
        problems[0].next.contains("blank line above"),
        "{problems:?}"
    );
}
#[test]
fn text_between_divider_and_appendix_is_refused() {
    for between in ["Stray note.\n", "```\nfenced\n```\n"] {
        let problems = refusal(&format!("{HUMAN}\n---\n\n{between}\n{APPENDIX}"));
        assert_eq!(problems.len(), 1, "{between}: {problems:?}");
        assert_eq!(problems[0].line, Some(14), "{between}: {problems:?}");
        assert!(says(&problems, "between the --- line"), "{problems:?}");
    }
}
#[test]
fn human_section_below_divider_is_refused() {
    let text = "# Rows\n\n## Intent\nExport rows.\n\n## Done when\nRows work.\n\n---\n\n## Out of scope\nNothing.\n\n## Appendix\n### Checks\nCheck 1: `cargo test`\n";
    let problems = refusal(text);
    assert!(says(&problems, "Move the --- line down"), "{problems:?}");
}
#[test]
fn behavior_choices_sit_between_done_when_and_out_of_scope() {
    let good = "# Rows\n\n## Intent\nExport rows.\n\n## Done when\nRows work.\n\n## Behavior choices\n- Rows keep their order.\n\n## Out of scope\n\n---\n\n## Appendix\n### Checks\nCheck 1: `cargo test`\n";
    let spec = spec::parse(good).unwrap();
    assert_eq!(
        spec.section(spec::Section::BehaviorChoices).map(str::trim),
        Some("- Rows keep their order.")
    );
    let late = format!("{HUMAN}\n## Behavior choices\n- Late.\n\n---\n\n{APPENDIX}");
    assert!(says(&refusal(&late), "out of order"));
}
#[test]
fn appendix_parts_have_one_order_and_end_with_checks() {
    let divided = format!("{HUMAN}\n---\n\n## Appendix\n");
    for (parts, words) in [
        (
            "### Test plan\nT.\n### Changes\nC.\n### Checks\nCheck 1: `cargo test`\n",
            "### Changes",
        ),
        (
            "### Notes\nN.\n### Checks\nCheck 1: `cargo test`\n",
            "### Notes",
        ),
        (
            "### Checks\nCheck 1: `cargo test`\n### Test plan\nT.\n",
            "### Test plan",
        ),
        ("### Changes\nC.\nCheck 1: `cargo test`\n", "no ### Checks"),
    ] {
        let problems = refusal(&format!("{divided}{parts}"));
        assert_eq!(problems.len(), 1, "{parts}: {problems:?}");
        assert!(says(&problems, words), "{parts}: {problems:?}");
    }
    let all = "### Changes\nC.\n### Implementation choices\n- I.\n### Test plan\nT.\n### Checks\nCheck 1: `cargo test`\n";
    assert!(spec::parse(&format!("{divided}{all}")).is_ok());
}
#[test]
fn checks_are_read_only_under_the_checks_part() {
    let text = format!(
        "{HUMAN}\n---\n\n## Appendix\n### Test plan\nCheck 1: `cargo test`\n### Checks\nCheck 2: `cargo test`\n"
    );
    let spec = spec::parse(&text).unwrap();
    let checks = spec.checks();
    assert_eq!(checks.len(), 1, "{checks:?}");
    assert_eq!((checks[0].number, checks[0].line), (2, 18));
    let problems = spec.check(&lookup(Path::new(".")));
    assert!(says(&problems, "under ### Checks"), "{problems:?}");
}
#[test]
fn a_line_of_dashes_in_the_appendix_is_prose() {
    let text = format!(
        "{HUMAN}\n---\n\n## Appendix\n### Changes\nOne.\n\n---\n\nTwo.\n### Checks\nCheck 1: `cargo test`\n"
    );
    let spec = spec::parse(&text).unwrap();
    assert_eq!(
        spec.section(spec::Section::OutOfScope).map(str::trim),
        Some("Nothing.")
    );
    assert!(
        spec.section(spec::Section::Appendix)
            .unwrap()
            .contains("Two.")
    );
}
#[test]
fn missing_program_refused() {
    let problems = spec::parse(&fixture("missing-program"))
        .unwrap()
        .check(&lookup(Path::new(".")));
    assert_eq!(problems.len(), 1);
    assert!(
        problems[0]
            .message
            .contains("adlc-nonexistent-test-program")
    );
}
fn fake(top: &Path) -> PathBuf {
    let file = top.join(if cfg!(windows) {
        "checker.CMD"
    } else {
        "checker"
    });
    std::fs::write(&file, "echo synthetic\n").unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&file, std::fs::Permissions::from_mode(0o755)).unwrap();
    }
    file
}
#[test]
fn program_found_on_given_path() {
    let top = scratch();
    let file = fake(&top);
    let lookup = Lookup {
        top: &top,
        path: Some(std::env::join_paths([&top]).unwrap()),
        pathext: Some(".CMD".into()),
        login: Some(std::ffi::OsString::new()),
    };
    assert_eq!(lookup.find("MODE=test checker --flag").unwrap(), file);
}
/// The lookup tries the process `PATH` first, then the folders that only the login shell's
/// `PATH` holds, such as a version manager's shim folder (contract §4, "Programs of checks").
#[test]
fn program_found_on_the_login_path_after_the_process_path() {
    let top = scratch();
    let process = Scratch::temp("adlc-ticket-process-path");
    let shims = Scratch::temp("adlc-ticket-shims");
    let inside = top.join("bin");
    std::fs::create_dir_all(&inside).unwrap();
    let shim = fake(&shims);
    fake(&inside);
    let joined = |dirs: &[&Path]| std::env::join_paths(dirs).unwrap();
    // Name, the login shell's PATH, the program and the PATH to run it with, or `None`.
    for (name, login, found) in [
        (
            "only the login PATH holds it",
            joined(&[&process, &shims]),
            Some((shim.clone(), Some(joined(&[&process, &shims])))),
        ),
        (
            "a login folder inside the repository",
            joined(&[&inside]),
            None,
        ),
        ("missing everywhere", std::ffi::OsString::new(), None),
    ] {
        let lookup = Lookup {
            top: &top,
            path: Some(joined(&[&process])),
            pathext: Some(".CMD".into()),
            login: Some(login),
        };
        match (lookup.resolve("checker --flag"), found) {
            (Ok(got), Some((program, path))) => {
                assert_eq!((got.program, got.path), (program, path), "{name}");
                // The plan rules use the same lookup, so the check passes them.
                let spec = fixture("missing-program")
                    .replace("adlc-nonexistent-test-program", "checker --flag");
                assert!(
                    spec::parse(&spec).unwrap().check(&lookup).is_empty(),
                    "{name}"
                );
            }
            (Err(message), None) => {
                // The refusal lists the folders that the lookup searched.
                assert!(
                    message.contains(&process.path.display().to_string()),
                    "{name}: {message}"
                );
            }
            (got, _) => panic!("{name}: {got:?}"),
        }
    }
    // A program on the process PATH runs with the process PATH.
    let found = Lookup {
        top: &top,
        path: Some(joined(&[&shims])),
        pathext: Some(".CMD".into()),
        login: Some(joined(&[&process])),
    }
    .resolve("checker")
    .unwrap();
    assert_eq!((found.program, found.path), (shim, None));
}
#[cfg(unix)]
#[test]
fn non_executable_ignored() {
    let top = scratch();
    std::fs::write(top.join("checker"), "synthetic").unwrap();
    assert!(
        Lookup {
            top: &top,
            path: Some(top.path.clone().into()),
            pathext: None,
            login: Some(std::ffi::OsString::new()),
        }
        .find("checker")
        .is_err()
    );
}
#[cfg(windows)]
#[test]
fn pathext_tried() {
    let top = scratch();
    let file = fake(&top);
    assert_eq!(
        Lookup {
            top: &top,
            path: Some(top.path.clone().into()),
            pathext: Some(".CMD".into()),
            login: Some(std::ffi::OsString::new()),
        }
        .find("checker")
        .unwrap(),
        file
    );
}
/// A package manager puts an extensionless Unix script next to its `.cmd` shim.
fn script_and_shim(top: &Path) -> (PathBuf, PathBuf) {
    let script = top.join("tool");
    let shim = top.join("tool.cmd");
    std::fs::write(&script, "#!/bin/sh\necho synthetic\n").unwrap();
    std::fs::write(&shim, "@echo synthetic\r\n").unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        for file in [&script, &shim] {
            std::fs::set_permissions(file, std::fs::Permissions::from_mode(0o755)).unwrap();
        }
    }
    (script, shim)
}
#[cfg(windows)]
#[test]
fn pathext_shim_wins_over_extensionless_script() {
    let top = scratch();
    let (_, shim) = script_and_shim(&top);
    let lookup = Lookup {
        top: &top,
        path: Some(top.path.clone().into()),
        pathext: Some(".COM;.EXE;.BAT;.CMD".into()),
        login: Some(std::ffi::OsString::new()),
    };
    let found = lookup.find("tool run typecheck").unwrap();
    assert!(
        found.as_os_str().eq_ignore_ascii_case(shim.as_os_str()),
        "{found:?}"
    );
    // The relative form resolves the same way.
    let found = lookup.find("./tool run typecheck").unwrap();
    assert!(
        found
            .to_string_lossy()
            .to_ascii_lowercase()
            .ends_with("tool.cmd"),
        "{found:?}"
    );
}
#[cfg(windows)]
#[test]
fn pathext_named_extension_is_kept() {
    let top = scratch();
    let (_, shim) = script_and_shim(&top);
    let lookup = Lookup {
        top: &top,
        path: Some(top.path.clone().into()),
        pathext: Some(".COM;.EXE;.BAT;.CMD".into()),
        login: Some(std::ffi::OsString::new()),
    };
    assert_eq!(lookup.find("tool.cmd run").unwrap(), shim);
    assert_eq!(lookup.find("tool.CMD run").unwrap(), top.join("tool.CMD"));
}
#[cfg(windows)]
#[test]
fn pathext_absent_keeps_the_file_as_named() {
    let top = scratch();
    let script = top.join("only-script");
    std::fs::write(&script, "synthetic").unwrap();
    assert_eq!(
        Lookup {
            top: &top,
            path: Some(top.path.clone().into()),
            pathext: Some(".CMD".into()),
            login: Some(std::ffi::OsString::new()),
        }
        .find("only-script")
        .unwrap(),
        script
    );
}
#[cfg(unix)]
#[test]
fn unix_runs_the_script_not_the_shim() {
    let top = scratch();
    let (script, _) = script_and_shim(&top);
    assert_eq!(
        Lookup {
            top: &top,
            path: Some(top.path.clone().into()),
            pathext: Some(".CMD".into()),
            login: Some(std::ffi::OsString::new()),
        }
        .find("tool run typecheck")
        .unwrap(),
        script
    );
}
#[test]
fn relative_program_from_top() {
    let top = scratch();
    let file = fake(&top);
    let command = format!("./{}", file.file_name().unwrap().to_str().unwrap());
    assert_eq!(
        Lookup {
            top: &top,
            path: None,
            pathext: None,
            login: Some(std::ffi::OsString::new()),
        }
        .find(&command)
        .unwrap(),
        top.join(command)
    );
}
#[test]
fn crlf_parses_like_lf() {
    let text = fixture("good").replace("\r\n", "\n");
    let lf = spec::parse(&text).unwrap();
    let crlf = spec::parse(&text.replace('\n', "\r\n")).unwrap();
    assert_eq!(
        lf.section(spec::Section::DoneWhen),
        crlf.section(spec::Section::DoneWhen)
    );
    assert!(crlf.check(&lookup(Path::new("."))).is_empty());
}
#[test]
fn committed_specs_use_the_current_shape() {
    let changes = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../.adlc/changes");
    let mut count = 0;
    for entry in std::fs::read_dir(changes).unwrap() {
        let path = entry.unwrap().path().join("spec.md");
        if let Ok(text) = std::fs::read_to_string(&path) {
            let parsed = spec::parse(&text);
            assert!(parsed.is_ok(), "{}: {:?}", path.display(), parsed.err());
            count += 1;
        }
    }
    assert!(count > 0, "no committed spec found");
}

#[test]
fn wrapped_bulleted_done_when_is_one_item() {
    let spec = spec::parse(&fixture("wrapped-bulleted")).unwrap();
    let outcomes = spec.done_when();
    assert_eq!(outcomes.len(), 2, "{outcomes:?}");
    assert_eq!(outcomes[0].text, "- Rows are exported. Even long ones.");
    let problems = spec.check(&lookup(Path::new(".")));
    assert!(problems.is_empty(), "{problems:?}");
}

#[test]
fn unindented_second_line_is_its_own_item() {
    let problems = spec::parse(&fixture("unindented-second-line"))
        .unwrap()
        .check(&lookup(Path::new(".")));
    assert_eq!(problems.len(), 1, "{problems:?}");
    assert_eq!(problems[0].line, Some(8));
    assert_eq!(
        problems[0].message,
        "Done-when line 2 (`B`) needs exactly one check. Under ### Checks, use Check 2: `<command>`, or Check 2: pull-request: <what the description records> for a measurement or a report."
    );
    assert!(problems[0].next.contains("Check 2:"), "{problems:?}");
}

#[test]
fn items_keep_offsets_and_join_tabs_nested_lists_and_indented_fences() {
    assert_eq!(
        spec::items(
            "\n  First outcome.\n\tContinued.\n\n  - Nested detail.\n  ```text\n  Example.\n  ```\nNext outcome.\n"
        ),
        vec![
            (
                1,
                "First outcome. Continued. - Nested detail. ```text Example. ```".into()
            ),
            (8, "Next outcome.".into()),
        ]
    );
    assert!(spec::items("\n \t\n").is_empty());
}

#[test]
fn quoted_check_arguments_pass_the_plan_check() {
    let top = scratch();
    let checker = fake(&top);
    let node = top.join(if cfg!(windows) { "node.CMD" } else { "node" });
    std::fs::rename(checker, node).unwrap();
    let lookup = Lookup {
        top: &top,
        path: Some(top.path.clone().into()),
        pathext: Some(".CMD".into()),
        login: Some(std::ffi::OsString::new()),
    };
    let text = format!(
        "{HUMAN}\n---\n\n## Appendix\n### Checks\nCheck 1: `node --test --test-name-pattern=\"invalid input\" x.test.mjs`\n"
    );
    let problems = spec::parse(&text).unwrap().check(&lookup);
    assert!(problems.is_empty(), "{problems:?}");
}

#[test]
fn shell_operators_in_a_check_are_refused_at_plan() {
    let text = format!("{HUMAN}\n---\n\n## Appendix\n### Checks\nCheck 1: `checker | other`\n");
    let problems = spec::parse(&text).unwrap().check(&lookup(Path::new(".")));
    assert_eq!(problems.len(), 1, "{problems:?}");
    assert_eq!(problems[0].line, Some(16));
    assert!(
        problems[0].message.contains("shell character '|'"),
        "{problems:?}"
    );
    assert_eq!(
        problems[0].next,
        "Fix Check 1: `checker | other` so it runs without a shell: quotes are fine; put pipes, redirects, ;, && and $ in a repository script, then call done."
    );
}

#[test]
fn test_plan_paths_are_refused_outside_the_test_globs() {
    let text = "# Sum\n\n## Intent\nAdd.\n\n## Done when\nSums.\n\n## Out of scope\n\n---\n\n## Appendix\n### Changes\nTest: `src/ignored.rs` is not in the test plan.\n### Test plan\n- Inline. Test: `src/lib.rs`\n- Module. Test: `src/tests.rs` and Test: `tests/sum.rs`\n- Command. Test: `pnpm run test:github`\n<Test: `<path>` each>\n### Checks\nCheck 1: `git --version`\n";
    let spec = spec::parse(text).unwrap();
    assert_eq!(
        spec.test_plan_paths(),
        [
            (17, "src/lib.rs"),
            (18, "src/tests.rs"),
            (18, "tests/sum.rs"),
            (19, "pnpm run test:github")
        ]
    );
    let is_test = |path: &str| path.ends_with("tests.rs") || path.starts_with("tests/");
    let problems = spec.check_test_plan_paths(is_test, "`**/tests.rs`");
    // Each refused value: its line, words of the message, and words of the next action.
    let cases = [
        (17, "`src/lib.rs`", "`**/tests.rs`"),
        (
            19,
            "names the command `pnpm run test:github`",
            "put it on a Check line under ### Checks",
        ),
    ];
    assert_eq!(problems.len(), cases.len(), "{problems:?}");
    for (problem, (line, message, next)) in problems.iter().zip(cases) {
        assert_eq!(problem.line, Some(line), "{problem:?}");
        assert!(problem.message.contains(message), "{problem:?}");
        assert!(problem.next.contains(next), "{problem:?}");
    }
    // A command is not a misplaced file: its next action names no test glob.
    assert!(!problems[1].next.contains("`**/tests.rs`"), "{problems:?}");
}

#[test]
fn changed_and_unchanged_test_paths_are_read() {
    let text = "# Flag\n\n## Intent\nRemove a flag.\n\n## Done when\nIt is gone.\n\n## Out of scope\n\n## Changed tests\n- `tests/rows.rs`: The flag is gone.\n  - It keeps the other cases.\n\n---\n\n## Appendix\n### Changes\nUnchanged: `src/ignored.rs`: not in the test plan.\n### Test plan\n- Unchanged: `tests/other.rs`: It does not set the flag.\n- Unchanged: `tests/bare.rs`\n- Unchanged: `tests/colon.rs`:\n- Unchanged: `<test file>`: <reason>\n- Unchanged: `tests/a.rs`: Kept. Unchanged: `tests/b.rs`: Kept too.\n### Checks\nCheck 1: `git --version`\n";
    let spec = spec::parse(text).unwrap();
    assert_eq!(spec.changed_test_paths(), ["tests/rows.rs"]);
    assert_eq!(
        spec.unchanged_test_paths(),
        ["tests/other.rs", "tests/a.rs", "tests/b.rs"]
    );
}

#[test]
fn one_unchanged_line_keeps_several_files() {
    let text = "# Flag\n\n## Intent\nRemove a flag.\n\n## Done when\nIt is gone.\n\n## Out of scope\n\n---\n\n## Appendix\n### Test plan\n- Unchanged: `tests/a.rs`, `tests/b.rs` and `tests/c.rs`: They do not set the flag.\n- Unchanged: `tests/d.rs` `tests/e.rs`, and `tests/f.rs`: Same.\n- Unchanged: `tests/g.rs`, `tests/h.rs`\n- Unchanged: tests/i.rs: No backticks.\n- Unchanged: `<test file>`, `tests/j.rs`: Kept.\n- Unchanged: They do not set the flag.\n  - `tests/k.rs`\n  - `tests/l.rs` (parser cases)\n- Unchanged:\n  - `tests/m.rs`\n- Unchanged: No nested files.\n- `tests/n.rs`\n### Checks\nCheck 1: `git --version`\n";
    let spec = spec::parse(text).unwrap();
    assert_eq!(
        spec.unchanged_test_paths(),
        [
            "tests/a.rs",
            "tests/b.rs",
            "tests/c.rs",
            "tests/d.rs",
            "tests/e.rs",
            "tests/f.rs",
            "tests/j.rs",
            "tests/k.rs",
            "tests/l.rs"
        ]
    );
    let unread: Vec<_> = spec
        .unread_unchanged_lines()
        .into_iter()
        .map(|(_, line)| line)
        .collect();
    assert_eq!(
        unread,
        [
            "- Unchanged: `tests/g.rs`, `tests/h.rs`",
            "- Unchanged: tests/i.rs: No backticks.",
            "- Unchanged:",
            "- Unchanged: No nested files."
        ]
    );
}

#[test]
fn an_unchanged_path_may_carry_a_note_in_parentheses() {
    let text = "# Flag\n\n## Intent\nRemove a flag.\n\n## Done when\nIt is gone.\n\n## Out of scope\n\n---\n\n## Appendix\n### Test plan\n- Unchanged: `tests/a.rs` (parser cases): They do not set the flag.\n- Unchanged: `tests/b.rs` (rows), `tests/c.rs` (writer) and `tests/d.rs`: Same.\n- Unchanged: `tests/e.rs` (no reason)\n- Unchanged: `tests/f.rs` (see `tests/g.rs`): A note cannot name a file.\n- Unchanged: `tests/h.rs` (a: b): A note holds no colon.\n- Unchanged: `tests/i.rs` (open: Unclosed note.\n### Checks\nCheck 1: `git --version`\n";
    let spec = spec::parse(text).unwrap();
    assert_eq!(
        spec.unchanged_test_paths(),
        ["tests/a.rs", "tests/b.rs", "tests/c.rs", "tests/d.rs"]
    );
    let unread: Vec<_> = spec
        .unread_unchanged_lines()
        .into_iter()
        .map(|(_, line)| line)
        .collect();
    assert_eq!(
        unread,
        [
            "- Unchanged: `tests/e.rs` (no reason)",
            "- Unchanged: `tests/f.rs` (see `tests/g.rs`): A note cannot name a file.",
            "- Unchanged: `tests/h.rs` (a: b): A note holds no colon.",
            "- Unchanged: `tests/i.rs` (open: Unclosed note."
        ]
    );
}

/// A spec whose covered text holds terminal controls and bidirectional characters.
/// The characters are built at run time.
fn spec_with_hidden_characters() -> String {
    let esc = char::from(0x1b);
    fixture("good")
        .replace(
            "Keep exported rows readable.",
            &format!("Keep exported rows readable.{esc}[1A{esc}[2K"),
        )
        .replace("Empty input works.", "Empty input\u{202E} works.\u{200B}")
        .replace(
            "- Rows export as plain text.",
            "- Rows export\tas plain text.",
        )
        .replace("Add a text writer.", "Add a text\u{202E} writer.")
}

#[test]
fn every_group_of_hidden_characters_is_refused_above_the_line() {
    // Each group: its name and every character in it, or its first and last characters.
    let groups: [(&str, &[(u32, u32)]); 9] = [
        (
            "Arabic and Syriac format controls",
            &[
                (0x0600, 0x0605),
                (0x06DD, 0x06DD),
                (0x070F, 0x070F),
                (0x0890, 0x0891),
                (0x08E2, 0x08E2),
            ],
        ),
        (
            "Kaithi format controls",
            &[(0x110BD, 0x110BD), (0x110CD, 0x110CD)],
        ),
        ("Egyptian hieroglyph format controls", &[(0x13430, 0x1343F)]),
        ("shorthand format controls", &[(0x1BCA0, 0x1BCA3)]),
        ("musical symbol format controls", &[(0x1D173, 0x1D17A)]),
        ("tag block", &[(0xE0000, 0xE007F)]),
        (
            "Hangul fillers",
            &[(0x115F, 0x1160), (0x3164, 0x3164), (0xFFA0, 0xFFA0)],
        ),
        ("combining grapheme joiner", &[(0x034F, 0x034F)]),
        (
            "other invisible characters",
            &[
                (0x17B4, 0x17B5),
                (0x2029, 0x2029),
                (0x2065, 0x2065),
                (0xFFF0, 0xFFF8),
            ],
        ),
    ];
    for (group, ranges) in groups {
        for &(first, last) in ranges {
            for code in first..=last {
                let c = char::from_u32(code).unwrap();
                let text =
                    fixture("good").replace("Remote storage.", &format!("Remote{c}storage."));
                let problems = spec::check_hidden_characters(&text);
                assert_eq!(problems.len(), 1, "{group} U+{code:04X}: {problems:?}");
                assert_eq!(problems[0].line, Some(14), "{group} U+{code:04X}");
                assert!(
                    problems[0].message.contains(&format!("U+{code:04X}")),
                    "{group}: {problems:?}"
                );
            }
        }
    }
    // Visible text stays allowed: an emoji with its presentation selector, letters of other
    // scripts, a no-break space and a tab.
    for visible in [
        "\u{26A0}\u{FE0F}",
        "\u{0645}\u{0631}",
        "\u{1100}\u{1161}",
        "\u{00A0}",
        "\t",
    ] {
        let text = fixture("good").replace("Remote storage.", &format!("Remote{visible}storage."));
        assert!(
            spec::check_hidden_characters(&text).is_empty(),
            "{visible:?}"
        );
    }
}

#[test]
fn plan_check_refuses_hidden_characters_in_the_covered_text() {
    let top = scratch();
    let ticket: serde_json::Value =
        serde_json::from_str(include_str!("../fixtures/tickets/good/basic.json")).unwrap();
    let run = ticket["id"].as_str().unwrap();
    let dir = top.join(".adlc/changes").join(run);
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("ticket.json"), ticket.to_string()).unwrap();
    std::fs::write(dir.join("spec.md"), spec_with_hidden_characters()).unwrap();
    let Err(problems) = adlc_ticket::plan::check_plan(&top, run, run, &lookup(&top)) else {
        panic!("plan check accepted hidden characters");
    };
    assert!(
        problems
            .iter()
            .any(|p| p.line == Some(4) && p.message.contains("U+001B")),
        "{problems:?}"
    );
    assert!(
        problems
            .iter()
            .any(|p| p.line == Some(8) && p.message.contains("U+202E")),
        "{problems:?}"
    );
}
