#![cfg(unix)]
use crate::evidence_repo;
use crate::support;
use adlc_packs::command::{Exit, GitConfig, Limits, run, run_test};
use std::time::Duration;

#[test]
fn recording_lists_each_command_with_kind_id_ms_and_exit() {
    use adlc_packs::{command::Kind, trace};
    let top = support::scratch("trace-commands");
    evidence_repo::write_executable(
        &top.join("check"),
        "#!/bin/sh\nsleep 0.1\nexit \"$1\"\n",
        0o755,
    );
    let ((), trace) = trace::recording(|| {
        for (id, kind, exit) in [("test", Kind::Test, 0), ("check-1", Kind::Check, 1)] {
            let ran = run(
                &top,
                &format!("./check {exit}"),
                &Limits {
                    id: id.into(),
                    kind,
                    ..Limits::default()
                },
            )
            .unwrap();
            assert_eq!(ran.exit, Exit::Code(exit));
        }
    });
    assert_eq!(trace.commands.len(), 2);
    for (record, id, kind, exit) in [
        (&trace.commands[0], "test", "test", 0),
        (&trace.commands[1], "check-1", "check", 1),
    ] {
        assert_eq!(record["id"], id);
        assert_eq!(record["kind"], kind);
        assert_eq!(record["exit"], exit);
        assert!(record["ms"].as_u64().unwrap() >= 100);
        // The key stands for the text, which the trace never holds.
        assert_eq!(
            record["key"],
            adlc_packs::command::running::key(&format!("./check {exit}"))
        );
        assert_eq!(record.as_object().unwrap().len(), 5);
        assert!(!record.to_string().contains("./check"));
    }
    assert_eq!(trace.commands_dropped, 0);

    // A test run that prints the start of its tests records its build and test phases.
    evidence_repo::write_executable(
        &top.join("phase"),
        "#!/bin/sh\nsleep 0.2\necho 'running 1 test'\nsleep 0.2\n",
        0o755,
    );
    let ((), trace) = trace::recording(|| {
        trace::tree("0123456789ab");
        trace::command_rerun(|| {
            run_test(
                &top,
                "./phase",
                &Limits {
                    id: "phase".into(),
                    kind: Kind::Test,
                    ..Limits::default()
                },
            )
            .unwrap();
        });
        run(
            &top,
            "true",
            &Limits {
                id: "check".into(),
                kind: Kind::Check,
                ..Limits::default()
            },
        )
        .unwrap();
    });
    let phase = &trace.commands[0];
    assert_eq!(phase["tree"], "0123456789ab");
    assert_eq!(phase["rerun"], true);
    let ms = phase["ms"].as_u64().unwrap();
    let build_ms = phase["buildMs"].as_u64().unwrap();
    let test_ms = phase["testMs"].as_u64().unwrap();
    assert!(build_ms >= 100, "{phase}");
    assert!(test_ms >= 100, "{phase}");
    assert_eq!(build_ms + test_ms, ms, "{phase}");
    let check = &trace.commands[1];
    assert_eq!(check["tree"], "0123456789ab");
    assert!(check.get("buildMs").is_none(), "{check}");
    assert!(check.get("testMs").is_none(), "{check}");
    assert!(check.get("rerun").is_none(), "{check}");
}

#[test]
fn refused_command_is_recorded_as_not_run_with_cause() {
    use adlc_packs::trace;
    let top = support::scratch("trace-refusal");
    let (error, trace) =
        trace::recording(|| run(&top, "touch marker \"", &Limits::default()).unwrap_err());
    assert_eq!(error.cause, Some("command-refused"));
    assert_eq!(trace.causes, ["command-refused"]);
    assert_eq!(
        trace.commands,
        [serde_json::json!({"id":"other","kind":"other","ms":0,"exit":"not-run"})]
    );
    assert!(!top.join("marker").exists());
}

#[test]
fn commands_outside_a_recording_are_not_kept() {
    use adlc_packs::trace;
    let top = support::scratch("trace-outside");
    run(&top, "true", &Limits::default()).unwrap();
    assert!(trace::recording(|| {}).1.commands.is_empty());
    let _ = std::panic::catch_unwind(|| {
        trace::recording(|| {
            let _ = run(&top, "\"", &Limits::default());
            panic!("Synthetic scope unwind");
        })
    });
    let trace = trace::recording(|| {}).1;
    assert!(trace.commands.is_empty());
    assert!(trace.causes.is_empty());
}

#[test]
fn command_recording_is_capped_and_counts_dropped_commands() {
    use adlc_packs::trace;
    let top = support::scratch("trace-cap");
    let ((), trace) = trace::recording(|| {
        for _ in 0..1003 {
            assert!(run(&top, "\"", &Limits::default()).is_err());
        }
    });
    assert_eq!(trace.commands.len(), 1000);
    assert_eq!(trace.commands_dropped, 3);
    assert_eq!(trace.causes, ["command-refused"]);
}

#[test]
fn detached_descendant_cannot_hold_output_readers_past_timeout() {
    use std::process::Command;
    let top = support::scratch("detached");
    let lookup = adlc_ticket::program::Lookup::from_env(&top);
    let runtime = lookup.find("perl").ok().filter(|perl| {
        Command::new(perl).args(["-MPOSIX", "-e", "exit 0"]).status().is_ok_and(|s| s.success())
    }).map(|perl| (perl, "detach.pl", "use POSIX qw(setsid);\nmy $pid = fork();\ndie 'fork failed' unless defined $pid;\nif ($pid == 0) {\n    setsid() >= 0 or die 'setsid failed';\n    open my $out, '>', 'detached.pid' or die 'pid file failed';\n    print $out $$;\n    close $out;\n    sleep 30;\n} else { sleep 30; }\n"))
        .or_else(|| lookup.find("python3").ok().map(|python| (python, "detach.py", "import os, time\nif os.fork() == 0:\n    os.setsid()\n    open('detached.pid', 'w').write(str(os.getpid()))\n    time.sleep(30)\nelse:\n    time.sleep(30)\n")));
    let Some((program, file, source)) = runtime else {
        adlc_conformance::test_env::skip(
            "detached_descendant_cannot_hold_output_readers_past_timeout",
            "perl with POSIX or python3, for a setsid-detached descendant",
            "Install perl or python3.",
        );
        return;
    };
    std::fs::write(top.join(file), source).unwrap();
    let script = top.join("wait");
    evidence_repo::write_executable(
        &script,
        &format!("#!/bin/sh\nexec '{}' {file}\n", program.display()),
        0o755,
    );
    // A watchdog bounds this regression on the unfixed implementation: after 20 s it kills the
    // detached child, even if the core is stuck joining its readers.
    let pid_file = top.join("detached.pid");
    for _ in 0..3 {
        let _ = std::fs::remove_file(&pid_file);
        let (done, until_done) = std::sync::mpsc::channel::<()>();
        let watched = pid_file.clone();
        let watchdog = std::thread::spawn(move || {
            if until_done.recv_timeout(Duration::from_secs(20)).is_err()
                && let Ok(pid) = std::fs::read_to_string(&watched)
            {
                let _ = Command::new("/bin/kill")
                    .args(["-KILL", pid.trim()])
                    .status();
            }
        });
        let start = adlc_base::clock::now();
        let result = run(
            &top,
            "./wait",
            &Limits {
                timeout: Duration::from_millis(300),
                ..Limits::default()
            },
        );
        let elapsed = adlc_base::clock::since(start);
        // The child writes its pid right after the fork. Give a busy host time to get there.
        let wait_for_pid = adlc_base::clock::now() + Duration::from_secs(10);
        let pid = loop {
            if let Ok(pid) = std::fs::read_to_string(&pid_file)
                && !pid.trim().is_empty()
            {
                break Some(pid.trim().to_owned());
            }
            if adlc_base::clock::now() >= wait_for_pid {
                break None;
            }
            std::thread::sleep(Duration::from_millis(20));
        };
        // The event: the core returned while the detached child still held the output pipes.
        let held = pid.as_ref().is_some_and(|pid| {
            Command::new("/bin/kill")
                .args(["-0", pid])
                .status()
                .is_ok_and(|status| status.success())
        });
        if let Some(pid) = &pid {
            let _ = Command::new("/bin/kill").args(["-KILL", pid]).status();
        }
        let _ = done.send(());
        watchdog.join().unwrap();
        if pid.is_none() {
            // On a busy host the parent may be killed before the interpreter
            // forks. Retry setup; never pass without exercising a detached child.
            continue;
        }
        assert_eq!(result.unwrap().exit, Exit::TimedOut);
        assert!(
            held && elapsed < Duration::from_secs(15),
            "output readers held the core until the detached child ended ({elapsed:?})"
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
    let top = support::scratch("timeout");
    let script = top.join("wait");
    // The background child writes its process id, then waits far past the timeout
    // before it touches `escaped`. Only a kill can stop the touch.
    evidence_repo::write_executable(
        &script,
        "#!/bin/sh\nsh -c 'echo $$ > child.tmp && mv child.tmp child.pid && sleep 30 && touch escaped' &\nwait\n",
        0o755,
    );
    let limits = Limits {
        timeout: Duration::from_millis(300),
        ..Limits::default()
    };
    // Wait for the event: the timeout must come after the child started. A slow start
    // only repeats the run; it never lets the test pass without a child to kill.
    let (ran, child) = (0..20)
        .find_map(|_| {
            let _ = std::fs::remove_file(top.join("child.pid"));
            let ran = run(&top, "./wait", &limits).unwrap();
            let pid = std::fs::read_to_string(top.join("child.pid")).ok()?;
            Some((ran, pid.trim().to_owned()))
        })
        .expect("the background child never started before the timeout");
    assert_eq!(ran.exit, Exit::TimedOut);
    assert!(ran.took < Duration::from_secs(2));
    // Wait for the second event: the child is gone. A zombie no longer runs.
    let gone = || {
        let out = std::process::Command::new("ps")
            .args(["-o", "stat=", "-p", &child])
            .output()
            .unwrap();
        let stat = String::from_utf8_lossy(&out.stdout);
        stat.trim().is_empty() || stat.trim_start().starts_with('Z')
    };
    let limit = adlc_base::clock::now() + Duration::from_secs(20);
    while !gone() {
        assert!(
            adlc_base::clock::now() < limit,
            "the background child survived the kill"
        );
        std::thread::sleep(Duration::from_millis(20));
    }
    assert!(!top.join("escaped").exists());
}

#[test]
fn output_tail_and_log_are_bounded_and_preserve_the_end() {
    const MIB: usize = 1024 * 1024;
    let top = support::scratch("output");
    // (name, kind, command) The log of a test command over 1 MiB keeps its first 1 MiB, a marker
    // line and its last 1 MiB. Other logs keep the first 1 MiB.
    let rows = [
        ("other", adlc_packs::command::Kind::Other, "seq 1 400000"),
        ("test", adlc_packs::command::Kind::Test, "seq 1 400000"),
        (
            "test-short-end",
            adlc_packs::command::Kind::Test,
            "seq 1 200000",
        ),
        ("test-whole", adlc_packs::command::Kind::Test, "seq 1 1000"),
    ];
    for (name, kind, command) in rows {
        let log = top.join(format!("output/{name}.log"));
        let limits = Limits {
            kind,
            tail_bytes: 32,
            log: Some(log.clone()),
            ..Limits::default()
        };
        let ran = run(&top, command, &limits).unwrap();
        assert!(ran.passed(), "{name}");
        assert!(ran.tail.len() <= 32, "{name}");
        let last = command.rsplit(' ').next().unwrap();
        assert!(ran.tail.ends_with(&format!("{last}\n")), "{name}");
        let saved = std::fs::read(&log).unwrap();
        let marker = format!("\n{}\n", adlc_packs::command::LOG_CUT_MARKER);
        let at = saved
            .windows(marker.len())
            .position(|window| window == marker.as_bytes());
        match name {
            "other" => assert_eq!((saved.len(), at), (MIB, None), "{name}"),
            "test-whole" => assert_eq!(at, None, "{name}"),
            _ => {
                assert_eq!(at, Some(MIB), "{name}");
                let end = &saved[MIB + marker.len()..];
                assert!(end.len() <= MIB, "{name}");
                assert!(end.ends_with(format!("\n{last}\n").as_bytes()), "{name}");
                // The end starts where the first part stopped, or later.
                let whole: Vec<u8> = (1..=last.parse::<u32>().unwrap())
                    .flat_map(|n| format!("{n}\n").into_bytes())
                    .collect();
                assert_eq!(&saved[..MIB], &whole[..MIB], "{name}");
                assert!(whole.ends_with(end), "{name}");
                assert_eq!(end.len(), (whole.len() - MIB).min(MIB), "{name}");
            }
        }
    }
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
    // Head and base test commands get the same Git config. With `isolated`, the global
    // config and its include are not visible. With `user`, both sides see them.
    let home = top.join("home");
    std::fs::create_dir_all(&home).unwrap();
    std::fs::write(
        home.join(".gitconfig"),
        format!(
            "[include]\n\tpath = {}\n",
            home.join("synthetic.gitconfig").display()
        ),
    )
    .unwrap();
    std::fs::write(
        home.join("synthetic.gitconfig"),
        "[user]\n\tname = Synthetic User\n",
    )
    .unwrap();
    let command = format!(
        "GIT_CONFIG_GLOBAL={} HOME={} git config --global --list",
        home.join(".gitconfig").display(),
        home.display()
    );
    for (mode, visible) in [(GitConfig::Isolated, false), (GitConfig::User, true)] {
        let limits = Limits {
            git_config: mode,
            tail_bytes: 1024 * 1024,
            ..Limits::default()
        };
        let seen = run_test(&top, &command, &limits).unwrap();
        assert!(seen.passed(), "{mode:?}: {}", seen.tail);
        assert_eq!(
            seen.tail.contains("synthetic.gitconfig"),
            visible,
            "{mode:?}: {}",
            seen.tail
        );
        if !visible {
            assert!(seen.tail.trim().is_empty(), "{mode:?}: {}", seen.tail);
        }
    }
}

#[test]
fn a_command_that_leaves_a_process_holding_its_output_fails() {
    let top = support::scratch("left-holder");
    let script = top.join("wait");
    evidence_repo::write_executable(
        &script,
        "#!/bin/sh\n(sleep 0.8 && touch escaped) &\nexit 0\n",
        0o755,
    );
    let start = adlc_base::clock::now();
    let result = run(
        &top,
        "./wait",
        &Limits {
            timeout: Duration::from_secs(10),
            ..Limits::default()
        },
    );
    let elapsed = adlc_base::clock::since(start);
    // Wait even on the unfixed implementation, so the assertion also detects
    // the child's late write and leaves no live fixture process behind.
    std::thread::sleep(Duration::from_millis(400));
    assert!(
        !top.join("escaped").exists(),
        "the output-holding child must be stopped"
    );
    let error = result.unwrap_err();
    assert!(error.message.contains("holding its output"), "{error}");
    assert!(elapsed < Duration::from_secs(2), "{elapsed:?}");
}

#[test]
fn a_process_that_holds_the_output_past_the_settle_time_is_late_output() {
    use adlc_packs::command::OUTPUT_SETTLE;
    let top = support::scratch("late-output");
    // The background process outlives the settle time and ends before the drain limit.
    evidence_repo::write_executable(
        &top.join("late"),
        "#!/bin/sh\n(sleep 0.3; echo below) &\necho last >&2\nexit 3\n",
        0o755,
    );
    assert!(OUTPUT_SETTLE < Duration::from_millis(300));
    let ran = run(&top, "./late", &Limits::default()).unwrap();
    assert_eq!(ran.exit, Exit::Code(3));
    assert!(ran.late_output);
    assert_eq!(ran.stderr.as_deref(), Some("last\n"));
    assert!(ran.tail.ends_with("below\n"), "{}", ran.tail);
}

#[test]
fn a_command_that_closes_its_output_at_exit_has_no_late_output() {
    let top = support::scratch("prompt-output");
    // More output than a pipe holds, and a child that ends before the command does.
    evidence_repo::write_executable(
        &top.join("prompt"),
        "#!/bin/sh\n(echo child >&2) &\nwait\ni=0\nwhile [ $i -lt 4000 ]; do echo 'a line of ordinary test output' ; i=$((i+1)); done\necho 'error: 1 target failed:' >&2\nexit 101\n",
        0o755,
    );
    for _ in 0..20 {
        let ran = run(&top, "./prompt", &Limits::default()).unwrap();
        assert_eq!(ran.exit, Exit::Code(101));
        assert!(!ran.late_output);
        assert_eq!(
            ran.stderr.as_deref(),
            Some("child\nerror: 1 target failed:\n")
        );
    }
}

#[test]
fn standard_error_at_the_log_limit_is_not_whole() {
    let top = support::scratch("cut-stderr");
    evidence_repo::write_executable(
        &top.join("loud"),
        "#!/bin/sh\nhead -c 1048576 /dev/zero >&2\n",
        0o755,
    );
    let ran = run(&top, "./loud", &Limits::default()).unwrap();
    assert!(ran.passed());
    assert_eq!(ran.stderr, None);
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
        .args([
            "--exact",
            format!("command::{NAME}").as_str(),
            "--nocapture",
        ])
        .env("ADLC_PACK_SCENARIO", NAME)
        .env("PATH", empty)
        .output()
        .unwrap();
    assert!(output.status.success(), "{:?}", output);
    assert!(
        String::from_utf8_lossy(&output.stdout).contains("running 1 test"),
        "the child ran no test"
    );
}

#[test]
fn configured_cargo_test_uses_the_absolute_wrapper_and_inherits_environment() {
    const NAME: &str = "configured_cargo_test_uses_the_absolute_wrapper_and_inherits_environment";
    if std::env::var("ADLC_PACK_SCENARIO").as_deref() == Ok(NAME) {
        let top = std::env::current_dir().unwrap();
        let ran = run_test(&top, "cargo test --offline", &Limits::default()).unwrap();
        assert!(ran.passed(), "{ran:?}");
        return;
    }
    let top = support::scratch("cargo-test-wrapper");
    std::fs::create_dir_all(top.join("bin")).unwrap();
    evidence_repo::write_executable(
        &top.join("bin/cargo"),
        "#!/bin/sh\nprintf '%s\\n' \"$*\" > cargo-args\nprintf '%s' \"$CARGO_TARGET_DIR\" > target-dir\nprintf '%s' \"${ADLC_NEXT_CARGO_TEST_WRAPPER-unset}\" > wrapper-setting\n",
        0o755,
    );
    evidence_repo::write_executable(
        &top.join("wrapper"),
        "#!/bin/sh\nprintf '%s\\000' \"$@\" > wrapper-args\nexec \"$@\"\n",
        0o755,
    );
    let wrapper = top.join("wrapper");
    let target = top.join("isolated-target");
    let output = std::process::Command::new(std::env::current_exe().unwrap())
        .args([
            "--exact",
            format!("command::{NAME}").as_str(),
            "--nocapture",
        ])
        .current_dir(&top)
        .env("ADLC_PACK_SCENARIO", NAME)
        .env("PATH", top.join("bin"))
        .env(adlc_packs::command::CARGO_TEST_WRAPPER_ENV, &wrapper)
        .env("CARGO_TARGET_DIR", &target)
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert!(
        String::from_utf8_lossy(&output.stdout).contains("running 1 test"),
        "the child ran no test"
    );
    assert_eq!(
        std::fs::read(top.join("wrapper-args")).unwrap(),
        format!("{}\0test\0--offline\0", top.join("bin/cargo").display()).as_bytes()
    );
    assert_eq!(
        std::fs::read_to_string(top.join("cargo-args")).unwrap(),
        "test --offline\n"
    );
    assert_eq!(
        std::fs::read_to_string(top.join("target-dir")).unwrap(),
        target.to_string_lossy().into_owned()
    );
    assert_eq!(
        std::fs::read_to_string(top.join("wrapper-setting")).unwrap(),
        "unset"
    );
}

#[test]
fn configured_cargo_test_runs_directly_when_wrapper_is_unset() {
    const NAME: &str = "configured_cargo_test_runs_directly_when_wrapper_is_unset";
    if std::env::var("ADLC_PACK_SCENARIO").as_deref() == Ok(NAME) {
        let top = std::env::current_dir().unwrap();
        let ran = run_test(&top, "cargo test --offline", &Limits::default()).unwrap();
        assert!(ran.passed(), "{ran:?}");
        return;
    }
    let top = support::scratch("cargo-test-no-wrapper");
    std::fs::create_dir_all(top.join("bin")).unwrap();
    evidence_repo::write_executable(
        &top.join("bin/cargo"),
        "#!/bin/sh\nprintf '%s\\n' \"$*\" > cargo-args\n",
        0o755,
    );
    let output = std::process::Command::new(std::env::current_exe().unwrap())
        .args([
            "--exact",
            format!("command::{NAME}").as_str(),
            "--nocapture",
        ])
        .current_dir(&top)
        .env("ADLC_PACK_SCENARIO", NAME)
        .env("PATH", top.join("bin"))
        .env_remove(adlc_packs::command::CARGO_TEST_WRAPPER_ENV)
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert!(
        String::from_utf8_lossy(&output.stdout).contains("running 1 test"),
        "the child ran no test"
    );
    assert_eq!(
        std::fs::read_to_string(top.join("cargo-args")).unwrap(),
        "test --offline\n"
    );
}

#[test]
fn quoted_assignments_and_file_placeholders_remain_literal() {
    use adlc_packs::command::run_args;
    let top = support::scratch("quoted-assignments-files");
    evidence_repo::write_executable(
        &top.join("record"),
        "#!/bin/sh\nprintf '%s\\000' \"$FIXTURE_VALUE\" \"$@\" > arguments\n",
        0o755,
    );
    assert!(run_args(
        &top,
        r#"FIXTURE_VALUE='a b' ./record 'FIXTURE_VALUE=literal' "{files}" {fi""les} {files}'' {files}"#,
        &["path with spaces".into(), "literal$*;".into()],
        &Limits::default(),
    ).unwrap().passed());
    assert_eq!(
        std::fs::read(top.join("arguments")).unwrap(),
        b"a b\0FIXTURE_VALUE=literal\0{files}\0{files}\0{files}\0path with spaces\0literal$*;\0"
    );
    assert!(
        run(
            &top,
            r#"'FIXTURE_VALUE'=literal ./record"#,
            &Limits::default()
        )
        .is_err()
    );
}

#[test]
fn each_stream_reaches_the_log_and_the_tail_in_whole_lines() {
    // Cargo prints `Running` and the rest of its line in two writes on the standard error,
    // and a test program prints its result line on the standard output in between.
    let top = support::scratch("whole-lines");
    evidence_repo::write_executable(
        &top.join("mixed"),
        "#!/bin/sh\nprintf '     Running' >&2\nsleep 0.2\nprintf 'test one ... ok\\n'\nsleep 0.2\nprintf ' tests/one.rs\\n' >&2\nprintf 'no line end'\n",
        0o755,
    );
    let log = top.join("output/run.log");
    let limits = Limits {
        tail_bytes: 1024,
        log: Some(log.clone()),
        ..Limits::default()
    };
    let ran = run(&top, "./mixed", &limits).unwrap();
    assert!(ran.passed());
    let text = std::fs::read_to_string(log).unwrap();
    let mut lines: Vec<&str> = text.lines().collect();
    lines.sort_unstable();
    assert_eq!(
        lines,
        [
            "     Running tests/one.rs",
            "no line end",
            "test one ... ok"
        ]
    );
    assert_eq!(ran.tail, text);
}
