mod support;
use adlc_packs::steps::{Ctx, Verdict, static_checks};

#[test]
fn static_checks_refuse_unformatted_rust_and_accept_formatted_fixture() {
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
    };
    assert_eq!(static_checks(&ctx), Verdict::Pass);
    std::fs::write(&file, formatted + "pub fn extra( )->u32{1}\n").unwrap();
    let Verdict::NotReady { message, next } = static_checks(&ctx) else {
        panic!("unformatted Rust must fail the pack's format check");
    };
    assert!(message.contains("rust/format"), "{message}");
    assert!(!next.is_empty());
}
