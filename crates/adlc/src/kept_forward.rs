//! A request of a run that a newer build cannot read, passed to the kept copy of the build that
//! started the run (contract §13, "The kept build").
//!
//! [`crate::engine::Engine::kept_build_for`] decides, before any write, whether a request goes to
//! a kept copy. This module holds what a [`Forward`] does then: one function for each way a request
//! reaches ADLC (the command line, a hook, `serve` and the MCP server). A forward never builds a
//! command from saved run data or from report text. The program is the kept copy that
//! [`crate::kept_build::usable_hash`] checked. Its arguments are fixed verbs, or the caller's own
//! arguments for the command line.
use serde_json::{Value, json};
use std::io::{self, BufRead, Read, Write};
use std::path::PathBuf;
use std::process::{Command, Stdio};

/// The variable that a forwarded process holds, so that it never forwards again. A process that
/// holds it also never forwards a request of its own children. The check that stops a request from
/// going round in a circle is that the copy is a different build ([`Forward`]); this is a second
/// stop.
pub const FORWARDED_ENV: &str = "ADLC_NEXT_FORWARDED";

/// The hidden verb that takes one request of the MCP server from stdin.
pub const FORWARD_VERB: &str = "__forward";

/// The `schema` field of the text that the MCP forward writes to the copy.
pub const SCHEMA: &str = "adlc.forward/1";

/// The most bytes that `__forward mcp` reads from stdin.
pub const INPUT_LIMIT: u64 = 4 * 1024 * 1024;

/// A kept copy that a request goes to.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Forward {
    /// The kept copy, as an absolute path in the folder beside the running binary.
    pub path: PathBuf,
    /// Its SHA-256, which is the run's recorded `sha256`.
    pub sha256: String,
    /// The build identity, when it is plain text.
    pub build: Option<String>,
    /// The fixture step table that the run uses, when it is not `builtin`. Only test builds have
    /// one: the copy then runs under that table.
    pub table: Option<String>,
}

/// What a kept copy printed for a hook, and its exit code.
#[derive(Debug)]
pub struct HookOutput {
    pub stdout: Vec<u8>,
    pub stderr: Vec<u8>,
    pub code: i32,
}

/// Why a forward did not give a reply.
#[derive(Debug)]
pub enum Failed {
    /// The copy did not start, or does not know the verb. Nothing was done: the caller goes on
    /// as without a forward.
    NotStarted(String),
    /// The copy started and gave no reply. It may have changed the run, so the caller does not
    /// send the request again.
    NoReply(String),
}

impl Forward {
    /// The sentence for the person: which build the run goes on with. The command line prints it
    /// on stderr before it hands over.
    pub fn notice(&self) -> String {
        format!(
            "adlc-next: this run goes on with {}, kept at {}, because the installed adlc-next cannot read it.",
            self.build.as_ref().map_or_else(
                || "the adlc-next that started it".to_owned(),
                |build| format!("adlc-next {build}, the build that started it")
            ),
            self.path.display()
        )
    }

    /// The `keptBuild` field of a reply that came from the copy.
    pub fn reply_field(&self) -> Value {
        json!({"build": self.build, "path": self.path.display().to_string()})
    }

    /// The refusal for a copy that started and gave no reply.
    pub fn no_reply_refusal(&self, why: &str) -> Value {
        crate::refusal::Refusal::new(
            "kept-build-failed",
            format!(
                "The kept build {} gave no reply ({why}). It may have done part of the request.",
                self.path.display()
            ),
            "Call status to see where the run is, then repeat the request once. If it fails again, tell the owner.",
        )
        .to_json()
    }

    fn command(&self) -> Command {
        let mut command = Command::new(&self.path);
        command.env(FORWARDED_ENV, "1");
        if let Some(table) = &self.table {
            command.env("ADLC_NEXT_STEP_TABLE", table);
        }
        command
    }

    /// Replaces this process with the copy, with the caller's own arguments (the command line).
    /// It returns only when the copy cannot start.
    #[cfg(unix)]
    pub fn exec(&self, args: &[String]) -> io::Error {
        use std::os::unix::process::CommandExt;
        self.command().args(args).exec()
    }

    #[cfg(not(unix))]
    pub fn exec(&self, _args: &[String]) -> io::Error {
        io::Error::other("ADLC passes requests to a kept build on Unix only")
    }

    /// Runs `<copy> hook <event>` with the hook input on its stdin, and gives its stdout, its
    /// stderr and its exit code. The output format stays the copy's own.
    pub fn hook(&self, event: &str, input: &str) -> Result<HookOutput, Failed> {
        let output = self
            .run(&["hook", event], input.as_bytes())
            .map_err(|error| Failed::NotStarted(error.to_string()))?;
        Ok(HookOutput {
            code: output.status.code().unwrap_or(1),
            stdout: output.stdout,
            stderr: output.stderr,
        })
    }

    /// Runs `<copy> __forward mcp` with the request on its stdin, and gives its reply. The verb
    /// runs the body of one MCP tool call and prints the reply.
    pub fn mcp(&self, request: &Value) -> Result<Value, Failed> {
        let input = json!({"schema": SCHEMA, "request": request}).to_string();
        let output = self
            .run(&[FORWARD_VERB, "mcp"], input.as_bytes())
            .map_err(|error| Failed::NotStarted(error.to_string()))?;
        let reply = String::from_utf8_lossy(&output.stdout)
            .lines()
            .rev()
            .find_map(|line| {
                serde_json::from_str::<Value>(line)
                    .ok()
                    .filter(Value::is_object)
            });
        match reply {
            Some(reply) => Ok(reply),
            // A copy that does not know the verb exits 2 before it reads anything.
            None if output.status.code() == Some(2) => Err(Failed::NotStarted(
                "the kept build does not take forwarded MCP calls".into(),
            )),
            None => Err(Failed::NoReply(format!(
                "it exited with {}",
                output
                    .status
                    .code()
                    .map_or_else(|| "a signal".to_owned(), |code| format!("code {code}"))
            ))),
        }
    }

    /// Runs `<copy> serve` with one request line, and gives each output line to `out`: the budget
    /// frames and the reply, as the copy wrote them. It gives the lines as they come.
    pub fn serve(
        &self,
        line: &str,
        mut out: impl FnMut(&str) -> io::Result<()>,
    ) -> Result<(), Failed> {
        let mut child = self
            .command()
            .arg("serve")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::inherit())
            .spawn()
            .map_err(|error| Failed::NotStarted(error.to_string()))?;
        if let Some(mut stdin) = child.stdin.take() {
            // The copy reads one line and then the end of its input.
            if let Err(error) = writeln!(stdin, "{}", line.trim_end()) {
                let _ = child.kill();
                let _ = child.wait();
                return Err(Failed::NotStarted(error.to_string()));
            }
        }
        let mut given = 0usize;
        if let Some(stdout) = child.stdout.take() {
            for text in io::BufReader::new(stdout).lines() {
                let Ok(text) = text else { break };
                out(&text).map_err(|error| Failed::NoReply(error.to_string()))?;
                given += 1;
            }
        }
        let status = child
            .wait()
            .map_err(|error| Failed::NoReply(error.to_string()))?;
        if given == 0 {
            return Err(Failed::NoReply(format!(
                "it exited with {}",
                status
                    .code()
                    .map_or_else(|| "a signal".to_owned(), |code| format!("code {code}"))
            )));
        }
        Ok(())
    }

    /// Starts the copy with `args`, writes `input` to its stdin from another thread, and waits for
    /// its output.
    fn run(&self, args: &[&str], input: &[u8]) -> io::Result<std::process::Output> {
        let mut child = self
            .command()
            .args(args)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()?;
        let mut stdin = child.stdin.take();
        let input = input.to_vec();
        let writer = std::thread::spawn(move || {
            if let Some(stdin) = stdin.as_mut() {
                // A copy that ends before it reads everything closes the pipe: not an error here.
                let _ = stdin.write_all(&input);
            }
        });
        let output = child.wait_with_output();
        let _ = writer.join();
        output
    }
}

/// The request in the text that `__forward mcp` reads from stdin: a JSON object with this
/// [`SCHEMA`] and a `request` object. Anything else is `None`.
pub fn read_mcp_input(mut input: impl Read) -> Option<Value> {
    let mut text = String::new();
    input
        .by_ref()
        .take(INPUT_LIMIT + 1)
        .read_to_string(&mut text)
        .ok()?;
    if text.len() as u64 > INPUT_LIMIT {
        return None;
    }
    let value: Value = serde_json::from_str(&text).ok()?;
    if value.get("schema").and_then(Value::as_str) != Some(SCHEMA) {
        return None;
    }
    value
        .get("request")
        .filter(|request| request.is_object())
        .cloned()
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;

    /// A copy that is a shell script, in a folder of its own.
    fn copy(folder: &crate::testutil::Scratch, name: &str, script: &str) -> Forward {
        let path = folder.path.join(name);
        crate::testutil::write_executable(&path, &format!("#!/bin/sh\n{script}\n"), 0o755);
        Forward {
            path,
            sha256: "a".repeat(64),
            build: Some("0.1.0".into()),
            table: None,
        }
    }

    #[test]
    fn a_forward_gives_what_the_copy_answers() {
        let folder = crate::testutil::temp_dir("kept-forward");
        // (name, the copy's script, what the MCP forward gives, what the hook forward gives)
        // The script prints the arguments, the marker and the first input line.
        let rows = [
            (
                "answers",
                "read line; echo \"{\\\"ok\\\":true,\\\"args\\\":\\\"$*\\\",\\\"marker\\\":\\\"$ADLC_NEXT_FORWARDED\\\"}\"",
                "reply",
                "0",
            ),
            ("does not know the verb", "exit 2", "not-started", "2"),
            ("fails without a reply", "exit 1", "no-reply", "1"),
            ("prints no JSON object", "echo hello", "no-reply", "0"),
        ];
        for (name, script, mcp, hook_code) in rows {
            let forward = copy(&folder, name.split(' ').next().unwrap(), script);
            let request = json!({"session": "s-1", "op": "next"});
            match (forward.mcp(&request), mcp) {
                (Ok(reply), "reply") => {
                    assert_eq!(reply["args"], "__forward mcp", "{name}: {reply}");
                    assert_eq!(reply["marker"], "1", "{name}: {reply}");
                }
                (Err(Failed::NotStarted(_)), "not-started")
                | (Err(Failed::NoReply(_)), "no-reply") => {}
                (other, _) => panic!("{name}: {other:?}"),
            }
            let hook = forward.hook("pre-tool-use", "{}").unwrap();
            assert_eq!(hook.code.to_string(), hook_code, "{name}");
            if mcp == "reply" {
                assert!(String::from_utf8_lossy(&hook.stdout).contains("hook pre-tool-use"));
            }
        }
        // A copy that is not there does not start, and no other program runs in its place.
        let missing = Forward {
            path: folder.path.join("missing"),
            sha256: "a".repeat(64),
            build: None,
            table: None,
        };
        assert!(matches!(
            missing.mcp(&json!({})),
            Err(Failed::NotStarted(_))
        ));
        // The input of `__forward mcp` is one request with the schema.
        let ok = json!({"schema": SCHEMA, "request": {"op": "next"}}).to_string();
        let rows = [
            ("good", ok.clone(), true),
            ("other schema", ok.replace("forward/1", "forward/2"), false),
            ("no request", json!({"schema": SCHEMA}).to_string(), false),
            (
                "request is text",
                json!({"schema": SCHEMA, "request": "next"}).to_string(),
                false,
            ),
            ("not JSON", "next".to_owned(), false),
        ];
        for (name, text, accepted) in rows {
            assert_eq!(
                read_mcp_input(text.as_bytes()).is_some(),
                accepted,
                "{name}"
            );
        }
    }
}
