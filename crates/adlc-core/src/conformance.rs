//! JSON Lines for the path-rule conformance checks, without an engine or repository.

use adlc_paths::conformance::{glob_reply, tool_before_reply};
use serde_json::{Value, json};
use std::io::{self, BufRead, Write};

/// The conformance areas supported by the command line and JSON Lines runner.
pub const AREAS: &[&str] = &[
    "glob",
    "tool-before",
    "signing",
    "local-signature",
    "signals",
    "statements",
    "scrub",
    "substitute",
    "run-tests",
    "mutate",
];

/// The next action for a missing or unknown conformance area.
pub fn area_hint() -> String {
    format!(
        "Use {}.",
        AREAS
            .iter()
            .map(|area| format!("`{area}`"))
            .collect::<Vec<_>>()
            .join(" or ")
    )
}

/// The usage error for an unknown conformance area.
pub fn unknown_area(area: &str) -> String {
    format!("`{area}` is not a conformance area. {}", area_hint())
}

/// Answers each non-empty input line in order and flushes each reply.
pub fn run(area: &str, input: impl BufRead, mut output: impl Write) -> io::Result<()> {
    if !AREAS.contains(&area) {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            unknown_area(area),
        ));
    }
    let reply = match area {
        "glob" => glob_reply,
        "tool-before" => tool_before_or_hook_reply,
        "signing" => signing_reply,
        "local-signature" => local_signature_reply,
        "signals" => adlc_signals::conformance::reply,
        "statements" => statements_reply,
        "scrub" => scrub_reply,
        "substitute" => adlc_packs::mutation::substitute_reply,
        "run-tests" => adlc_packs::mutation::run_tests_reply,
        "mutate" => adlc_packs::mutation::mutate_reply,
        _ => unreachable!("every conformance area has a handler"),
    };
    for line in input.lines() {
        let line = line?;
        if line.trim().is_empty() {
            continue;
        }
        let answer = match serde_json::from_str::<Value>(&line) {
            Ok(input) => reply(&input),
            Err(error) => {
                json!({"id": null, "error": format!("Invalid JSON ({error}). Send a JSON object with an `id`.")})
            }
        };
        writeln!(output, "{answer}")?;
        output.flush()?;
    }
    Ok(())
}

/// `tool-before` with a Claude Code `PreToolUse` input under `hook` in place of `request`.
/// The core maps the input as the `pre-tool-use` hook does, then decides the call.
fn tool_before_or_hook_reply(input: &Value) -> Value {
    let Some(hook) = input.get("hook") else {
        return tool_before_reply(input);
    };
    if input.get("request").is_some() {
        return json!({"id":input["id"], "error":"Send `request` or `hook`, not both."});
    }
    match crate::claude_code::guard_call(hook) {
        Ok((tool, args)) => {
            let mut input = input.clone();
            if let Some(object) = input.as_object_mut() {
                object.remove("hook");
                object.insert("request".into(), json!({"tool": tool, "args": args}));
            }
            // The hook's own scratchpad field, as `pre-tool-use` sends it to the core.
            if let Some(folder) = crate::claude_code::scratchpad(hook)
                && let Some(context) = input["context"].as_object_mut()
            {
                context.insert("scratchpad".into(), json!(folder));
            }
            tool_before_reply(&input)
        }
        Err((reason, next)) => {
            json!({"id":input["id"], "decision":"deny", "reason":reason, "next":next})
        }
    }
}

fn scrub_reply(input: &Value) -> Value {
    let Some(text) = input["text"].as_str() else {
        return json!({"id":input["id"], "error":"Use a text string and a known-values array."});
    };
    let known = input["known"]
        .as_array()
        .into_iter()
        .flatten()
        .map(|v| v.as_str())
        .collect::<Option<Vec<_>>>();
    let Some(known) = known else {
        return json!({"id":input["id"], "error":"Use strings for known values."});
    };
    let text = adlc_evidence::scrub(text, &known);
    let again = adlc_evidence::scrub(&text, &known);
    json!({"id":input["id"], "text":text, "again":again})
}

fn statements_reply(input: &Value) -> Value {
    let result: Result<_, &str> = (|| {
        let ticket = input["ticket"].as_str().ok_or("Use a ticket string.")?;
        let entries = input["statements"]
            .as_array()
            .ok_or("Use an array of statement strings.")?
            .iter()
            .map(|s| {
                s.as_str()
                    .map(|s| format!("{s}\n").into_bytes())
                    .ok_or("Use statement strings.")
            })
            .collect::<Result<Vec<_>, _>>()?;
        let head: Option<adlc_evidence::Digest> = input
            .get("head")
            .map(|head| serde_json::from_value(head.clone()))
            .transpose()
            .map_err(|_| "Use a head digest with gitCommit and gitTree.")?;
        let tip = if adlc_evidence::closed_tip(&entries) {
            "closed"
        } else {
            "incomplete"
        };
        Ok((
            adlc_evidence::check_statements(ticket, &entries, head.as_ref()),
            tip,
        ))
    })();
    let mut reply = match result {
        Ok((Ok(()), tip)) => json!({"id":input["id"], "outcome":"valid", "chainTip":tip}),
        Ok((Err(error), tip)) => {
            json!({"id":input["id"], "outcome":error.message.split(':').next(), "chainTip":tip})
        }
        Err(error) => json!({"id":input["id"], "error":error}),
    };
    if let Some(repo) = input.get("usageRepo") {
        let outcome = match (repo.as_str(), input["ticket"].as_str()) {
            (Some(repo), Some(ticket)) => {
                match adlc_evidence::check_usage(std::path::Path::new(repo), ticket) {
                    Ok(adlc_evidence::UsageCheck::Checked) => "checked",
                    Ok(adlc_evidence::UsageCheck::NotChecked) => "not-checked",
                    Ok(adlc_evidence::UsageCheck::NoEntries) => "no-entries",
                    Err(adlc_evidence::UsageError::Missing(_)) => "usage-missing",
                    Err(adlc_evidence::UsageError::Mismatch(_)) => "usage-mismatch",
                    Err(adlc_evidence::UsageError::Other(_)) => "error",
                }
            }
            _ => "error",
        };
        reply["usageOutcome"] = json!(outcome);
    }
    reply
}

fn local_signature_reply(input: &Value) -> Value {
    let expected = match input["format"].as_str() {
        Some("sha1") => b"gpgsig".as_slice(),
        Some("sha256") => b"gpgsig-sha256".as_slice(),
        _ => return json!({"id": input["id"], "error": "Use sha1 or sha256 for format."}),
    };
    let shaped = adlc_evidence::signature_header(
        input["headers"].as_str().unwrap_or_default().as_bytes(),
        expected,
    );
    json!({"id": input["id"], "outcome": if shaped { "signature-shaped" } else { "no-signature" }})
}

fn signing_reply(input: &Value) -> Value {
    let result = (|| {
        let domain = adlc_evidence::Domain::parse(input["domain"].as_str().unwrap_or_default())
            .map_err(|_| "config-error")?;
        let v: adlc_evidence::HostVerification =
            serde_json::from_value(input["verification"].clone())
                .map_err(|_| "invalid-verification")?;
        // A `signing/delegated-signer.jsonl` vector: `baseConfig` and `policy` are the
        // trusted base's files. One that sets `signing.delegatedSigners` to `off` turns the
        // delegation off, and one whose signing settings do not parse is a config error,
        // never a silent file.
        let files: Vec<String> = ["baseConfig", "policy"]
            .iter()
            .filter_map(|name| input.get(*name))
            .map(Value::to_string)
            .collect();
        let files: Vec<&str> = files.iter().map(String::as_str).collect();
        let allowed =
            adlc_evidence::delegated_signers_allowed_in(&files).map_err(|_| "config-error")?;
        Ok::<_, &str>((
            adlc_evidence::judge_allowed(
                &v,
                &domain,
                input["step"].as_str().unwrap_or_default(),
                input["actor"].as_str().unwrap_or_default(),
                adlc_evidence::Allowed {
                    express: input["allowExpress"].as_bool().unwrap_or(false),
                    policy: input["allowPolicy"].as_bool().unwrap_or(false),
                    policy_waiver: input["allowPolicyWaiver"].as_bool().unwrap_or(false),
                    leader: input["allowLeader"].as_bool().unwrap_or(false),
                },
            ),
            allowed,
        ))
    })();
    // `delegation` is the delegation of the run. `signedBy` is the public key that signed
    // the statement; absent, it is the delegated key.
    let result = result.map(|(outcome, allowed)| match input.get("delegation") {
        Some(delegation) if allowed => {
            let field = |name: &str| {
                delegation
                    .get(name)
                    .and_then(Value::as_str)
                    .unwrap_or_default()
                    .to_string()
            };
            let delegation = adlc_evidence::Delegation {
                id: "remote-000000000000".into(),
                key: field("key"),
                expires: field("expires"),
                // A delegation from the owner's `delegate` decision names its issue time.
                from: delegation
                    .get("from")
                    .and_then(Value::as_str)
                    .map(str::to_string),
            };
            let signer = input["signedBy"]
                .as_str()
                .map_or_else(|| delegation.key.clone(), str::to_string);
            adlc_evidence::delegated_outcome(
                outcome,
                adlc_evidence::delegation_for_signer(&delegation, &signer),
                input["step"].as_str().unwrap_or_default(),
                input["actor"].as_str().unwrap_or_default(),
                input["source"]
                    .as_str()
                    .and_then(adlc_evidence::ApprovalSource::parse),
                input["time"].as_str().unwrap_or_default(),
                input["now"].as_str().unwrap_or_default(),
            )
            .0
        }
        _ => outcome,
    });
    let mut reply = match result {
        Ok(outcome) => serde_json::to_value(outcome).expect("serializable outcome"),
        Err(error) => json!({"outcome": error}),
    };
    reply["id"] = input["id"].clone();
    reply
}
