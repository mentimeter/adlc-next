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
        ("Check 1: `cargo test`", "Check 2: `cargo test`"),
        ("- Check 1: `cargo test`", "- Check 2: `cargo test`"),
        ("Check 1: `cargo test`", "- Check 2: `cargo test`"),
        ("- Check 1: `cargo test`", "Check 2: `cargo test`"),
    ] {
        let text = fixture("good")
            .replace("Check 1: `cargo test`", first)
            .replace("Check 2: `cargo test`", second);
        let spec = spec::parse(&text).unwrap();
        let checks = spec.checks();
        assert_eq!(checks.len(), 2, "{first}, {second}: {checks:?}");
        assert_eq!((checks[0].number, checks[0].line), (1, 30));
        assert_eq!((checks[1].number, checks[1].line), (2, 31));
        assert_eq!(checks[0].command, "cargo test");
        assert_eq!(checks[1].command, "cargo test");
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
        "Check 2: `cargo test`",
        "Check 2: `cargo test`\n- Check 2: `cargo test`",
    );
    let problems = spec::parse(&text).unwrap().check(&lookup(Path::new(".")));
    assert_eq!(problems.len(), 1, "{problems:?}");
    assert_eq!(problems[0].line, Some(8));
    assert!(problems[0].message.contains("needs exactly one check."));
    assert!(problems[0].message.contains("Check 2: `<command>`"));
    assert!(problems[0].next.contains("exactly one"));
}

#[test]
fn missing_check_refusal_shows_the_form_for_each_outcome() {
    let text = fixture("good")
        .replace("Check 1: `cargo test`\n", "")
        .replace("Check 2: `cargo test`\n", "");
    let problems = spec::parse(&text).unwrap().check(&lookup(Path::new(".")));
    assert_eq!(problems.len(), 2, "{problems:?}");
    for (index, problem) in problems.iter().enumerate() {
        assert!(problem.message.contains("needs exactly one check."));
        assert!(
            problem
                .message
                .contains(&format!("Check {}: `<command>`", index + 1)),
            "{problem:?}"
        );
        assert!(problem.next.contains("exactly one"));
    }
}

#[test]
fn invalid_decision_section_suggests_changed_tests() {
    let top = scratch();
    let ticket: serde_json::Value =
        serde_json::from_str(include_str!("../fixtures/tickets/good/basic.json")).unwrap();
    let run = ticket["id"].as_str().unwrap();
    let dir = top.join(".adlc/changes").join(run);
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("spec.md"), fixture("good")).unwrap();
    std::fs::write(dir.join("ticket.json"), ticket.to_string()).unwrap();
    let mut plan = adlc_ticket::plan::check_plan(&top, run, &lookup(&top)).unwrap();
    plan.ticket["decisions"][0]["specSection"] = serde_json::json!("Appendix");
    let problems = adlc_ticket::plan::check_decisions(&plan, &dir, &[("D1", "CSV")]);
    assert!(
        problems
            .iter()
            .any(|problem| problem.next.contains("Changed tests")),
        "{problems:?}"
    );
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

#[test]
fn outside_states_changes_only_the_digest_of_specs_that_have_it() {
    let text = fixture("good");
    let digest =
        |text: &str| adlc_ticket::approval::covered(&spec::parse(text).unwrap(), &[]).hash();
    // A spec without the section keeps its schema 2 digest.
    assert_eq!(
        adlc_ticket::approval::covered(&spec::parse(&text).unwrap(), &[]).hash_v2(),
        "sha256:74500476a1efea33edc3d2d67378d2354b9fc382fe7723d0988220fc800b99da"
    );
    let with = text.replace(
        "\n---",
        "\n## Outside states\n- Live connection — offline: Show a retry. Test: `test/retry.test.mjs`\n\n---",
    );
    assert_ne!(digest(&text), digest(&with));
    assert_ne!(digest(&with), digest(&with.replace("retry.", "notice.")));
}

fn check_run_spec(text: &str, existing_work: bool) -> Vec<adlc_ticket::Problem> {
    let top = scratch();
    let mut ticket: serde_json::Value =
        serde_json::from_str(include_str!("../fixtures/tickets/good/basic.json")).unwrap();
    if existing_work {
        ticket["existingWork"] = serde_json::json!({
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
    match adlc_ticket::plan::check_plan(&top, run, &lookup(&top)) {
        Ok(_) => vec![],
        Err(problems) => problems,
    }
}

#[test]
fn known_gaps_is_required_in_existing_work_specs_and_refused_elsewhere() {
    let normal = format!("{HUMAN}\n---\n\n{APPENDIX}");
    let existing = format!(
        "{HUMAN}\n## Known gaps\nScheduled exports are not built in this run.\n\n---\n\n{APPENDIX}"
    );
    assert!(check_run_spec(&normal, false).is_empty());
    let missing = check_run_spec(&normal, true);
    assert!(
        says(
            &missing,
            "The spec of a run for existing work needs a `## Known gaps` section after `## Out of scope`. Write what the intent asks for and the commits do not do, or `None.`"
        ),
        "{missing:?}"
    );
    assert!(check_run_spec(&existing, true).is_empty());
    let unexpected = check_run_spec(&existing, false);
    assert!(
        says(
            &unexpected,
            "`## Known gaps` is only for a run for existing work. Remove it, or move its lines to `## Out of scope`."
        ),
        "{unexpected:?}"
    );
    for misplaced in [
        format!("{HUMAN}\n---\n\n## Known gaps\nNone.\n\n{APPENDIX}"),
        normal.replace("## Out of scope", "## Known gaps\nNone.\n\n## Out of scope"),
        existing.replace("## Known gaps", "## Known gaps\nNone.\n\n## Known gaps"),
    ] {
        assert!(says(
            &check_run_spec(&misplaced, true),
            "unknown, repeated or out of order"
        ));
    }
}

#[test]
fn known_gaps_none_is_valid() {
    let text = format!("{HUMAN}\n## Known gaps\nNone.\n\n---\n\n{APPENDIX}");
    let problems = check_run_spec(&text, true);
    assert!(problems.is_empty(), "{problems:?}");
}

#[test]
fn blank_known_gaps_is_missing_and_names_none_as_valid() {
    let text = format!("{HUMAN}\n## Known gaps\n \t\n\n---\n\n{APPENDIX}");
    let spec = spec::parse(&text).unwrap();
    let problems = spec.check_existing_work(true);
    assert_eq!(problems.len(), 1);
    assert!(
        problems[0]
            .message
            .contains("needs a `## Known gaps` section")
    );
    assert!(problems[0].message.contains("`None.`"));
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
fn unknown_h2_refused() {
    assert!(spec::parse(&fixture("unknown-heading")).is_err());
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
fn old_behavior_heading_names_its_new_place() {
    let text = format!("{HUMAN}\n## Behavior\nUse a helper.\n\n---\n\n{APPENDIX}");
    let problems = refusal(&text);
    assert!(says(&problems, "## Behavior choices"), "{problems:?}");
    assert!(
        says(&problems, "### Implementation choices"),
        "{problems:?}"
    );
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
    };
    assert_eq!(lookup.find("MODE=test checker --flag").unwrap(), file);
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
            pathext: None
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
            pathext: Some(".CMD".into())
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
            pathext: Some(".CMD".into())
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
            pathext: Some(".CMD".into())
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
            pathext: None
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
fn wrapped_numbered_done_when_is_one_item() {
    let spec = spec::parse(&fixture("wrapped-numbered")).unwrap();
    let outcomes = spec.done_when();
    assert_eq!(outcomes.len(), 2, "{outcomes:?}");
    assert_eq!((outcomes[0].number, outcomes[0].line), (1, 7));
    assert_eq!(
        outcomes[0].text,
        "7. Rows are exported with the same message as a single row."
    );
    assert_eq!((outcomes[1].number, outcomes[1].line), (2, 9));
    let problems = spec.check(&lookup(Path::new(".")));
    assert!(problems.is_empty(), "{problems:?}");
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
fn three_line_wrap_and_indented_paragraph_stay_one_item() {
    let spec = spec::parse(&fixture("wrapped-paragraph")).unwrap();
    let outcomes = spec.done_when();
    assert_eq!(outcomes.len(), 1, "{outcomes:?}");
    assert_eq!(outcomes[0].line, 7);
    assert_eq!(
        outcomes[0].text,
        "Rows are exported with their order kept intact. Empty rows stay visible."
    );
    let problems = spec.check(&lookup(Path::new(".")));
    assert!(problems.is_empty(), "{problems:?}");
}

#[test]
fn missing_check_quotes_the_whole_wrapped_item_at_its_first_line() {
    let problems = spec::parse(&fixture("wrapped-missing-check"))
        .unwrap()
        .check(&lookup(Path::new(".")));
    assert_eq!(problems.len(), 1, "{problems:?}");
    assert_eq!(problems[0].line, Some(8));
    assert_eq!(
        problems[0].message,
        "Done-when line 2 (`2. Empty input works with the same message as an empty file.`) needs exactly one check. Under ### Checks, use Check 2: `<command>`."
    );
    assert!(problems[0].next.contains("Check 2:"), "{problems:?}");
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
        "Done-when line 2 (`B`) needs exactly one check. Under ### Checks, use Check 2: `<command>`."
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
fn unclosed_quotes_and_leading_comments_name_the_syntax_fix() {
    for (command, message) in [
        ("checker 'open", "unclosed ' quote"),
        ("checker \"open", "unclosed \" quote"),
        ("checker # comment", "word cannot start with #"),
    ] {
        let text = format!("{HUMAN}\n---\n\n## Appendix\n### Checks\nCheck 1: `{command}`\n");
        let problems = spec::parse(&text).unwrap().check(&lookup(Path::new(".")));
        assert_eq!(problems.len(), 1, "{command}: {problems:?}");
        assert!(problems[0].message.contains(message), "{problems:?}");
        assert_eq!(
            problems[0].next,
            format!(
                "Fix Check 1: `{command}` so its quotes close and no word starts with #, then call done."
            )
        );
        assert!(
            !problems[0].next.contains("quotes are fine"),
            "{problems:?}"
        );
    }
}

#[test]
fn test_plan_paths_are_refused_outside_the_test_globs() {
    let text = "# Sum\n\n## Intent\nAdd.\n\n## Done when\nSums.\n\n## Out of scope\n\n---\n\n## Appendix\n### Changes\nTest: `src/ignored.rs` is not in the test plan.\n### Test plan\n- Inline. Test: `src/lib.rs`\n- Module. Test: `src/tests.rs` and Test: `tests/sum.rs`\n<Test: `<path>` each>\n### Checks\nCheck 1: `git --version`\n";
    let spec = spec::parse(text).unwrap();
    assert_eq!(
        spec.test_plan_paths(),
        [
            (17, "src/lib.rs"),
            (18, "src/tests.rs"),
            (18, "tests/sum.rs")
        ]
    );
    let is_test = |path: &str| path.ends_with("tests.rs") || path.starts_with("tests/");
    let problems = spec.check_test_plan_paths(is_test, "`**/tests.rs`");
    assert_eq!(problems.len(), 1, "{problems:?}");
    assert_eq!(problems[0].line, Some(17));
    assert!(problems[0].message.contains("`src/lib.rs`"), "{problems:?}");
    assert!(problems[0].next.contains("`**/tests.rs`"), "{problems:?}");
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
    let text = "# Flag\n\n## Intent\nRemove a flag.\n\n## Done when\nIt is gone.\n\n## Out of scope\n\n---\n\n## Appendix\n### Test plan\n- Unchanged: `tests/a.rs`, `tests/b.rs` and `tests/c.rs`: They do not set the flag.\n- Unchanged: `tests/d.rs` `tests/e.rs`, and `tests/f.rs`: Same.\n- Unchanged: `tests/g.rs`, `tests/h.rs`\n- Unchanged: tests/i.rs: No backticks.\n- Unchanged: `<test file>`, `tests/j.rs`: Kept.\n### Checks\nCheck 1: `git --version`\n";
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
            "tests/j.rs"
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
            "- Unchanged: tests/i.rs: No backticks."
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

#[test]
fn an_unchanged_path_may_carry_a_note_without_parentheses() {
    let text = "# Flag\n\n## Intent\nRemove a flag.\n\n## Done when\nIt is gone.\n\n## Out of scope\n\n---\n\n## Appendix\n### Test plan\n- Unchanged: `src/stats.rs` unit tests: They only call the helper.\n- Unchanged: `tests/a.rs` parser cases, `tests/b.rs` row cases: Same.\n- Unchanged: `tests/c.rs` unit tests\n- Unchanged: `tests/d.rs` a (b): A bare note holds no parenthesis.\n- Unchanged: `tests/e.rs` kept Unchanged: `tests/f.rs`: Another entry starts.\n### Checks\nCheck 1: `git --version`\n";
    let spec = spec::parse(text).unwrap();
    assert_eq!(
        spec.unchanged_test_paths(),
        ["src/stats.rs", "tests/a.rs", "tests/b.rs", "tests/f.rs"]
    );
    let unread: Vec<_> = spec
        .unread_unchanged_lines()
        .into_iter()
        .map(|(_, line)| line)
        .collect();
    assert_eq!(
        unread,
        [
            "- Unchanged: `tests/c.rs` unit tests",
            "- Unchanged: `tests/d.rs` a (b): A bare note holds no parenthesis.",
            "- Unchanged: `tests/e.rs` kept Unchanged: `tests/f.rs`: Another entry starts."
        ]
    );
}

#[test]
fn a_wrapped_unchanged_entry_keeps_its_files() {
    let text = "# Flag\n\n## Intent\nRemove a flag.\n\n## Done when\nIt is gone.\n\n## Out of scope\n\n---\n\n## Appendix\n### Test plan\n- Unchanged: `tests/a.rs`,\n  `tests/b.rs` and `tests/c.rs`:\n  They only call the helper.\n- Unchanged: `tests/d.rs`\n- Test: `tests/new.rs`\n  covers the flag.\nUnchanged: `tests/e.rs`\nunit tests: Wrapped without indent.\n\n- Unchanged: `tests/f.rs`\n\n  A blank line ends the entry.\n### Checks\nCheck 1: `git --version`\n";
    let spec = spec::parse(text).unwrap();
    assert_eq!(
        spec.unchanged_test_paths(),
        ["tests/a.rs", "tests/b.rs", "tests/c.rs", "tests/e.rs"]
    );
    let unread = spec.unread_unchanged_lines();
    let lines: Vec<_> = unread.iter().map(|(_, line)| *line).collect();
    assert_eq!(
        lines,
        ["- Unchanged: `tests/d.rs`", "- Unchanged: `tests/f.rs`"]
    );
    // Each unread entry is named by the number of its first line.
    let numbers: Vec<_> = unread.iter().map(|(number, _)| *number).collect();
    let line_of = |needle: &str| text.lines().position(|line| line == needle).unwrap() + 1;
    assert_eq!(
        numbers,
        [
            line_of("- Unchanged: `tests/d.rs`"),
            line_of("- Unchanged: `tests/f.rs`")
        ]
    );
}

#[test]
fn changed_tests_refusal_says_how_to_wrap_an_entry() {
    let text = fixture("good");
    let plan =
        |section: &str| text.replace("\n---", &format!("\n## Changed tests\n{section}\n\n---"));
    let hint = |section: &str, needle: &str| {
        let plan = plan(section);
        let line = plan.lines().position(|line| line.contains(needle)).unwrap() + 1;
        spec::parse(&plan)
            .unwrap_err()
            .into_iter()
            .find(|p| p.line == Some(line))
            .map(|p| p.next)
            .unwrap_or_default()
    };
    // An unindented line right after an entry reads as a wrapped line.
    let next = hint(
        "- `tests/rows.rs`: Rows now have a header, so the\nexpected output changes.",
        "expected output",
    );
    assert!(next.contains("indent it by two spaces"), "{next}");
    assert!(next.contains("- `<test file>`: <why it changes>"), "{next}");
    // A reason that starts on the next line belongs on the first line.
    let next = hint(
        "- `tests/rows.rs`:\n  Rows now have a header.",
        "Rows now have",
    );
    assert!(
        next.contains("Put the reason on the entry's first line"),
        "{next}"
    );
    // A line after a blank line, or a list item, is not a wrapped line.
    for (section, needle) in [
        ("- `tests/rows.rs`: Valid.\n\nOrphan line.", "Orphan line."),
        (
            "- `tests/rows.rs`: Valid.\n- tests/other.rs: No backticks.",
            "No backticks",
        ),
    ] {
        let next = hint(section, needle);
        assert!(!next.contains("indent it"), "{section}: {next}");
        assert!(
            next.starts_with("List each changed test file"),
            "{section}: {next}"
        );
    }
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
fn hidden_characters_above_the_line_are_refused_by_line() {
    let text = spec_with_hidden_characters();
    let problems = spec::check_hidden_characters(&text);
    let lines: Vec<_> = problems.iter().map(|p| p.line).collect();
    // The escape on line 4 and the bidirectional and zero-width marks on line 8.
    // A tab is allowed, and the Appendix is not covered.
    assert_eq!(lines, [Some(4), Some(8)], "{problems:?}");
    assert!(problems[0].message.contains("U+001B"), "{problems:?}");
    assert!(
        problems[1].message.contains("U+202E, U+200B"),
        "{problems:?}"
    );
    assert!(problems.iter().all(|p| p.file == "spec.md"));
    assert!(spec::check_hidden_characters(&fixture("good")).is_empty());
    let carriage = fixture("good").replace("Remote storage.", "Remote\rstorage.");
    assert_eq!(spec::check_hidden_characters(&carriage)[0].line, Some(14));
    let windows = fixture("good").replace('\n', "\r\n");
    assert!(spec::check_hidden_characters(&windows).is_empty());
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
    let Err(problems) = adlc_ticket::plan::check_plan(&top, run, &lookup(&top)) else {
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
