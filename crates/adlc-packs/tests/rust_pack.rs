mod support;
use adlc_packs::steps::{Ctx, Verdict, static_checks};

#[test]
fn static_checks_refuse_unformatted_rust_and_accept_formatted_fixture() {
    if !support::isolate_cargo("static_checks_refuse_unformatted_rust_and_accept_formatted_fixture")
    {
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
        run_dir: &run_dir,
        deadline: std::time::Instant::now() + adlc_packs::steps::STEP_BUDGET,
        tests_required: false,
        frozen_at: None,
        frozen_base: None,
        built_tree: None,
    };
    let change = top.join(".adlc/changes").join(ctx.run);
    std::fs::create_dir_all(&change).unwrap();
    let mut ticket: serde_json::Value = serde_json::from_str(include_str!(
        "../../adlc-ticket/tests/fixtures/tickets/good/basic.json"
    ))
    .unwrap();
    ticket["id"] = serde_json::json!(ctx.run);
    ticket["tests"] = serde_json::json!({"required":false,"skipReason":"Format scenario"});
    std::fs::write(change.join("ticket.json"), ticket.to_string()).unwrap();
    std::fs::write(
        top.join(".adlc/config.json"),
        r#"{"test":{"command":"cargo test --offline"}}"#,
    )
    .unwrap();
    std::fs::write(change.join("spec.md"), "# Format\n\n## Intent\nCheck Rust.\n\n## Done when\nTests pass.\n\n## Out of scope\n\n## Appendix\nCheck 1: `cargo test --offline`\n").unwrap();
    adlc_packs::freeze::accept_planner_ticket(&top, ctx.run, &run_dir).unwrap();
    assert_eq!(adlc_packs::steps::test_first(&ctx), Verdict::Pass);
    assert_eq!(adlc_packs::steps::build(&ctx), Verdict::Pass);
    assert_eq!(static_checks(&ctx), Verdict::Pass);
    std::fs::write(&file, formatted + "pub fn extra( )->u32{1}\n").unwrap();
    let Verdict::NotReady { message, next } = static_checks(&ctx) else {
        panic!("unformatted Rust must fail the pack's format check");
    };
    assert!(message.contains("rust/format"), "{message}");
    assert!(!next.is_empty());
}
