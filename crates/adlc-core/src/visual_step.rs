//! The opt-in `visual-check` pack after `static-checks` (contract §11.2, "Visual-check pack").
//!
//! The pack's settings come from the run base's config. The core chooses the capture rung and
//! records the outcome as a `visual-check` statement. A rung that does not capture records
//! `not-run` with its reason. It never asks a person and never blocks the run; the gate
//! accepts the statement but never requires it.
use crate::refusal::Refusal;
use crate::steps::CheckCtx;
use adlc_packs::visual_check;

fn refusal(error: adlc_packs::PackError) -> Refusal {
    Refusal::new(visual_check::STEP, error.message, error.next)
}

/// Record the pack's statement for the passing `static-checks` of the run in `ctx`. A run
/// whose base does not turn the pack on records nothing.
pub(crate) fn record(ctx: &CheckCtx) -> Result<(), Refusal> {
    let base = adlc_packs::changes::base(ctx.state_dir).map_err(refusal)?;
    let Some((settings, storybook)) = visual_check::at_base(ctx.top, &base).map_err(refusal)?
    else {
        return Ok(());
    };
    let changed = adlc_packs::changes::changed_files(ctx.top, &base).map_err(refusal)?;
    let rung = visual_check::rung(ctx.top, &settings, storybook.as_ref(), &changed);
    // Capture is not built yet, so every rung records not-run with its reason.
    let reason = visual_check::not_run_reason(&rung);
    let st = crate::state::load_from_dir(ctx.state_dir, ctx.run)?;
    let repo = crate::git::discover(ctx.top)?;
    let signals = crate::signals::load(ctx.state_dir)?
        .map(|s| s.signals.ids())
        .unwrap_or_default();
    adlc_evidence::not_run(&adlc_evidence::NotRun {
        repo: &repo.top,
        ticket: ctx.run,
        step: visual_check::STEP,
        reason: &reason,
        signals: &signals,
        signer: &crate::signing::for_run(&repo, &st, ctx.eval)?.signer,
    })
    .map_err(|error| Refusal::new("evidence", error.message, error.next))?;
    let _ = crate::state::append_log(
        ctx.state_dir,
        &serde_json::json!({"event": visual_check::STEP, "rung": rung.name(), "result": "not-run", "reason": reason}),
    );
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testutil::temp_repo;
    use serde_json::json;
    use std::process::Command;

    fn git(dir: &std::path::Path, args: &[&str]) {
        let status = Command::new("git")
            .args(args)
            .current_dir(dir)
            .status()
            .unwrap();
        assert!(status.success(), "{args:?}");
    }

    /// A started run whose base config is `config`, and whose branch then changes a page.
    fn started(label: &str, config: serde_json::Value) -> (crate::testutil::Scratch, String) {
        let repo = temp_repo(label);
        std::fs::create_dir_all(repo.join(".adlc")).unwrap();
        std::fs::create_dir_all(repo.join("src/pages")).unwrap();
        std::fs::write(repo.join(".adlc/config.json"), config.to_string()).unwrap();
        std::fs::write(repo.join("src/pages/Home.tsx"), "export {};\n").unwrap();
        git(
            &repo,
            &["add", "--", ".adlc/config.json", "src/pages/Home.tsx"],
        );
        git(&repo, &["commit", "--quiet", "-m", "Synthetic base"]);
        let engine = crate::engine::Engine::new(repo.to_path_buf(), crate::steps::stubs());
        let reply = crate::testutil::serve_once(
            &engine,
            &json!({"session":"visual","op":"start","request":"Synthetic page change"}),
        );
        let run = reply["run"].as_str().expect("a started run").to_string();
        std::fs::write(repo.join("src/pages/Home.tsx"), "export const a = 1;\n").unwrap();
        git(
            &repo,
            &["commit", "--quiet", "-am", "Synthetic page change"],
        );
        (repo, run)
    }

    fn record_for(repo: &std::path::Path, run: &str) -> Vec<adlc_evidence::Statement> {
        let common = crate::git::discover(repo).unwrap().common_dir;
        let dir = crate::state::run_dir(&common, run);
        let ctx = CheckCtx {
            eval: None,
            top: repo,
            run,
            state_dir: &dir,
            answers: &[],
            on_done: true,
        };
        record(&ctx).unwrap();
        // A second pass of static-checks records nothing new.
        record(&ctx).unwrap();
        adlc_evidence::read_chain(repo, run)
            .unwrap()
            .iter()
            .map(|(_, bytes)| serde_json::from_slice(bytes).unwrap())
            .collect()
    }

    fn packs(visual: serde_json::Value) -> serde_json::Value {
        let mut packs = adlc_packs::rule_packs::recommended().unwrap();
        packs.push("visual-check".into());
        json!({"signing": {"mode": "unsigned"}, "packs": {"use": packs, "visual-check": visual}})
    }

    fn not_run_reason(statements: &[adlc_evidence::Statement]) -> String {
        let visual: Vec<_> = statements
            .iter()
            .filter(|st| st.predicate.step == "visual-check")
            .collect();
        assert_eq!(visual.len(), 1, "one visual-check statement");
        let adlc_evidence::StepResult::NotRun { reason } = &visual[0].predicate.result else {
            panic!("{:?}", visual[0].predicate.result);
        };
        reason.clone()
    }

    #[test]
    fn no_capture_records_not_run_with_the_reason() {
        let (repo, run) = started("visual-step-none", packs(json!({})));
        let reason = not_run_reason(&record_for(&repo, &run));
        assert!(reason.contains("sets no capture command"), "{reason}");
    }

    #[test]
    fn the_preview_rung_records_not_run_until_capture_is_built() {
        let (repo, run) = started(
            "visual-step-preview",
            packs(
                json!({"preview": {"command": "npm run capture-pages", "pages": ["/", "/about"]}}),
            ),
        );
        let reason = not_run_reason(&record_for(&repo, &run));
        assert!(reason.contains("preview rung is not built yet"), "{reason}");
    }

    #[test]
    fn a_base_without_the_pack_records_nothing() {
        let (repo, run) = started("visual-step-off", json!({"signing": {"mode": "unsigned"}}));
        let statements = record_for(&repo, &run);
        assert!(
            statements
                .iter()
                .all(|st| st.predicate.step != "visual-check")
        );
    }
}
