//! Repository signing settings. Missing config uses normal git signing.
use crate::{git::Repo, refusal::Refusal, state};
pub use adlc_evidence::Settings;
use adlc_evidence::{ChainReport, Signer, Statement, Verify};
use std::path::Path;

pub fn load(top: &Path) -> Result<Settings, Refusal> {
    load_config(top, false)
}
pub(crate) fn load_for_approval(top: &Path) -> Result<Settings, Refusal> {
    load_config(top, true)
}
/// The immutable run marker, not repository settings, selects eval signing.
pub(crate) fn for_run(
    repo: &crate::git::Repo,
    st: &crate::state::RunState,
    mode: Option<&crate::eval::EvalMode>,
) -> Result<Settings, Refusal> {
    crate::eval::check_process(mode, repo, st)?;
    if !st.eval {
        return load_for_approval(&repo.top);
    }
    Ok(Settings {
        signer: mode.expect("checked process").signer(repo)?,
        domain: None,
    })
}
fn load_config(top: &Path, allow_unparsable: bool) -> Result<Settings, Refusal> {
    let text = match std::fs::read_to_string(top.join(".adlc/config.json")) {
        Ok(text) => text,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => "{}".into(),
        Err(_) => {
            return Err(Refusal::new(
                "signing-config",
                "Cannot read signing settings.",
                "Restore .adlc/config.json and retry.",
            ));
        }
    };
    if allow_unparsable && let Err(error) = serde_json::from_str::<serde_json::Value>(&text) {
        eprintln!(
            "adlc-next: warning: .adlc/config.json cannot be parsed ({error}); treating signing as git mode. Fix .adlc/config.json before verification."
        );
        return Ok(Settings {
            signer: Signer::Git,
            domain: None,
        });
    }
    adlc_evidence::signing_settings(&text)
        .map_err(|e| Refusal::new("signing-config", e.message, e.next))
}
pub(crate) fn evidence_error(e: adlc_evidence::Error) -> Refusal {
    Refusal::new("signing", e.message, e.next)
}

/// A chain without a local run record has no trusted base that can allow express.
pub fn chain_report(repo: &Repo, run: &str, verify: &Verify<'_>) -> Result<ChainReport, Refusal> {
    adlc_evidence::reuse_object_reads(|| {
        let failure = |e: adlc_evidence::Error| Refusal::new("evidence", e.message, e.next);
        let entries = adlc_evidence::read_chain(&repo.top, run).map_err(failure)?;
        chain_report_entries(repo, run, verify, &entries)
    })
}

/// Reports on captured chain bytes, including the trusted express policy.
pub fn chain_report_entries(
    repo: &Repo,
    run: &str,
    verify: &Verify<'_>,
    entries: &[(String, Vec<u8>)],
) -> Result<ChainReport, Refusal> {
    adlc_evidence::reuse_object_reads(|| {
        let failure = |e: adlc_evidence::Error| Refusal::new("evidence", e.message, e.next);
        let mut allow_express = false;
        for (commit, bytes) in entries {
            if serde_json::from_slice::<Statement>(bytes)
                .is_ok_and(|s| !s.predicate.eval && s.predicate.step == "plan-approval")
                && adlc_evidence::actor(&repo.top, commit).map_err(failure)? == "express"
            {
                match state::load(&repo.common_dir, run) {
                    Ok(st) => {
                        if let Some(base) = crate::signals::trusted_run_base(repo, &st)? {
                            allow_express =
                                adlc_gate::policy::BasePolicy::read(&repo.top, &base, None)
                                    .map_err(|e| Refusal::new("config", e.message, e.next))?
                                    .allow_express;
                        }
                    }
                    Err(e) if e.code == "unknown-run" => {}
                    Err(e) => return Err(e),
                }
                break;
            }
        }
        let mut report = adlc_evidence::check_chain_entries_with_express(
            &repo.top,
            run,
            verify,
            entries,
            allow_express,
        )
        .map_err(failure)?;
        // A chain without a closing tip may have lost statements (§7.3).
        let statements: Vec<_> = entries.iter().map(|(_, bytes)| bytes).collect();
        if !adlc_evidence::closed_tip(&statements) {
            report.signatures.summary = INCOMPLETE.into();
        }
        Ok(report)
    })
}

/// The chain report summary when the last statement is not `certificate` or `minimal`.
pub const INCOMPLETE: &str = "incomplete";
