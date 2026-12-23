use crate::support;
use adlc_packs::steps::{Ctx, Verdict, static_checks};

#[test]
fn test_first_refuses_an_unformatted_rust_test_then_passes_through_static_checks() {
    if !support::isolate_cargo(
        "rust_pack::test_first_refuses_an_unformatted_rust_test_then_passes_through_static_checks",
    ) {
        return;
    }
    let top = support::scratch("test-first-format");
    support::fixture(&top);
    let run_dir = top.join(".git/run");
    std::fs::create_dir_all(&run_dir).unwrap();
    adlc_packs::changes::record_base(&top, &run_dir).unwrap();
    let ctx = Ctx {
        top: &top,
        run: "T-00000000000000000000000000",
        folder: "T-00000000000000000000000000",
        run_dir: &run_dir,
        deadline: std::time::Instant::now() + adlc_packs::steps::STEP_BUDGET,
        tests_required: true,
        config_only_no_test: false,
        frozen_at: None,
        frozen_base: None,
        built_tree: None,
        retroactive: None,
        verification: Vec::new(),
        reuse: None,
        later_review: false,
        round_base: None,
    };
    let change = top.join(".adlc/changes").join(ctx.run);
    std::fs::create_dir_all(&change).unwrap();
    let mut ticket: serde_json::Value = serde_json::from_str(include_str!(
        "../../../adlc-ticket/tests/fixtures/tickets/good/basic.json"
    ))
    .unwrap();
    ticket["id"] = serde_json::json!(ctx.run);
    std::fs::write(change.join("ticket.json"), ticket.to_string()).unwrap();
    std::fs::write(
        top.join(".adlc/config.json"),
        r#"{"test":{"command":"cargo test --offline"},"repositoryChecks":[{"name":"format","kind":"format","command":"rustfmt --check --edition 2024 {files}","paths":["**/*.rs"]}]}"#,
    )
    .unwrap();
    support::commit_config(&top);
    std::fs::write(change.join("spec.md"), "# Format\n\n## Intent\nCheck Rust.\n\n## Done when\nTests pass.\n\n## Out of scope\n\n---\n\n## Appendix\n### Checks\nCheck 1: `cargo test --offline`\n").unwrap();
    adlc_packs::test_record::accept_planner_ticket(&top, ctx.run, &run_dir).unwrap();
    std::fs::write(
        top.join("tests/new.rs"),
        "#[test]\nfn missing( ){assert_eq!(shipping::shipping_fee(0,false),0);}\n",
    )
    .unwrap();
    let Verdict::NotReady { message, next } = adlc_packs::steps::test_first(&ctx) else {
        panic!("unformatted tests must not be frozen");
    };
    assert!(
        message.contains("repository/format") && message.contains("tests/new.rs"),
        "{message}"
    );
    assert!(
        next.contains("rustfmt --check") && next.contains("done"),
        "{next}"
    );
    let formatted = std::process::Command::new("cargo")
        .arg("fmt")
        .current_dir(&top)
        .output()
        .unwrap();
    assert!(formatted.status.success(), "{formatted:?}");
    assert_eq!(adlc_packs::steps::test_first(&ctx), Verdict::Pass);
    let file = top.join("src/lib.rs");
    let source = std::fs::read_to_string(&file).unwrap().replace(
        "    if weight_kg > 30 {",
        "    if weight_kg == 0 {\n        return 0;\n    }\n    if weight_kg > 30 {",
    );
    std::fs::write(file, source).unwrap();
    assert_eq!(adlc_packs::steps::build(&ctx), Verdict::Pass);
    assert_eq!(static_checks(&ctx), Verdict::Pass);
}

#[test]
fn static_checks_refuse_unformatted_rust_and_accept_formatted_fixture() {
    if !support::isolate_cargo(
        "rust_pack::static_checks_refuse_unformatted_rust_and_accept_formatted_fixture",
    ) {
        return;
    }
    let top = support::scratch("format");
    support::fixture(&top);
    let run_dir = top.join(".git/run");
    std::fs::create_dir_all(&run_dir).unwrap();
    adlc_packs::changes::record_base(&top, &run_dir).unwrap();
    let file = top.join("src/lib.rs");
    let formatted = std::fs::read_to_string(&file).unwrap() + "\n// A formatted change.\n";
    std::fs::write(&file, &formatted).unwrap();
    let ctx = Ctx {
        top: &top,
        run: "T-00000000000000000000000000",
        folder: "T-00000000000000000000000000",
        run_dir: &run_dir,
        deadline: std::time::Instant::now() + adlc_packs::steps::STEP_BUDGET,
        tests_required: false,
        config_only_no_test: false,
        frozen_at: None,
        frozen_base: None,
        built_tree: None,
        retroactive: None,
        verification: Vec::new(),
        reuse: None,
        later_review: false,
        round_base: None,
    };
    let change = top.join(".adlc/changes").join(ctx.run);
    std::fs::create_dir_all(&change).unwrap();
    let mut ticket: serde_json::Value = serde_json::from_str(include_str!(
        "../../../adlc-ticket/tests/fixtures/tickets/good/basic.json"
    ))
    .unwrap();
    ticket["id"] = serde_json::json!(ctx.run);
    ticket["tests"] = serde_json::json!({"required":false,"skipReason":"Format scenario"});
    std::fs::write(change.join("ticket.json"), ticket.to_string()).unwrap();
    std::fs::write(
        top.join(".adlc/config.json"),
        r#"{"test":{"command":"cargo test --offline"},"repositoryChecks":[{"name":"format","kind":"format","command":"rustfmt --check --edition 2024 {files}","paths":["**/*.rs"]}]}"#,
    )
    .unwrap();
    support::commit_config(&top);
    std::fs::write(change.join("spec.md"), "# Format\n\n## Intent\nCheck Rust.\n\n## Done when\nTests pass.\n\n## Out of scope\n\n---\n\n## Appendix\n### Checks\nCheck 1: `cargo test --offline`\n").unwrap();
    adlc_packs::test_record::accept_planner_ticket(&top, ctx.run, &run_dir).unwrap();
    assert_eq!(adlc_packs::steps::test_first(&ctx), Verdict::Pass);
    assert_eq!(adlc_packs::steps::build(&ctx), Verdict::Pass);
    assert_eq!(static_checks(&ctx), Verdict::Pass);
    std::fs::write(&file, formatted + "pub fn extra( )->u32{1}\n").unwrap();
    let Verdict::NotReady { message, next } = static_checks(&ctx) else {
        panic!("unformatted Rust must fail the repository format check");
    };
    assert!(message.contains("repository/format"), "{message}");
    assert!(!next.is_empty());
}

fn rust_test_first(name: &str, test: &str, source: &str, check: impl FnOnce(&Ctx, Verdict)) {
    rust_test_first_with_config(
        name,
        test,
        source,
        r#"{"test":{"command":"cargo test --offline"}}"#,
        check,
    );
}

fn rust_test_first_with_config(
    name: &str,
    test: &str,
    source: &str,
    config: &str,
    check: impl FnOnce(&Ctx, Verdict),
) {
    if !support::isolate_cargo(&format!("rust_pack::{name}")) {
        return;
    }
    let top = support::scratch(name);
    support::fixture(&top);
    let run_dir = top.join(".git/run");
    std::fs::create_dir_all(&run_dir).unwrap();
    adlc_packs::changes::record_base(&top, &run_dir).unwrap();
    let ctx = Ctx {
        top: &top,
        run: "T-00000000000000000000000000",
        folder: "T-00000000000000000000000000",
        run_dir: &run_dir,
        deadline: std::time::Instant::now() + adlc_packs::steps::STEP_BUDGET,
        tests_required: true,
        config_only_no_test: false,
        frozen_at: None,
        frozen_base: None,
        built_tree: None,
        retroactive: None,
        verification: Vec::new(),
        reuse: None,
        later_review: false,
        round_base: None,
    };
    let change = top.join(".adlc/changes").join(ctx.run);
    std::fs::create_dir_all(&change).unwrap();
    let mut ticket: serde_json::Value = serde_json::from_str(include_str!(
        "../../../adlc-ticket/tests/fixtures/tickets/good/basic.json"
    ))
    .unwrap();
    ticket["id"] = serde_json::json!(ctx.run);
    std::fs::write(change.join("ticket.json"), ticket.to_string()).unwrap();
    std::fs::write(top.join(".adlc/config.json"), config).unwrap();
    support::commit_config(&top);
    std::fs::write(change.join("spec.md"), "# Static checks\n\n## Intent\nCheck Rust.\n\n## Done when\nTests pass.\n\n## Out of scope\n\n---\n\n## Appendix\n### Checks\nCheck 1: `cargo test --offline`\n").unwrap();
    adlc_packs::test_record::accept_planner_ticket(&top, ctx.run, &run_dir).unwrap();
    std::fs::write(top.join("tests/new.rs"), test).unwrap();
    if !source.is_empty() {
        let file = top.join("src/lib.rs");
        let text = std::fs::read_to_string(&file).unwrap();
        std::fs::write(file, text + source).unwrap();
    }
    check(&ctx, adlc_packs::steps::test_first(&ctx));
}

#[test]
fn test_first_rust_security_lint_refuses_run_data_reference() {
    let test = format!(
        "#[test]\nfn fee() {{\n    let _folder = \"{}/changes/\";\n    assert_eq!(shipping::shipping_fee(0, false), 0);\n}}\n",
        ".adlc"
    );
    rust_test_first(
        "test_first_rust_security_lint_refuses_run_data_reference",
        &test,
        "",
        |_ctx, verdict| {
            let Verdict::NotReady { message, .. } = verdict else {
                panic!("expected security lint refusal, got {verdict:?}");
            };
            assert!(message.contains("rust/security-lint"), "{message}");
            assert!(message.contains("run-data-reference"), "{message}");
            assert!(
                message.replace('\\', "/").contains("tests/new.rs"),
                "{message}"
            );
        },
    );
}

#[test]
fn test_first_rust_replaced_security_lint_refuses_common_rule() {
    let test = format!(
        "#[test]\nfn fee() {{\n    let _folder = \"{}/changes/\";\n    assert_eq!(shipping::shipping_fee(0, false), 0);\n}}\n",
        ".adlc"
    );
    rust_test_first_with_config(
        "test_first_rust_replaced_security_lint_refuses_common_rule",
        &test,
        "",
        r#"{"test":{"command":"cargo test --offline"},"staticChecks":{"rust/security-lint":"git --version"}}"#,
        |ctx, verdict| {
            let Verdict::NotReady { message, .. } = verdict else {
                panic!("expected common lint refusal, got {verdict:?}");
            };
            assert!(message.contains("run-data-reference"), "{message}");
            assert!(message.contains("rust/security-lint"), "{message}");
            assert!(test_first_log(ctx, "rust-security-lint").contains("git version"));
        },
    );
}

#[test]
fn test_first_rust_security_lint_accepts_reasoned_ignore() {
    let test = format!(
        "#[test]\nfn fee() {{\n    // adlc-lint-ignore run-data-reference -- This fixture only names the run folder\n    let _folder = \"{}/changes/\";\n    assert_eq!(shipping::shipping_fee(0, false), 0);\n}}\n",
        ".adlc"
    );
    rust_test_first(
        "test_first_rust_security_lint_accepts_reasoned_ignore",
        &test,
        "",
        |ctx, verdict| {
            assert_eq!(verdict, Verdict::Pass);
            let file = ctx.top.join("src/lib.rs");
            let source = std::fs::read_to_string(&file).unwrap().replace(
                "    if weight_kg > 30 {",
                "    if weight_kg == 0 {\n        return 0;\n    }\n    if weight_kg > 30 {",
            );
            std::fs::write(file, source).unwrap();
            assert_eq!(adlc_packs::steps::build(ctx), Verdict::Pass);
            assert_eq!(static_checks(ctx), Verdict::Pass);
            let report: serde_json::Value =
                serde_json::from_slice(&std::fs::read(ctx.run_dir.join("lint.json")).unwrap())
                    .unwrap();
            assert!(
                report["ignores"].as_array().unwrap().iter().any(|ignore| {
                    ignore["path"] == "tests/new.rs"
                        && ignore["rules"] == serde_json::json!(["run-data-reference"])
                        && ignore["reason"] == "This fixture only names the run folder"
                        && ignore["used"] == true
                }),
                "{report}"
            );
        },
    );
}

#[test]
fn test_first_rust_security_lint_accepts_clean_test() {
    rust_test_first(
        "test_first_rust_security_lint_accepts_clean_test",
        "#[test]\nfn fee() {\n    assert_eq!(shipping::shipping_fee(0, false), 0);\n}\n",
        "",
        |_ctx, verdict| {
            assert_eq!(verdict, Verdict::Pass);
        },
    );
}

fn test_first_log(ctx: &Ctx, name: &str) -> String {
    std::fs::read_to_string(ctx.run_dir.join(format!("output/test-first/{name}.log"))).unwrap()
}

fn assert_compile_refusal(_ctx: &Ctx, verdict: Verdict, diagnostic: &str) -> String {
    let Verdict::NotReady { message, next } = verdict else {
        panic!("expected the compile check to refuse {diagnostic}, got {verdict:?}");
    };
    assert!(message.contains("rust/check"), "{message}");
    assert!(
        message.replace('\\', "/").contains("tests/new.rs"),
        "{message}"
    );
    assert!(message.contains(diagnostic), "{message}");
    assert!(next.contains("commit only the test files"), "{next}");
    message
}

#[test]
fn test_first_refuses_a_rust_test_with_a_type_error() {
    rust_test_first(
        "test_first_refuses_a_rust_test_with_a_type_error",
        "#[test]\nfn fee() {\n    let _: u32 = \"wrong\";\n}\n",
        "",
        |ctx, verdict| {
            assert_compile_refusal(ctx, verdict, "error[E0308]");
        },
    );
}

#[test]
fn test_first_allows_a_missing_rust_function() {
    rust_test_first(
        "test_first_allows_a_missing_rust_function",
        "#[test]\nfn fee() {\n    assert_eq!(shipping::missing_fee(), 0);\n}\n",
        "",
        |ctx, verdict| {
            assert_eq!(verdict, Verdict::Pass);
            let log = test_first_log(ctx, "rust-check");
            assert!(log.contains("error[E0425]"), "{log}");
        },
    );
}

#[test]
fn test_first_refuses_a_rust_type_error_alongside_a_missing_function() {
    rust_test_first(
        "test_first_refuses_a_rust_type_error_alongside_a_missing_function",
        "#[test]\nfn fee() {\n    let _: u32 = \"wrong\";\n    assert_eq!(shipping::missing_fee(), 0);\n}\n",
        "",
        |ctx, verdict| {
            let message = assert_compile_refusal(ctx, verdict, "error[E0308]");
            assert!(!message.contains("error[E0425]"), "{message}");
            let log = test_first_log(ctx, "rust-check");
            assert!(
                log.contains("error[E0308]") && log.contains("error[E0425]"),
                "{log}"
            );
            assert!(
                !ctx.run_dir.join("output/test-first/test.log").exists(),
                "compile check failure should refuse before running the test command"
            );
        },
    );
}

#[test]
fn test_first_leaves_rust_source_errors_to_static_checks() {
    rust_test_first(
        "test_first_leaves_rust_source_errors_to_static_checks",
        "#[test]\nfn fee() {\n    assert_eq!(shipping::shipping_fee(0, false), 0);\n}\n",
        "\npub const INVALID: u32 = \"wrong\";\n",
        |ctx, verdict| {
            assert_eq!(verdict, Verdict::Pass);
            let log = test_first_log(ctx, "rust-check").replace('\\', "/");
            assert!(
                log.contains("error[E0308]") && log.contains("src/lib.rs"),
                "{log}"
            );
            assert!(!log.contains("--> tests/"), "{log}");
        },
    );
}

#[test]
fn test_first_refuses_a_missing_rust_crate() {
    rust_test_first(
        "test_first_refuses_a_missing_rust_crate",
        "use missing_package::fee;\n\n#[test]\nfn check_fee() {\n    assert_eq!(fee(), absent_package::fee());\n}\n",
        "",
        |ctx, verdict| {
            let message = assert_compile_refusal(ctx, verdict, "error[E0432]");
            assert!(message.contains("unlinked crate"), "{message}");
            assert!(message.contains("error[E0433]"), "{message}");
            let log = test_first_log(ctx, "rust-check");
            assert!(
                log.contains("error[E0432]") && log.contains("unlinked crate `missing_package`"),
                "{log}"
            );
            assert!(
                log.contains("error[E0433]") && log.contains("unlinked crate `absent_package`"),
                "{log}"
            );
            assert!(
                !ctx.run_dir.join("output/test-first/test.log").exists(),
                "compile check failure should refuse before running the test command"
            );
        },
    );
}
