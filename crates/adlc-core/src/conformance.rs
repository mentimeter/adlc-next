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
        "tool-before" => tool_before_reply,
        "signing" => signing_reply,
        "local-signature" => local_signature_reply,
        "signals" => adlc_signals::conformance::reply,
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
        Ok::<_, &str>(adlc_evidence::judge(
            &v,
            &domain,
            input["step"].as_str().unwrap_or_default(),
            input["actor"].as_str().unwrap_or_default(),
        ))
    })();
    let mut reply = match result {
        Ok(outcome) => serde_json::to_value(outcome).expect("serializable outcome"),
        Err(error) => json!({"outcome": error}),
    };
    reply["id"] = input["id"].clone();
    reply
}
