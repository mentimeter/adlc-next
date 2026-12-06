use adlc_conformance::vectors;
use std::fs;

fn section(contract: &str, start: &str, end: &str) -> String {
    let from = contract
        .find(start)
        .unwrap_or_else(|| panic!("contract has {start}"));
    let to = from
        + contract[from..]
            .find(end)
            .unwrap_or_else(|| panic!("contract has {end} after {start}"));
    contract[from..to]
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
}

#[test]
fn contract_states_that_only_the_claude_code_launch_environment_grants() {
    let root = vectors::repo_root();
    let contract = fs::read_to_string(root.join("docs/contract.md")).unwrap();
    let rule = section(
        &contract,
        "#### The launch environment under Claude Code",
        "#### Stopping a run and the dashboard",
    );
    for text in [
        "The session-start hook runs in Claude Code's own process environment.",
        "`<git common dir>/adlc-next/claude-code/`",
        "Each of `ADLC_NEXT_GRANT` and `ADLC_NEXT_EVAL` that is set must have the digest that the record holds.",
        "A missing, unreadable or invalid record holds no grant and no eval mode.",
        "A failed check prints a `launch-environment` refusal for the owner and exits 2.",
        "With or without an open run, the guard also denies these calls:",
        "A write to the session-start record folder, by any tool.",
        "`ADLC_NEXT_GRANT`, `ADLC_NEXT_EVAL`, `ADLC_NEXT_SESSION`, `ADLC_NEXT_HARNESS`, `ADLC_NEXT_PROJECT`, `ADLC_NEXT_REPOS`, `ADLC_NEXT_SETTINGS` or `ADLC_NEXT_GH`",
        "the file that `CLAUDE_ENV_FILE` names, in the core's environment or in the session-start record;",
        "Claude Code settings, `settings.json` and `settings.local.json` in a `.claude` folder.",
        "The launch environment is set only by the person who starts the harness.",
        "When the shell scan knows every write of the command, the command counts only when a write target is one of the files, names one of them, or holds `$`, `%`, `` ` `` or `~`.",
        "So `export`, `env`, unknown programs and writes through `$CLAUDE_ENV_FILE` or `~` count.",
        "a path-like argument, or an argument of one word such as `.envrc`, is one of the files below; or",
        "the guard cannot read its arguments in full.",
        "any argument that is not message text names one of the files below.",
        "Message text does not count unless it is a path. So a message to another session, or an issue comment, that names the variables and a file below passes.",
        "under `routes`, the route variables that are set",
        "Each route variable must be set as the record holds it, or be unset when the record does not hold it.",
        "or `ADLC_NEXT_GH`, or a route variable, in its arguments",
        "The home folder, `curl-program`, `XDG_CONFIG_HOME` and the proxy and CA variables are often held for other reasons, so they count only against a record that holds `routes`.",
        "under `harness`, `claude-code`, and under `project`, the folder that the hook names in `ADLC_NEXT_PROJECT`.",
        "`ADLC_NEXT_HARNESS` must be the `harness` that the record holds.",
        "So another worktree of the project is refused.",
        "the command line also refuses such a call when its session has a session-start record in the repository:",
        "The session is the `--session` value, else `ADLC_NEXT_SESSION`, else `CLAUDE_CODE_SESSION_ID`.",
        "It reads every `.git` entry from the working folder up to the root, so an entry that is not a valid repository cannot hide the repository above it.",
        "An entry counts when it exists after links are followed, so a dangling link is skipped.",
        "A matched `.git` entry or a record that cannot be read refuses too.",
        "A call that names no session, or a session without a record, is unchanged. So OpenCode and a person at a terminal see no change.",
    ] {
        assert!(rule.contains(text), "§8 must say {text}");
    }
    let ids: Vec<String> = vectors::load("adapter/claude-code.jsonl")
        .unwrap()
        .iter()
        .filter_map(|case| case.value["id"].as_str().map(str::to_string))
        .collect();
    assert!(
        ids.iter().any(|id| id == "claude-code.launch-markers"),
        "missing vector claude-code.launch-markers"
    );
    let routes = section(
        &contract,
        "#### Route variables",
        "#### Claude Code's config files",
    );
    for text in [
        "| `ADLC_CURL` |",
        "| `ADLC_AI_GATEWAY_URL` |",
        "| `AI_GATEWAY_API_KEY` |",
        "It never holds a key or a token.",
        "`start` holds the route variables of its process in the run state, under `routes`.",
        "refuse `route-changed` for the owner when a route variable differs from run start.",
        "Only a test build accepts plain HTTP on loopback",
        "| `curl-program` |",
        "| `HTTPS_PROXY`, `ALL_PROXY`, `NO_PROXY`, each also in lower case |",
        "| `CURL_CA_BUNDLE`, `SSL_CERT_FILE`, `SSL_CERT_DIR` |",
        "| `XDG_CONFIG_HOME` |",
        "The core never starts curl by a bare name",
        "A relative folder of `PATH` is skipped.",
        "The entry holds the SHA-256 of the path and of the file's bytes.",
        "The core starts curl by that path.",
        "a gateway that cannot be built refuses `route-unusable` for the owner.",
        "Review never moves to the harness route while the pin holds the key.",
        "for `HTTPS_PROXY` and `ALL_PROXY`, of the scheme, host and port only.",
        "The proxy address is the scheme, the host and the port.",
        "It does not hold the credentials, so new credentials do not change the pin.",
        "Nothing follows but an optional `/`.",
        "A missing port differs from a written port",
        "The core holds any other value as the SHA-256 of the whole value.",
        "Curl reads the path of a SOCKS proxy as a Unix socket",
        "A new scheme, host or port refuses, also a new loopback port",
        "it names the parts that changed, such as `HTTPS_PROXY (port)`.",
        "The refusal holds no value.",
        "other credentials at the same scheme, host and port are a route change that the pin does not see.",
        "An owner with such a proxy must not rely on the route pin for that change.",
    ] {
        assert!(routes.contains(text), "§8 Route variables must say {text}");
    }
    let grants = section(
        &contract,
        "#### Run grants",
        "#### Reading the config of the run base",
    );
    assert!(
        grants.contains(
            "Under Claude Code, the grant must also be in Claude Code's launch environment"
        )
    );
    let eval = section(&contract, "#### Turning eval mode on", "#### The config");
    assert!(
        eval.contains(
            "Under Claude Code, the value must also be in Claude Code's launch environment"
        )
    );

    let ids: Vec<String> = vectors::load("adapter/claude-code.jsonl")
        .unwrap()
        .iter()
        .filter_map(|case| case.value["id"].as_str().map(str::to_string))
        .collect();
    for id in [
        "claude-code.launch-grant-not-in-launch-environment",
        "claude-code.launch-eval-not-in-launch-environment",
        "claude-code.launch-grant-without-session-start",
        "claude-code.launch-grant-other-session",
        "claude-code.launch-grant-from-launch-environment",
        "claude-code.launch-variables-in-startup-files",
        "claude-code.launch-names-only-pass",
        "claude-code.launch-writes-and-settings-denied",
        "claude-code.launch-route-variables",
    ] {
        assert!(ids.iter().any(|known| known == id), "missing vector {id}");
    }
}
