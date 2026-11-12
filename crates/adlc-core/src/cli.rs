//! The command line of `adlc-next`:
//! `adlc-next [--session S] [--run ID] start <request…> | next | done [--step ID]
//! | answer <qid> <text…> | status | why [step] | serve | conformance <area>`.
//! `adlc-next -V | --version` prints the version.

use crate::engine::Engine;
use crate::serve::serve;
use crate::steps;
use serde_json::{Value, json};
use std::io;

const USAGE: &str = "\
Usage: adlc-next [--session S] [--run ID] <verb>
       adlc-next -V | --version

Verbs:
  start <request…>        begin a run on this branch
  next                    show the open step again
  done [--step ID]        report the open step finished
  answer <qid> <text…>    submit the owner's answer, word for word
  status                  where the run is and who is waiting
  why [step]              why a step applies
  serve                   JSON Lines on stdin and stdout, for harness plugins
  conformance <area>      JSON Lines for glob or tool-before conformance checks
  debug provider --role R <packet…>  try a packet-only role through the AI Gateway
  doctor                  install or update the user-level OpenCode plugin

The session defaults to `cli`. Exit codes: 0 ok, 1 refused, 2 usage.";

/// Runs the command line and returns the exit code: 0 ok, 1 refusal, 2 usage.
pub fn main(args: Vec<String>) -> i32 {
    match run(args) {
        Ok(code) => code,
        Err(Usage(message)) => {
            eprintln!("adlc-next: {message}\n\n{USAGE}");
            2
        }
    }
}

struct Usage(String);

fn usage(message: &str) -> Usage {
    Usage(message.to_string())
}

fn run(args: Vec<String>) -> Result<i32, Usage> {
    let mut rest = args.into_iter();
    let mut session = "cli".to_string();
    let mut run_id: Option<String> = None;
    let verb = loop {
        match rest.next().as_deref() {
            Some("--session") => {
                session = rest
                    .next()
                    .ok_or_else(|| usage("--session needs a value."))?;
            }
            Some("--run") => {
                run_id = Some(rest.next().ok_or_else(|| usage("--run needs a run id."))?);
            }
            Some("-h" | "--help" | "help") => {
                println!("{USAGE}");
                return Ok(0);
            }
            Some("-V" | "--version") => {
                println!("adlc-next {}", crate::version());
                return Ok(0);
            }
            Some(verb) => break verb.to_string(),
            None => return Err(usage("Give a verb.")),
        }
    };
    let rest: Vec<String> = rest.collect();
    let mut request = json!({ "session": session, "op": verb });
    match verb.as_str() {
        "conformance" => {
            let [area] = rest.as_slice() else {
                return Err(usage(&format!(
                    "conformance needs one area. {}",
                    crate::conformance::area_hint()
                )));
            };
            if !crate::conformance::AREAS.contains(&area.as_str()) {
                return Err(usage(&crate::conformance::unknown_area(area)));
            }
            return Ok(
                match crate::conformance::run(area, io::stdin().lock(), io::stdout().lock()) {
                    Ok(()) => 0,
                    Err(error) => {
                        eprintln!(
                            "adlc-next: conformance stopped: {error}. Check the input and output pipes, then restart `adlc-next conformance {area}`."
                        );
                        1
                    }
                },
            );
        }
        "debug" => return crate::debug::provider(&rest, run_id.as_deref()).map_err(Usage),
        "start" => {
            if rest.is_empty() {
                return Err(usage("start needs the request text."));
            }
            request["request"] = json!(rest.join(" "));
        }
        "next" | "status" => no_more(&rest, &verb)?,
        "done" => match rest.as_slice() {
            [] => {}
            [flag, id] if flag == "--step" => request["step"] = json!(id),
            _ => return Err(usage("done takes only `--step ID`.")),
        },
        "answer" => {
            let [question, text @ ..] = rest.as_slice() else {
                return Err(usage("answer needs a question id and the answer text."));
            };
            if text.is_empty() {
                return Err(usage("answer needs the answer text after the question id."));
            }
            request["question"] = json!(question);
            request["text"] = json!(text.join(" "));
        }
        "why" => match rest.as_slice() {
            [] => {}
            [id] => request["step"] = json!(id),
            _ => return Err(usage("why takes at most one step id.")),
        },
        "serve" => {
            no_more(&rest, &verb)?;
            return Ok(serve_stdio());
        }
        "doctor" => {
            no_more(&rest, &verb)?;
            return Ok(crate::doctor::run(&mut io::stdout().lock()));
        }
        other => return Err(usage(&format!("`{other}` is not a verb."))),
    }
    if let Some(run_id) = run_id {
        request["run"] = json!(run_id);
    }
    let engine = engine()?;
    let reply: Value = engine.handle(&request);
    println!("{reply}");
    Ok(if reply["ok"] == Value::Bool(true) {
        0
    } else {
        1
    })
}

fn no_more(rest: &[String], verb: &str) -> Result<(), Usage> {
    if rest.is_empty() {
        Ok(())
    } else {
        Err(Usage(format!("{verb} takes no arguments.")))
    }
}

fn engine() -> Result<Engine, Usage> {
    let cwd = std::env::current_dir().map_err(|e| {
        Usage(format!(
            "cannot read the current folder ({e}). Run from a folder that exists."
        ))
    })?;
    // Internal test switch. Remove it when the placeholder table is retired.
    let table = match std::env::var_os("ADLC_NEXT_STEP_TABLE") {
        None => steps::builtin(),
        Some(value) if value == "builtin" => steps::builtin(),
        Some(value) if value == "stubs" => steps::stubs(),
        Some(value) if value == "build-steps" => steps::build_steps(),
        Some(_) => {
            return Err(usage(
                "Unknown ADLC_NEXT_STEP_TABLE. Use builtin, stubs or build-steps, or unset it.",
            ));
        }
    };
    Ok(Engine::new(cwd, table))
}

fn serve_stdio() -> i32 {
    let engine = match engine() {
        Ok(engine) => engine,
        Err(Usage(message)) => {
            eprintln!("adlc-next: {message}");
            return 2;
        }
    };
    let stdin = io::stdin();
    let stdout = io::stdout();
    match serve(&engine, stdin.lock(), stdout.lock()) {
        Ok(()) => 0,
        Err(e) => {
            eprintln!("adlc-next: serve stopped: {e}. Restart `adlc-next serve`.");
            1
        }
    }
}
