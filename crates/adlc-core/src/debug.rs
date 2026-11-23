//! Wire the provider probe to repository settings and the run's evidence files.

use crate::{git, ids, state};
use adlc_models::{GatewayProvider, call::DebugCall};
use serde_json::{Value, json};

/// Invalid arguments return a usage error; all operational failures are refusals.
pub fn provider(args: &[String], run_id: Option<&str>) -> Result<i32, String> {
    let call = DebugCall::parse(args)?;
    let result = (|| -> Result<Value, String> {
        let provider = GatewayProvider::from_env().map_err(|e| e.to_string())?;
        let cwd = std::env::current_dir()
            .map_err(|_| "Run from an existing repository folder.".to_string())?;
        let repo = git::discover(&cwd).map_err(|e| e.message)?;
        let config =
            crate::models::load(&repo.top).map_err(|e| format!("{} {}", e.message, e.next))?;
        let run = match run_id {
            Some(id) if ids::is_ticket_id(id) => {
                Some(state::load(&repo.common_dir, id).map_err(|e| e.message)?)
            }
            Some(_) => return Err("Give --run a valid ticket id from adlc-next status.".into()),
            None => repo
                .branch
                .as_deref()
                .and_then(|branch| state::find_run(&repo.common_dir, branch)),
        };
        let dir = run.map(|run| state::run_dir(&repo.common_dir, &run.run));
        let spend = dir.as_ref().map(|dir| dir.join("spend.jsonl"));
        let (mut reply, mut event) = call.invoke(&config, &provider, spend.as_deref());
        crate::refusal::Refusal::mark_agent(&mut reply);
        crate::refusal::Refusal::mark_agent(&mut event["reply"]);
        if let Some(dir) = dir {
            // Match the engine's epoch-millisecond timestamps; its helper is private.
            event["ts"] = json!(
                std::time::SystemTime::now()
                    .duration_since(std::time::UNIX_EPOCH)
                    .map_or(0, |d| d.as_millis() as u64)
            );
            if state::append_log(&dir, &event).is_err() {
                return Ok(DebugCall::log_failure(reply));
            }
        }
        Ok(reply)
    })();
    let mut reply = result.unwrap_or_else(|message| {
        crate::refusal::Refusal::new(
            "provider",
            message,
            "Fix the named setting or file. Do not repeat a provider call that already completed.",
        )
        .to_json()
    });
    crate::refusal::Refusal::mark_agent(&mut reply);
    println!("{reply}");
    Ok(if reply["ok"] == true { 0 } else { 1 })
}
