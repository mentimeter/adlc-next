//! Owner-facing notices for the size derived by the signal engine.

use crate::{refusal::Refusal, state::RunState};
use serde_json::{Value, json};
use std::path::Path;

fn canonical(size: &str) -> Option<&'static str> {
    match size {
        "small" | "minimal" => Some("minimal"),
        "bounded" => Some("bounded"),
        "standard" => Some("standard"),
        "deep" => Some("deep"),
        _ => None,
    }
}

fn line(size: &str) -> &'static str {
    match size {
        "minimal" => "Size: minimal — no plan or build is needed.",
        "bounded" => {
            "Size: bounded — requires a plan and security review, without premortem or a failing test first."
        }
        "standard" => "Size: standard — requires a plan, person approval, and security review.",
        "deep" => {
            "Size: deep — requires a plan, person approval, security review, and deeper checks."
        }
        _ => unreachable!("only canonical sizes are queued"),
    }
}

/// Save every change, including those made by a subagent, until the main agent can relay it.
pub(crate) fn update(
    dir: &Path,
    st: &mut RunState,
    reply: &mut Value,
    relay: bool,
) -> Result<(), Refusal> {
    if let Some(size) = crate::signals::load(dir)?
        .as_ref()
        .and_then(|run| canonical(&run.derived.size))
    {
        let previous = st.observed_size.as_deref().and_then(canonical);
        if previous != Some(size) {
            st.observed_size = Some(size.to_string());
            st.pending_sizes.push(size.to_string());
        }
    }
    if relay && !st.pending_sizes.is_empty() {
        let lines: Vec<&str> = st
            .pending_sizes
            .iter()
            .filter_map(|size| canonical(size))
            .map(line)
            .collect();
        if !lines.is_empty() {
            reply["sizeNotices"] = json!(lines);
            let first = "Post each line of sizeNotices to the owner, word for word, one line each. Do not ask the owner to choose a size.";
            reply["instruction"] = json!(match reply["instruction"].as_str() {
                Some(rest) if !rest.is_empty() => format!("{rest} {first}"),
                _ => first.to_string(),
            });
        }
        st.pending_sizes.clear();
    }
    Ok(())
}
