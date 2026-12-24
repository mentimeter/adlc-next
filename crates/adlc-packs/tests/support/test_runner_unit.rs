//! Unit tests of the runner forms (contract §11.1, "Runner results at `build`"). They use the
//! shipped TypeScript pack, so they are not in `src`.
use crate::{
    manifest::Pack,
    test_runner::{Ask, holds_skip_marker, plain, plain_script, program_words, refused},
};
use std::path::Path;

fn typescript() -> &'static Pack {
    crate::manifest::builtin()
        .unwrap()
        .iter()
        .find(|pack| pack.id == "typescript")
        .unwrap()
}

fn form(command: &str) -> Option<String> {
    let args = program_words(command)?;
    plain(typescript(), &args, true).map(|(form, _)| form.words.join(" "))
}

/// The folder of the Go runner form of `command`, or `None` when the Go pack does not know it.
fn go_folder(command: &str) -> Option<String> {
    let go = crate::manifest::builtin()
        .unwrap()
        .iter()
        .find(|pack| pack.id == "go")
        .unwrap();
    plain(go, &program_words(command)?, true).map(|(_, dir)| dir)
}

#[test]
fn a_go_test_command_has_a_form_with_the_folder_of_its_folder_option() {
    for (command, folder) in [
        ("go test ./...", Some("")),
        ("CGO_ENABLED=0 go test -race -count=1 ./...", Some("")),
        (
            "go test -coverprofile=cover.out ./svc/... ./lib/...",
            Some(""),
        ),
        ("go -C backend test ./...", Some("backend")),
        (
            "go -C=./services/api/ test -race ./...",
            Some("services/api"),
        ),
        ("go -C . test ./...", Some("")),
        // The folder must be a plain folder inside the repository.
        ("go -C ../other test ./...", None),
        ("go -C /abs test ./...", None),
        ("go -C 'back end' test ./...", None),
        // Another option between the program and `test`, or the option without a folder.
        ("go -x test ./...", None),
        ("go -C", None),
        ("go -C backend vet ./...", None),
        // The command sets an option that the form sets itself, or the core does not know it.
        ("go test -json ./...", None),
        ("go -C backend test -json ./...", None),
        ("go test -c ./...", None),
        ("make test", None),
        ("gotestsum -- ./...", None),
    ] {
        assert_eq!(go_folder(command).as_deref(), folder, "{command}");
    }
}

#[test]
fn a_plain_runner_command_has_a_form() {
    for (command, runner) in [
        ("vitest run", "vitest run"),
        ("CI=1 vitest run", "vitest run"),
        ("./node_modules/.bin/vitest run", "vitest run"),
        ("npx vitest run", "vitest run"),
        ("npx --no-install vitest run --coverage", "vitest run"),
        ("pnpm exec vitest run src", "vitest run"),
        ("pnpm --dir apps/web exec -- vitest run", "vitest run"),
        ("pnpm -C apps/web exec vitest run", "vitest run"),
        ("yarn exec -- vitest run", "vitest run"),
        ("node node_modules/.bin/vitest run", "vitest run"),
        ("bunx vitest run", "vitest run"),
        ("jest", "jest"),
        ("npx jest --ci --runInBand", "jest"),
        ("npm exec -- jest", "jest"),
        ("jest --config jest.config.js src/a.test.js", "jest"),
        ("jest --reporters=default", "jest"),
    ] {
        assert_eq!(form(command).as_deref(), Some(runner), "{command}");
    }
}

#[test]
fn a_command_that_the_core_does_not_know_has_no_form() {
    for command in [
        // Not the runner, or not its run command.
        "vitest",
        "vitest related src/a.ts",
        "vitest watch",
        "cargo test",
        "node scripts/test.mjs",
        "sh -c 'vitest run'",
        "turbo run test",
        // The command sets the reporter or the output file itself.
        "vitest run --reporter=junit",
        "vitest run --reporter junit",
        "vitest run --outputFile=out.json",
        "vitest run --outputFile.junit=out.xml",
        "jest --json",
        "jest --json --outputFile=out.json",
        "jest --outputFile out.json",
        // The words after `--` are no options, so appended options would be operands.
        "vitest run -- src",
        "jest -- src",
        // A prefix that the pack does not list. `yarn exec` without `--` reads the
        // options itself.
        "yarn exec vitest run",
        "yarn exec jest",
        "time vitest run",
        "npm exec vitest run",
        // A manager before the runner needs the package scripts, which `ask` reads.
        "pnpm vitest run",
        "yarn jest",
    ] {
        assert_eq!(form(command), None, "{command}");
    }
    // `--reporters` is another option of jest than `--json`.
    assert!(!refused(&typescript().test.runners.forms[1], "--jsonify"));
    assert!(refused(&typescript().test.runners.forms[0], "--reporter"));
    assert!(!refused(&typescript().test.runners.forms[0], "--reporters"));
}

#[test]
fn a_script_text_with_shell_syntax_is_not_plain() {
    for text in ["vitest run", "CI=1 vitest run --coverage", "jest --ci"] {
        assert!(plain_script(text), "{text}");
    }
    for text in [
        "",
        "tsc && vitest run",
        "vitest run; true",
        "vitest run | tee log",
        "vitest run > out",
        "vitest run $EXTRA",
        "vitest run \"a b\"",
        "vitest run #",
        "vitest run\n",
    ] {
        assert!(!plain_script(text), "{text:?}");
    }
}

#[test]
fn the_arguments_name_the_results_file_and_stay_literal_words() {
    let ask = Ask {
        separator: vec!["--".into()],
        args: vec!["--json".into(), "--outputFile={results}".into()],
        format: "jest-json".into(),
        files: Vec::new(),
        skip_markers: Vec::new(),
        failure_summary: None,
        dir: String::new(),
    };
    let results = Path::new("/tmp/results dir/test.results");
    assert_eq!(
        ask.args(results),
        ["--", "--json", "--outputFile=/tmp/results dir/test.results"]
    );
    let command = ask.command("npm test ", results).unwrap();
    assert_eq!(
        crate::command::words(&command),
        [
            "npm",
            "test",
            "--",
            "--json",
            "--outputFile=/tmp/results dir/test.results"
        ]
    );
    assert_eq!(ask.shown(), "--json --outputFile={results}");
}

/// The focus and skip markers of the shipped pack, then the skip markers of its forms.
fn markers() -> Vec<String> {
    let pack = typescript();
    let mut markers = pack.test_focus_skip_markers.clone();
    markers.push(".todo".into());
    assert!(
        pack.test
            .runners
            .forms
            .iter()
            .all(|form| form.skip_markers == [".todo"]),
        "each form names `.todo`"
    );
    markers
}

#[test]
fn only_the_frozen_bytes_of_a_test_file_can_hold_a_skip_marker() {
    let scratch = adlc_conformance::fixture::Scratch::temp("runner-skip-marker");
    let top = scratch.to_path_buf();
    std::fs::create_dir_all(top.join("src")).unwrap();
    let write = |name: &str, text: &str| std::fs::write(top.join(name), text).unwrap();
    write(
        "src/plain.test.js",
        "test('adds', () => { expect(1).toBe(1); });\n",
    );
    write(
        "src/skip.test.js",
        "test('adds', () => {});\ntest.skip('later', () => {});\n",
    );
    write(
        "src/todo.test.js",
        "test('adds', () => {});\nit.todo('later');\n",
    );
    write(
        "src/only.test.js",
        "it . only('adds', () => {});\nit('other', () => {});\n",
    );
    write(
        "src/alias.test.js",
        "const { skipIf } = test;\nskipIf(true)('adds', () => {});\n",
    );
    write(
        "src/comment.test.js",
        "// No test.skip here.\ntest('adds', () => {});\n",
    );
    write(
        "src/word.test.js",
        "test('is skipped by nobody', () => { todo(); exit(); });\n",
    );
    let paths: Vec<String> = ["plain", "skip", "todo", "only", "alias", "comment", "word"]
        .iter()
        .map(|name| format!("src/{name}.test.js"))
        .collect();
    let frozen = crate::test_record::freeze(&top, &paths).unwrap();
    let markers = markers();
    let holds = |path: &str| holds_skip_marker(&frozen, &top, path, &markers);
    assert!(holds("src/skip.test.js"));
    assert!(holds("src/todo.test.js"));
    assert!(holds("src/only.test.js"));
    assert!(holds("src/alias.test.js"));
    // The match reads the text, so a marker in a comment counts too.
    assert!(holds("src/comment.test.js"));
    // The match is the match of the `test-first` marker check: a marker needs its own
    // boundaries, so these words are no markers.
    assert!(!holds("src/plain.test.js"));
    assert!(!holds("src/word.test.js"));
    // A marker that the change adds after the freeze is not in the frozen bytes.
    write(
        "src/plain.test.js",
        "test.skip('adds', () => { expect(1).toBe(1); });\n",
    );
    assert!(!holds("src/plain.test.js"));
    // A file that no longer has its frozen bytes holds none, also when the marker stays.
    write(
        "src/skip.test.js",
        "test.skip('adds', () => {});\ntest.skip('later', () => {});\n",
    );
    assert!(!holds("src/skip.test.js"));
    // A file that the freeze does not record, and a file that is gone, hold none.
    write("src/new.test.js", "test.skip('adds', () => {});\n");
    assert!(!holds("src/new.test.js"));
    std::fs::remove_file(top.join("src/todo.test.js")).unwrap();
    assert!(!holds("src/todo.test.js"));
    // Without a marker list, nothing is a marker.
    assert!(!holds_skip_marker(&frozen, &top, "src/only.test.js", &[]));
}
