//! Shared check helper for the pull-request and passes-gate tests.
#![allow(dead_code)]

/// The Appendix checks of the run `run`, whose spec is in `.adlc/changes/<folder>/`, compared
/// with its approval, as `pull-request` reads them.
pub fn checks_since(
    top: &std::path::Path,
    dir: &std::path::Path,
    run: &str,
    folder: &str,
) -> adlc_packs::steps::ChecksSinceApproval {
    let ctx = adlc_packs::steps::Ctx {
        top,
        run,
        folder,
        run_dir: dir,
        deadline: std::time::Instant::now() + std::time::Duration::from_secs(60),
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
    adlc_packs::steps::checks_since_approval(&ctx)
        .unwrap()
        .unwrap_or_default()
}
