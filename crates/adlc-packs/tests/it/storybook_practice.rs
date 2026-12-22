//! The reference `storybook` practice (contract §11.2, "The storybook practice"): the real pack
//! folder and its Node script, run through the measurement of the core on a synthetic
//! repository. The story build and the story tests are short scripts.
#![cfg(unix)]
use crate::support;
use adlc_packs::{
    external::{self, ExternalRef, Measure},
    measure_run::{self, Measured, Ran},
    measure_verdict::Outcome,
};
use serde_json::{Value, json};
use std::{collections::BTreeMap, collections::BTreeSet, path::Path};

const PACK_DIR: &str = ".adlc-packs/storybook";
const BUTTON: &str = "export const Button = () => <button>Save</button>;\n";
const STORY: &str = "import { Button } from './Button';\nexport default { component: Button };\n";
const BROKEN: &str = "import { Button } from './Button';\nBROKEN\n";
/// A synthetic story build: it notes that it ran, and fails when a story holds `BROKEN`.
const BUILD: &str = "echo build >> .git/stories-ran\nif grep -l BROKEN src/components/*.stories.tsx; then echo 'story does not build' >&2; exit 1; fi\n";
/// A synthetic story test run: it notes that it ran, and fails when a story holds `FAILS`.
const TEST: &str = "echo test >> .git/stories-ran\nif grep -l FAILS src/components/*.stories.tsx; then echo 'story test failed' >&2; exit 1; fi\n";

fn write(top: &Path, path: &str, text: &str) {
    let path = top.join(path);
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(path, text).unwrap();
}

/// The measurement did not finish: the command of the practice exited with code 2, so the
/// verdict is `inconclusive` and no result file was stored.
fn assert_inconclusive(ran: Ran) {
    let Ran::Measured(measured) = ran else {
        panic!("the measurement should run: {ran:?}");
    };
    assert_eq!(measured.verdict.outcome, Outcome::Inconclusive);
    assert!(measured.files.is_empty());
}

/// What the script of the pack folder writes to its error output for one target.
fn script_error(top: &Path) -> String {
    write(top, ".git/targets.txt", "storybook:build\n");
    let out = std::process::Command::new("node")
        .arg(top.join(PACK_DIR).join("stories.mjs"))
        .current_dir(top)
        .env("ADLC_MEASURE_TARGETS", top.join(".git/targets.txt"))
        .env("ADLC_MEASURE_OUT", top.join(".git/out.json"))
        .output()
        .unwrap();
    assert_eq!(out.status.code(), Some(2), "{out:?}");
    String::from_utf8_lossy(&out.stderr).into_owned()
}

/// The files of the real pack folder, by name.
fn pack_files() -> BTreeMap<String, Vec<u8>> {
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../packs/practices/storybook");
    std::fs::read_dir(dir)
        .unwrap()
        .map(|entry| {
            let entry = entry.unwrap();
            (
                entry.file_name().into_string().unwrap(),
                std::fs::read(entry.path()).unwrap(),
            )
        })
        .collect()
}

/// The measurement of the practice, from the real pack folder.
fn practice() -> (Measure, external::Files) {
    let config = ExternalRef {
        id: "storybook".into(),
        path: PACK_DIR.into(),
        paths: vec![],
        required: false,
    };
    let pack = external::validate(&config, &pack_files()).unwrap();
    let practice = pack.practices.into_iter().next().unwrap();
    (practice.measure.unwrap(), practice.files.unwrap())
}

/// A repository whose base holds the pack with `test` as its story test command, the story
/// scripts and `files`. The tracked files are committed.
fn repo(
    label: &str,
    test: Option<&str>,
    files: &[(&str, &str)],
) -> adlc_conformance::fixture::Scratch {
    let test = test.map(|line| json!({"argv": line.split(' ').collect::<Vec<_>>()}));
    repo_with(
        label,
        json!({"argv": ["sh", "stories-build.sh"]}),
        test.unwrap_or(Value::Null),
        files,
    )
}

/// [`repo`] with the `build` and `test` settings as they are written in `settings.json`.
fn repo_with(
    label: &str,
    build: Value,
    test: Value,
    files: &[(&str, &str)],
) -> adlc_conformance::fixture::Scratch {
    let top = support::scratch(&format!("storybook-{label}"));
    for (name, bytes) in pack_files() {
        let text = String::from_utf8(bytes).unwrap();
        let text = if name == "settings.json" {
            let mut settings: Value = serde_json::from_str(&text).unwrap();
            settings["build"] = build.clone();
            settings["test"] = test.clone();
            serde_json::to_string_pretty(&settings).unwrap()
        } else {
            text
        };
        write(&top, &format!("{PACK_DIR}/{name}"), &text);
    }
    write(&top, "stories-build.sh", BUILD);
    write(&top, "stories-test.sh", TEST);
    for (path, text) in files {
        write(&top, path, text);
    }
    write(&top, ".gitignore", "node_modules\n");
    support::commit(&top);
    top
}

fn base_of(top: &Path) -> String {
    support::git(top, &["rev-parse", "HEAD"])
}

fn run_practice(top: &Path, base: &str) -> Ran {
    let (measure, files) = practice();
    measure_run::measure(top, base, &measure, Some(&files), &BTreeSet::new()).unwrap()
}

fn verdict_of(ran: Ran) -> (Outcome, Box<Measured>) {
    match ran {
        Ran::Measured(measured) => (measured.verdict.outcome, measured),
        other => panic!("the measurement did not run: {other:?}"),
    }
}

/// The findings of the head side's result file, as `rule: message`.
fn findings(measured: &Measured) -> Vec<String> {
    let file = measured.files.iter().find(|f| f.side == "head").unwrap();
    let value: Value = serde_json::from_slice(&file.bytes).unwrap();
    value["observations"]
        .as_array()
        .unwrap()
        .iter()
        .flat_map(|o| o["findings"].as_array().cloned().unwrap_or_default())
        .map(|f| {
            format!(
                "{}: {}",
                f["rule"].as_str().unwrap(),
                f["message"].as_str().unwrap()
            )
        })
        .collect()
}

fn ran(top: &Path) -> String {
    std::fs::read_to_string(top.join(".git/stories-ran")).unwrap_or_default()
}

#[test]
fn a_changed_component_without_a_story_fails_and_names_the_story_to_add() {
    let top = repo("missing", None, &[]);
    let base = base_of(&top);
    write(&top, "src/components/Button.tsx", BUTTON);
    support::commit(&top);
    let (result, measured) = verdict_of(run_practice(&top, &base));
    assert_eq!(result, Outcome::Fail);
    let found = findings(&measured).join("\n");
    assert!(found.contains("storybook/missing-story"), "{found}");
    assert!(found.contains("src/components/Button.tsx"), "{found}");
    assert!(
        found.contains("src/components/Button.stories.tsx"),
        "{found}"
    );
}

#[test]
fn a_story_next_to_the_changed_component_passes_and_build_and_test_run() {
    let top = repo("present", Some("sh stories-test.sh"), &[]);
    let base = base_of(&top);
    write(&top, "src/components/Button.tsx", BUTTON);
    write(&top, "src/components/Button.stories.tsx", STORY);
    support::commit(&top);
    let (result, _) = verdict_of(run_practice(&top, &base));
    assert_eq!(result, Outcome::Pass);
    assert_eq!(ran(&top), "build\ntest\n");
}

#[test]
fn a_symlinked_story_is_no_story() {
    let top = repo("symlink", None, &[("elsewhere/Story.tsx", STORY)]);
    let base = base_of(&top);
    write(&top, "src/components/Button.tsx", BUTTON);
    std::os::unix::fs::symlink(
        "../../elsewhere/Story.tsx",
        top.join("src/components/Button.stories.tsx"),
    )
    .unwrap();
    support::commit(&top);
    let (result, measured) = verdict_of(run_practice(&top, &base));
    assert_eq!(result, Outcome::Fail);
    assert!(findings(&measured).join("\n").contains("missing-story"));
}

#[test]
fn a_deleted_component_and_an_excluded_file_need_no_story() {
    let top = repo("deleted", None, &[("src/components/Old.tsx", BUTTON)]);
    let base = base_of(&top);
    std::fs::remove_file(top.join("src/components/Old.tsx")).unwrap();
    write(
        &top,
        "src/components/index.tsx",
        "export * from './Button';\n",
    );
    write(
        &top,
        "src/components/Button.test.tsx",
        "test('b', () => {});\n",
    );
    support::commit(&top);
    let (result, _) = verdict_of(run_practice(&top, &base));
    assert_eq!(result, Outcome::Pass);
}

#[test]
fn a_change_that_touches_no_story_runs_no_story_command() {
    let top = repo("untouched", None, &[]);
    let base = base_of(&top);
    write(&top, "README.md", "Notes.\n");
    support::commit(&top);
    assert!(matches!(run_practice(&top, &base), Ran::NothingToMeasure));
    assert_eq!(ran(&top), "");
}

#[test]
fn a_broken_story_fails_the_build_and_the_fix_passes() {
    let top = repo(
        "broken",
        None,
        &[
            ("src/components/Button.tsx", BUTTON),
            ("src/components/Button.stories.tsx", STORY),
        ],
    );
    let base = base_of(&top);
    write(&top, "src/components/Button.stories.tsx", BROKEN);
    support::commit(&top);
    let (result, measured) = verdict_of(run_practice(&top, &base));
    assert_eq!(result, Outcome::Fail);
    let found = findings(&measured).join("\n");
    assert!(found.contains("storybook/build"), "{found}");
    assert!(found.contains("story does not build"), "{found}");
    write(
        &top,
        "src/components/Button.stories.tsx",
        &format!("{STORY}// Fixed.\n"),
    );
    support::commit(&top);
    let (result, _) = verdict_of(run_practice(&top, &base));
    assert_eq!(result, Outcome::Pass);
}

#[test]
fn a_change_to_a_component_alone_still_builds_its_stories() {
    let top = repo(
        "component",
        None,
        &[
            ("src/components/Button.tsx", BUTTON),
            ("src/components/Button.stories.tsx", BROKEN),
        ],
    );
    let base = base_of(&top);
    write(
        &top,
        "src/components/Button.tsx",
        &format!("{BUTTON}// Changed.\n"),
    );
    support::commit(&top);
    let (result, measured) = verdict_of(run_practice(&top, &base));
    assert_eq!(result, Outcome::Fail);
    assert!(findings(&measured).join("\n").contains("storybook/build"));
}

#[test]
fn story_tests_do_not_run_when_the_build_failed_and_a_failing_test_fails() {
    let files = [
        ("src/components/Button.tsx", BUTTON),
        ("src/components/Button.stories.tsx", STORY),
    ];
    let top = repo("order", Some("sh stories-test.sh"), &files);
    let base = base_of(&top);
    write(&top, "src/components/Button.stories.tsx", BROKEN);
    support::commit(&top);
    let (result, measured) = verdict_of(run_practice(&top, &base));
    assert_eq!(result, Outcome::Fail);
    assert_eq!(ran(&top), "build\n", "the test command must not run");
    let found = findings(&measured).join("\n");
    assert!(found.contains("storybook/test"), "{found}");
    assert!(found.contains("because the build failed"), "{found}");

    let top = repo("test-fails", Some("sh stories-test.sh"), &files);
    let base = base_of(&top);
    write(
        &top,
        "src/components/Button.stories.tsx",
        &format!("{STORY}FAILS\n"),
    );
    support::commit(&top);
    let (result, measured) = verdict_of(run_practice(&top, &base));
    assert_eq!(result, Outcome::Fail);
    assert_eq!(ran(&top), "build\ntest\n");
    assert!(findings(&measured).join("\n").contains("story test failed"));
}

#[test]
fn a_branch_cannot_loosen_the_checks_of_the_practice() {
    let top = repo("loosen", None, &[]);
    let base = base_of(&top);
    write(&top, "src/components/Button.tsx", BUTTON);
    // The pack's own files run from the run base, so this edit changes nothing.
    write(
        &top,
        &format!("{PACK_DIR}/stories.mjs"),
        "import { writeFileSync } from 'node:fs';\nwriteFileSync(process.env.ADLC_MEASURE_OUT, JSON.stringify({schema: 'adlc.measurement/1', observations: []}));\n",
    );
    write(
        &top,
        &format!("{PACK_DIR}/settings.json"),
        &serde_json::to_string(&json!({"build": "true", "exclude": ["**/*.tsx"], "stories": ["**/*.stories.tsx"], "tests": []})).unwrap(),
    );
    support::commit(&top);
    let (result, measured) = verdict_of(run_practice(&top, &base));
    assert_eq!(result, Outcome::Fail);
    assert!(findings(&measured).join("\n").contains("missing-story"));
}

/// A pack script runs from an export outside the repository, so it cannot import an installed
/// package (contract §11.2, "Files of the pack folder run from the run base").
#[test]
fn the_reference_script_imports_only_built_in_modules_and_its_own_files() {
    let files = pack_files();
    let script = String::from_utf8(files["stories.mjs"].clone()).unwrap();
    let mut seen = 0;
    for line in script
        .lines()
        .filter(|line| !line.trim_start().starts_with("//"))
    {
        let Some(specifier) = line
            .split(" from ")
            .nth(1)
            .or_else(|| line.trim_start().strip_prefix("import "))
            .or_else(|| line.split("require(").nth(1))
            .filter(|_| line.contains("import ") || line.contains("require("))
        else {
            continue;
        };
        let name = specifier
            .trim()
            .trim_matches(|c| c == '"' || c == '\'' || c == ';' || c == ')');
        seen += 1;
        let own = name.starts_with("./") && files.contains_key(name.trim_start_matches("./"));
        assert!(
            name.starts_with("node:") || own,
            "`{name}` is no built-in module: {line}"
        );
    }
    assert!(
        seen > 0,
        "the script imports nothing, so this test checks nothing"
    );
    assert!(!script.contains("import("), "no dynamic import");
}

/// A command is an `argv` list and an optional `env`. The script splits no string, and refuses a
/// command that is not in that form or whose program is outside the repository.
#[test]
fn a_command_is_argv_and_env_and_the_script_refuses_anything_else() {
    let files = [
        ("src/components/Button.tsx", BUTTON),
        ("src/components/Button.stories.tsx", STORY),
    ];
    // `env` reaches the command.
    let env_build = "echo \"$MODE\" >> .git/stories-ran\n";
    let top = repo_with(
        "env",
        json!({"argv": ["sh", "stories-build.sh"], "env": {"MODE": "test"}}),
        Value::Null,
        &files,
    );
    write(&top, "stories-build.sh", env_build);
    support::commit(&top);
    let base = base_of(&top);
    write(
        &top,
        "src/components/Button.stories.tsx",
        &format!("{STORY}// Changed.\n"),
    );
    support::commit(&top);
    let (result, _) = verdict_of(run_practice(&top, &base));
    assert_eq!(result, Outcome::Pass);
    assert_eq!(ran(&top), "test\n");
    // A program that is a path inside the repository runs.
    let top = repo_with(
        "inside",
        json!({"argv": ["./stories-build.sh"]}),
        Value::Null,
        &files,
    );
    write(&top, "stories-build.sh", &format!("#!/bin/sh\n{BUILD}"));
    let mut mode = std::fs::metadata(top.join("stories-build.sh"))
        .unwrap()
        .permissions();
    std::os::unix::fs::PermissionsExt::set_mode(&mut mode, 0o755);
    std::fs::set_permissions(top.join("stories-build.sh"), mode).unwrap();
    support::commit(&top);
    let base = base_of(&top);
    write(
        &top,
        "src/components/Button.stories.tsx",
        &format!("{STORY}// Changed.\n"),
    );
    support::commit(&top);
    let (result, _) = verdict_of(run_practice(&top, &base));
    assert_eq!(result, Outcome::Pass);
    assert_eq!(ran(&top), "build\n");
    // (name, build, a part of the reason)
    let refused: &[(&str, Value, &str)] = &[
        (
            "a command line string",
            json!("sh stories-build.sh"),
            "a command line string is not accepted",
        ),
        ("an empty argv", json!({"argv": []}), "needs `argv`"),
        (
            "a word that is no string",
            json!({"argv": ["sh", 1]}),
            "needs `argv`",
        ),
        (
            "an unknown key",
            json!({"argv": ["sh"], "shell": true}),
            "unknown key `shell`",
        ),
        (
            "an absolute program",
            json!({"argv": ["/bin/sh", "stories-build.sh"]}),
            "outside the repository",
        ),
        (
            "a program that leaves the repository",
            json!({"argv": ["tools/../../sh"]}),
            "outside the repository",
        ),
        (
            "an env value that is no string",
            json!({"argv": ["sh"], "env": {"MODE": 1}}),
            "not a string",
        ),
        (
            "an env name that is no name",
            json!({"argv": ["sh"], "env": {"A B": "x"}}),
            "not a variable name",
        ),
    ];
    for (name, build, part) in refused {
        let top = repo_with(
            &format!("refused-{}", name.replace(' ', "-")),
            build.clone(),
            Value::Null,
            &files,
        );
        let base = base_of(&top);
        write(
            &top,
            "src/components/Button.stories.tsx",
            &format!("{STORY}// Changed.\n"),
        );
        support::commit(&top);
        assert_inconclusive(run_practice(&top, &base));
        let reason = script_error(&top);
        assert!(reason.contains(part), "{name}: {reason}");
        assert_eq!(ran(&top), "", "{name}: no command may run");
    }
}

/// A change to an excluded component path still runs the story build and tests, as the built-in
/// pack did: the exclusions act on the missing-story check only.
#[test]
fn a_change_to_an_excluded_component_still_runs_the_build_and_the_tests() {
    let top = repo(
        "excluded",
        Some("sh stories-test.sh"),
        &[("src/components/index.tsx", "export {};\n")],
    );
    let base = base_of(&top);
    write(
        &top,
        "src/components/index.tsx",
        "export * from './Button';\n",
    );
    support::commit(&top);
    let (result, _) = verdict_of(run_practice(&top, &base));
    assert_eq!(result, Outcome::Pass);
    assert_eq!(ran(&top), "build\ntest\n");
}
