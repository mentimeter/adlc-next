//! Plan prose that contradicts the run's rules is ignored. ADLC keeps the plan text, skips
//! the effect of the conflicting line, and tells the owner in a short notice.
use crate::steps::CheckCtx;
use serde::{Deserialize, Serialize};
use std::path::Path;

/// ADLC-owned file in the run state folder that holds the ignored lines and their reasons.
pub(crate) const FILE: &str = "ignored-prose.json";

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Ignored {
    /// The plan words that ADLC ignores, without the list marker or the reason after it.
    pub what: String,
    /// A short sentence that says why the words are ignored.
    pub reason: String,
}

impl Ignored {
    fn sentence(&self) -> String {
        format!(
            "Ignored in the plan: `{}` — {}.",
            self.what,
            self.reason.trim_end_matches('.')
        )
    }
}

pub(crate) fn list(state_dir: &Path) -> Vec<Ignored> {
    std::fs::read(state_dir.join(FILE))
        .ok()
        .and_then(|bytes| serde_json::from_slice(&bytes).ok())
        .unwrap_or_default()
}

/// The owner-facing notice for the ignored lines, or `None` when there are none.
pub(crate) fn notice(state_dir: &Path) -> Option<String> {
    let entries = list(state_dir);
    (!entries.is_empty()).then(|| {
        entries
            .iter()
            .map(Ignored::sentence)
            .collect::<Vec<_>>()
            .join(" ")
    })
}

/// The notice block for the plan approval reply text.
pub(crate) fn approval_notice(state_dir: &Path) -> String {
    notice(state_dir).map_or_else(String::new, |text| format!("\n\n{text}"))
}

/// The reason ADLC ignores a retroactive plan's preserved-behaviour claim, or `None` when
/// the claim holds. A change that updates existing tests cannot keep every behaviour.
pub(crate) fn preserved_route_ignored_reason(
    top: &Path,
    state_dir: &Path,
    run: &str,
    folder: &str,
) -> Option<String> {
    let st = crate::state::load_from_dir(state_dir, run).ok()?;
    if st.eval {
        return None;
    }
    let work = st.retroactive.as_ref()?;
    let base = work["base"].as_str()?;
    let head = work["head"].as_str()?;
    let path = top
        .join(".adlc")
        .join("changes")
        .join(folder)
        .join("spec.md");
    let text = std::fs::read_to_string(path).ok()?;
    let spec = adlc_ticket::spec::parse(&text).ok()?;
    spec.no_new_test_route()?;
    let packs = adlc_packs::manifest::builtin().ok()?;
    let data = adlc_packs::test_data::TestData::of_run(top, state_dir);
    let plan_changes_tests = !spec.changed_test_paths().is_empty();
    adlc_packs::existing_test_change::preserved_route_ignored_in_change(
        top,
        base,
        head,
        folder,
        plan_changes_tests,
        packs,
        &data,
    )
    .map(str::to_owned)
}

/// The same reason for a check context.
pub(crate) fn ctx_reason(ctx: &CheckCtx) -> Option<String> {
    preserved_route_ignored_reason(ctx.top, ctx.state_dir, ctx.run, ctx.folder)
}

/// Records the ignored line for the notice, or clears it when the conflict is gone.
pub(crate) fn record(ctx: &CheckCtx) {
    let path = ctx.state_dir.join(FILE);
    match ctx_reason(ctx) {
        Some(reason) => {
            let entries = [Ignored {
                what: "No new test".into(),
                reason,
            }];
            if let Ok(bytes) = serde_json::to_vec_pretty(&entries) {
                let _ = std::fs::write(path, bytes);
            }
        }
        None => {
            let _ = std::fs::remove_file(path);
        }
    }
}

/// The notice when the plan prose has an ignored line.
pub(crate) fn packet_notice(state_dir: &Path) -> Option<String> {
    notice(state_dir)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_test_changing_plan_ignores_its_no_new_test_claim() {
        let rows = [
            (false, false, None),
            (
                true,
                false,
                Some("the change updates existing tests, so tests are still required"),
            ),
            (
                false,
                true,
                Some("the change updates existing tests, so tests are still required"),
            ),
            (
                true,
                true,
                Some("the change updates existing tests, so tests are still required"),
            ),
        ];
        for (plan, branch, want) in rows {
            assert_eq!(
                adlc_packs::existing_test_change::preserved_route_ignored(plan, branch),
                want,
                "{plan} {branch}"
            );
        }
    }

    #[test]
    fn the_notice_names_the_ignored_plan_line_and_its_reason() {
        let dir = crate::testutil::temp_dir("ignored-prose");
        let entries = [Ignored {
            what: "No new test".into(),
            reason: "the change updates existing tests, so tests are still required.".into(),
        }];
        std::fs::write(dir.join(FILE), serde_json::to_vec(&entries).unwrap()).unwrap();
        assert_eq!(
            notice(&dir).as_deref(),
            Some(
                "Ignored in the plan: `No new test` — the change updates existing tests, so tests are still required."
            )
        );
        assert_eq!(
            approval_notice(&dir),
            "\n\nIgnored in the plan: `No new test` — the change updates existing tests, so tests are still required."
        );
    }
}
