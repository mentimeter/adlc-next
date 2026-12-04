//! Unit tests of the runner forms (contract §11.1, "Runner results at `build`"). They use the
//! shipped TypeScript pack, so they are not in `src`.
use crate::{
    freeze::FrozenFile,
    manifest::Pack,
    test_runner::{Ask, Required, Unproven, plain, plain_script, plan, program_words, refused},
};
use std::{collections::BTreeMap, path::Path};

fn typescript() -> &'static Pack {
    crate::manifest::builtin()
        .unwrap()
        .iter()
        .find(|pack| pack.id == "typescript")
        .unwrap()
}

fn form(command: &str) -> Option<String> {
    let args = program_words(command)?;
    plain(typescript(), &args, true).map(|form| form.words.join(" "))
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

fn frozen(path: &str) -> FrozenFile {
    FrozenFile {
        path: path.into(),
        sha256: "00".into(),
        modules: None,
    }
}

#[test]
fn plan_requires_the_files_that_a_known_command_covers() {
    let top = Path::new("/nonexistent");
    let packs = crate::manifest::builtin().unwrap();
    let files = [
        frozen("web/src/a.test.ts"),
        frozen("web/src/__tests__/helper.ts"),
        frozen("api/src/b.spec.js"),
        frozen("tests/passing.rs"),
        FrozenFile {
            path: "web/src/gone.test.ts".into(),
            sha256: "deleted".into(),
            modules: None,
        },
    ];
    // One scope runs vitest, the other a command that the core does not know.
    let runs = [
        ("npx vitest run", Some(vec!["web/**"])),
        ("node scripts/test.mjs", Some(vec!["api/**"])),
    ];
    let found = plan(top, "HEAD", packs, &BTreeMap::new(), &files, &runs);
    assert!(found.asks[0].is_some() && found.asks[1].is_none());
    assert_eq!(
        found.required,
        [Required {
            path: "web/src/a.test.ts".into(),
            runs: vec![0]
        }]
    );
    // The helper has no test name, and the other command has no known form.
    assert_eq!(
        found.unproven,
        Unproven {
            files: vec![
                "api/src/b.spec.js".into(),
                "web/src/__tests__/helper.ts".into()
            ],
            commands: vec!["npx vitest run".into(), "node scripts/test.mjs".into()],
        }
    );
    // `test.command` covers every file.
    let found = plan(
        top,
        "HEAD",
        packs,
        &BTreeMap::new(),
        &files,
        &[("jest", None)],
    );
    let required: Vec<&str> = found.required.iter().map(|r| r.path.as_str()).collect();
    assert_eq!(required, ["web/src/a.test.ts", "api/src/b.spec.js"]);
    assert_eq!(found.unproven.files, ["web/src/__tests__/helper.ts"]);
    // A repository that names a result format for the pack keeps that rule alone.
    let chosen = BTreeMap::from([("typescript".to_string(), "junit".to_string())]);
    let found = plan(top, "HEAD", packs, &chosen, &files, &[("jest", None)]);
    assert!(found.asks[0].is_none() && found.required.is_empty());
    assert_eq!(found.unproven, Unproven::default());
    // A run without a frozen test of the pack asks nothing.
    let found = plan(
        top,
        "HEAD",
        packs,
        &BTreeMap::new(),
        &[frozen("tests/passing.rs")],
        &[("jest", None)],
    );
    assert!(found.asks[0].is_none() && found.required.is_empty());
    assert_eq!(found.unproven, Unproven::default());
}
