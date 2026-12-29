//! Shell completion: `completion <shell>`, the hidden `__complete` verb and the doctor install.

use crate::support;

use serde_json::{Value, json};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::process::Output;
use support::{BIN, scratch_repo};

/// A `__complete` budget that no answer reaches, so a busy machine cannot make an answer late.
const IN_TIME: &str = "complete=600000";
/// A `__complete` budget that every answer misses.
const LATE: &str = "complete=0";

fn adlc(repo: &Path, args: &[&str]) -> Output {
    adlc_within(repo, args, IN_TIME)
}

fn adlc_within(repo: &Path, args: &[&str], limits: &str) -> Output {
    support::command()
        .env("ADLC_NEXT_STEP_TABLE", "stubs")
        .env("ADLC_NEXT_TEST_LIMITS", limits)
        .args(args)
        .current_dir(repo)
        .output()
        .expect("cannot run adlc-next")
}

fn lines(output: &Output) -> Vec<String> {
    String::from_utf8_lossy(&output.stdout)
        .lines()
        .map(str::to_string)
        .collect()
}

/// A repository whose branch run has the open question `D1`, plus 20 runs on other branches.
fn repo_with_runs(label: &str) -> (adlc_conformance::fixture::Scratch, String) {
    let repo = scratch_repo(label);
    let started = adlc(&repo, &["start", "Export rows"]);
    assert!(started.status.success(), "{started:?}");
    let reply: Value = serde_json::from_slice(&started.stdout).unwrap();
    let run = reply["run"].as_str().unwrap().to_string();
    let runs = repo.join(".git/adlc-next/runs");
    let state_path = runs.join(&run).join("state.json");
    let mut state: Value = serde_json::from_slice(&std::fs::read(&state_path).unwrap()).unwrap();
    state["questions"] =
        json!([{"id": "D1", "text": "Keep the old export?", "options": ["retry", "stop"]}]);
    std::fs::write(&state_path, serde_json::to_vec(&state).unwrap()).unwrap();
    // The other runs have a zero time part, so they are older than the branch run whatever
    // its random end is. Completion lists the newest run first.
    for n in 0..20 {
        let id = format!("T-{}{n:02}", "0".repeat(24));
        let dir = runs.join(&id);
        std::fs::create_dir_all(&dir).unwrap();
        let mut copy = state.clone();
        copy["run"] = json!(id);
        copy["branch"] = json!(format!("other-{n}"));
        std::fs::write(dir.join("state.json"), serde_json::to_vec(&copy).unwrap()).unwrap();
    }
    (repo, run)
}

/// Every file under `root` with its length and modification time.
fn snapshot(root: &Path) -> BTreeMap<PathBuf, (u64, std::time::SystemTime)> {
    let mut files = BTreeMap::new();
    let mut stack = vec![root.to_path_buf()];
    while let Some(dir) = stack.pop() {
        for entry in std::fs::read_dir(&dir).unwrap().flatten() {
            let meta = entry.metadata().unwrap();
            if meta.is_dir() {
                stack.push(entry.path());
            } else {
                files.insert(entry.path(), (meta.len(), meta.modified().unwrap()));
            }
        }
    }
    files
}

#[test]
fn complete_reads_the_branch_run_within_the_budget_and_writes_nothing() {
    let (repo, run) = repo_with_runs("complete-runs");
    let before = snapshot(&repo);
    let verbs = lines(&adlc(&repo, &["__complete", ""]));
    for verb in ["start", "answer", "done", "completion"] {
        assert!(verbs.contains(&verb.to_string()), "{verbs:?}");
    }
    assert!(
        !verbs.iter().any(|verb| verb.starts_with("__")),
        "{verbs:?}"
    );
    // Each answer below comes from the run state. A late answer prints nothing and exits zero.
    assert_eq!(lines(&adlc(&repo, &["__complete", "answer", ""])), ["D1"]);
    let late = adlc_within(&repo, &["__complete", "answer", ""], LATE);
    assert!(late.status.success(), "{late:?}");
    assert!(late.stdout.is_empty() && late.stderr.is_empty(), "{late:?}");
    assert_eq!(
        lines(&adlc(&repo, &["__complete", "answer", "D1", ""])),
        ["retry", "stop"]
    );
    let runs = lines(&adlc(&repo, &["__complete", "--run", ""]));
    // 21 run ids, and the folder name of the one run that has state.
    assert_eq!(runs.len(), 22, "{runs:?}");
    assert!(runs.contains(&run));
    let run_folder = adlc_evidence::run_folder::name(&run, None);
    assert_eq!(runs[..2], [run_folder, run.clone()], "{runs:?}");
    assert_eq!(
        lines(&adlc(
            &repo,
            &["__complete", "--run", &run[..run.len() - 2], "an"]
        )),
        ["answer"]
    );
    let steps = lines(&adlc(&repo, &["__complete", "done", "--step", ""]));
    assert!(!steps.is_empty(), "the stub run has steps");
    let why = lines(&adlc(&repo, &["__complete", "why", ""]));
    assert!(why.contains(&"wide-change".to_string()), "{why:?}");
    assert!(
        why.iter().any(|target| target.starts_with("reviewer.")),
        "{why:?}"
    );
    assert!(why.contains(&steps[0]), "{why:?}");
    // `--help` as the word being completed is a word, not a request for help.
    assert_eq!(lines(&adlc(&repo, &["__complete", "--he"])), ["--help"]);
    let unknown = adlc(&repo, &["__complete", "nonsense", ""]);
    assert!(unknown.status.success());
    assert!(unknown.stdout.is_empty() && unknown.stderr.is_empty());
    assert_eq!(snapshot(&repo), before, "__complete changed a file");
}

#[test]
fn complete_outside_a_repository_offers_only_static_words() {
    let dir = adlc_conformance::fixture::outside_git_scratch("complete-no-repo");
    let out = adlc(&dir, &["__complete", "answer", ""]);
    assert!(out.status.success());
    assert!(out.stdout.is_empty());
    assert_eq!(
        lines(&adlc(&dir, &["__complete", "completion", ""])),
        ["zsh", "bash", "fish"]
    );
}

#[test]
fn init_help_and_completion_show_agent_models() {
    let dir = adlc_conformance::fixture::outside_git_scratch("complete-agent-models");
    let flags = lines(&adlc(&dir, &["__complete", "init", "--agent-"]));
    assert_eq!(flags, ["--agent-checks", "--agent-models"]);
    // The value of a file flag is free text, not a flag name.
    assert!(lines(&adlc(&dir, &["__complete", "init", "--agent-models", ""])).is_empty());
    let help = String::from_utf8(adlc(&dir, &["--help"]).stdout).unwrap();
    assert!(help.contains("--agent-models <file>"), "{help}");
}

#[test]
fn completion_prints_a_script_per_shell_and_refuses_others() {
    let dir = scratch_repo("completion-script");
    for shell in ["zsh", "bash", "fish"] {
        let out = adlc(&dir, &["completion", shell]);
        assert!(out.status.success(), "{out:?}");
        assert!(String::from_utf8_lossy(&out.stdout).contains("adlc-next __complete"));
    }
    for args in [
        &["completion"][..],
        &["completion", "tcsh"],
        &["completion", "bash", "zsh"],
        &["--run", "T-1", "completion", "bash"],
    ] {
        let out = adlc(&dir, args);
        assert_eq!(out.status.code(), Some(2), "{args:?}: {out:?}");
    }
    let help = String::from_utf8(adlc(&dir, &["--help"]).stdout).unwrap();
    assert!(help.contains("completion zsh|bash|fish"), "{help}");
    assert!(!help.contains("__complete"), "{help}");
}

/// A PATH where `adlc-next` is the binary under test.
fn path_with_binary() -> std::ffi::OsString {
    let mut paths = vec![Path::new(BIN).parent().unwrap().to_path_buf()];
    paths.extend(std::env::split_paths(
        &std::env::var_os("PATH").unwrap_or_default(),
    ));
    std::env::join_paths(paths).unwrap()
}

fn on_path(program: &str) -> bool {
    std::env::split_paths(&std::env::var_os("PATH").unwrap_or_default())
        .any(|dir| dir.join(program).is_file())
}

/// Runs `code` in `shell` in `repo` after loading the completion script, with the
/// `__complete` budget that `limits` sets.
fn in_shell(repo: &Path, shell: &str, args: &[&str], code: &str, limits: &str) -> Vec<String> {
    let script = repo.join(format!("completion.{shell}"));
    std::fs::write(&script, adlc(repo, &["completion", shell]).stdout).unwrap();
    let out = adlc_conformance::core::isolated_command(shell)
        .args(args)
        .arg(code.replace("SCRIPT", &script.display().to_string()))
        .current_dir(repo)
        .env("ADLC_NEXT_STEP_TABLE", "stubs")
        .env("ADLC_NEXT_TEST_LIMITS", limits)
        .env("PATH", path_with_binary())
        .env("HOME", repo)
        .env("USERPROFILE", repo)
        .output()
        .unwrap();
    assert!(out.status.success(), "{shell}: {out:?}");
    lines(&out)
        .into_iter()
        .map(|line| line.split('\t').next().unwrap().to_string())
        .collect()
}

fn assert_shell_completes(shell: &str, args: &[&str], code: &dyn Fn(&str) -> String) {
    if cfg!(windows) {
        return;
    }
    if !on_path(shell) {
        eprintln!("note: {shell} is not on PATH; its completion script is not exercised here");
        return;
    }
    let (repo, _) = repo_with_runs(&format!("completion-{shell}"));
    let verbs = in_shell(&repo, shell, args, &code(""), IN_TIME);
    for verb in ["start", "answer", "status", "completion"] {
        assert!(verbs.contains(&verb.to_string()), "{shell}: {verbs:?}");
    }
    // (budget, candidates): a late answer is no candidate, never a blank one.
    for (limits, candidates) in [(IN_TIME, &["D1"][..]), (LATE, &[])] {
        assert_eq!(
            in_shell(&repo, shell, args, &code("answer"), limits),
            candidates,
            "{shell} {limits}"
        );
    }
}

#[test]
fn bash_script_completes_verbs_and_open_questions() {
    assert_shell_completes("bash", &["-c"], &|line| {
        let words: Vec<&str> = line.split_whitespace().collect();
        format!(
            "source SCRIPT; COMP_WORDS=(adlc-next {} ''); COMP_CWORD={}; _adlc_next; for c in \"${{COMPREPLY[@]}}\"; do printf '%s\\n' \"$c\"; done",
            words.join(" "),
            words.len() + 1
        )
    });
}

#[test]
fn zsh_script_completes_verbs_and_open_questions() {
    assert_shell_completes("zsh", &["-f", "-c"], &|line| {
        let words: Vec<&str> = line.split_whitespace().collect();
        format!(
            "compdef() {{ :; }}; compadd() {{ local c; for c in \"${{(@P)2}}\"; do print -r -- \"$c\"; done; }}; source SCRIPT; words=(adlc-next {} ''); CURRENT={}; _adlc-next",
            words.join(" "),
            words.len() + 2
        )
    });
}

#[test]
fn fish_script_completes_verbs_and_open_questions() {
    assert_shell_completes("fish", &["--no-config", "-c"], &|line| {
        let typed = if line.is_empty() {
            "adlc-next ".to_string()
        } else {
            format!("adlc-next {line} ")
        };
        format!("source SCRIPT; complete -C '{typed}'")
    });
}

fn doctor(home: &Path, shell: &str) -> String {
    doctor_on_path(
        home,
        shell,
        Path::new(BIN).parent().unwrap().as_os_str(),
        None,
    )
}

fn doctor_on_path(
    home: &Path,
    shell: &str,
    path: &std::ffi::OsStr,
    limits: Option<&str>,
) -> String {
    let mut command = support::command();
    command
        .arg("doctor")
        .current_dir(home)
        .env("HOME", home)
        .env("SHELL", format!("/bin/{shell}"))
        .env("XDG_CONFIG_HOME", home.join("config"))
        .env_remove("XDG_DATA_HOME")
        .env_remove("BASH_COMPLETION_USER_DIR")
        .env_remove("OPENCODE_CONFIG_DIR")
        .env_remove("USERPROFILE")
        .env("PATH", path);
    if let Some(limits) = limits {
        command.env("ADLC_NEXT_TEST_LIMITS", limits);
    }
    let out = command.output().unwrap();
    String::from_utf8(out.stdout).unwrap()
}

fn completion_line(text: &str) -> &str {
    text.lines()
        .find(|line| line.starts_with("completion: "))
        .unwrap_or_else(|| panic!("no completion line in {text}"))
}

#[test]
fn doctor_installs_the_script_and_rewrites_it_after_a_version_change() {
    let home = adlc_conformance::fixture::outside_git_scratch("completion-doctor");
    let fish = home.join("config/fish/completions/adlc-next.fish");
    let text = doctor(&home, "fish");
    assert_eq!(
        completion_line(&text),
        format!("completion: installed ({})", fish.display())
    );
    assert!(text.find("completion: ").unwrap() < text.find("signing: note:").unwrap());
    assert_eq!(
        completion_line(&doctor(&home, "fish")),
        format!("completion: ok ({})", fish.display())
    );
    std::fs::write(&fish, "# Shell completion for adlc-next 0.0.1.\n").unwrap();
    assert_eq!(
        completion_line(&doctor(&home, "fish")),
        format!("completion: installed ({})", fish.display())
    );
    let printed = adlc(&home, &["completion", "fish"]).stdout;
    assert_eq!(std::fs::read(&fish).unwrap(), printed);
    let bash = home.join(".local/share/bash-completion/completions/adlc-next");
    assert_eq!(
        completion_line(&doctor(&home, "bash")),
        format!("completion: installed ({})", bash.display())
    );
    let other = doctor(&home, "tcsh");
    assert!(
        completion_line(&other).starts_with("completion: missing (SHELL names tcsh"),
        "{other}"
    );
    for rc in [".bashrc", ".zshrc", "config/fish/config.fish"] {
        assert!(!home.join(rc).exists(), "doctor wrote {rc}");
    }
}

#[cfg(unix)]
#[test]
fn doctor_tells_a_slow_zsh_from_a_missing_zsh() {
    use std::os::unix::fs::PermissionsExt;
    let home = adlc_conformance::fixture::outside_git_scratch("completion-zsh");
    let slow = home.join("slow-bin");
    std::fs::create_dir_all(&slow).unwrap();
    let zsh = slow.join("zsh");
    std::fs::write(&zsh, "#!/bin/sh\nexec /bin/sleep 30\n").unwrap();
    std::fs::set_permissions(&zsh, std::fs::Permissions::from_mode(0o755)).unwrap();
    let bin = Path::new(BIN).parent().unwrap().to_path_buf();
    let cases = [
        (
            vec![bin.clone()],
            None,
            "completion: missing (cannot read fpath from zsh). Fix: check that zsh is on PATH, then run adlc-next doctor again",
        ),
        (
            vec![slow, bin],
            Some("zsh=200"),
            "completion: missing (zsh did not answer within 3 s; a slow shell start is the likely cause). Fix: run adlc-next doctor again",
        ),
    ];
    for (dirs, limits, line) in cases {
        let path = std::env::join_paths(dirs).unwrap();
        let text = doctor_on_path(&home, "zsh", &path, limits);
        assert_eq!(completion_line(&text), line, "{text}");
    }
}

#[test]
fn complete_is_refused_as_a_serve_op() {
    let repo = scratch_repo("complete-serve");
    let mut child = support::command()
        .env("ADLC_NEXT_STEP_TABLE", "stubs")
        .arg("serve")
        .current_dir(&repo)
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::piped())
        .spawn()
        .unwrap();
    use std::io::Write;
    writeln!(
        child.stdin.take().unwrap(),
        "{}",
        json!({"id": "1", "session": "s", "op": "__complete"})
    )
    .unwrap();
    let out = child.wait_with_output().unwrap();
    let reply: Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(reply["ok"], false, "{reply}");
    assert_eq!(reply["refusal"]["code"], "unknown-op", "{reply}");
}
