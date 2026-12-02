use std::path::Path;

#[test]
fn claude_code_hook_fails_closed_on_unexpected_core_results() {
    let test =
        Path::new(env!("CARGO_MANIFEST_DIR")).join("../../adapters/claude-code/test/hook.test.mjs");
    let output = match std::process::Command::new("node")
        .arg("--test")
        .arg(test)
        .output()
    {
        Ok(output) => output,
        Err(err)
            if err.kind() == std::io::ErrorKind::NotFound && std::env::var_os("CI").is_none() =>
        {
            eprintln!("skipped: node not found (claude_code_hook_fails_closed)");
            return;
        }
        Err(err) => panic!("could not run the Claude Code hook test: {err}"),
    };
    assert!(output.status.success(), "{output:?}");
}
