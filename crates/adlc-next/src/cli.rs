//! The command line of `adlc-next`:
//! `adlc-next [--session S] [--run ID] start [<request…>] | next | done [--step ID]
//! | answer <qid> [--reply WORDS] [<text…>] | status | rebase | runs | why [signal | step | reviewer.<id>] | report [--run ID] | feedback [--run ID]
//! | reopen [--run ID] ITEM…
//! | serve | conformance <area>
//! | update [v<version> | <branch>]`.
//! `adlc-next -V | --version` prints the version.

use adlc::engine::Engine;
use adlc::serve::{ExeIdentity, ParentWatch, serve_watched};
use serde_json::{Value, json};
use std::io::{self, IsTerminal, Read, Write};

/// The OpenCode session id that OpenCode sets in the shell of a session.
const OPENCODE_SESSION_ENV: &str = "OPENCODE_SESSION_ID";

/// The OpenCode session that an agent verb from a shell belongs to. The call names a valid
/// session id whose parent or root record is in this repository.
fn opencode_session(verb: &str, env: Option<&str>, cwd: &std::path::Path) -> Option<String> {
    if !adlc::claude_code::AGENT_VERBS.contains(&verb) {
        return None;
    }
    let id = env?;
    if !adlc::state::valid_session_id(id) {
        return None;
    }
    let repo = adlc::git::discover(cwd).ok()?;
    matches!(
        adlc::state::ancestry_checked(&repo.common_dir, id),
        Ok(adlc::state::Ancestry::Parent(_) | adlc::state::Ancestry::Root)
    )
    .then(|| id.to_owned())
}

/// Runs the command line and returns the exit code: 0 ok, 1 refusal, 2 usage.
pub fn main(args: Vec<String>) -> i32 {
    match run(args) {
        Ok(code) => code,
        Err(Usage(message)) => {
            eprintln!("adlc-next: {message}\n\n{}", crate::verbs::help());
            2
        }
    }
}

struct Usage(String);

fn usage(message: &str) -> Usage {
    Usage(message.to_string())
}

/// Read bounded packet replies without interpreting their JSON in the adapter.
fn add_judge_reply(request: &mut Value, value: &str) -> Result<(), Usage> {
    const LIMIT: usize = 256 * 1024;
    const MAX_REPLIES: usize = 16;
    let (id, path) = value
        .split_once('=')
        .ok_or_else(|| usage("Use --triage-reply ID=PATH, where PATH holds the agent's reply."))?;
    if id.is_empty()
        || id.len() > 128
        || !id.bytes().all(|b| b.is_ascii_hexdigit())
        || path.is_empty()
    {
        return Err(usage(
            "Use a hexadecimal packet ID and a nonempty path in --triage-reply ID=PATH.",
        ));
    }
    if request.get("triageReplies").is_none() {
        request["triageReplies"] = json!({});
    }
    let replies = request["triageReplies"]
        .as_object_mut()
        .expect("reply object");
    if replies.len() >= MAX_REPLIES || replies.contains_key(id) {
        return Err(usage("Use at most 16 distinct --triage-reply IDs."));
    }
    let file =
        std::fs::File::open(path).map_err(|_| usage("Cannot read the --triage-reply file."))?;
    let mut bytes = Vec::new();
    file.take((LIMIT + 1) as u64)
        .read_to_end(&mut bytes)
        .map_err(|_| usage("Cannot read the --triage-reply file."))?;
    if bytes.len() > LIMIT {
        return Err(usage("A --triage-reply file must be at most 256 KiB."));
    }
    let text =
        String::from_utf8(bytes).map_err(|_| usage("A --triage-reply file must be UTF-8."))?;
    replies.insert(id.into(), json!(text));
    Ok(())
}

/// Resolves a local `--run` id outside its own repository, through the configured list. A handle
/// or folder name is not looked up in another repository.
fn lookup_run_folder(
    current: Option<&adlc::git::Repo>,
    text: &str,
    folder: &mut Option<std::path::PathBuf>,
) -> Result<(), adlc::refusal::Refusal> {
    if !adlc::ids::is_ticket_id(text) {
        return Ok(());
    }
    if let Some(repo) = current {
        match adlc::state::load(&repo.common_dir, text) {
            Ok(_) => return Ok(()),
            Err(refusal) if refusal.code == "unknown-run" => {}
            Err(refusal) => return Err(refusal),
        }
    }
    *folder = Some(adlc::state::lookup_run(current, text)?);
    Ok(())
}

fn lookup_failure(verb: &str, refusal: &adlc::refusal::Refusal, force_json: bool) -> i32 {
    let reply = refusal.to_json();
    match verb {
        "report" => {
            eprintln!("adlc-next: {} {}", refusal.message, refusal.next);
            1
        }
        "stop" | "status" | "why" => {
            print_reply(verb, &reply, force_json);
            1
        }
        _ => {
            println!("{reply}");
            1
        }
    }
}

fn run(args: Vec<String>) -> Result<i32, Usage> {
    let cwd = std::env::current_dir().map_err(|_| usage("Run from a folder that exists."))?;
    let mut rest = args.into_iter();
    let mut session = "cli".to_string();
    let mut explicit_session = false;
    let mut run_id: Option<String> = None;
    let mut repeated_run = false;
    let verb = loop {
        match rest.next().as_deref() {
            Some("--session") => {
                explicit_session = true;
                session = rest
                    .next()
                    .ok_or_else(|| usage("--session needs a value."))?;
            }
            Some("--run") => {
                repeated_run |= run_id.is_some();
                run_id = Some(rest.next().ok_or_else(|| usage("--run needs a run id."))?);
            }
            Some("-h" | "--help" | "help") => {
                println!("{}", crate::verbs::help());
                return Ok(0);
            }
            Some("-V" | "--version") => {
                println!(
                    "{}",
                    adlc::build_info::current_version_line(io::stdout().is_terminal())
                );
                return Ok(0);
            }
            Some(verb) => break verb.to_string(),
            None => return Err(usage("Give a verb.")),
        }
    };
    let mut rest: Vec<String> = rest.collect();
    // Completion reads no eval settings and writes nothing; its words may include `--help`.
    if verb == "__complete" {
        return Ok(crate::completion::run(rest));
    }
    // An older core's `adlc-next update` asks the new build what it does with each open run.
    // It reads and writes nothing else.
    if verb == "__open-runs" {
        let table = adlc::cli_support::step_table().map_err(|refusal| Usage(refusal.message))?;
        let cwd = std::env::current_dir().map_err(|e| Usage(e.to_string()))?;
        println!("{}", adlc::update_preview::open_runs(&cwd, &table));
        return Ok(0);
    }
    // `start` runs this verb as a process of its own to install a newer release after its reply
    // (contract §7.1, "Automatic updates"). It prints nothing.
    if verb == "__auto-update" {
        return Ok(adlc::auto_update::main(&rest));
    }
    // A build that passes a request of the MCP server to a kept copy of an older build runs this
    // verb on the copy (contract §13, "The kept build"). It is not a command for a person.
    if verb == "__forward" {
        return Ok(forward_stdio(&rest));
    }
    if rest.as_slice() == ["--help"] {
        if verb == "confirm" {
            println!("confirm is an adlc_next tool action, not a command-line verb.\n");
        }
        println!("{}", crate::verbs::help());
        return Ok(0);
    }
    // A local `--run` takes a run id, or the handle, code or folder of one run in this clone's
    // store (contract §2, "Run folders"). A remote form names a run of another machine: its id.
    // Only resolve `--run` in `rest` for verbs that accept it as a flag, never inside free-form
    // request or answer text.
    let verb_accepts_run_flag = matches!(
        verb.as_str(),
        "report"
            | "artifacts"
            | "feedback"
            | "reopen"
            | "repin"
            | "stop"
            | "resume"
            | "move"
            | "approve"
    );
    let has_rest_run = verb_accepts_run_flag && rest.iter().any(|arg| arg == "--run");
    let remote = rest.iter().any(|arg| arg == "--remote");
    let current_repo = if !remote && (run_id.is_some() || has_rest_run) {
        adlc::git::discover(&cwd).ok()
    } else {
        None
    };
    if !remote
        && (run_id.is_some() || has_rest_run)
        && let Some(repo) = &current_repo
    {
        let select = |text: &str| adlc::state::select_run(&repo.common_dir, text).map_err(Usage);
        if let Some(text) = &run_id {
            run_id = Some(select(text)?);
        }
        if has_rest_run {
            let mut index = 0;
            while index + 1 < rest.len() {
                if rest[index] == "--" {
                    break;
                }
                if rest[index] == "--run" {
                    rest[index + 1] = select(&rest[index + 1])?;
                    index += 1;
                }
                index += 1;
            }
        }
    }
    let mut force_json = false;
    if matches!(verb.as_str(), "status" | "stop" | "why") {
        let count = rest.iter().filter(|arg| arg.as_str() == "--json").count();
        if count > 1 {
            return Err(usage("Pass --json at most once."));
        }
        force_json = count == 1;
        rest.retain(|arg| arg != "--json");
    }
    let mut run_folder: Option<std::path::PathBuf> = None;
    let lookup_verb = matches!(
        verb.as_str(),
        "stop" | "status" | "why" | "report" | "resume" | "reopen" | "artifacts"
    );
    if !remote && lookup_verb {
        if let Some(text) = run_id.clone() {
            if let Err(refusal) = lookup_run_folder(current_repo.as_ref(), &text, &mut run_folder) {
                return Ok(lookup_failure(&verb, &refusal, force_json));
            }
            run_id = Some(text);
        }
        if has_rest_run {
            let mut index = 0;
            while index + 1 < rest.len() {
                if rest[index] == "--" {
                    break;
                }
                if rest[index] == "--run" {
                    let text = rest[index + 1].clone();
                    if let Err(refusal) =
                        lookup_run_folder(current_repo.as_ref(), &text, &mut run_folder)
                    {
                        return Ok(lookup_failure(&verb, &refusal, force_json));
                    }
                    index += 1;
                }
                index += 1;
            }
        }
    }
    if let Some(folder) = &run_folder {
        std::env::set_current_dir(folder).map_err(|error| {
            usage(&format!(
                "Cannot enter the run's working tree {}: {error}.",
                folder.display()
            ))
        })?;
    }
    if verb == "report" {
        const FORM: &str = "Use adlc-next report [--run ID], without --session.";
        if explicit_session || repeated_run {
            return Err(usage(FORM));
        }
        let run = match rest.as_slice() {
            [] => run_id.as_deref(),
            [flag, id] if flag == "--run" && run_id.is_none() => Some(id.as_str()),
            _ => return Err(usage(FORM)),
        };
        // Loading eval mode can write temporary signing files. Report only reads.
        let folder = run_folder.as_deref().unwrap_or(&cwd);
        return Ok(match adlc::report::bundle(folder, run) {
            Ok(text) => {
                print!("{text}");
                0
            }
            Err(error) => {
                eprintln!("adlc-next: {error}");
                1
            }
        });
    }
    if verb == "artifacts" {
        const FORM: &str =
            "Use adlc-next artifacts [--run ID] [--publish [--yes]], without --session.";
        if explicit_session || repeated_run {
            return Err(usage(FORM));
        }
        let (mut run, mut publish, mut yes) = (run_id.clone(), false, false);
        let mut words = rest.iter();
        while let Some(word) = words.next() {
            match word.as_str() {
                "--run" if run.is_none() => {
                    run = Some(words.next().ok_or_else(|| usage(FORM))?.clone());
                }
                "--publish" if !publish => publish = true,
                "--yes" if !yes => yes = true,
                _ => return Err(usage(FORM)),
            }
        }
        if yes && !publish {
            return Err(usage(FORM));
        }
        use adlc::pull_request_step::artifacts::{Consent, rebuild};
        // The question goes to stderr: stdout holds the JSON reply.
        let mut ask = |question: &str| {
            eprint!("{question}");
            let mut answer = String::new();
            io::stdin().read_line(&mut answer).is_ok()
                && matches!(answer.trim().to_ascii_lowercase().as_str(), "y" | "yes")
        };
        let consent = if yes {
            Consent::Given
        } else if io::stdin().is_terminal() && io::stderr().is_terminal() {
            Consent::Ask(&mut ask)
        } else {
            Consent::Missing
        };
        // No engine and no run lock: the command writes only pages, their records and, with
        // consent, the description.
        let folder = run_folder.as_deref().unwrap_or(&cwd);
        let reply = rebuild(folder, run.as_deref(), publish, consent)
            .unwrap_or_else(|refusal| refusal.to_json());
        let known = adlc_evidence::known_from_env();
        let known: Vec<_> = known.iter().map(String::as_str).collect();
        println!("{}", adlc_evidence::scrub(&reply.to_string(), &known));
        return Ok(if reply["ok"] == true { 0 } else { 1 });
    }
    if verb == "feedback" {
        const FORM: &str = "Use adlc-next feedback [--run ID], without --session.";
        if explicit_session || repeated_run {
            return Err(usage(FORM));
        }
        let run = match rest.as_slice() {
            [] => run_id.as_deref(),
            [flag, id] if flag == "--run" && run_id.is_none() => Some(id.as_str()),
            _ => return Err(usage(FORM)),
        };
        // Feedback only reads: no eval setup, no engine and no run lock.
        let reply = adlc::feedback::read(&cwd, run).unwrap_or_else(|refusal| refusal.to_json());
        let known = adlc_evidence::known_from_env();
        let known: Vec<_> = known.iter().map(String::as_str).collect();
        println!("{}", adlc_evidence::scrub(&reply.to_string(), &known));
        return Ok(if reply["ok"] == true { 0 } else { 1 });
    }
    // `reopen --remote` signs a decision for another machine, as `approve --remote` does.
    if verb == "reopen" && !rest.iter().any(|arg| arg == "--remote") {
        const FORM: &str = "Use adlc-next reopen [--run ID] ITEM..., without --session.";
        if explicit_session || repeated_run {
            return Err(usage(FORM));
        }
        let mut run = run_id.clone();
        let mut items = Vec::new();
        let mut words = rest.iter();
        while let Some(word) = words.next() {
            match word.as_str() {
                "--run" if run.is_none() => {
                    run = Some(words.next().ok_or_else(|| usage(FORM))?.clone());
                }
                word if word.starts_with('-') => return Err(usage(FORM)),
                word => items.push(word.to_owned()),
            }
        }
        if items.is_empty() {
            return Err(usage(FORM));
        }
        let result = (|| {
            if !io::stdin().is_terminal() || !io::stdout().is_terminal() {
                return Err(adlc::refusal::Refusal::new(
                    "person-reopen-required",
                    "Only a person can reopen a run for a feedback round.",
                    "Show the person the items from adlc-next feedback. When the person says in chat which items to address or asks for another change, relay their words with the approve action and reopen.question from adlc-next feedback, with items only for the items they name, or ask for ADLC's page in an OpenCode chat (confirm kind reopen). Otherwise the person runs adlc-next reopen with the ids in a terminal.",
                ));
            }
            let table = adlc::cli_support::select_table(
                std::env::var_os("ADLC_NEXT_STEP_TABLE").as_deref(),
                adlc::cli_support::fixture_tables_enabled(),
            )
            .map_err(|message| {
                adlc::refusal::Refusal::new(
                    "config",
                    format!("Cannot load the step table: {message}"),
                    "Unset ADLC_NEXT_STEP_TABLE, then run adlc-next reopen again.",
                )
            })?;
            let folder = run_folder.as_deref().unwrap_or(&cwd);
            adlc::reopen::reopen(folder, run.as_deref(), &items, &table, &mut TerminalReopen)
        })();
        let reply = result.unwrap_or_else(|refusal| refusal.to_json());
        let known = adlc_evidence::known_from_env();
        let known: Vec<_> = known.iter().map(String::as_str).collect();
        println!("{}", adlc_evidence::scrub(&reply.to_string(), &known));
        return Ok(if reply["ok"] == true { 0 } else { 1 });
    }
    if verb == "runs" {
        if explicit_session || run_id.is_some() || !rest.is_empty() {
            return Err(usage(
                "Use adlc-next runs without arguments, --session or --run.",
            ));
        }
        // The run list only reads: no eval setup, no engine and no run lock.
        let now = adlc_base::clock::now_ms();
        let reply = match adlc::runs::list(&cwd, now) {
            Ok(runs) => serde_json::to_value(&runs).unwrap_or_else(|error| {
                adlc::refusal::Refusal::new(
                    "runs-unreadable",
                    format!("Cannot encode the run list: {error}."),
                    "Retry adlc-next runs, then report this error.",
                )
                .to_json()
            }),
            Err(refusal) => refusal.to_json(),
        };
        let known = adlc_evidence::known_from_env();
        let known: Vec<_> = known.iter().map(String::as_str).collect();
        println!(
            "{}",
            adlc::runs::escape_display(&adlc_evidence::scrub(&reply.to_string(), &known))
        );
        return Ok(if reply["ok"] == true { 0 } else { 1 });
    }
    if verb == "learn" {
        if explicit_session || run_id.is_some() {
            return Err(usage(LEARN_FORM));
        }
        // `learn export` takes no flag and `learn verify` takes its own. Every other form goes
        // through `learn_args`.
        let export = rest.first().is_some_and(|sub| sub == "export");
        if export && rest.len() > 1 {
            return Err(usage(LEARN_FORM));
        }
        let verify = if rest.first().is_some_and(|sub| sub == "verify") {
            Some(learn_verify_args(&rest[1..])?)
        } else {
            None
        };
        let (propose, retire, open_pr, statement, window) = if export || verify.is_some() {
            (false, false, false, None, learn_window())
        } else {
            learn_args(&rest)?
        };
        // No eval setup, no engine, no run lock and no model. The report, the export, verify
        // and a dry run of propose write nothing; --open-pr writes only through the host API.
        let reply = if (propose || retire)
            && (open_pr || statement.is_some())
            && let Some(refusal) =
                adlc::learn::propose::agent_refusal(&cwd, |name| std::env::var(name).ok())
        {
            refusal.to_json()
        } else if let Some((statement, head)) = verify {
            adlc::learn::verify::verify(&cwd, &statement, &head)
                .unwrap_or_else(|refusal| refusal.to_json())
        } else if export {
            adlc::learn::export::export(&cwd).unwrap_or_else(|refusal| refusal.to_json())
        } else if retire {
            adlc::learn::propose::GitHubHost::from_env(&cwd)
                .and_then(|host| {
                    let options = adlc::learn::retire::Options {
                        open_pr,
                        statement,
                        now: window.now,
                    };
                    adlc::learn::retire::retire(&cwd, options, &host)
                })
                .unwrap_or_else(|refusal| refusal.to_json())
        } else if propose {
            adlc::learn::propose::GitHubHost::from_env(&cwd)
                .and_then(|host| {
                    let options = adlc::learn::propose::Options {
                        window,
                        open_pr,
                        statement,
                    };
                    adlc::learn::propose::propose(&cwd, options, &host)
                })
                .unwrap_or_else(|refusal| refusal.to_json())
        } else {
            adlc::learn::report(&cwd, window).unwrap_or_else(|refusal| refusal.to_json())
        };
        let known = adlc_evidence::known_from_env();
        let known: Vec<_> = known.iter().map(String::as_str).collect();
        println!("{}", adlc_evidence::scrub(&reply.to_string(), &known));
        return Ok(if reply["ok"] == true { 0 } else { 1 });
    }
    if verb == "stats" {
        let (mut json, mut records, mut by) = (false, false, None);
        let mut args = rest.iter();
        while let Some(arg) = args.next() {
            match arg.as_str() {
                "--json" if !json => json = true,
                "--records" if !records => records = true,
                "--by" if by.is_none() => {
                    by = args
                        .next()
                        .and_then(|value| adlc::record_stats::By::parse(value));
                    if by.is_none() {
                        return Err(usage(STATS_FORM));
                    }
                }
                _ => return Err(usage(STATS_FORM)),
            }
        }
        if by.is_some() && !records {
            return Err(usage(STATS_FORM));
        }
        if explicit_session || run_id.is_some() {
            return Err(usage(STATS_FORM));
        }
        // No eval setup, no engine, no run lock and no model. Stats only reads.
        let reply = if records {
            adlc::record_stats::records(&cwd, by.unwrap_or(adlc::record_stats::By::Step))
        } else {
            adlc::stats::stats(&cwd)
        }
        .unwrap_or_else(|refusal| refusal.to_json());
        let known = adlc_evidence::known_from_env();
        let known: Vec<_> = known.iter().map(String::as_str).collect();
        let ok = reply["ok"] == true;
        if json {
            println!("{}", adlc_evidence::scrub(&reply.to_string(), &known));
        } else if ok {
            let text = if records {
                adlc::record_stats::render(&reply)
            } else {
                adlc::stats::render(&reply)
            };
            print!("{}", adlc_evidence::scrub(&text, &known));
        } else {
            let refusal = &reply["refusal"];
            let text = format!(
                "adlc-next: {} {}",
                refusal["message"].as_str().unwrap_or_default(),
                refusal["next"].as_str().unwrap_or_default()
            );
            eprintln!("{}", adlc_evidence::scrub(&text, &known));
        }
        return Ok(if ok { 0 } else { 1 });
    }
    // The owner's remote form signs a decision for a run on another machine, below.
    if verb == "update" && !rest.iter().any(|arg| arg == "--remote") {
        if explicit_session || run_id.is_some() {
            return Err(usage(
                "update takes no --session or --run. Use adlc-next update [v<version> | <branch>].",
            ));
        }
        // Update replaces the binary; it needs no repository, run or eval settings.
        let yes = rest.iter().filter(|arg| *arg == "--yes").count();
        if yes > 1 {
            return Err(usage("update takes --yes once."));
        }
        let rest: Vec<String> = rest.into_iter().filter(|arg| arg != "--yes").collect();
        return adlc::update::main(&rest, yes == 1).map_err(usage);
    }
    if matches!(verb.as_str(), "setup" | "disable" | "uninstall") {
        let usage_text = "Use adlc-next setup [claude-code] [opencode] [--project] [--detect], adlc-next disable [claude-code] [opencode] or adlc-next uninstall, without --session or --run. --project needs Claude Code, and --detect takes nothing else.";
        if explicit_session || run_id.is_some() {
            return Err(usage(usage_text));
        }
        let out = &mut io::stdout().lock();
        return match verb.as_str() {
            "setup" => {
                let options = setup_options(&rest).ok_or_else(|| usage(usage_text))?;
                Ok(adlc::harness_setup::setup(&options, out))
            }
            "disable" => {
                let harnesses = harness_names(&rest).ok_or_else(|| usage(usage_text))?;
                Ok(adlc::harness_setup::disable(&harnesses, out))
            }
            _ if rest.is_empty() => Ok(adlc::harness_setup::uninstall(out)),
            _ => Err(usage(usage_text)),
        };
    }
    if verb == "completion" {
        if explicit_session || run_id.is_some() {
            return Err(usage(
                "Use adlc-next completion zsh|bash|fish, without --session or --run.",
            ));
        }
        return adlc::completion::print_script(&rest).map_err(Usage);
    }
    if verb == "doctor" {
        let (mut run_static_checks, mut run_base_tests) = (false, false);
        let mut scope = Vec::new();
        let mut words = rest.iter();
        while let Some(flag) = words.next() {
            if flag == "--scope" {
                match words.next() {
                    Some(path) if !path.starts_with("--") => scope.push(path.clone()),
                    _ => {
                        return Err(usage(
                            "doctor --scope takes a path, for example doctor --run-base-tests --scope src/lib.rs.",
                        ));
                    }
                }
                continue;
            }
            let seen = match flag.as_str() {
                "--run-static-checks" => &mut run_static_checks,
                "--run-base-tests" => &mut run_base_tests,
                _ => {
                    return Err(usage(
                        "doctor takes no arguments except --run-static-checks, --run-base-tests and --scope <path>.",
                    ));
                }
            };
            if std::mem::replace(seen, true) {
                return Err(usage(&format!("doctor takes {flag} once.")));
            }
        }
        if !scope.is_empty() && !run_base_tests {
            return Err(usage(
                "doctor --scope limits the base tests, so it needs --run-base-tests. Use doctor --run-base-tests --scope <path>.",
            ));
        }
        // Doctor reports a bad eval config itself, so it runs before eval mode loads.
        let runs = adlc::doctor::Runs {
            static_checks: run_static_checks,
            base_tests: run_base_tests,
            base_test_scope: scope,
        };
        // Agents and scripts read the plain lines; a person at a terminal gets the sectioned view.
        if io::stdout().is_terminal() {
            let style = adlc::dashboard::render::Style::from_env(true, false);
            let cols = adlc::dashboard::render::terminal_columns(true);
            let mut view = adlc::doctor_view::View::new(io::stdout().lock(), style, cols);
            return Ok(adlc::doctor::run(&mut view, runs));
        }
        return Ok(adlc::doctor::run(&mut io::stdout().lock(), runs));
    }
    if verb == "hook" {
        let [event] = rest.as_slice() else {
            return Err(usage(
                "Use adlc-next hook session-start|pre-tool-use|stop, with the hook JSON on stdin.",
            ));
        };
        if explicit_session || run_id.is_some() {
            return Err(usage(
                "hook takes no --session or --run; the hook JSON names the session.",
            ));
        }
        let eval = adlc::eval::EvalMode::from_env(&cwd);
        return Ok(hook_stdio(event, eval));
    }
    if verb == "mcp" {
        if explicit_session || run_id.is_some() || !rest.is_empty() {
            return Err(usage(
                "mcp takes no arguments, --session or --run; each tool call names its session.",
            ));
        }
        return Ok(mcp_stdio());
    }
    // Under Claude Code, the session-start hook names the harness and the session.
    let claude = adlc::claude_code::cli_harness(|name| std::env::var(name).ok()).map_err(Usage)?;
    // A call that names a session that the session-start hook recorded comes from Claude Code,
    // even when its harness marker was removed. It must keep the marker (contract §8).
    if claude.is_none() {
        let env = |name: &str| std::env::var(name).ok().filter(|v| !v.trim().is_empty());
        let named = if explicit_session {
            Some(session.clone())
        } else {
            env(adlc::claude_code::SESSION_ENV).or_else(|| env("CLAUDE_CODE_SESSION_ID"))
        };
        // Reading files only: a plain call keeps its single repository discovery.
        // The record may be under any `.git` entry above the folder, so each one is read.
        let common_dirs = match &named {
            Some(_) => adlc::launch_env::common_dirs_by_files(&cwd),
            None => Ok(Vec::new()),
        };
        let common_dirs = match &common_dirs {
            Ok(dirs) => Ok(dirs.as_slice()),
            Err(why) => Err(why.as_str()),
        };
        if let Some(refusal) = adlc::launch_env::unmarked_session(common_dirs, named.as_deref()) {
            println!("{}", refusal.to_json());
            return Ok(2);
        }
    }
    if let Some(claude) = &claude
        && !explicit_session
        && let Some(id) = &claude.session
    {
        session = id.clone();
    }
    // Under OpenCode, an agent verb from the shell keeps the session id that OpenCode set
    // when the session has an ancestry record in this repository. Other calls stay `cli`.
    if claude.is_none()
        && !explicit_session
        && let Some(id) = opencode_session(
            &verb,
            std::env::var(OPENCODE_SESSION_ENV).ok().as_deref(),
            &cwd,
        )
    {
        session = id;
    }
    // Under Claude Code, a verb that changes run state runs only in the repository that the
    // session was started for, wherever the shell line ran it from (contract §8).
    if let Some(claude) = &claude
        && let Some(refusal) =
            adlc::claude_code::project_repo_refusal(&verb, &cwd, claude.project.as_deref())
    {
        println!("{}", refusal.to_json());
        return Ok(2);
    }
    // Under Claude Code, the agent's shell starts ADLC. A grant or eval value counts only
    // when the session-start hook saw it in Claude Code's launch environment (contract §8).
    // The route variables must match the launch environment too.
    if claude.is_some() {
        let common_dir = adlc::git::discover(&cwd).ok().map(|repo| repo.common_dir);
        if let Err(refusal) = adlc::launch_env::check_markers(
            common_dir.as_deref(),
            &session,
            adlc::claude_code::HARNESS,
            claude.as_ref().and_then(|claude| claude.project.as_deref()),
        )
        .and_then(|()| {
            adlc::launch_env::check(
                common_dir.as_deref(),
                &session,
                std::env::var_os(adlc::grant::VARIABLE).as_deref(),
                adlc::eval::process_env().as_deref(),
            )
        })
        .and_then(|()| {
            adlc::launch_env::check_routes(
                common_dir.as_deref(),
                &session,
                &adlc::routes::from_env(),
            )
        }) {
            println!("{}", refusal.to_json());
            return Ok(2);
        }
    }
    let eval = match adlc::eval::EvalMode::from_env(&cwd) {
        Ok(eval) => eval,
        // A missing program is not a usage error: say what to do and skip the help text.
        Err(e) if e.code == adlc::eval::MISSING_TOOL => {
            eprintln!("adlc-next: {} {}", e.message, e.next);
            return Ok(1);
        }
        Err(e) => return Err(usage(&format!("{} {}", e.message, e.next))),
    };
    // Like eval mode, a launch grant is read once, before the verb (contract §12).
    let grant = adlc::grant::LaunchGrant::from_env()
        .map_err(|e| usage(&format!("{} {}", e.message, e.next)))?;
    let mut request = json!({ "session": session, "op": verb });
    match verb.as_str() {
        "approve" | "stop" | "archive" | "reopen" | "answer" | "update" | "delegate"
        | "countersign" | "repin"
            if rest.iter().any(|arg| arg == "--remote") =>
        {
            return remote_decision(&verb, &rest, run_id, explicit_session, eval.is_some());
        }
        "archive" => {
            return Err(usage(
                "archive works only with --remote: adlc-next archive --remote --run ID [--key PATH]. In a chat, ask for the confirm action with kind archive.",
            ));
        }
        "delegate" => {
            return Err(usage(
                "delegate works only with --remote, in the owner's own clone: adlc-next delegate --remote --run ID [--key PATH].",
            ));
        }
        "countersign" => {
            return Err(usage(
                "countersign works only with --remote, in the owner's own clone: adlc-next countersign --remote --run ID [--key PATH].",
            ));
        }
        "dashboard" | "dash" => {
            let mut open_number = None;
            let mut port: u16 = 0;
            let mut args = rest.iter();
            while let Some(arg) = args.next() {
                match arg.as_str() {
                    "--once" | "--json" | "--all" | "--ascii" | "--web" | "--cli" | "--no-open"
                    | "--serve" => {}
                    "--port" => {
                        port = args
                            .next()
                            .and_then(|n| n.parse::<u16>().ok())
                            .ok_or_else(|| usage("Use --port with a port number."))?;
                    }
                    "--open" if open_number.is_none() => {
                        open_number = Some(
                            args.next()
                                .and_then(|n| n.parse::<usize>().ok())
                                .filter(|n| *n > 0)
                                .ok_or_else(|| usage("Use --open with a positive row number."))?,
                        );
                    }
                    _ => {
                        return Err(usage(
                            "Use adlc-next dashboard [--web | --cli | --once | --json] [--all] [--ascii] [--port N] [--no-open] [--open N], without --session or --run.",
                        ));
                    }
                }
            }
            let serve = rest.iter().any(|arg| arg == "--serve");
            if explicit_session
                || run_id.is_some()
                || (open_number.is_some()
                    && rest.iter().any(|arg| arg == "--once" || arg == "--json"))
                || (serve
                    && rest.iter().any(|arg| {
                        arg == "--once"
                            || arg == "--json"
                            || arg == "--cli"
                            || arg == "--web"
                            || arg == "--no-open"
                    }))
            {
                return Err(usage(
                    "Use adlc-next dashboard [--web | --cli | --once | --json] [--serve] [--all] [--ascii] [--port N] [--no-open] [--open N], without --session or --run; --open cannot be combined with --once or --json; --serve cannot be combined with --once, --json, --cli, --web or --no-open.",
                ));
            }
            let cwd = std::env::current_dir().map_err(|_| usage("Run from a folder that exists. Use adlc-next dashboard [--once] [--json] [--all] [--ascii]."))?;
            let now = adlc_base::clock::now_ms();
            let list = adlc::dashboard::repos::configured_path();
            match adlc::dashboard::collect(
                &cwd,
                list.as_deref(),
                rest.iter().any(|arg| arg == "--all"),
                now,
            ) {
                Ok(mut view) => {
                    let terminal = io::stdin().is_terminal() && io::stdout().is_terminal();
                    if let Some(number) = open_number {
                        let Some(row) = view.runs.iter().find(|row| row.n == number) else {
                            eprintln!(
                                "No dashboard row {number}. Run adlc-next dashboard --once and choose a visible row."
                            );
                            return Ok(1);
                        };
                        if !terminal {
                            if let Some(command) = adlc::dashboard::live::open_command(row) {
                                println!("{command}");
                                return Ok(0);
                            }
                            eprintln!(
                                "No usable session command is available for row {number}. Check the run's session and worktree."
                            );
                            return Ok(1);
                        }
                        return Ok(match adlc::dashboard::live::open_session(row) {
                            Ok(status) if status.success() => 0,
                            Ok(status) => {
                                eprintln!(
                                    "OpenCode exited with {status}. Check the session and try again."
                                );
                                1
                            }
                            Err(error) => {
                                eprintln!(
                                    "Cannot open the session: {error}. Check OpenCode and the worktree, then try again."
                                );
                                1
                            }
                        });
                    }
                    let snapshot_only = rest.iter().any(|arg| arg == "--once" || arg == "--json");
                    let cli_view = rest.iter().any(|arg| arg == "--cli");
                    let web_view = rest.iter().any(|arg| arg == "--web")
                        || (!cli_view
                            && terminal
                            && std::env::var("TERM").ok().as_deref() != Some("dumb"));
                    if serve || (!snapshot_only && web_view) {
                        return Ok(
                            match adlc::dashboard::web::run(adlc::dashboard::web::Options {
                                cwd: cwd.clone(),
                                list: list.clone(),
                                all: rest.iter().any(|arg| arg == "--all"),
                                port,
                                open_browser: !serve && !rest.iter().any(|arg| arg == "--no-open"),
                                serve,
                                eval: eval.clone(),
                            }) {
                                Ok(()) => 0,
                                Err(error) => {
                                    eprintln!(
                                        "Cannot run the web dashboard: {error}. Retry, or use --cli for the terminal view."
                                    );
                                    1
                                }
                            },
                        );
                    }
                    if !snapshot_only
                        && adlc::dashboard::live::available(
                            io::stdin().is_terminal(),
                            io::stdout().is_terminal(),
                            std::env::var("TERM").ok().as_deref(),
                        )
                    {
                        return Ok(
                            match adlc::dashboard::live::run(
                                &cwd,
                                list.as_deref(),
                                view,
                                rest.iter().any(|arg| arg == "--all"),
                                rest.iter().any(|arg| arg == "--ascii"),
                                eval.as_ref(),
                            ) {
                                Ok(()) => 0,
                                Err(error) => {
                                    eprintln!(
                                        "Cannot run the live dashboard: {error}. Retry with --once."
                                    );
                                    1
                                }
                            },
                        );
                    }
                    adlc::dashboard::enrich_from_opencode(&mut view);
                    if cfg!(windows) && !rest.iter().any(|arg| arg == "--once" || arg == "--json") {
                        eprintln!(
                            "The live dashboard needs a Unix terminal; showing --once instead."
                        );
                    }
                    if rest.iter().any(|arg| arg == "--json") {
                        match serde_json::to_string(&view) {
                            Ok(json) => println!("{json}"),
                            Err(error) => {
                                eprintln!(
                                    "Cannot encode the dashboard: {error}. Retry adlc-next dashboard --once, then report this error."
                                );
                                return Ok(1);
                            }
                        }
                    } else {
                        let output_terminal = io::stdout().is_terminal();
                        let cols = adlc::dashboard::render::terminal_columns(output_terminal);
                        let style = adlc::dashboard::render::Style::from_env(
                            output_terminal,
                            rest.iter().any(|arg| arg == "--ascii"),
                        );
                        let text = if terminal {
                            adlc::dashboard::render::table(&view, cols, style)
                        } else {
                            adlc::dashboard::render::table_with_open_commands(&view, cols, style)
                        };
                        print!("{text}");
                    }
                    return Ok(0);
                }
                Err(error) => {
                    if rest.iter().any(|arg| arg == "--json") {
                        println!("{}", error.to_json());
                    } else {
                        eprintln!("{} {}", error.message, error.next);
                    }
                    return Ok(1);
                }
            }
        }
        "settings" => {
            let known = match rest.as_slice() {
                [] => true,
                [action, _, _] => action == "set",
                [action, _] => action == "unset",
                _ => false,
            };
            if !known {
                return Err(usage(
                    "Use settings, settings set <key> <value> or settings unset <key>.",
                ));
            }
            let cwd =
                std::env::current_dir().map_err(|_| usage("Run from a folder that exists."))?;
            let result = match rest.as_slice() {
                [] => adlc::settings::list(&cwd),
                [_, key] => adlc::settings::unset(&cwd, key),
                _ => adlc::settings::set(&cwd, &rest[1], &rest[2]),
            };
            let reply = result.unwrap_or_else(|error| error.for_owner().to_json());
            println!("{reply}");
            return Ok(if reply["ok"] == true { 0 } else { 1 });
        }
        "repin" => {
            const FORM: &str = "Use adlc-next repin [--run ID] --address NAME=ADDRESS..., or repin --remote --run ID --routes DIGEST --address NAME=ADDRESS... [--key PATH], without --session. Copy the command from the route-changed refusal.";
            if explicit_session || repeated_run {
                return Err(usage(FORM));
            }
            let mut addresses = Vec::new();
            let mut words = rest.iter();
            while let Some(word) = words.next() {
                match word.as_str() {
                    "--run" if run_id.is_none() => {
                        run_id = Some(words.next().ok_or_else(|| usage(FORM))?.clone());
                    }
                    "--address" => {
                        addresses.push(words.next().ok_or_else(|| usage(FORM))?.clone());
                    }
                    _ => return Err(usage(FORM)),
                }
            }
            if addresses.is_empty() {
                return Err(usage(FORM));
            }
            let result = (|| {
                if eval.is_some() {
                    return Err(adlc::approve::eval_refusal());
                }
                // Only the owner re-pins: the agent's shell has no terminal.
                if !io::stdin().is_terminal() || !io::stdout().is_terminal() {
                    return Err(adlc::refusal::Refusal::new(
                        "person-repin-required",
                        "adlc-next repin needs the owner at a terminal. The agent never re-pins.",
                        String::from("Show the owner the route-changed refusal. The owner accepts the re-pin in chat, which you relay with the approve action, or on ADLC's page in an OpenCode chat (confirm kind repin). Otherwise the owner signs the repin --remote command from their own clone, runs adlc-next repin in their own terminal, or stops the run."),
                    )
                    .for_owner());
                }
                let repo = adlc::git::discover(&cwd)?;
                adlc::repin::terminal(&repo, run_id.as_deref(), &addresses, &mut |text| {
                    // Keep stdout for the JSON reply.
                    eprintln!(
                        "{text}\n\nType {} to accept this re-pin:",
                        adlc::repin::CONFIRM_WORD
                    );
                    if io::stderr().flush().is_err() {
                        return false;
                    }
                    let mut line = String::new();
                    io::stdin().read_line(&mut line).is_ok()
                        && line.trim() == adlc::repin::CONFIRM_WORD
                })
            })();
            let reply = result.unwrap_or_else(|refusal| refusal.to_json());
            println!("{reply}");
            return Ok(if reply["ok"] == true { 0 } else { 1 });
        }
        "stop" => {
            if explicit_session {
                return Err(usage(
                    "stop takes no --session. Run adlc-next stop without --session; use --run ID to select a run.",
                ));
            }
            match rest.as_slice() {
                [] => {}
                [flag, id] if flag == "--run" => run_id = Some(id.clone()),
                _ => return Err(usage("stop takes only --run ID.")),
            }
            let result = (|| {
                if !io::stdin().is_terminal() || !io::stdout().is_terminal() {
                    return Err(adlc::refusal::Refusal::new(
                        "person-stop-required",
                        "Only a person can stop a run.",
                        if eval.is_some() {
                            adlc::approve::EVAL_STOP_NEXT
                        } else if in_claude_code() {
                            "While a question is open in the run and the run base allows a relayed chat approval, call adlc_next with action chat-stop when the owner says in chat to stop the run, with that question's id as question and their words verbatim as reply. Otherwise the owner stops the run from an OpenCode chat: in this repository with confirm kind remote-run, action stop, or in their own clone with confirm kind remote-decision, action stop. The last route is that the owner types adlc-next stop in their own terminal app. A command button in a chat app does not count."
                        } else {
                            "When the owner asks in chat to stop the run, call confirm with kind stop and the run id, then relay their go-ahead verbatim in reply, or show the page that it returns. Otherwise the owner types adlc-next stop in their own terminal app. A command button in a chat app does not count."
                        },
                    ));
                }
                let cwd = match &run_folder {
                    Some(folder) => folder.clone(),
                    None => std::env::current_dir().map_err(|_| {
                        adlc::refusal::Refusal::new(
                            "no-repo",
                            "Cannot read the current folder.",
                            "Run adlc-next stop from a git repository.",
                        )
                    })?,
                };
                let repo = adlc::git::discover(&cwd)?;
                adlc::stop::stop_with_eval(
                    &repo,
                    run_id.as_deref(),
                    &mut TerminalConfirm,
                    eval.as_ref(),
                )
            })();
            let reply = result.unwrap_or_else(|refusal| refusal.to_json());
            print_reply(&verb, &reply, force_json);
            return Ok(if reply["ok"] == true { 0 } else { 1 });
        }
        "resume" => {
            if explicit_session {
                return Err(usage(
                    "resume takes no --session. Run adlc-next resume without --session; use --run ID to select a run.",
                ));
            }
            match rest.as_slice() {
                [] => {}
                [flag, id] if flag == "--run" && run_id.is_none() => run_id = Some(id.clone()),
                _ => return Err(usage("resume takes only --run ID.")),
            }
            let result = (|| {
                if eval.is_some() {
                    return Err(adlc::refusal::Refusal::new(
                        "resume-eval",
                        "An eval run cannot resume.",
                        "Start a new eval run.",
                    ));
                }
                if !io::stdin().is_terminal() || !io::stdout().is_terminal() {
                    // Only the owner decides that a stopped run continues.
                    return Err(adlc::refusal::Refusal::new(
                        "person-resume-required",
                        "Only a person can resume a stopped run.",
                        "Ask the owner to confirm kind resume on ADLC's page in an OpenCode chat, or to run adlc-next resume in a terminal, in the checkout of the run's branch.",
                    ));
                }
                let folder = run_folder.as_deref().unwrap_or(&cwd);
                let repo = adlc::git::discover(folder)?;
                adlc::resume::resume(
                    &repo,
                    &adlc::cli_support::step_table()?,
                    run_id.as_deref(),
                    &mut TerminalResume,
                )
            })();
            let reply = result.unwrap_or_else(|refusal| refusal.to_json());
            println!("{reply}");
            return Ok(if reply["ok"] == true { 0 } else { 1 });
        }
        "restack" => {
            if explicit_session || run_id.is_some() || !rest.is_empty() {
                return Err(usage(
                    "restack takes no arguments. Run adlc-next restack in the checkout of the run's branch.",
                ));
            }
            let result = (|| {
                if eval.is_some() {
                    return Err(adlc::refusal::Refusal::new(
                        "restack-eval",
                        "An eval run cannot restack.",
                        "Stop the eval run and start a new one on the current default branch.",
                    ));
                }
                adlc::restack::run(&cwd)
            })();
            let reply = result.unwrap_or_else(|refusal| refusal.to_json());
            println!("{reply}");
            return Ok(if reply["ok"] == true { 0 } else { 1 });
        }
        "move" => {
            if explicit_session {
                return Err(usage(
                    "move takes no --session. Run adlc-next move without --session; use --run ID to select a run.",
                ));
            }
            match rest.as_slice() {
                [] => {}
                [flag, id] if flag == "--run" && run_id.is_none() => run_id = Some(id.clone()),
                _ => return Err(usage("move takes only --run ID.")),
            }
            let result = (|| {
                if eval.is_some() {
                    return Err(adlc::refusal::Refusal::new(
                        "move-eval",
                        "An eval run cannot move onto a newer base.",
                        "Stop the eval run and start a new one on the current default branch.",
                    ));
                }
                if !io::stdin().is_terminal() || !io::stdout().is_terminal() {
                    // Only a person confirms the handoff and the signing of replayed commits.
                    return Err(adlc::refusal::Refusal::new(
                        "person-move-required",
                        "Only a person can move an approved run onto a newer base.",
                        "Ask the owner to confirm kind move on ADLC's page in an OpenCode chat, or to run adlc-next move in a terminal.",
                    ));
                }
                let cwd = std::env::current_dir().map_err(|_| {
                    adlc::refusal::Refusal::new(
                        "no-repo",
                        "Cannot read the current folder.",
                        "Run adlc-next move from a git repository.",
                    )
                })?;
                adlc::base_move::run(&cwd, run_id.as_deref(), &mut TerminalMove)
            })();
            let reply = result.unwrap_or_else(|refusal| refusal.to_json());
            println!("{reply}");
            return Ok(if reply["ok"] == true { 0 } else { 1 });
        }
        "grant" => {
            if eval.is_some() {
                eprintln!(
                    "adlc-next: a grant does not apply to an eval run; unset ADLC_NEXT_EVAL."
                );
                return Ok(1);
            }
            if explicit_session || run_id.is_some() {
                return Err(usage("grant takes no --session or --run."));
            }
            let mut scope = None;
            let mut expires = None;
            let mut standing = false;
            let mut options = rest.iter();
            while let Some(flag) = options.next() {
                match flag.as_str() {
                    "--scope" if scope.is_none() => {
                        scope = Some(
                            options
                                .next()
                                .ok_or_else(|| usage("grant --scope needs gate names or all."))?
                                .clone(),
                        )
                    }
                    "--expires" if expires.is_none() => {
                        expires = Some(
                            options
                                .next()
                                .ok_or_else(|| {
                                    usage("grant --expires needs a duration such as 8h or 7d.")
                                })?
                                .clone(),
                        )
                    }
                    "--standing" if !standing => standing = true,
                    _ => {
                        return Err(usage(
                            "Use grant --scope GATES|all --expires DURATION [--standing].",
                        ));
                    }
                }
            }
            let (Some(scope), Some(expires)) = (scope, expires) else {
                return Err(usage(
                    "grant needs --scope GATES|all and --expires DURATION, such as --scope all --expires 8h.",
                ));
            };
            // Only a person grants: the agent's shell has no terminal (contract §12).
            let reply = if !io::stdin().is_terminal() || !io::stdout().is_terminal() {
                adlc::refusal::Refusal::new(
                    "person-grant-required",
                    "adlc-next grant needs a person at a terminal.",
                    "Ask the owner to grant the run on ADLC's page in an OpenCode chat (confirm kind grant with params scope and expires), or to run adlc-next grant in their terminal.",
                )
                .to_json()
            } else {
                let cwd =
                    std::env::current_dir().map_err(|_| usage("Run from a git repository."))?;
                adlc::grant::create(&cwd, &scope, &expires, standing)
                    .unwrap_or_else(|refusal| refusal.to_json())
            };
            println!(
                "{}",
                serde_json::to_string_pretty(&reply).expect("grant reply")
            );
            return Ok(if reply["ok"] == true { 0 } else { 1 });
        }
        "approve" if rest.as_slice() == ["--chat"] => {
            if eval.is_some() {
                println!("{}", adlc::approve::eval_refusal().to_json());
                return Ok(1);
            }
            if run_id.is_some() {
                return Err(usage(
                    "approve --chat takes no --run; the chat session names the run.",
                ));
            }
            return Ok(approve_chat());
        }
        "approve" => {
            if eval.is_some() {
                println!("{}", adlc::approve::eval_refusal().to_json());
                return Ok(1);
            }
            if !io::stdin().is_terminal() || !io::stdout().is_terminal() {
                eprintln!(
                    "adlc-next: this command requires a terminal. For approval in chat, relay the owner's words with the adlc_next approve action and the current approval id."
                );
                return Ok(1);
            }
            let mut skip = false;
            let mut waive: Option<String> = None;
            let mut options = rest.iter();
            while let Some(flag) = options.next() {
                match flag.as_str() {
                    "--run" => {
                        run_id = Some(
                            options
                                .next()
                                .ok_or_else(|| usage("approve --run needs an ID."))?
                                .clone(),
                        )
                    }
                    "--without-team-review" if !skip && waive.is_none() => skip = true,
                    "--waive" if !skip && waive.is_none() => {
                        waive = Some(
                            options
                                .next()
                                .ok_or_else(|| usage("approve --waive needs a step."))?
                                .clone(),
                        )
                    }
                    _ => {
                        return Err(usage(
                            "Use approve [--run ID] [--without-team-review], approve [--run ID] --waive STEP, or approve --chat.",
                        ));
                    }
                }
            }
            let cwd = std::env::current_dir().map_err(|_| usage("Run from a git repository."))?;
            let result = (|| {
                let repo = adlc::git::discover(&cwd)?;
                let run = match run_id {
                    Some(id) => id,
                    None => {
                        adlc::state::find_run(
                            &repo.common_dir,
                            repo.branch.as_deref().unwrap_or_default(),
                        )
                        .ok_or_else(|| {
                            adlc::refusal::Refusal::new(
                                "no-run",
                                "No run on this branch.",
                                "Call start first.",
                            )
                        })?
                        .run
                    }
                };
                if let Some(step) = &waive {
                    adlc::waive::waive(&repo, &run, step, &mut confirm_waiver)
                } else if skip {
                    adlc::approve::approve_without_team_review(&repo, &run, &mut TerminalConfirm)
                } else {
                    adlc::approve::approve(&repo, &run, &mut TerminalConfirm)
                }
            })();
            return Ok(match result {
                Ok(commit) => {
                    println!("{commit}");
                    0
                }
                Err(e) => {
                    if e.code == "team-review-pending" {
                        eprintln!("{}: {} {}", e.code, e.message, e.next);
                    } else {
                        eprintln!("{} {}", e.message, e.next);
                    }
                    1
                }
            });
        }
        "verify" => {
            #[cfg(not(unix))]
            eprintln!(
                "Note: the trusted-program write-access check is Unix-only; on this platform only program location is checked."
            );
            return if rest.iter().any(|arg| arg == "--chain") {
                verify_chain(&rest, eval.as_ref())
            } else {
                adlc_gate::cli::run(&rest).map_err(Usage)
            };
        }
        "conformance" => {
            let [area] = rest.as_slice() else {
                return Err(usage(&format!(
                    "conformance needs one area. {}",
                    adlc::conformance::area_hint()
                )));
            };
            if !adlc::conformance::AREAS.contains(&area.as_str()) {
                return Err(usage(&adlc::conformance::unknown_area(area)));
            }
            return Ok(
                match adlc::conformance::run(area, io::stdin().lock(), io::stdout().lock()) {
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
        "review-eval" => return adlc::review_eval::run(&rest).map_err(Usage),
        "measure" => {
            if explicit_session || run_id.is_some() {
                return Err(usage(adlc::measure_verb::USAGE));
            }
            return adlc::measure_verb::run(&rest).map_err(Usage);
        }
        "start" => {
            let mut text = rest.as_slice();
            let text = loop {
                text = match text {
                    [flag, id, more @ ..]
                        if flag == "--grant" && request.get("grant").is_none() =>
                    {
                        request["grant"] = json!(id);
                        more
                    }
                    [flag] if flag == "--grant" => {
                        return Err(usage("start --grant needs a grant id."));
                    }
                    [flag, level, more @ ..]
                        if flag == "--artifacts" && request.get("artifacts").is_none() =>
                    {
                        request["artifacts"] = json!(level);
                        more
                    }
                    [flag] if flag == "--artifacts" => {
                        return Err(usage(
                            "start --artifacts needs a level: off, complex, most or every.",
                        ));
                    }
                    [flag, level, more @ ..]
                        if flag == "--diagram" && request.get("diagram").is_none() =>
                    {
                        request["diagram"] = json!(level);
                        more
                    }
                    [flag] if flag == "--diagram" => {
                        return Err(usage(
                            "start --diagram needs a level: off, complex, most or every.",
                        ));
                    }
                    // The model of a work role for this run (contract §7.2, "Models for one
                    // run"). `--model WORDS` names no role. `--set models.ROLE=ID` is the same.
                    // A setting for one run that a person typed (contract §12, "Settings for one
                    // run").
                    [flag, value, more @ ..]
                        if flag == "--set" && !value.starts_with("models.") =>
                    {
                        set_flag(&mut request, value);
                        more
                    }
                    [flag, value, more @ ..] if flag == "--model" || flag == "--set" => {
                        // Best effort, as for settings: a malformed value is skipped with a
                        // warning, and a later model of a role replaces the earlier one.
                        let named = if flag == "--set" {
                            value
                                .strip_prefix("models.")
                                .and_then(|rest| rest.split_once('='))
                        } else {
                            Some(
                                value
                                    .split_once('=')
                                    .unwrap_or((adlc::run_models::ANY_ROLE, value.as_str())),
                            )
                        };
                        match named {
                            Some((role, words)) => {
                                request[adlc::run_models::FIELD][role] = json!(words);
                            }
                            None => eprintln!(
                                "adlc-next: ignoring --set {value}: it takes KEY=VALUE, such as models.builder=acme/large."
                            ),
                        }
                        more
                    }
                    [flag] if flag == "--model" || flag == "--set" => {
                        return Err(usage(&format!(
                            "start {flag} needs a value, such as builder=acme/large."
                        )));
                    }
                    // A fresh session that a long chat handed off (contract §7.2, "A long chat
                    // at `start`").
                    [flag, id, more @ ..]
                        if flag == "--handoff" && request.get("handoff").is_none() =>
                    {
                        request["handoff"] = json!(id);
                        more
                    }
                    [flag] if flag == "--handoff" => {
                        return Err(usage("start --handoff needs the id of a hand-off."));
                    }
                    // The agent's context of the chat, from a file (contract §7.2, "The start
                    // context").
                    [flag, path, more @ ..]
                        if flag == "--context-file" && request.get("context").is_none() =>
                    {
                        let text = std::fs::read_to_string(path).map_err(|error| {
                            usage(&format!(
                                "start --context-file cannot read {path}: {error}. Write the context to a readable UTF-8 file and pass its path."
                            ))
                        })?;
                        request["context"] = json!(text);
                        more
                    }
                    [flag] if flag == "--context-file" => {
                        return Err(usage(
                            "start --context-file needs the path of a file that holds the context.",
                        ));
                    }
                    // The agent's reading of the owner's words: they name no change, so ADLC
                    // asks the owner what the run should change.
                    [flag, kind, more @ ..]
                        if flag == "--request-kind"
                            && request.get(adlc::start_goal::FIELD).is_none() =>
                    {
                        request[adlc::start_goal::FIELD] = json!(kind);
                        more
                    }
                    [flag] if flag == "--request-kind" => {
                        return Err(usage(&format!(
                            "start --request-kind needs a value: {}.",
                            adlc::start_goal::NO_CHANGE
                        )));
                    }
                    // The unmerged parent branch to stack the run on (contract §7.2, "Start on
                    // an unmerged parent branch"). Naming it is the owner's confirmation.
                    [flag, branch, more @ ..]
                        if flag == "--parent" && request.get("parent").is_none() =>
                    {
                        request["parent"] = json!(branch);
                        more
                    }
                    [flag] if flag == "--parent" => {
                        return Err(usage("start --parent needs the name of the parent branch."));
                    }
                    text => break text,
                };
            };
            // No text is `start` with no request: ADLC checks the branch's
            // unchecked commits, or refuses when there is none (contract §7.2).
            if !text.is_empty() {
                request["request"] = json!(text.join(" "));
            }
        }
        "next" => {
            let mut rest = rest.as_slice();
            while let [flag, value, more @ ..] = rest
                && flag == "--set"
            {
                set_flag(&mut request, value);
                rest = more;
            }
            no_more(rest, &verb)?;
        }
        "status" | "rebase" => no_more(&rest, &verb)?,
        "done" => {
            let mut rest = rest.as_slice();
            while let [flag, value, more @ ..] = rest {
                if flag == "--triage-reply" || flag == crate::verbs::OLD_JUDGE_REPLY_FLAG {
                    add_judge_reply(&mut request, value)?;
                    rest = more;
                    continue;
                }
                let field = match flag.as_str() {
                    "--step" if request.get("step").is_none() => "step",
                    "--items" if request.get("items").is_none() => "items",
                    flag if (flag == "--test-report"
                        || flag == "--description"
                        || flag == crate::verbs::OLD_TEST_REPORT_FLAG)
                        && request.get("text").is_none() =>
                    {
                        "text"
                    }
                    _ => break,
                };
                request[field] = json!(value);
                rest = more;
            }
            if !rest.is_empty() {
                return Err(usage(
                    "done takes `--step ID`, `--items IDS`, repeatable `--triage-reply ID=PATH`, and one of `--test-report <report>` and `--description <text>`.",
                ));
            }
        }
        "answer" => {
            let (question, text, reply) = answer_args(&rest).map_err(|text| usage(&text))?;
            request["question"] = json!(question);
            if let Some(text) = text {
                request["text"] = json!(text);
            }
            if let Some(reply) = reply {
                request["reply"] = json!(reply);
            }
        }
        "why" => match rest.as_slice() {
            [] => {}
            [id] => request["step"] = json!(id),
            _ => return Err(usage("why takes at most one step id.")),
        },
        "serve" => {
            no_more(&rest, &verb)?;
            return Ok(serve_stdio(eval, grant));
        }
        "init" => {
            use adlc::learn::ci::Signing;
            let init_usage = || {
                usage(
                    "Use adlc-next init, with --apply-proposals to apply setup proposals, --agent-checks <file> to check the agent's repository check proposals, --agent-models <file> to check the agent's model families, --learn-ci [--unsigned] to add the learn job and --verify-ci to add the pull request verify job.",
                )
            };
            let (mut learn, mut unsigned, mut verify_ci, mut apply_proposals) =
                (false, false, false, false);
            let mut agent_checks = None;
            let mut agent_models = None;
            let mut flags = rest.iter();
            while let Some(flag) = flags.next() {
                if flag == "--agent-checks" || flag == "--agent-models" {
                    let file = flags.next().ok_or_else(init_usage)?;
                    let seen = if flag == "--agent-checks" {
                        &mut agent_checks
                    } else {
                        &mut agent_models
                    };
                    if seen.replace(std::path::PathBuf::from(file)).is_some() {
                        return Err(init_usage());
                    }
                    continue;
                }
                let seen = match flag.as_str() {
                    "--learn-ci" => &mut learn,
                    "--unsigned" => &mut unsigned,
                    "--verify-ci" => &mut verify_ci,
                    "--apply-proposals" => &mut apply_proposals,
                    _ => return Err(init_usage()),
                };
                if std::mem::replace(seen, true) {
                    return Err(init_usage());
                }
            }
            let learn_ci = match (learn, unsigned) {
                (false, false) => None,
                (true, false) => Some(Signing::Signed),
                (true, true) => Some(Signing::Unsigned),
                (false, true) => return Err(init_usage()),
            };
            return Ok(adlc::init::run(
                &mut io::stdout().lock(),
                learn_ci,
                verify_ci,
                adlc::init::Proposing {
                    apply: apply_proposals,
                    agent_checks,
                    agent_models,
                },
            ));
        }
        other => return Err(usage(&format!("`{other}` is not a verb."))),
    }
    if let Some(run_id) = run_id {
        request["run"] = json!(run_id);
    }
    if let Some(claude) = &claude {
        let common_dir = || adlc::git::discover(&cwd).ok().map(|repo| repo.common_dir);
        if verb == "start" {
            request["capabilities"] = adlc::claude_code::capabilities();
            if let Some(tokens) =
                adlc::claude_code::recorded_context_tokens(common_dir().as_deref(), &session)
            {
                request[adlc::long_chat::FIELD] = json!(tokens);
            }
        }
        if matches!(verb.as_str(), "start" | "next") {
            // The hook's model comes first. Without it, the session's transcript names it.
            let model = claude.model.clone().or_else(|| {
                adlc::claude_code::recorded_session_model(common_dir().as_deref(), &session).ok()
            });
            request["harness"] = adlc::claude_code::harness_report(model.as_deref());
        }
    }
    let engine = engine_at(run_folder.clone().unwrap_or_else(|| cwd.clone()))?
        .with_eval(eval)
        .with_grant(grant)
        .with_cloud_session(cloud_session());
    // A run that this build cannot read goes on with the kept copy of the build that started it
    // (contract §13, "The kept build"). The check reads only. The process becomes the copy, so the
    // exit code and the terminal are the copy's own.
    if let Some(forward) = engine.kept_build_for(&request) {
        eprintln!("{}", forward.notice());
        let args: Vec<String> = std::env::args().skip(1).collect();
        let error = forward.exec(&args);
        eprintln!(
            "adlc-next: cannot start the kept build {}: {error}. This build answers instead.",
            forward.path.display()
        );
    }
    let mut reply: Value = engine.handle(&request);
    if claude.is_none()
        && matches!(verb.as_str(), "start" | "next")
        && let Some(unknown) = adlc::claude_code::unknown_harness(&|name| std::env::var(name).ok())
    {
        explain_unknown_harness(&mut reply, unknown);
    }
    print_reply(&verb, &reply, force_json);
    Ok(if reply["ok"] == Value::Bool(true) {
        0
    } else {
        1
    })
}

/// Under Claude Code without the session-start hook, the reply says why the harness is
/// unknown. The dispatch's agent entry, which would only say that the adapter reported no
/// agents, takes the same reason.
fn explain_unknown_harness(reply: &mut Value, unknown: Value) {
    if reply["ok"] != Value::Bool(true) {
        return;
    }
    if let Some(entries) = reply["dispatch"]["unmapped"].as_array_mut() {
        for entry in entries.iter_mut().filter(|entry| entry["field"] == "agent") {
            entry["reason"] = unknown["reason"].clone();
            entry["next"] = unknown["next"].clone();
        }
    }
    reply["harnessUnknown"] = unknown;
}

/// Harness names, each once. `None` is a usage error.
fn harness_names(rest: &[String]) -> Option<Vec<adlc::harness_setup::Harness>> {
    let mut harnesses = Vec::new();
    for arg in rest {
        let harness = adlc::harness_setup::Harness::parse(arg)?;
        if harnesses.contains(&harness) {
            return None;
        }
        harnesses.push(harness);
    }
    Some(harnesses)
}

/// The options of `setup`: harness names, `--project` and `--detect`. `None` is a usage error.
/// `--project` adds Claude Code hooks, so named harnesses must include Claude Code.
fn setup_options(rest: &[String]) -> Option<adlc::harness_setup::SetupOptions> {
    let mut options = adlc::harness_setup::SetupOptions::default();
    let mut names = Vec::new();
    for arg in rest {
        match arg.as_str() {
            "--project" if !options.project => options.project = true,
            "--detect" if !options.detect => options.detect = true,
            _ => names.push(arg.clone()),
        }
    }
    options.harnesses = harness_names(&names)?;
    if options.detect && (options.project || !options.harnesses.is_empty()) {
        return None;
    }
    if options.project
        && !options.harnesses.is_empty()
        && !options
            .harnesses
            .contains(&adlc::harness_setup::Harness::ClaudeCode)
    {
        return None;
    }
    Some(options)
}

/// Only verbs that accept `--json` get a readable view, so every caller can opt out.
fn print_reply(verb: &str, reply: &Value, force_json: bool) {
    if !force_json
        && matches!(verb, "status" | "stop" | "why")
        && io::stdout().is_terminal()
        && let Some(text) = adlc::human_output::format(
            verb,
            reply,
            adlc::human_output::Style::from_env(true, false),
        )
    {
        print!("{text}");
    } else {
        println!("{reply}");
    }
}

/// Reads one answered chat prompt as JSON on stdin and prints one JSON reply.
fn approve_chat() -> i32 {
    let mut input = String::new();
    let reply = match io::Read::read_to_string(&mut io::stdin(), &mut input)
        .ok()
        .and_then(|_| serde_json::from_str::<Value>(&input).ok())
    {
        None => adlc::refusal::Refusal::new(
            "bad-json",
            "approve --chat needs one JSON object on stdin.",
            "Send {\"session\": S, \"input\": <question args>, \"answers\": [[label]]} on stdin.",
        )
        .to_json(),
        Some(request) => match std::env::current_dir()
            .map_err(|_| ())
            .and_then(|cwd| adlc::git::discover(&cwd).map_err(|_| ()))
        {
            Ok(repo) => adlc::approve::chat(&repo, &request),
            // Outside a repository there is no run, so no prompt to answer.
            Err(()) => json!({"ok": true, "text": null}),
        },
    };
    println!("{reply}");
    if reply["ok"] == Value::Bool(true) {
        0
    } else {
        1
    }
}

/// `approve --remote BRANCH`, `stop --remote`, `archive --remote`, `reopen --remote
/// ITEM...`, `answer --remote --generation G --answers N QUESTION ANSWER` and `update --remote
/// --target TARGET TAG` and `delegate --remote`, each with `--run ID` and an optional `--key PATH` (contract §7.1, "Act on
/// a run from another machine").
fn remote_decision(
    verb: &str,
    rest: &[String],
    mut run_id: Option<String>,
    explicit_session: bool,
    eval: bool,
) -> Result<i32, Usage> {
    use adlc_signals::remote::Action;
    let form = match verb {
        "approve" => "Use approve --remote BRANCH --run ID [--key PATH].",
        "stop" => "Use stop --remote --run ID [--key PATH].",
        "reopen" => "Use reopen --remote --run ID [--head COMMIT] ITEM... [--key PATH].",
        "answer" => {
            "Use answer --remote --run ID --generation G --answers N QUESTION retry|stop [--key PATH]."
        }
        "update" => {
            "Use update --remote --run ID --target TARGET v<version> [--downgrade] [--key PATH]."
        }
        "delegate" => "Use delegate --remote --run ID [--key PATH].",
        "countersign" => "Use countersign --remote --run ID [--key PATH].",
        "repin" => {
            "Use repin --remote --run ID --routes DIGEST --address NAME=ADDRESS... [--key PATH]."
        }
        _ => "Use archive --remote --run ID [--key PATH].",
    };
    if explicit_session {
        return Err(usage(form));
    }
    let mut branch = None;
    let mut key = None;
    let mut remote = false;
    let mut items = Vec::new();
    let mut head: Option<String> = None;
    let mut generation = None;
    let mut answers = None;
    let mut target = None;
    let mut downgrade = false;
    let mut routes = None;
    let mut addresses = Vec::new();
    let mut words = Vec::new();
    let mut options = rest.iter();
    while let Some(flag) = options.next() {
        match flag.as_str() {
            "--remote" if !remote => {
                remote = true;
                if verb == "approve" {
                    branch = Some(options.next().ok_or_else(|| usage(form))?.clone());
                }
            }
            "--run" if run_id.is_none() => {
                run_id = Some(options.next().ok_or_else(|| usage(form))?.clone())
            }
            "--key" if key.is_none() => {
                key = Some(std::path::PathBuf::from(
                    options.next().ok_or_else(|| usage(form))?,
                ))
            }
            "--generation" if verb == "answer" && generation.is_none() => {
                generation = Some(options.next().ok_or_else(|| usage(form))?.clone())
            }
            "--head" if verb == "reopen" && head.is_none() => {
                head = Some(options.next().ok_or_else(|| usage(form))?.clone())
            }
            item if verb == "reopen" && !item.starts_with('-') => items.push(item.to_owned()),
            "--answers" if verb == "answer" && answers.is_none() => {
                let count = options.next().ok_or_else(|| usage(form))?;
                answers = Some(count.parse::<u64>().map_err(|_| usage(form))?)
            }
            "--downgrade" if verb == "update" && !downgrade => downgrade = true,
            "--routes" if verb == "repin" && routes.is_none() => {
                routes = Some(options.next().ok_or_else(|| usage(form))?.clone())
            }
            "--address" if verb == "repin" => {
                addresses.push(options.next().ok_or_else(|| usage(form))?.clone())
            }
            "--target" if verb == "update" && target.is_none() => {
                target = Some(options.next().ok_or_else(|| usage(form))?.clone())
            }
            word if matches!(verb, "answer" | "update") && !word.starts_with('-') => {
                words.push(word.to_owned())
            }
            _ => return Err(usage(form)),
        }
    }
    let Some(run) = run_id else {
        return Err(usage(form));
    };
    if verb == "reopen" && items.is_empty() {
        return Err(usage(form));
    }
    // An answer names exactly one question and one answer word.
    if verb == "answer" && (words.len() != 2 || generation.is_none() || answers.is_none()) {
        return Err(usage(form));
    }
    // A re-pin names the re-pin digest from the route-changed refusal.
    if verb == "repin" && (routes.is_none() || addresses.is_empty()) {
        return Err(usage(form));
    }
    // An update names one release tag and the target of the agent's machine.
    if verb == "update" && (words.len() != 1 || target.is_none()) {
        return Err(usage(form));
    }
    let action = match verb {
        "approve" => Action::Approve,
        "stop" => Action::Stop,
        "reopen" => Action::Reopen,
        "answer" => Action::Answer,
        "update" => Action::UpdateCore,
        "delegate" => Action::Delegate,
        "countersign" => Action::Countersign,
        "repin" => Action::Repin,
        _ => Action::Archive,
    };
    let reply = if eval {
        adlc::approve::eval_refusal().to_json()
    } else if !io::stdin().is_terminal() || !io::stdout().is_terminal() {
        // Only a person signs a remote decision; the agent's shell has no terminal.
        adlc::refusal::Refusal::new(
            "person-remote-required",
            "A --remote command needs a person at a terminal: only a person signs a remote decision.",
            "Ask the owner to sign on ADLC's page in an OpenCode chat on their own clone (confirm kind remote-decision with the same values), or to run this command in their own terminal.",
        )
        .to_json()
    } else {
        let cwd = std::env::current_dir().map_err(|_| usage("Run from a git repository."))?;
        let request = adlc::remote_decision::Request {
            action,
            run: &run,
            branch: branch.as_deref(),
            key: key.as_deref(),
            items: &items,
            head: head.as_deref(),
            question: (action == Action::Answer)
                .then(|| words.first().map(String::as_str))
                .flatten(),
            generation: generation.as_deref(),
            answers,
            answer: words.get(1).map(String::as_str),
            tag: (action == Action::UpdateCore)
                .then(|| words.first().map(String::as_str))
                .flatten(),
            target: target.as_deref(),
            downgrade,
            routes: routes.as_deref(),
            addresses: &addresses,
        };
        adlc::remote_decision::create(&cwd, &request, &mut TerminalAsk)
            .unwrap_or_else(|refusal| refusal.to_json())
    };
    println!(
        "{}",
        serde_json::to_string_pretty(&reply).expect("remote decision reply")
    );
    Ok(if reply["ok"] == true { 0 } else { 1 })
}

struct TerminalAsk;
impl adlc::remote_decision::Ask for TerminalAsk {
    fn ask(&mut self, text: &str, word: &str) -> bool {
        // Keep stdout for the JSON reply.
        eprintln!("{text}\n\n{APPROVE_KEY_NOTE}\nType {word} to sign this decision:");
        if io::stderr().flush().is_err() {
            return false;
        }
        let mut line = String::new();
        io::stdin().read_line(&mut line).is_ok() && line.trim() == word
    }
}

struct TerminalMove;
impl adlc::base_move::Confirm for TerminalMove {
    fn confirm(&mut self, text: &str) -> bool {
        // Keep stdout for the JSON reply.
        eprintln!(
            "{text}\n\nType {} to move this run:",
            adlc::base_move::CONFIRM_WORD
        );
        if io::stderr().flush().is_err() {
            return false;
        }
        let mut line = String::new();
        io::stdin().read_line(&mut line).is_ok() && line.trim() == adlc::base_move::CONFIRM_WORD
    }
}

struct TerminalResume;
impl adlc::resume::Confirm for TerminalResume {
    fn confirm(&mut self, text: &str) -> bool {
        // Keep stdout for the JSON reply.
        eprintln!(
            "{text}\n\nType {} to resume this run:",
            adlc::resume::CONFIRM_WORD
        );
        if io::stderr().flush().is_err() {
            return false;
        }
        let mut line = String::new();
        io::stdin().read_line(&mut line).is_ok() && line.trim() == adlc::resume::CONFIRM_WORD
    }
}

struct TerminalReopen;
impl adlc::reopen::Confirm for TerminalReopen {
    fn confirm(&mut self, text: &str) -> bool {
        // Keep stdout for the JSON reply.
        eprintln!(
            "{text}\n\nType {} to reopen this run:",
            adlc::reopen::CONFIRM_WORD
        );
        if io::stderr().flush().is_err() {
            return false;
        }
        let mut line = String::new();
        io::stdin().read_line(&mut line).is_ok() && line.trim() == adlc::reopen::CONFIRM_WORD
    }
}

struct TerminalConfirm;
impl adlc::stop::Confirm for TerminalConfirm {
    fn confirm(&mut self, text: &str) -> bool {
        // Keep stdout for the result, including JSON when requested.
        eprintln!("{text}\n\nType stop to stop this run:");
        if io::stderr().flush().is_err() {
            return false;
        }
        let mut line = String::new();
        io::stdin().read_line(&mut line).is_ok() && line.trim() == "stop"
    }

    fn confirm_run(&mut self, summary: &adlc::stop::StopSummary<'_>) -> bool {
        let text = adlc::human_output::stop_summary(
            summary.run,
            summary.branch,
            summary.request,
            summary.step,
            summary.waiting,
            adlc::human_output::Style::from_env(io::stderr().is_terminal(), false),
        );
        self.confirm(text.trim_end())
    }
}

fn confirm_waiver(text: &str) -> bool {
    println!(
        "{}\n\nType {} to sign this waiver:",
        adlc::remote_decision::escaped(text),
        adlc::waive::CONFIRM_WORD
    );
    if io::stdout().flush().is_err() {
        return false;
    }
    let mut line = String::new();
    io::stdin().read_line(&mut line).is_ok() && line.trim() == adlc::waive::CONFIRM_WORD
}

/// The terminal approval prompt says that the terminal check alone does not prove a person.
const APPROVE_KEY_NOTE: &str = concat!(
    "Note: unless your signing key needs a touch or a passphrase for each signature, ",
    "an agent with a terminal could approve in your name. See ",
    "docs/signing-keys.md."
);

impl adlc::approve::Confirm for TerminalConfirm {
    fn confirm(&mut self, text: &str, digest: &str) -> bool {
        let text = adlc::approve::terminal_text(text);
        println!("{text}\n\nDigest: {digest}\n{APPROVE_KEY_NOTE}\nType approve to sign this plan:");
        if io::stdout().flush().is_err() {
            return false;
        }
        let mut line = String::new();
        io::stdin().read_line(&mut line).is_ok() && line.trim() == "approve"
    }
}

const STATS_FORM: &str = "Use adlc-next stats [--json], or adlc-next stats --records [--by step|model|month|version] [--json], without --session or --run.";
const LEARN_FORM: &str = "Use adlc-next learn report [--days N] [--runs N], adlc-next learn propose [--days N] [--runs N] [--open-pr] [--statement FILE], adlc-next learn propose --retire [--open-pr] [--statement FILE], adlc-next learn export, or adlc-next learn verify --statement FILE --head REV, without --session or --run.";

/// The statement file and the pull request head of `learn verify`. Both flags once each.
fn learn_verify_args(args: &[String]) -> Result<(std::path::PathBuf, String), Usage> {
    let mut statement = None;
    let mut head = None;
    let mut args = args.iter();
    while let Some(arg) = args.next() {
        let value = args
            .next()
            .filter(|value| !value.is_empty() && !value.starts_with('-'));
        match (arg.as_str(), value) {
            ("--statement", Some(path)) if statement.is_none() => {
                statement = Some(std::path::PathBuf::from(path));
            }
            ("--head", Some(rev)) if head.is_none() => head = Some(rev.clone()),
            _ => return Err(usage(LEARN_FORM)),
        }
    }
    match (statement, head) {
        (Some(statement), Some(head)) => Ok((statement, head)),
        _ => Err(usage(LEARN_FORM)),
    }
}

/// The default window of `learn`, ending now.
fn learn_window() -> adlc::learn::Window {
    adlc::learn::Window {
        days: adlc::learn::DEFAULT_DAYS,
        runs: adlc::learn::DEFAULT_RUNS,
        now: adlc_base::clock::now_ms() / 1000,
    }
}

/// The subcommand, `--retire`, `--open-pr`, `--statement` and the window of `learn`. Each flag
/// at most once, each number a whole number above 0. Only `propose` takes `--retire`,
/// `--open-pr` and `--statement`. `--retire` reads its window from the base config, so it takes
/// no `--days` or `--runs`.
#[allow(clippy::type_complexity)]
fn learn_args(
    args: &[String],
) -> Result<
    (
        bool,
        bool,
        bool,
        Option<std::path::PathBuf>,
        adlc::learn::Window,
    ),
    Usage,
> {
    let mut window = learn_window();
    let Some((sub, rest)) = args.split_first() else {
        return Err(usage(LEARN_FORM));
    };
    let propose = match sub.as_str() {
        "report" => false,
        "propose" => true,
        _ => return Err(usage(LEARN_FORM)),
    };
    let mut open_pr = false;
    let mut retire = false;
    let mut statement = None;
    let mut flags = Vec::new();
    let mut args = rest.iter();
    while let Some(arg) = args.next() {
        if propose && arg == "--open-pr" && !open_pr {
            open_pr = true;
        } else if propose && arg == "--retire" && !retire {
            retire = true;
        } else if propose && arg == "--statement" && statement.is_none() {
            let path = args
                .next()
                .filter(|path| !path.is_empty() && !path.starts_with('-'))
                .ok_or_else(|| usage(&format!("--statement needs a file. {LEARN_FORM}")))?;
            statement = Some(std::path::PathBuf::from(path));
        } else if arg == "--open-pr" || arg == "--statement" || arg == "--retire" {
            return Err(usage(LEARN_FORM));
        } else {
            flags.push(arg.clone());
        }
    }
    let mut rest = flags.as_slice();
    let (mut days, mut runs) = (false, false);
    while let [flag, value, tail @ ..] = rest {
        let number = value
            .parse::<u64>()
            .ok()
            .filter(|n| *n > 0)
            .ok_or_else(|| {
                usage(&format!(
                    "{flag} needs a whole number above 0. {LEARN_FORM}"
                ))
            })?;
        match flag.as_str() {
            "--days" if !days => {
                days = true;
                window.days = number;
            }
            "--runs" if !runs => {
                runs = true;
                window.runs = usize::try_from(number).unwrap_or(usize::MAX);
            }
            _ => return Err(usage(LEARN_FORM)),
        }
        rest = tail;
    }
    if !rest.is_empty() || (retire && !flags.is_empty()) {
        return Err(usage(LEARN_FORM));
    }
    Ok((propose, retire, open_pr, statement, window))
}

fn verify_chain(args: &[String], eval_mode: Option<&adlc::eval::EvalMode>) -> Result<i32, Usage> {
    use adlc_evidence::{GitHub, HostVerification, HostVerifier, Verify};
    let mut chain = None;
    let mut mode = "warn";
    let mut repository = None;
    let mut allow_eval = false;
    let mut rest = args.iter();
    while let Some(flag) = rest.next() {
        if flag == "--allow-eval" {
            allow_eval = true;
            continue;
        }
        let value = rest.next().ok_or_else(|| {
            usage("verify needs --chain TICKET [--mode warn|enforce] [--repo owner/name].")
        })?;
        match flag.as_str() {
            "--chain" => chain = Some(value.as_str()),
            "--mode" => mode = value.as_str(),
            "--repo" => repository = Some(value.clone()),
            _ => {
                return Err(usage(
                    "Unknown verify option. Use --chain, --mode or --repo.",
                ));
            }
        }
    }
    let chain = chain.ok_or_else(|| usage("verify needs --chain TICKET."))?;
    if !["warn", "enforce"].contains(&mode) {
        return Err(usage("verify --chain --mode must be warn or enforce."));
    }
    // Lazily construct the host client. Unsigned commits never need a token,
    // repository, or domain setting and never make a network request.
    struct Host {
        repository: Option<String>,
        top: std::path::PathBuf,
    }
    impl HostVerifier for Host {
        fn verify(&self, sha: &str) -> Result<HostVerification, adlc_evidence::Error> {
            let error = |message: &str| {
                adlc_evidence::Error { message: message.into(), next: "Set signing.emailDomain, pass --repo owner/name, set GITHUB_API_URL for GitHub Enterprise, and set GITHUB_TOKEN with contents: read or run `gh auth login`, then retry.".into() }
            };
            let repo = self
                .repository
                .clone()
                .or_else(|| std::env::var("GITHUB_REPOSITORY").ok())
                .ok_or_else(|| error("No GitHub repository configured."))?;
            let (api, host) = adlc::pull_request_step::verification_destination(&self.top, &repo)
                .map_err(error)?;
            let token = adlc::github_token::lookup(&host, &self.top).map_err(|reason| {
                error(&format!("No GH_TOKEN or GITHUB_TOKEN, and `gh auth token --hostname {host}` failed: {reason}."))
            })?;
            GitHub::new(api, repo, token)?.verify(sha)
        }
    }
    let result = (|| {
        let cwd = std::env::current_dir().map_err(|_| usage("Run from a git repository."))?;
        let repo =
            adlc::git::discover(&cwd).map_err(|e| usage(&format!("{} {}", e.message, e.next)))?;
        let settings = adlc::signing::load(&repo.top)
            .map_err(|e| usage(&format!("{} {}", e.message, e.next)))?;
        let entries =
            adlc_evidence::read_chain(&repo.top, chain).map_err(|e| usage(&e.to_string()))?;
        let eval = entries.iter().any(|(_, bytes)| {
            serde_json::from_slice::<adlc_evidence::Statement>(bytes)
                .is_ok_and(|st| st.predicate.eval)
        });
        if eval && !allow_eval {
            return Err(usage(
                "Eval evidence is not a person's certificate. Use --allow-eval only in an eval harness; never in a repository gate workflow.",
            ));
        }
        let signed = entries
            .iter()
            .try_fold(false, |found, (sha, _)| {
                adlc_evidence::has_signature(&repo.top, sha).map(|signed| found || signed)
            })
            .map_err(|e| usage(&e.to_string()))?;
        let host = Host {
            repository,
            top: repo.top.clone(),
        };
        let verify = if eval {
            eval_mode.ok_or_else(|| usage("Set ADLC_NEXT_EVAL to the original eval config before verifying eval evidence."))?.verification()
        } else if signed {
            Verify::Host(&host, settings.domain.as_ref().ok_or_else(|| usage("Set signing.emailDomain in .adlc/config.json before verifying signed statements."))?)
        } else {
            Verify::Unsigned
        };
        let report = adlc::signing::chain_report_entries(&repo, chain, &verify, &entries)
            .map_err(|e| usage(&format!("{} {}", e.message, e.next)))?;
        if report.eval {
            use adlc::planning::ApprovalCoverage;
            match adlc::planning::approval_coverage(&repo.top, chain, eval_mode, None)
                .map_err(|e| usage(&format!("{} {}", e.message, e.next)))?
            {
                ApprovalCoverage::Covered => {}
                ApprovalCoverage::Missing => {
                    return Err(usage(
                        "This eval chain has no passing eval plan approval. Run the eval again; a run with a plan step records one.",
                    ));
                }
                ApprovalCoverage::OtherText => {
                    return Err(usage(
                        "The eval approval covers other text than the current plan. Restore the approved spec and decisions, or run the eval again.",
                    ));
                }
                ApprovalCoverage::PolicyLapsed => {
                    return Err(usage(
                        "A human gate policy approval does not hold for the run's current change. A person must approve the plan.",
                    ));
                }
                ApprovalCoverage::PolicyNotApprove => {
                    return Err(usage(
                        "The eval config's `planApproval` policy is not `approve`, so no eval approval counts. Point `ADLC_NEXT_EVAL` at the config the run used, or set `planApproval` to `approve` and run the eval again.",
                    ));
                }
            }
        }
        Ok((report, repo.top, entries))
    })();
    match result {
        Ok((report, top, entries)) => {
            println!(
                "{}",
                serde_json::to_string(&report.signatures).expect("serializable report")
            );
            match adlc_evidence::check_usage_entries(&top, chain, &entries) {
                Ok(adlc_evidence::UsageCheck::Checked) => eprintln!("usage: checked"),
                Ok(adlc_evidence::UsageCheck::NotChecked) => {
                    eprintln!("usage: not checked (no local evidence ref)")
                }
                Ok(adlc_evidence::UsageCheck::NoEntries) => eprintln!("usage: no entries"),
                Err(error) => {
                    eprintln!("adlc-next: {error}");
                    return Ok(1);
                }
            }
            let unreferenced = match adlc_evidence::unreferenced_usage(&top, chain, &entries) {
                Ok(unreferenced) => unreferenced,
                Err(error) => {
                    eprintln!("adlc-next: {error}");
                    return Ok(1);
                }
            };
            for digest in &unreferenced {
                eprintln!(
                    "usage: unreferenced blob {digest}. No statement names it, so the chain may have lost statements. Restore the original certificate ref from the remote with git fetch, or start a new run."
                );
            }
            let incomplete = report.signatures.summary == adlc::signing::INCOMPLETE;
            if incomplete {
                eprintln!(
                    "chain: incomplete. The last statement is not `certificate` or `minimal`. Finish the run with `done`, or restore the original certificate ref from the remote with git fetch."
                );
            }
            Ok(
                if mode == "enforce"
                    && (incomplete
                        || !unreferenced.is_empty()
                        || (report.signatures.summary != "certified"
                            && !(allow_eval && report.eval)))
                {
                    1
                } else {
                    0
                },
            )
        }
        Err(Usage(message)) => {
            eprintln!("adlc-next: {message}");
            Ok(1)
        }
    }
}

/// Adds one `--set KEY=VALUE` to the request's `set` field. Settings are best effort (contract
/// §12, "Settings for one run"): a value without `=` is skipped with a warning, and a later value
/// of a key replaces the earlier one.
fn set_flag(request: &mut Value, value: &str) {
    let Some((key, value)) = value.split_once('=').filter(|(key, _)| !key.is_empty()) else {
        eprintln!(
            "adlc-next: ignoring --set {value}: it takes KEY=VALUE, such as pullRequest.draft=true. adlc-next settings lists the keys."
        );
        return;
    };
    request[adlc::run_settings::SET_FIELD][key] = json!(value);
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
    engine_at(cwd)
}

fn engine_at(cwd: std::path::PathBuf) -> Result<Engine, Usage> {
    adlc::cli_support::engine_at(cwd).map_err(Usage)
}

/// Runs one Claude Code hook. A failure to start ADLC denies a guarded call.
fn hook_stdio(
    event: &str,
    eval: Result<Option<adlc::eval::EvalMode>, adlc::refusal::Refusal>,
) -> i32 {
    let mut input = String::new();
    stop_with_parent();
    // An unreadable stdin leaves the input empty, which the hook refuses.
    // The read stops one byte past the cap; the hook denies the input. The rest is drained
    // unparsed, so the sender does not fail on a closed pipe.
    let cap = adlc::claude_code::MAX_HOOK_INPUT as u64;
    let _ = io::Read::read_to_string(&mut io::Read::take(io::stdin(), cap + 1), &mut input);
    let _ = io::copy(&mut io::stdin(), &mut io::sink());
    // Claude Code runs hooks in the session's current folder; the project folder is stable.
    let cwd = std::env::var_os("CLAUDE_PROJECT_DIR")
        .map(std::path::PathBuf::from)
        .filter(|dir| dir.is_dir())
        .or_else(|| std::env::current_dir().ok());
    let folder = cwd.clone();
    let engine = match (cwd, eval) {
        (None, _) => Err(adlc::refusal::Refusal::new(
            "no-folder",
            "The hook runs in a folder that does not exist.",
            "Run Claude Code from the project folder.",
        )),
        (_, Err(error)) => Err(error),
        (Some(cwd), Ok(eval)) => {
            engine_at(cwd)
                .map(|engine| engine.with_eval(eval))
                .map_err(|Usage(message)| {
                    adlc::refusal::Refusal::new("usage", message, "Run adlc-next doctor.")
                })
        }
    };
    // The leader chat that started this Claude Code session, if any.
    let leader = std::env::var(adlc::claude_code::LEADER_ENV).ok();
    // The output of a kept copy that answered this hook, instead of this build.
    let forwarded: std::cell::RefCell<Option<adlc::kept_forward::HookOutput>> =
        std::cell::RefCell::new(None);
    let mut handle = |request: &Value| match &engine {
        Ok(engine) => {
            let mut request = request.clone();
            adlc::claude_code::leader_link(&mut request, leader.as_deref());
            if forwarded.borrow().is_some() {
                return json!({"ok": false});
            }
            // A run that this build cannot read goes on with the kept copy of the build that
            // started it (contract §13, "The kept build"). The copy runs the whole hook.
            if let Some(forward) = engine.kept_build_for(&request)
                && let Ok(output) = forward.hook(event, &input)
            {
                *forwarded.borrow_mut() = Some(output);
                return json!({"ok": false});
            }
            engine.handle(&request)
        }
        Err(error) => error.to_json(),
    };
    if event == "session-start" {
        record_launch(&input);
    }
    stamp_activity(event, &input, folder.as_deref());
    let env_path = std::env::var_os("CLAUDE_ENV_FILE").map(std::path::PathBuf::from);
    let mut env_file = env_path.as_deref().map(adlc::claude_code::ClaudeEnvFile);
    // The merged learnings of the default branch, for the session-start context only.
    let mut learnings = || {
        folder
            .as_deref()
            .and_then(adlc::session_learnings::at_session_start)
    };
    // Only this hook path reaches the prompt answers; no op of `handle` does.
    let mut prompt_answers = |session: &str, completed: &Value| match &engine {
        // The PreToolUse hook reports a question call that the guard let through.
        Ok(engine) if completed["phase"] == "allowed" => engine
            .native_prompt_allowed(
                session,
                completed["id"].as_str().unwrap_or_default(),
                &completed["questions"],
            )
            .map(adlc::native_question::HookText::person),
        // A failed core shows the person nothing before the call; the guard decided it.
        Err(_) if completed["phase"] == "allowed" => None,
        Ok(engine) => engine.native_answers(session, completed),
        Err(error) => Some(adlc::native_question::HookText::agent(format!(
            "ADLC cannot read this prompt: {} {}",
            error.message, error.next
        ))),
    };
    // Whether Claude Code loaded the adapter's MCP server, for the session-start context only.
    let mut mcp = || mcp_at_start(folder.as_deref());
    // The real top-level folder of the project's repository, for the project verbs.
    let project = folder
        .as_deref()
        .and_then(|folder| adlc::git::discover(folder).ok())
        .map(|repo| repo.top);
    let output = adlc::claude_code::hook_at_start(
        event,
        &input,
        &mut handle,
        &mut prompt_answers,
        env_file
            .as_mut()
            .map(|file| file as &mut dyn adlc::claude_code::EnvFile),
        &mut learnings,
        &mut mcp,
        project.as_deref(),
    );
    if let Some(copy) = forwarded.take() {
        let _ = io::stdout().write_all(&copy.stdout);
        let _ = io::stderr().write_all(&copy.stderr);
        return copy.code;
    }
    if let Some(text) = output.stdout {
        println!("{text}");
    }
    if let Some(text) = output.stderr {
        eprintln!("{text}");
    }
    output.code
}

/// Whether Claude Code loaded the `adlc-next` MCP server when the session in `folder` started.
/// It reads the files that doctor's `claude-code-mcp` line reads.
fn mcp_at_start(folder: Option<&std::path::Path>) -> adlc::claude_code::McpAtStart {
    let env = |name: &str| std::env::var(name).ok();
    let read = |path: &std::path::Path| std::fs::read_to_string(path).ok();
    let project = folder.map(|folder| {
        adlc::git::discover(folder).map_or_else(|_| folder.to_path_buf(), |repo| repo.top)
    });
    let project_text = project
        .as_deref()
        .map(adlc::claude_install::project_mcp_file)
        .as_deref()
        .and_then(read);
    let target = adlc::claude_install::target(env).ok();
    let user_text = target.as_ref().and_then(|target| read(&target.config_file));
    adlc::claude_code::mcp_at_start(
        adlc::claude_code::remote(&env),
        target
            .as_ref()
            .map(|target| (target.config_file.as_path(), user_text.as_deref())),
        project_text.as_deref(),
    )
}

/// Exits when the process that started the hook dies, so a killed `hook.mjs` leaves no orphan.
/// The parent id changes to the reaper when the parent dies.
#[cfg(unix)]
fn stop_with_parent() {
    let parent = std::os::unix::process::parent_id();
    // The hook's parent is `hook.mjs`, never the reaper. A parent that is already the reaper died before
    // this core read its own parent id, so there is no change left to wait for.
    if parent == 1 {
        eprintln!("adlc-next: the hook process ended. Stopping.");
        std::process::exit(1);
    }
    std::thread::spawn(move || {
        while std::os::unix::process::parent_id() == parent {
            std::thread::sleep(std::time::Duration::from_millis(100));
        }
        eprintln!("adlc-next: the hook process ended. Stopping.");
        std::process::exit(1);
    });
}

#[cfg(not(unix))]
fn stop_with_parent() {}

/// Stamps the session's last tool call or turn end for the dashboard
/// ([`adlc::claude_code::activity`]). A failure changes nothing.
fn stamp_activity(event: &str, input: &str, folder: Option<&std::path::Path>) {
    let Some(stamp) = adlc::claude_code::activity::Stamp::of_event(event) else {
        return;
    };
    let Some(session) = serde_json::from_str::<Value>(input)
        .ok()
        .and_then(|input| input["session_id"].as_str().map(str::to_string))
        .filter(|session| !session.trim().is_empty())
    else {
        return;
    };
    let Some(repo) = folder.and_then(|folder| adlc::git::discover(folder).ok()) else {
        return;
    };
    adlc::claude_code::activity::stamp(
        &repo.common_dir,
        &session,
        stamp,
        adlc::engine::now_millis(),
    );
}

/// Records what the session-start hook sees in Claude Code's launch environment. Without a
/// record, the command line accepts no launch grant and no eval mode, so a failure only warns.
fn record_launch(input: &str) {
    let Some(session) = serde_json::from_str::<Value>(input)
        .ok()
        .and_then(|input| input["session_id"].as_str().map(str::to_string))
        .filter(|session| !session.trim().is_empty())
    else {
        return;
    };
    let cwd = std::env::var_os("CLAUDE_PROJECT_DIR")
        .map(std::path::PathBuf::from)
        .filter(|dir| dir.is_dir())
        .or_else(|| std::env::current_dir().ok());
    let Some(repo) = cwd.and_then(|cwd| adlc::git::discover(&cwd).ok()) else {
        return;
    };
    // Claude Code names the session's transcript in the hook input. The record keeps it, so
    // that `start` and `next` can read the session model (contract §8).
    let transcript = serde_json::from_str::<Value>(input).ok().and_then(|input| {
        input["transcript_path"]
            .as_str()
            .map(std::path::PathBuf::from)
    });
    if let Err(error) = adlc::launch_env::record_from_env(
        &repo.common_dir,
        &session,
        &repo.top,
        transcript.as_deref(),
    ) {
        eprintln!(
            "adlc-next: cannot record the launch environment in {}: {error}. A launch grant or eval mode will not apply in this session. Fix the folder, then restart Claude Code.",
            adlc::launch_env::records_dir(&repo.common_dir).display()
        );
    }
}

/// `adlc-next mcp`: the MCP server of the Claude Code adapter (contract §8). Claude Code
/// starts it with its own environment, but an agent can write the server's `env`. So each
/// call checks a grant or eval value and the route variables against the session-start
/// record of its session, as the command line does under Claude Code, before it reads them.
fn mcp_stdio() -> i32 {
    let cwd = std::env::var_os("CLAUDE_PROJECT_DIR")
        .map(std::path::PathBuf::from)
        .filter(|dir| dir.is_dir())
        .or_else(|| std::env::current_dir().ok());
    let Some(cwd) = cwd else {
        eprintln!(
            "adlc-next: the MCP server runs in a folder that does not exist. Start Claude Code from the project folder."
        );
        return 2;
    };
    // The server serves only Claude Code, whose server entry sets the harness.
    let harness = std::env::var(adlc::claude_code::HARNESS_ENV).ok();
    if let Err(refusal) = adlc::claude_mcp::check_harness(harness.as_deref()) {
        eprintln!("adlc-next: {} {}", refusal.message, refusal.next);
        return 2;
    }
    let call = move |request: &Value| -> Value { mcp_call(&cwd, request) };
    let stdin = io::stdin();
    let stdout = io::stdout();
    // Each tool call runs in its own thread, so the server shares the call.
    let call: std::sync::Arc<adlc::claude_mcp::Call> = std::sync::Arc::new(call);
    match adlc::claude_mcp::serve(stdin.lock(), stdout, call, adlc::claude_mcp::REPLY_WINDOW) {
        Ok(()) => 0,
        Err(e) => {
            eprintln!("adlc-next: the MCP server stopped: {e}. Restart Claude Code.");
            1
        }
    }
}

/// One tool call of the MCP server: the launch checks, then the engine. A run that this build
/// cannot read goes on with the kept copy of the build that started it (contract §13, "The kept
/// build"): the copy answers through `adlc-next __forward mcp`, and the reply says so.
fn mcp_call(started: &std::path::Path, request: &Value) -> Value {
    let session = request["session"].as_str().unwrap_or_default();
    let common_dir = adlc::git::discover(started)
        .ok()
        .map(|repo| repo.common_dir);
    // The server starts once, in the folder of the project. The session may have moved to
    // another folder of the same repository, such as a linked worktree. The guard hook
    // records the folder of each call, and the call acts there.
    let moved = common_dir
        .as_deref()
        .and_then(|common| session_folder_in(common, session));
    let cwd = moved.as_deref().unwrap_or(started);
    // Each call needs the session-start record of its session, then the launch check.
    let checked =
        adlc::launch_env::require_record(common_dir.as_deref(), session).and_then(|recorded| {
            adlc::launch_env::check(
                common_dir.as_deref(),
                &recorded,
                std::env::var_os(adlc::grant::VARIABLE).as_deref(),
                adlc::eval::process_env().as_deref(),
            )
            .and_then(|()| {
                adlc::launch_env::check_routes(
                    common_dir.as_deref(),
                    &recorded,
                    &adlc::routes::from_env(),
                )
            })
        });
    let engine = checked
        .and_then(|()| adlc::eval::EvalMode::from_env(cwd))
        .and_then(|eval| {
            let grant = adlc::grant::LaunchGrant::from_env()?;
            engine_at(cwd.to_path_buf())
                .map(|engine| {
                    engine
                        .with_eval(eval)
                        .with_grant(grant)
                        .with_cloud_session(cloud_session())
                        .with_claude_mcp()
                })
                .map_err(|Usage(message)| {
                    adlc::refusal::Refusal::new("usage", message, "Run adlc-next doctor.")
                })
        });
    match engine {
        Ok(engine) => {
            // The server does not see the hook's model. The session's transcript names it,
            // and the chat size at start.
            let mut request = request.clone();
            adlc::claude_code::add_transcript_facts(&mut request, common_dir.as_deref());
            if let Some(forward) = engine.kept_build_for(&request) {
                match forward.mcp(&request) {
                    Ok(mut reply) => {
                        reply["keptBuild"] = forward.reply_field();
                        return reply;
                    }
                    Err(adlc::kept_forward::Failed::NoReply(why)) => {
                        return forward.no_reply_refusal(&why);
                    }
                    // The copy did not start, or does not take forwarded calls: nothing was
                    // done, so this build answers as without a copy.
                    Err(adlc::kept_forward::Failed::NotStarted(_)) => {}
                }
            }
            engine.handle(&request)
        }
        Err(refusal) => refusal.to_json(),
    }
}

/// The folder that the guard hook last reported for `session`, when it is a folder of the
/// repository with `common_dir`. A folder of another repository, or one that is gone, is
/// not used.
fn session_folder_in(common_dir: &std::path::Path, session: &str) -> Option<std::path::PathBuf> {
    let folder = adlc::state::session_folder(common_dir, session)?;
    let repo = adlc::git::discover(&folder).ok()?;
    (repo.common_dir == common_dir).then_some(folder)
}

/// `adlc-next __forward mcp`: one tool call of the MCP server, passed by a newer build to this
/// kept build (contract §13, "The kept build"). It reads `{"schema":"adlc.forward/1",
/// "request":{…}}` from stdin, runs the call as the MCP server does, and prints the reply. It
/// runs only for a process that a forward started.
fn forward_stdio(rest: &[String]) -> i32 {
    if rest != ["mcp"] || std::env::var_os(adlc::kept_forward::FORWARDED_ENV).is_none() {
        eprintln!(
            "adlc-next: __forward is for a newer adlc-next that passes a request to this build. It is not a command."
        );
        return 2;
    }
    let cwd = std::env::var_os("CLAUDE_PROJECT_DIR")
        .map(std::path::PathBuf::from)
        .filter(|dir| dir.is_dir())
        .or_else(|| std::env::current_dir().ok());
    let Some(cwd) = cwd else {
        eprintln!("adlc-next: the forwarded call runs in a folder that does not exist.");
        return 2;
    };
    let harness = std::env::var(adlc::claude_code::HARNESS_ENV).ok();
    if let Err(refusal) = adlc::claude_mcp::check_harness(harness.as_deref()) {
        eprintln!("adlc-next: {} {}", refusal.message, refusal.next);
        return 2;
    }
    let Some(request) = adlc::kept_forward::read_mcp_input(io::stdin().lock()) else {
        eprintln!(
            "adlc-next: __forward mcp reads one JSON object with the schema adlc.forward/1 and a request."
        );
        return 2;
    };
    println!("{}", mcp_call(&cwd, &request));
    0
}

/// Whether this process runs in a Claude Code cloud session. Only the Claude Code paths, the
/// command line and the MCP server, read it.
fn cloud_session() -> bool {
    adlc::claude_code::cloud_session(&|name| std::env::var(name).ok())
}

fn serve_stdio(eval: Option<adlc::eval::EvalMode>, grant: Option<adlc::grant::LaunchGrant>) -> i32 {
    // Record the executable first, so an install during the start still counts as a replacement.
    let exe = ExeIdentity::record();
    let engine = match engine() {
        Ok(engine) => engine.with_eval(eval).with_grant(grant).with_serve(),
        Err(Usage(message)) => {
            eprintln!("adlc-next: {message}");
            return 2;
        }
    };
    let stdin = io::stdin();
    let stdout = io::stdout();
    match serve_watched(
        &engine,
        stdin.lock(),
        stdout,
        ParentWatch::start(),
        exe.as_ref(),
    ) {
        Ok(()) => 0,
        Err(e) => {
            eprintln!("adlc-next: serve stopped: {e}. Restart `adlc-next serve`.");
            1
        }
    }
}

/// The question id, the answer text and the owner's own words of a local `answer`:
/// `answer <qid> [--reply WORDS] [<text…>]`. The text words are joined with spaces. The
/// `--reply` value is one argument and stays byte for byte, as the adapter's `reply` does.
/// Without text, ADLC uses the reply as the text (contract §7.2).
fn answer_args(rest: &[String]) -> Result<(&str, Option<String>, Option<&str>), String> {
    let [question, text @ ..] = rest else {
        return Err("answer needs a question id and the answer text.".into());
    };
    if question.starts_with('-') {
        return Err(
            "answer takes the question id first: adlc-next answer <qid> [--reply WORDS] [<text…>]."
                .into(),
        );
    }
    let (reply, text) = match text {
        [flag, words, text @ ..] if flag == "--reply" => (Some(words.as_str()), text),
        [flag] if flag == "--reply" => {
            return Err("answer --reply needs the owner's words as one quoted argument.".into());
        }
        text => (None, text),
    };
    if text.iter().any(|word| word == "--reply") {
        return Err(
            "answer takes --reply once, right after the question id: adlc-next answer <qid> --reply WORDS [<text…>]."
                .into(),
        );
    }
    if text.is_empty() && reply.is_none() {
        return Err(
            "answer needs the answer text after the question id, or --reply with the owner's words."
                .into(),
        );
    }
    let text = (!text.is_empty()).then(|| text.join(" "));
    Ok((question, text, reply))
}

/// Whether the command runs under Claude Code, whose `adlc_next` tool has no `confirm` action.
fn in_claude_code() -> bool {
    adlc::claude_code::inside_claude_code(&|name| std::env::var(name).ok())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn args(words: &[&str]) -> Vec<String> {
        words.iter().map(|word| word.to_string()).collect()
    }

    #[test]
    fn answer_reply_keeps_the_owner_words_byte_for_byte() {
        let words = "Keep \"rows\" as they are,\n  and don't touch it's  spacing. $HOME `x`";
        let rest = args(&["Q1", "--reply", words, "keep", "rows"]);
        let (question, text, reply) = answer_args(&rest).unwrap();
        assert_eq!(question, "Q1");
        assert_eq!(text.as_deref(), Some("keep rows"));
        assert_eq!(reply, Some(words));
        // Without text, only the reply travels; ADLC uses it as the text.
        let rest = args(&["Q1", "--reply", words]);
        assert_eq!(answer_args(&rest).unwrap(), ("Q1", None, Some(words)));
        // The plain form is unchanged, and the CLI never builds a reply from the text.
        let rest = args(&["Q1", "keep", "rows"]);
        assert_eq!(
            answer_args(&rest).unwrap(),
            ("Q1", Some("keep rows".to_string()), None)
        );
    }

    #[test]
    fn answer_reply_misuse_is_a_usage_error() {
        for words in [
            &["Q1"][..],
            &["Q1", "--reply"],
            &["--reply", "words", "Q1"],
            &["Q1", "text", "--reply", "words"],
            &["Q1", "--reply", "a", "--reply", "b"],
        ] {
            let error = answer_args(&args(words)).unwrap_err();
            assert!(error.contains("answer"), "{words:?}: {error}");
        }
    }
    use std::ffi::OsStr;

    #[test]
    fn select_table_without_fixtures_refuses_every_fixture() {
        for name in ["planning", "stubs", "signals-fixture", "build-steps"] {
            let Err(message) = adlc::cli_support::select_table(Some(OsStr::new(name)), false)
            else {
                panic!("the test-only table {name} must be refused without fixtures");
            };
            assert!(message.contains(name), "{message}");
            assert!(message.contains("test-only"), "{message}");
            assert!(message.contains("unset"), "{message}");
            assert!(message.contains("ADLC_NEXT_STEP_TABLE"), "{message}");
            assert!(message.contains("builtin"), "{message}");
        }
    }

    #[test]
    fn select_table_without_fixtures_accepts_unset_and_builtin() {
        for name in [None, Some(OsStr::new("builtin"))] {
            let Ok(table) = adlc::cli_support::select_table(name, false) else {
                panic!("unset and builtin must select the builtin table without fixtures");
            };
            assert_eq!(table.ids(), adlc::steps::builtin().ids());
            assert!(table.signal_driven());
        }
    }

    #[test]
    fn opencode_session_is_only_for_agent_verbs_with_a_repository_record() {
        let scratch = adlc_conformance::fixture::Scratch::temp("opencode-session-helper");
        adlc_conformance::test_env::init_repo(&scratch.path);
        let common = adlc::git::discover(&scratch.path).unwrap().common_dir;
        adlc::state::record_parent(&common, "child", "holder").unwrap();
        adlc::state::record_root(&common, "root").unwrap();
        for verb in adlc::claude_code::AGENT_VERBS {
            assert_eq!(
                opencode_session(verb, Some("child"), &scratch.path),
                Some("child".into()),
                "{verb}"
            );
        }
        assert_eq!(
            opencode_session("status", Some("root"), &scratch.path),
            Some("root".into())
        );
        for verb in ["approve", "stop", "confirm"] {
            assert_eq!(
                opencode_session(verb, Some("child"), &scratch.path),
                None,
                "{verb}"
            );
        }
        for id in [
            None,
            Some(""),
            Some("  "),
            Some("../child"),
            Some("a/b"),
            Some("bad\nid"),
            Some("unrecorded"),
        ] {
            assert_eq!(
                opencode_session("status", id, &scratch.path),
                None,
                "{id:?}"
            );
        }
        let long = "x".repeat(513);
        assert_eq!(opencode_session("status", Some(&long), &scratch.path), None);
    }
}
