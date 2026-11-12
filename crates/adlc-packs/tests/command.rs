#![cfg(unix)]
mod support;
use adlc_packs::command::{Exit, Limits, run};
use std::time::Duration;

#[test]
fn detached_descendant_cannot_hold_output_readers_past_timeout() {
    use std::{os::unix::fs::PermissionsExt, process::Command, time::Instant};
    let top = support::scratch("detached");
    let lookup = adlc_ticket::program::Lookup::from_env(&top);
    let runtime = lookup.find("perl").ok().filter(|perl| {
        Command::new(perl).args(["-MPOSIX", "-e", "exit 0"]).status().is_ok_and(|s| s.success())
    }).map(|perl| (perl, "detach.pl", "use POSIX qw(setsid);\nmy $pid = fork();\ndie 'fork failed' unless defined $pid;\nif ($pid == 0) {\n    setsid() >= 0 or die 'setsid failed';\n    open my $out, '>', 'detached.pid' or die 'pid file failed';\n    print $out $$;\n    close $out;\n    sleep 30;\n} else { sleep 30; }\n"))
        .or_else(|| lookup.find("python3").ok().map(|python| (python, "detach.py", "import os, time\nif os.fork() == 0:\n    os.setsid()\n    open('detached.pid', 'w').write(str(os.getpid()))\n    time.sleep(30)\nelse:\n    time.sleep(30)\n")));
    let Some((program, file, source)) = runtime else {
        eprintln!("skipped: perl with POSIX or python3 is needed for a setsid-detached descendant");
        return;
    };
    std::fs::write(top.join(file), source).unwrap();
    let script = top.join("wait");
    std::fs::write(
        &script,
        format!("#!/bin/sh\nexec '{}' {file}\n", program.display()),
    )
    .unwrap();
    std::fs::set_permissions(script, std::fs::Permissions::from_mode(0o755)).unwrap();
    // A watchdog also bounds this regression on the unfixed implementation.
    // Kill the detached child even if the core gets stuck joining its readers.
    for _ in 0..3 {
        let cleanup_top = top.clone();
        let cleanup = std::thread::spawn(move || {
            std::thread::sleep(Duration::from_secs(3));
            let Ok(pid) = std::fs::read_to_string(cleanup_top.join("detached.pid")) else {
                return false;
            };
            let _ = Command::new("/bin/kill")
                .args(["-KILL", pid.trim()])
                .status();
            true
        });
        let start = Instant::now();
        let result = run(
            &top,
            "./wait",
            &Limits {
                timeout: Duration::from_millis(300),
                ..Limits::default()
            },
        );
        let elapsed = start.elapsed();
        if !cleanup.join().unwrap() {
            // On a busy host the parent may be killed before the interpreter
            // forks. Retry setup; never pass without exercising a detached child.
            continue;
        }
        assert_eq!(result.unwrap().exit, Exit::TimedOut);
        assert!(
            elapsed < Duration::from_secs(2),
            "output readers held the core for {elapsed:?}"
        );
        return;
    }
    panic!("the detached fixture never started before the 300 ms command deadline");
}

#[test]
fn whitespace_environment_cwd_stdin_and_exit_code() {
    let top = support::scratch("command");
    let result = run(
        &top,
        "  FIXTURE_VALUE=hello   printenv FIXTURE_VALUE  ",
        &Limits::default(),
    )
    .unwrap();
    assert!(result.passed());
    assert_eq!(result.tail, "hello\n");
    assert_eq!(
        run(&top, "test -f missing", &Limits::default())
            .unwrap()
            .exit,
        Exit::Code(1)
    );
    let cwd = run(&top, "pwd", &Limits::default()).unwrap();
    assert_eq!(
        std::path::Path::new(cwd.tail.trim())
            .canonicalize()
            .unwrap(),
        top.canonicalize().unwrap()
    );
    assert!(run(&top, "cat", &Limits::default()).unwrap().passed());
}

#[test]
fn shell_syntax_and_missing_program_are_refused_before_execution() {
    let top = support::scratch("shell");
    for character in "|&;<>()$`'\"\\*?~\n\r".chars() {
        let command = format!("touch marker {character}");
        let error = run(&top, &command, &Limits::default()).unwrap_err();
        assert!(!error.next.is_empty());
        assert!(!top.join("marker").exists(), "{character:?}");
    }
    for command in ["", "A=value", "# comment", "adlc-fixture-no-such-program"] {
        assert!(run(&top, command, &Limits::default()).is_err(), "{command}");
    }
}

#[test]
fn timeout_kills_the_process_group() {
    use std::os::unix::fs::PermissionsExt;
    let top = support::scratch("timeout");
    let script = top.join("wait");
    std::fs::write(&script, "#!/bin/sh\n(sleep 2 && touch escaped) &\nwait\n").unwrap();
    std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o755)).unwrap();
    let limits = Limits {
        timeout: Duration::from_millis(300),
        ..Limits::default()
    };
    let ran = run(&top, "./wait", &limits).unwrap();
    assert_eq!(ran.exit, Exit::TimedOut);
    assert!(ran.took < Duration::from_secs(2));
    std::thread::sleep(Duration::from_secs(2));
    assert!(!top.join("escaped").exists());
}

#[test]
fn output_tail_and_log_are_bounded_and_preserve_the_end() {
    let top = support::scratch("output");
    let log = top.join("output/run.log");
    let limits = Limits {
        tail_bytes: 32,
        log: Some(log.clone()),
        ..Limits::default()
    };
    let ran = run(&top, "seq 1 400000", &limits).unwrap();
    assert!(ran.passed());
    assert!(ran.tail.len() <= 32);
    assert!(ran.tail.ends_with("400000\n"));
    assert_eq!(std::fs::metadata(log).unwrap().len(), 1024 * 1024);
}

#[test]
fn git_environment_is_removed_even_from_leading_assignments() {
    let top = support::scratch("git-env");
    let limits = Limits {
        tail_bytes: 1024 * 1024,
        ..Limits::default()
    };
    let ran = run(
        &top,
        "GIT_DIR=elsewhere GIT_WORK_TREE=elsewhere GIT_INDEX_FILE=elsewhere /usr/bin/env",
        &limits,
    )
    .unwrap();
    for key in ["GIT_DIR=", "GIT_WORK_TREE=", "GIT_INDEX_FILE="] {
        assert!(
            !ran.tail.lines().any(|line| line.starts_with(key)),
            "{}",
            ran.tail
        );
    }
}

#[test]
fn a_command_that_leaves_a_process_holding_its_output_fails() {
    use std::os::unix::fs::PermissionsExt;
    let top = support::scratch("left-holder");
    let script = top.join("wait");
    std::fs::write(&script, "#!/bin/sh\n(sleep 2 && touch escaped) &\nexit 0\n").unwrap();
    std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o755)).unwrap();
    let start = std::time::Instant::now();
    let result = run(
        &top,
        "./wait",
        &Limits {
            timeout: Duration::from_secs(10),
            ..Limits::default()
        },
    );
    let elapsed = start.elapsed();
    // Wait even on the unfixed implementation, so the assertion also detects
    // the child's late write and leaves no live fixture process behind.
    std::thread::sleep(Duration::from_secs(3));
    assert!(
        !top.join("escaped").exists(),
        "the output-holding child must be stopped"
    );
    let error = result.unwrap_err();
    assert!(error.message.contains("holding its output"), "{error}");
    assert!(elapsed < Duration::from_secs(2), "{elapsed:?}");
}

#[test]
fn files_placeholder_keeps_paths_as_literal_arguments_and_omits_deleted_files() {
    use adlc_packs::steps;
    use serde_json::json;
    if !support::needs_node(
        "files_placeholder_keeps_paths_as_literal_arguments_and_omits_deleted_files",
        false,
    ) {
        return;
    }
    let s = support::TypeScriptScenario::new(
        "file-args",
        false,
        "node --test test/passing.test.ts",
        json!({
            "typescript/typecheck":"node record.mjs with-files before {files} after",
            "typescript/security-lint":"node record.mjs project-check"
        }),
    );
    std::fs::write(s.top.join("src/deleted.ts"), "// To be deleted.\n").unwrap();
    support::commit(&s.top);
    adlc_packs::changes::record_base(&s.top, &s.state).unwrap();
    std::fs::remove_file(s.top.join("src/deleted.ts")).unwrap();
    let path = "src/space ; dollar$ quote' glob*.ts";
    std::fs::write(s.top.join(path), "// Literal path.\n").unwrap();
    std::fs::write(s.top.join("record.mjs"), "import fs from 'node:fs'; fs.writeFileSync('.git/' + process.argv[2] + '.json', JSON.stringify(process.argv.slice(3)));\n").unwrap();
    s.built();
    assert_eq!(steps::static_checks(&s.ctx()), steps::Verdict::Pass);
    for (label, expected) in [
        ("with-files", json!(["before", path, "after"])),
        ("project-check", json!([])),
    ] {
        assert!(
            s.top.join(format!(".git/{label}.json")).is_file(),
            "override command {label} must run"
        );
        let got: serde_json::Value = serde_json::from_slice(
            &std::fs::read(s.top.join(format!(".git/{label}.json"))).unwrap(),
        )
        .unwrap();
        assert_eq!(got, expected);
    }
}

#[test]
fn missing_node_names_the_program_and_next_action() {
    const NAME: &str = "missing_node_names_the_program_and_next_action";
    if std::env::var("ADLC_PACK_SCENARIO").as_deref() == Ok(NAME) {
        let top = std::env::current_dir().unwrap();
        let error = run(&top, "node --version", &Limits::default()).unwrap_err();
        assert!(
            error.message.contains("Program `node` was not found"),
            "{error}"
        );
        assert!(error.next.contains("install"), "{error}");
        return;
    }
    let empty = support::scratch("no-node");
    let output = std::process::Command::new(std::env::current_exe().unwrap())
        .args(["--exact", NAME, "--nocapture"])
        .env("ADLC_PACK_SCENARIO", NAME)
        .env("PATH", empty)
        .output()
        .unwrap();
    assert!(output.status.success(), "{:?}", output);
}
