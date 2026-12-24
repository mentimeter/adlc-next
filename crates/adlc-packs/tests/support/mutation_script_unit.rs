//! Related tests through a package script (contract, "Mutation: related tests"). They use the
//! shipped TypeScript pack, so they are not in `src`.
use crate::{
    manifest,
    mutation::{
        builtin,
        related::{Baselines, planned, plans, prepare_plans},
    },
};
use adlc_conformance::fixture::Scratch;
use adlc_mutator::{Input, Mutant};
use serde_json::json;
use std::{
    fs,
    os::unix::fs::PermissionsExt,
    path::Path,
    time::{Duration, Instant},
};

fn git(top: &Path, args: &[&str]) -> String {
    let out = adlc_conformance::test_env::git()
        .args(args)
        .current_dir(top)
        .output()
        .unwrap();
    assert!(out.status.success(), "{out:?}");
    String::from_utf8(out.stdout).unwrap().trim().into()
}

/// A repository whose run base holds `files`. Returns the scratch and the base commit.
fn repo(label: &str, files: &[(&str, &str)]) -> (Scratch, String) {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../target/tmp");
    let scratch = Scratch::new(&root, label).unwrap();
    let top = &scratch.path;
    git(top, &["init", "--quiet", "--initial-branch=master"]);
    for (path, text) in files {
        write(top, path, text);
    }
    git(top, &["add", "."]);
    git(
        top,
        &[
            "-c",
            "user.name=Fixture",
            "-c",
            "user.email=fixture@example.invalid",
            "-c",
            "commit.gpgsign=false",
            "commit",
            "--quiet",
            "-m",
            "fixture",
        ],
    );
    let base = git(top, &["rev-parse", "HEAD"]);
    (scratch, base)
}

fn write(top: &Path, path: &str, text: &str) {
    let path = top.join(path);
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(path, text).unwrap();
}

fn package(scripts: serde_json::Value) -> String {
    json!({"name":"fixture","private":true,"scripts":scripts}).to_string()
}

fn mutants(files: &[&str]) -> Vec<Mutant> {
    builtin("typescript")
        .unwrap()
        .generate(
            files
                .iter()
                .map(|file| Input {
                    file: (*file).into(),
                    bytes: b"export const answer = 42;\n".to_vec(),
                    lines: None,
                })
                .collect(),
        )
        .unwrap()
        .mutants
}

/// The related command of `file` for `selected`, or `None` when its mutants run `selected`.
fn related(top: &Path, base: &str, selected: &str, file: &str) -> Option<String> {
    planned(
        top,
        Some(base),
        manifest::builtin().unwrap(),
        selected,
        &mutants(&[file]),
    )
    .remove(file)
    .map(|plan| plan.command)
}

#[test]
fn a_jest_script_takes_the_related_arguments_through_each_manager() {
    let scripts = json!({"test":"jest","unit":"jest --ci --silent"});
    let (scratch, base) = repo("script-jest", &[("package.json", &package(scripts))]);
    let top = &scratch.path;
    let tail = "--findRelatedTests src/a.ts --bail";
    for (selected, expected) in [
        // npm reads the words after the script name itself, up to `--`.
        ("npm test", format!("npm test -- {tail}")),
        ("npm run unit", format!("npm run unit -- {tail}")),
        ("CI=1 npm test", format!("CI=1 npm test -- {tail}")),
        // pnpm, yarn and bun give the words after the script name to the script.
        ("pnpm test", format!("pnpm test {tail}")),
        ("pnpm unit", format!("pnpm unit {tail}")),
        ("yarn test", format!("yarn test {tail}")),
        ("yarn run unit", format!("yarn run unit {tail}")),
        ("bun run test", format!("bun run test {tail}")),
    ] {
        assert_eq!(
            related(top, &base, selected, "src/a.ts").as_deref(),
            Some(expected.as_str()),
            "{selected}"
        );
    }
    // A file name that could read as an option stays a path.
    assert_eq!(
        related(top, &base, "npm test", "-a.ts").as_deref(),
        Some("npm test -- --findRelatedTests ./-a.ts --bail")
    );
}

#[test]
fn a_vitest_script_runs_the_related_form_through_the_manager_exec() {
    let scripts = json!({"test":"vitest run","unit":"vitest run --passWithNoTests --silent"});
    let (scratch, base) = repo("script-vitest", &[("package.json", &package(scripts))]);
    let top = &scratch.path;
    let form = "vitest related src/a.ts --run --bail=1 --isolate";
    for (selected, expected) in [
        ("npm test", format!("npm exec --no -- {form}")),
        ("npm run --silent test", format!("npm exec --no -- {form}")),
        ("pnpm test", format!("pnpm exec {form}")),
        ("yarn test", format!("yarn exec -- {form}")),
        ("bun run test", format!("bunx --no-install {form}")),
        ("CI=1 pnpm test", format!("CI=1 pnpm exec {form}")),
        // The script's safe options stay last.
        (
            "npm run unit",
            format!("npm exec --no -- {form} --passWithNoTests --silent"),
        ),
        (
            "pnpm unit",
            format!("pnpm exec {form} --passWithNoTests --silent"),
        ),
    ] {
        assert_eq!(
            related(top, &base, selected, "src/a.ts").as_deref(),
            Some(expected.as_str()),
            "{selected}"
        );
    }
    // No `exec` form that the core writes may fetch a runner that the project lacks.
    for selected in ["npm test", "bun run test"] {
        let command = related(top, &base, selected, "src/a.ts").unwrap();
        assert!(
            command.starts_with("npm exec --no -- ") || command.starts_with("bunx --no-install "),
            "{command}"
        );
    }
    // A recheck keeps the script's options too.
    let plan = planned(
        top,
        Some(&base),
        manifest::builtin().unwrap(),
        "pnpm unit",
        &mutants(&["src/a.ts"]),
    )
    .remove("src/a.ts")
    .unwrap();
    let file = adlc_mutator::TestFile {
        file: "src/a.test.ts".into(),
        project: None,
    };
    assert_eq!(
        plan.recheck_command(&file).as_deref(),
        Some("pnpm exec vitest run src/a.test.ts --isolate --passWithNoTests --silent")
    );
}

#[test]
fn a_script_that_is_not_proven_plain_runs_the_selected_command() {
    let scripts = json!({
        "chain":"vitest run && echo done",
        "env":"CI=1 vitest run",
        "flag":"vitest run --coverage",
        "npx":"npx vitest run",
        "watch":"vitest",
        "related":"vitest related src/a.ts",
        "quoted":"jest '--ci'",
        "empty":"",
        "test":"vitest run",
        "later":"vitest run"
    });
    let (scratch, base) = repo("script-unsafe", &[("package.json", &package(scripts))]);
    let top = &scratch.path;
    let mut selected: Vec<String> = [
        "chain", "env", "flag", "npx", "watch", "related", "quoted", "empty", "missing",
    ]
    .iter()
    .map(|name| format!("npm run {name}"))
    .collect();
    selected.extend(
        [
            // The selected command already passes its own arguments.
            "npm test -- --silent",
            // Workspaces the core cannot resolve to one package.json.
            "pnpm -r test",
            // bun does not run the script after a folder option.
            "bun --cwd . run test",
        ]
        .map(String::from),
    );
    for command in &selected {
        assert_eq!(related(top, &base, command, "src/a.ts"), None, "{command}");
    }
    // A script whose text changed since the run base, or that the run base lacks.
    write(
        top,
        "package.json",
        &package(json!({"test":"vitest run --silent","later":"vitest run","fresh":"jest"})),
    );
    for command in ["npm test", "npm run fresh"] {
        assert_eq!(related(top, &base, command, "src/a.ts"), None, "{command}");
    }
    assert!(related(top, &base, "npm run later", "src/a.ts").is_some());
    // Without a run base the core cannot prove the script unchanged.
    let none = planned(
        top,
        None,
        manifest::builtin().unwrap(),
        "npm run later",
        &mutants(&["src/a.ts"]),
    );
    assert!(none.is_empty(), "{none:?}");
}

#[test]
fn an_exec_run_needs_a_script_without_pre_or_post_scripts() {
    for (hook, label) in [("pretest", "script-pre"), ("posttest", "script-post")] {
        let mut scripts = json!({"test":"vitest run","jest":"jest","prejest":"node build.js"});
        scripts[hook] = json!("node build.js");
        let (scratch, base) = repo(label, &[("package.json", &package(scripts))]);
        let top = &scratch.path;
        // `exec` would leave the hook out.
        assert_eq!(related(top, &base, "npm test", "src/a.ts"), None, "{hook}");
        // Arguments through the script keep the hook, as the selected command does.
        assert_eq!(
            related(top, &base, "npm run jest", "src/a.ts").as_deref(),
            Some("npm run jest -- --findRelatedTests src/a.ts --bail"),
            "{hook}"
        );
    }
}

#[test]
fn a_monorepo_package_script_runs_in_its_own_folder() {
    let (scratch, base) = repo(
        "script-monorepo",
        &[
            ("package.json", &package(json!({"test":"vitest run"}))),
            (
                "packages/web/package.json",
                &package(json!({"test":"vitest run --passWithNoTests"})),
            ),
            ("packages/web/src/a.ts", "export const answer = 42;\n"),
            (
                "packages/api/package.json",
                &package(json!({"test":"jest --ci"})),
            ),
            ("packages/api/src/b.ts", "export const answer = 42;\n"),
            ("other/c.ts", "export const answer = 42;\n"),
        ],
    );
    let top = &scratch.path;
    let web = "packages/web/src/a.ts";
    for selected in [
        "pnpm --dir packages/web test",
        "pnpm -C ./packages/web/ run test",
    ] {
        assert_eq!(
            related(top, &base, selected, web).as_deref(),
            Some(
                "pnpm --dir packages/web exec vitest related src/a.ts --run --bail=1 --isolate --passWithNoTests"
            ),
            "{selected}"
        );
    }
    assert_eq!(
        related(
            top,
            &base,
            "npm --prefix packages/api test",
            "packages/api/src/b.ts"
        )
        .as_deref(),
        Some("npm --prefix packages/api test -- --findRelatedTests src/b.ts --bail")
    );
    assert_eq!(
        related(
            top,
            &base,
            "yarn --cwd packages/api test",
            "packages/api/src/b.ts"
        )
        .as_deref(),
        Some("yarn --cwd packages/api test --findRelatedTests src/b.ts --bail")
    );
    // A file outside the package folder has no related tests there.
    assert_eq!(
        related(top, &base, "pnpm --dir packages/web test", "other/c.ts"),
        None
    );
    // npm has no exec form for another folder.
    assert_eq!(
        related(top, &base, "npm --prefix packages/web test", web),
        None
    );
    // A root script reaches every package with its own path.
    assert_eq!(
        related(top, &base, "pnpm test", web).as_deref(),
        Some("pnpm exec vitest related packages/web/src/a.ts --run --bail=1 --isolate")
    );
}

fn executable(path: &Path, text: &str) {
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(path, text).unwrap();
    fs::set_permissions(path, fs::Permissions::from_mode(0o755)).unwrap();
}

#[test]
fn a_script_related_baseline_must_pass_and_find_a_test() {
    let scripts = json!({"test":"vitest run","unit":"jest --ci"});
    let (scratch, base) = repo(
        "script-baseline",
        &[
            ("package.json", &package(scripts)),
            ("src.ts", "export const answer = 42;\n"),
        ],
    );
    let top = &scratch.path;
    // A manager that runs the fixture's scripts with the runners in `bin`.
    let manager = "#!/bin/sh\nhere=$(cd \"$(dirname \"$0\")\" && pwd)\nPATH=\"$here/bin:$PATH\"\nexport PATH\ncase \"$1\" in\n  exec) shift; [ \"$1\" = --no ] && [ \"$2\" = -- ] || exit 3; shift 2; exec \"$@\";;\n  test) shift; [ \"$1\" = -- ] && shift; exec vitest run \"$@\";;\n  run) shift 2; [ \"$1\" = -- ] && shift; exec jest --ci \"$@\";;\nesac\nexit 2\n";
    executable(&top.join("npm"), manager);
    executable(
        &top.join("bin/vitest"),
        "#!/bin/sh\nif [ \"$1\" = related ]; then\n  case \"$MODE\" in fail) exit 1;; empty) printf 'No test files found\\n'; exit 0;; esac\n  [ \"$2\" = src.ts ] && [ \"$3\" = --run ] && [ \"$4\" = --bail=1 ] && [ \"$5\" = --isolate ] || exit 2\n  printf '      Tests  1 passed (1)\\n'\nfi\n",
    );
    executable(
        &top.join("bin/jest"),
        "#!/bin/sh\n[ \"$1\" = --ci ] || exit 2\n[ \"$#\" -eq 1 ] && exit 0\ncase \"$MODE\" in fail) exit 1;; empty) exit 0;; esac\n[ \"$2\" = --findRelatedTests ] && [ \"$3\" = src.ts ] && [ \"$4\" = --bail ] || exit 2\nprintf 'Tests:       1 passed, 1 total\\n'\n",
    );
    let mutants = mutants(&["src.ts"]);
    let run = |selected: &str| {
        let mut records = serde_json::Map::new();
        let (prepared, why) = prepare_plans(
            top,
            Some(&base),
            manifest::builtin().unwrap(),
            selected,
            &mutants,
            Instant::now() + Duration::from_secs(30),
            Baselines {
                key: "key",
                records: &mut records,
            },
            || Ok(()),
        )
        .unwrap();
        (prepared.related.get("src.ts").cloned(), records, why)
    };
    for (selected, expected) in [
        (
            "./npm test",
            "./npm exec --no -- vitest related src.ts --run --bail=1 --isolate",
        ),
        (
            "./npm run unit",
            "./npm run unit -- --findRelatedTests src.ts --bail",
        ),
    ] {
        let (related, records, why) = run(selected);
        assert_eq!(related.as_deref(), Some(expected), "{records:?}");
        assert_eq!(records[expected]["passed"], true, "{records:?}");
        // A used related command needs no reason.
        assert_eq!(why, None);
        // A failing or empty related baseline falls back to the selected command.
        for mode in ["fail", "empty"] {
            let selected = format!("MODE={mode} {selected}");
            let (related, records, why) = run(&selected);
            assert_eq!(related, None, "{selected}: {records:?}");
            assert_eq!(
                why,
                Some("the related baseline did not pass or found no test"),
                "{selected}"
            );
            assert_eq!(records.len(), 1, "{records:?}");
            assert!(
                records.values().all(|record| record["passed"] == false),
                "{records:?}"
            );
        }
    }
}

/// The cases of `related-unavailable.jsonl`: whether a test command has a related plan for a
/// file, and why not (contract, "Mutation: related tests").
#[test]
fn related_unavailable_vectors_hold() {
    const FILE: &str = "mutator/related-unavailable.jsonl";
    for case in adlc_conformance::vectors::load(FILE).unwrap() {
        adlc_conformance::schema::check_vector(FILE, &case.value)
            .unwrap_or_else(|e| panic!("{}: {e}", case.at()));
        let mut files = Vec::new();
        for (folder, scripts) in case.value["packages"].as_object().unwrap() {
            let path = if folder.is_empty() {
                "package.json".to_owned()
            } else {
                format!("{folder}/package.json")
            };
            files.push((path, package(scripts.clone())));
        }
        let file = case.str("file");
        files.push((file.to_owned(), "export const answer = 42;\n".to_owned()));
        let files = files
            .iter()
            .map(|(path, text)| (path.as_str(), text.as_str()))
            .collect::<Vec<_>>();
        let (scratch, base) = repo("related-unavailable", &files);
        let (plans, why) = plans(
            &scratch.path,
            Some(&base),
            manifest::builtin().unwrap(),
            case.str("selected"),
            &mutants(&[file]),
        );
        let expected = case.value["expect"].as_str();
        assert_eq!(why, expected, "{}", case.at());
        // A reason comes exactly when the file has no related plan.
        assert_eq!(
            plans.contains_key(file),
            expected.is_none(),
            "{}",
            case.at()
        );
    }
}

#[test]
fn related_python_vectors_hold() {
    const FILE: &str = "mutator/related-python.jsonl";
    for case in adlc_conformance::vectors::load(FILE).unwrap() {
        adlc_conformance::schema::check_vector(FILE, &case.value)
            .unwrap_or_else(|e| panic!("{}: {e}", case.at()));
        let files = case.value["files"]
            .as_object()
            .unwrap()
            .iter()
            .map(|(path, text)| (path.as_str(), text.as_str().unwrap()))
            .collect::<Vec<_>>();
        let (scratch, base) = repo("related-python", &files);
        let file = case.str("file");
        let (plans, why) = plans(
            &scratch.path,
            Some(&base),
            manifest::builtin().unwrap(),
            case.str("selected"),
            &python_mutants(file),
        );
        assert_eq!(
            plans.get(file).map(|plan| plan.command.as_str()),
            case.value["command"].as_str(),
            "{}",
            case.at()
        );
        assert_eq!(why, case.value["reason"].as_str(), "{}", case.at());
    }
    // The same workspaces give `build` one command that leaves out the packages that no
    // changed file reaches (contract §11.1, "Left-out packages").
    // The Go vectors use the import rule of the Go pack (contract §11.1, "Import-related changes").
    for build in [
        "packs/left-out-build.jsonl",
        "packs/go-build-selection.jsonl",
    ] {
        for case in adlc_conformance::vectors::load(build).unwrap() {
            adlc_conformance::schema::check_vector(build, &case.value)
                .unwrap_or_else(|e| panic!("{}: {e}", case.at()));
            let files = case.value["files"]
                .as_object()
                .unwrap()
                .iter()
                .map(|(path, text)| (path.as_str(), text.as_str().unwrap()))
                .collect::<Vec<_>>();
            let (scratch, base) = repo("left-out-build", &files);
            let changed: Vec<String> = case.value["changed"]
                .as_array()
                .unwrap()
                .iter()
                .map(|path| path.as_str().unwrap().to_owned())
                .collect();
            let found = crate::related_build::build_command(
                &scratch.path,
                &base,
                manifest::builtin().unwrap(),
                case.str("selected"),
                &changed,
            );
            let reason = case.str("reason");
            match (case.value["command"].as_str(), found) {
                (Some(expected), Ok((command, why))) => {
                    assert_eq!((command.as_str(), why), (expected, reason), "{}", case.at());
                }
                (None, Err(why)) => assert!(why.contains(reason), "{}: {why}", case.at()),
                (expected, found) => panic!("{}: {found:?}, not {expected:?}", case.at()),
            }
        }
    }
}

/// Pending mutants of a Python source file at `file`.
fn python_mutants(file: &str) -> Vec<Mutant> {
    let mutants = builtin("python")
        .unwrap()
        .generate(vec![Input {
            file: file.into(),
            bytes: b"def fee(weight: int) -> int:\n    return weight + 1\n".to_vec(),
            lines: None,
        }])
        .unwrap()
        .mutants;
    assert!(mutants.iter().any(|m| m.outcome == "pending"), "{file}");
    mutants
}

/// Why the mutants of `file` run the selected command, or `None` when `file` has a plan.
fn why(top: &Path, base: &str, selected: &str, file: &str) -> Option<&'static str> {
    let (plans, why) = plans(
        top,
        Some(base),
        manifest::builtin().unwrap(),
        selected,
        &mutants(&[file]),
    );
    assert_eq!(plans.contains_key(file), why.is_none(), "{selected}");
    why
}

fn named(name: &str, scripts: serde_json::Value) -> String {
    json!({"name":name,"private":true,"scripts":scripts}).to_string()
}

const SOURCE: &str = "export const answer = 42;\n";

/// A workspace with `packages/web` (named `web`), `packages/api` (named `@acme/api`), and
/// `other`, which no pattern lists. `root` is the root `package.json`.
fn workspace_repo(label: &str, root: &str, extra: &[(&str, &str)]) -> (Scratch, String) {
    let mut files = vec![
        ("package.json", root.to_owned()),
        (
            "packages/web/package.json",
            named(
                "web",
                json!({"test":"vitest run --passWithNoTests","jest":"jest"}),
            ),
        ),
        ("packages/web/src/a.ts", SOURCE.to_owned()),
        (
            "packages/api/package.json",
            named("@acme/api", json!({"test":"jest --ci"})),
        ),
        ("packages/api/src/b.ts", SOURCE.to_owned()),
        (
            "other/package.json",
            named("other", json!({"test":"vitest run"})),
        ),
        ("other/c.ts", SOURCE.to_owned()),
    ];
    files.extend(extra.iter().map(|(path, text)| (*path, (*text).to_owned())));
    let files = files
        .iter()
        .map(|(path, text)| (*path, text.as_str()))
        .collect::<Vec<_>>();
    repo(label, &files)
}

const WEB: &str = "packages/web/src/a.ts";
const API: &str = "packages/api/src/b.ts";

#[test]
fn an_npm_workspace_script_runs_related_tests_in_the_listed_workspace() {
    for (label, workspaces) in [
        ("npm-workspace-array", json!(["packages/*"])),
        (
            "npm-workspace-object",
            json!({"packages":["./packages/*/"]}),
        ),
        (
            "npm-workspace-literal",
            json!(["packages/web", "packages/api"]),
        ),
    ] {
        let root = json!({"name":"root","private":true,"workspaces":workspaces}).to_string();
        let (scratch, base) = workspace_repo(label, &root, &[]);
        let top = &scratch.path;
        let form = "npm -w packages/web exec --no -- vitest related src/a.ts --run --bail=1 --isolate --passWithNoTests";
        for selected in [
            "npm -w packages/web test",
            "npm --workspace=packages/web test",
            "npm test -w packages/web",
        ] {
            assert_eq!(
                related(top, &base, selected, WEB).as_deref(),
                Some(form),
                "{label}: {selected}"
            );
        }
        // Arguments through the script keep the selected command.
        assert_eq!(
            related(top, &base, "npm -w packages/api test", API).as_deref(),
            Some("npm -w packages/api test -- --findRelatedTests src/b.ts --bail"),
            "{label}"
        );
        // The direct `exec` form needs the same proof.
        assert_eq!(
            related(
                top,
                &base,
                "npm -w packages/web exec --no -- vitest run",
                WEB
            )
            .as_deref(),
            Some(
                "npm -w packages/web exec --no -- vitest related src/a.ts --run --bail=1 --isolate"
            ),
            "{label}"
        );
    }
}

#[test]
fn an_npm_workspace_that_is_not_certain_runs_the_selected_command() {
    let root = json!({"name":"root","private":true,"workspaces":["packages/*"]}).to_string();
    let (scratch, base) = workspace_repo("npm-workspace-unsure", &root, &[]);
    let top = &scratch.path;
    for (selected, file, expected) in [
        // A parent folder selects every workspace below it.
        (
            "npm -w packages test",
            WEB,
            "the workspace value matches no workspace package or more than one",
        ),
        (
            "npm -w packages/web/src test",
            WEB,
            "the workspace value matches no workspace package or more than one",
        ),
        // A package name is no folder.
        (
            "npm -w web test",
            WEB,
            "the npm workspace value is not the folder of exactly one listed workspace",
        ),
        (
            "npm -w packages/web -w packages/api test",
            WEB,
            "the test command names more than one workspace filter",
        ),
        (
            "npm --workspaces test",
            WEB,
            "the test command runs the script in more than one package",
        ),
        (
            "npm -w packages/web --include-workspace-root test",
            WEB,
            "the test command runs the script in more than one package",
        ),
        (
            "npm -w packages/web --loglevel warn test",
            WEB,
            "the test command has a package manager option that the core does not know",
        ),
        (
            "npm -w packages/web --prefix packages/web test",
            WEB,
            "the test command names both a folder and a workspace",
        ),
        (
            "npm -w packages/web test",
            "other/c.ts",
            "the file is not inside the folder that the test command names",
        ),
    ] {
        assert_eq!(
            why(top, &base, selected, file),
            Some(expected),
            "{selected}"
        );
    }
}

#[test]
fn npm_workspace_patterns_that_the_core_does_not_read_run_the_selected_command() {
    let pattern = "a workspace pattern uses negation or a form that the core does not read";
    let listed =
        "the root `package.json` has no `workspaces` list of folder patterns that the core reads";
    for (label, workspaces, expected) in [
        (
            "npm-negation",
            json!(["packages/*", "!packages/api"]),
            pattern,
        ),
        ("npm-globstar", json!(["packages/**"]), pattern),
        ("npm-parent", json!(["../packages/*"]), pattern),
        ("npm-none", serde_json::Value::Null, listed),
        ("npm-not-strings", json!([1]), listed),
    ] {
        let root = json!({"name":"root","private":true,"workspaces":workspaces}).to_string();
        let (scratch, base) = workspace_repo(label, &root, &[]);
        assert_eq!(
            why(&scratch.path, &base, "npm -w packages/web test", WEB),
            Some(expected),
            "{label}"
        );
    }
}

#[test]
fn a_workspace_pattern_through_a_symbolic_link_runs_the_selected_command() {
    let root = json!({"name":"root","private":true,"workspaces":["packages/*"]}).to_string();
    let (scratch, base) = workspace_repo("npm-workspace-link", &root, &[]);
    let top = &scratch.path;
    std::os::unix::fs::symlink(top.join("other"), top.join("packages/linked")).unwrap();
    assert_eq!(
        why(top, &base, "npm -w packages/web test", WEB),
        Some("the core cannot read the `package.json` of each workspace package")
    );
}

#[test]
fn a_pnpm_folder_option_runs_related_tests_in_that_folder() {
    let root = package(json!({}));
    let (scratch, base) = workspace_repo("pnpm-folder-forms", &root, &[]);
    let top = &scratch.path;
    let form = "pnpm --dir packages/web exec vitest related src/a.ts --run --bail=1 --isolate --passWithNoTests";
    for selected in [
        "pnpm -C packages/web test",
        "pnpm --dir packages/web test",
        "pnpm --dir=packages/web test",
        "pnpm --dir=./packages/web/ run test",
    ] {
        assert_eq!(
            related(top, &base, selected, WEB).as_deref(),
            Some(form),
            "{selected}"
        );
    }
    assert_eq!(
        related(top, &base, "pnpm -C packages/api test", API).as_deref(),
        Some("pnpm -C packages/api test --findRelatedTests src/b.ts --bail")
    );
    assert_eq!(
        why(top, &base, "pnpm -C packages/web test", "other/c.ts"),
        Some("the file is not inside the folder that the test command names")
    );
}

const PNPM_WORKSPACE: &str = "# The packages of the fixture.\npackages:\n  - 'packages/*'\n  - \"tools\"\n\ncatalog:\n  vitest: ^3.0.0\n";

#[test]
fn a_pnpm_filter_runs_related_tests_in_the_one_package_it_names() {
    let root = named("root", json!({}));
    let (scratch, base) = workspace_repo(
        "pnpm-filter-forms",
        &root,
        &[("pnpm-workspace.yaml", PNPM_WORKSPACE)],
    );
    let top = &scratch.path;
    let form = "pnpm --dir packages/web exec vitest related src/a.ts --run --bail=1 --isolate --passWithNoTests";
    for selected in [
        "pnpm --filter web test",
        "pnpm -F web test",
        "pnpm --filter=web test",
        "pnpm --filter ./packages/web test",
        "pnpm --filter=./packages/web/ run test",
        "CI=1 pnpm -F web test",
        // `!{.}` leaves out the root package, which the name does not select.
        "pnpm --filter web --filter '!{.}' test",
    ] {
        let expected = if selected.starts_with("CI=1 ") {
            format!("CI=1 {form}")
        } else {
            form.to_owned()
        };
        assert_eq!(
            related(top, &base, selected, WEB).as_deref(),
            Some(expected.as_str()),
            "{selected}"
        );
    }
    // A plain name also matches the last part of a scoped name, as pnpm does.
    for selected in ["pnpm -F api test", "pnpm --filter @acme/api test"] {
        assert_eq!(
            related(top, &base, selected, API).as_deref(),
            Some(format!("{selected} --findRelatedTests src/b.ts --bail").as_str()),
            "{selected}"
        );
    }
    // The script in the package's folder is the one that runs.
    assert_eq!(
        related(top, &base, "pnpm -F web jest", WEB).as_deref(),
        Some("pnpm -F web jest --findRelatedTests src/a.ts --bail")
    );
}

#[test]
fn a_pnpm_filter_that_is_not_certain_runs_the_selected_command() {
    let root = named("root", json!({}));
    let (scratch, base) = workspace_repo(
        "pnpm-filter-unsure",
        &root,
        &[
            ("pnpm-workspace.yaml", PNPM_WORKSPACE),
            ("tools/package.json", &named("dup", json!({"test":"jest"}))),
            (
                "packages/dup/package.json",
                &named("@other/dup", json!({"test":"jest"})),
            ),
        ],
    );
    let top = &scratch.path;
    let selector = "the workspace filter is a selector, not one plain package name or `./` folder";
    let not_one = "the workspace value matches no workspace package or more than one";
    let many = "the test command names more than one workspace filter";
    let range = "the files that changed since the git range filter's ref are in no workspace package other than the root, or in more than one";
    for (selected, file, expected) in [
        ("pnpm --filter web... test", WEB, selector),
        ("pnpm --filter '{packages/web}' test", WEB, selector),
        ("pnpm --filter packages/web test", WEB, selector),
        ("pnpm --filter nope test", WEB, not_one),
        // A folder that selects more than one package.
        ("pnpm --filter ./packages test", WEB, not_one),
        (
            "pnpm --filter web --filter api test",
            WEB,
            "the test command names more than one workspace filter",
        ),
        (
            "pnpm --filter '!{.}' test",
            WEB,
            "the test command runs the script in more than one package",
        ),
        (
            "pnpm --filter '!{.}' --filter web --filter api test",
            WEB,
            "the test command names more than one workspace filter",
        ),
        ("pnpm --filter '[master]' --filter '!{./}' test", WEB, many),
        // Nothing changed since the run base.
        ("pnpm --filter '[master]' --filter '!{.}' test", WEB, range),
        (
            "pnpm -r test",
            WEB,
            "the test command runs the script in more than one package",
        ),
        (
            "pnpm --recursive --filter web test",
            WEB,
            "the test command runs the script in more than one package",
        ),
        (
            "pnpm --filter web --include-workspace-root test",
            WEB,
            "the test command runs the script in more than one package",
        ),
        (
            "pnpm --filter web --workspace-concurrency 1 test",
            WEB,
            "the test command has a package manager option that the core does not know",
        ),
        (
            "pnpm --filter web -C packages/web test",
            WEB,
            "the test command names both a folder and a workspace",
        ),
        (
            "pnpm --filter web test",
            "other/c.ts",
            "the file is not inside the folder that the test command names",
        ),
    ] {
        assert_eq!(
            why(top, &base, selected, file),
            Some(expected),
            "{selected}"
        );
    }
    // The direct `exec` form with a filter is no related prefix.
    assert_eq!(
        related(top, &base, "pnpm --filter web exec vitest run", WEB),
        None
    );
}

#[test]
fn a_pnpm_git_range_filter_runs_related_tests_in_the_one_changed_package() {
    let form = "pnpm --dir packages/web exec vitest related src/a.ts --run --bail=1 --isolate --passWithNoTests";
    let quoted = r#"pnpm --silent --filter "[origin/main]" --filter "!{.}" test"#;
    let changed = "the files that changed since the git range filter's ref are in no workspace package other than the root, or in more than one";
    let reference = "the git range filter names no plain git ref, or the core cannot read the files that changed since it";
    let ignored = "a pnpm setting leaves out some changed files from the git range filter";
    let edited = "export const answer = 43;\n";
    for (label, base_files, edits, selected, expected) in [
        ("range-one", &[][..], &[WEB][..], quoted, Ok(form)),
        (
            "range-equals",
            &[],
            &[WEB],
            "pnpm --filter=[origin/main] --filter=!{.} test",
            Ok(form),
        ),
        // A new file in the same package and a root file that `!{.}` leaves out.
        (
            "range-root-out",
            &[],
            &[WEB, "packages/web/src/new.ts", "README.md"],
            quoted,
            Ok(form),
        ),
        (
            "range-no-exclusion",
            &[],
            &[WEB],
            "pnpm --filter '[origin/main]' test",
            Ok(form),
        ),
        (
            "range-root",
            &[],
            &[WEB, "README.md"],
            "pnpm --filter '[origin/main]' test",
            Err(changed),
        ),
        ("range-two", &[], &[WEB, API], quoted, Err(changed)),
        (
            "range-untracked",
            &[],
            &[WEB, "packages/api/src/new.ts"],
            quoted,
            Err(changed),
        ),
        (
            "range-unknown-ref",
            &[],
            &[WEB],
            "pnpm --filter '[nope]' --filter '!{.}' test",
            Err(reference),
        ),
        (
            "range-ref-option",
            &[],
            &[WEB],
            "pnpm --filter '[--all]' --filter '!{.}' test",
            Err(reference),
        ),
        (
            "range-ignore",
            &[(".npmrc", "changed-files-ignore-pattern=**/*.md\n")],
            &[WEB],
            quoted,
            Err(ignored),
        ),
    ] {
        let mut extra = vec![
            ("pnpm-workspace.yaml", PNPM_WORKSPACE),
            ("README.md", "# Fixture\n"),
        ];
        extra.extend_from_slice(base_files);
        let (scratch, base) = workspace_repo(label, &named("root", json!({})), &extra);
        let top = &scratch.path;
        git(top, &["update-ref", "refs/remotes/origin/main", &base]);
        for path in edits {
            write(top, path, edited);
        }
        let outcome = match related(top, &base, selected, WEB) {
            Some(command) => Ok(command),
            None => Err(why(top, &base, selected, WEB).unwrap()),
        };
        assert_eq!(
            outcome.as_ref().map(String::as_str).map_err(|why| *why),
            expected,
            "{label}"
        );
    }
}

#[test]
fn pnpm_workspace_files_that_the_core_does_not_read_run_the_selected_command() {
    let pattern = "a workspace pattern uses negation or a form that the core does not read";
    let listed = "the repository top has no `pnpm-workspace.yaml` with a `packages` list that the core reads";
    for (label, yaml, expected) in [
        (
            "pnpm-negation",
            Some("packages:\n  - 'packages/*'\n  - '!packages/api'\n"),
            pattern,
        ),
        ("pnpm-flow", Some("packages: ['packages/*']\n"), listed),
        (
            "pnpm-nested",
            Some("packages:\n  - - 'packages/*'\n"),
            listed,
        ),
        (
            "pnpm-escape",
            Some("packages:\n  - \"packages/\\x2a\"\n"),
            listed,
        ),
        (
            "pnpm-twice",
            Some("packages:\n  - 'packages/*'\npackages:\n  - 'tools'\n"),
            listed,
        ),
        ("pnpm-missing", None, listed),
    ] {
        let mut extra = Vec::new();
        if let Some(yaml) = yaml {
            extra.push(("pnpm-workspace.yaml", yaml));
        }
        let (scratch, base) = workspace_repo(label, &named("root", json!({})), &extra);
        assert_eq!(
            why(&scratch.path, &base, "pnpm --filter web test", WEB),
            Some(expected),
            "{label}"
        );
    }
    // A sequence at the key's own indent is a list too.
    let (scratch, base) = workspace_repo(
        "pnpm-flat-list",
        &named("root", json!({})),
        &[("pnpm-workspace.yaml", "packages:\n- packages/*\n")],
    );
    assert_eq!(
        why(&scratch.path, &base, "pnpm --filter web test", WEB),
        None
    );
}

#[test]
fn a_workspace_command_without_a_run_base_names_its_reason() {
    let root = named("root", json!({}));
    let (scratch, _) = workspace_repo(
        "pnpm-filter-no-base",
        &root,
        &[("pnpm-workspace.yaml", PNPM_WORKSPACE)],
    );
    let (plans, why) = plans(
        &scratch.path,
        None,
        manifest::builtin().unwrap(),
        "pnpm --filter web test",
        &mutants(&[WEB]),
    );
    assert!(plans.is_empty(), "{plans:?}");
    assert_eq!(
        why,
        Some("the one-off reply has no run base to check the package script")
    );
}

/// A root `package.json` that lists `packages/*` as workspaces, with `packageManager` set to
/// `manager` when it is given.
fn yarn_root(name: &str, manager: Option<&str>) -> String {
    let mut root = json!({"name":name,"private":true,"workspaces":["packages/*"]});
    if let Some(manager) = manager {
        root["packageManager"] = json!(manager);
    }
    root.to_string()
}

const CLASSIC: &str = "yarn@1.22.22";
const BERRY: &str = "yarn@4.19.0";

#[test]
fn a_yarn_classic_workspace_runs_related_tests_in_the_named_package() {
    for (label, root) in [
        ("yarn-classic-array", yarn_root("root", Some(CLASSIC))),
        (
            "yarn-classic-object",
            json!({"name":"root","private":true,"packageManager":"yarn@1.22.22+sha512.0123abcd","workspaces":{"packages":["packages/web","packages/api"]}})
                .to_string(),
        ),
    ] {
        let (scratch, base) = workspace_repo(label, &root, &[]);
        let top = &scratch.path;
        let form = "yarn workspace web exec -- -- vitest related src/a.ts --run --bail=1 --isolate --passWithNoTests";
        for (selected, expected) in [
            ("yarn workspace web test", form.to_owned()),
            ("yarn workspace web run test", form.to_owned()),
            ("CI=1 yarn workspace web test", format!("CI=1 {form}")),
        ] {
            assert_eq!(
                related(top, &base, selected, WEB).as_deref(),
                Some(expected.as_str()),
                "{label}: {selected}"
            );
        }
        // Arguments through the script keep the selected command.
        for (selected, file) in [
            ("yarn workspace @acme/api test", API),
            ("yarn workspace web jest", WEB),
        ] {
            let relative = file.rsplit_once("/src/").unwrap().1;
            assert_eq!(
                related(top, &base, selected, file).as_deref(),
                Some(format!("{selected} --findRelatedTests src/{relative} --bail").as_str()),
                "{label}: {selected}"
            );
        }
        // The direct `exec` form needs the same proof.
        assert_eq!(
            related(
                top,
                &base,
                "yarn workspace web exec -- -- vitest run",
                WEB
            )
            .as_deref(),
            Some("yarn workspace web exec -- -- vitest related src/a.ts --run --bail=1 --isolate"),
            "{label}"
        );
    }
}

#[test]
fn a_yarn_workspace_that_is_not_certain_runs_the_selected_command() {
    let (scratch, base) = workspace_repo(
        "yarn-workspace-unsure",
        &yarn_root("root", Some(CLASSIC)),
        &[
            ("packages/one/package.json", &named("dup", json!({}))),
            ("packages/two/package.json", &named("dup", json!({}))),
        ],
    );
    let top = &scratch.path;
    let not_one = "the workspace value matches no workspace package or more than one";
    let wide = "the test command runs the script in more than one package";
    let unknown = "the test command has a package manager option that the core does not know";
    for (selected, file, expected) in [
        // Yarn matches the whole name only.
        ("yarn workspace api test", API, not_one),
        // The root package is no workspace.
        ("yarn workspace root test", WEB, not_one),
        // Two workspaces have the name.
        ("yarn workspace dup test", "packages/one/x.ts", not_one),
        ("yarn workspaces run test", WEB, wide),
        ("yarn --silent workspace web test", WEB, unknown),
        (
            "yarn workspace web --cwd packages/web test",
            WEB,
            "the test command names both a folder and a workspace",
        ),
        (
            "yarn workspace web test --watch",
            WEB,
            "the package manager does not pass arguments through to the script",
        ),
        (
            "yarn workspace web test",
            "other/c.ts",
            "the file is not inside the folder that the test command names",
        ),
        ("yarn workspace nope exec -- -- vitest run", WEB, not_one),
    ] {
        assert_eq!(
            why(top, &base, selected, file),
            Some(expected),
            "{selected}"
        );
    }
    // Yarn 1 takes the first `--` itself, so one `--` is no related prefix.
    assert_eq!(
        related(top, &base, "yarn workspace web exec -- vitest run", WEB),
        None
    );
    assert_eq!(
        related(top, &base, "yarn workspace web exec vitest run", WEB),
        None
    );
}

#[test]
fn a_yarn_workspace_without_a_certain_version_runs_the_selected_command() {
    let version = "the core is not certain of the Yarn major version: the root `package.json` `packageManager` field names no `yarn@<version>`, or a Yarn config file sets another Yarn";
    for (label, manager, extra, expected) in [
        ("yarn-no-manager", None, None, version),
        ("yarn-tag", Some("yarn@stable"), None, version),
        (
            "yarn-path-yml",
            Some(CLASSIC),
            Some((".yarnrc.yml", "yarnPath: .yarn/releases/yarn-4.5.3.cjs\n")),
            version,
        ),
        (
            "yarn-path-rc",
            Some(CLASSIC),
            Some((".yarnrc", "yarn-path \".yarn/releases/yarn-1.19.0.cjs\"\n")),
            version,
        ),
        (
            "yarn-path-berry",
            Some(BERRY),
            Some((
                ".yarnrc.yml",
                "nodeLinker: node-modules\nyarnPath: .yarn/releases/yarn-4.19.0.cjs\n",
            )),
            version,
        ),
    ] {
        let extra = extra.into_iter().collect::<Vec<_>>();
        let (scratch, base) = workspace_repo(label, &yarn_root("root", manager), &extra);
        let top = &scratch.path;
        for selected in [
            "yarn workspace web test",
            "yarn workspace web exec -- -- vitest run",
        ] {
            assert_eq!(
                why(top, &base, selected, WEB),
                Some(expected),
                "{label}: {selected}"
            );
        }
    }
    // A Yarn config file without another Yarn leaves the version certain.
    let (scratch, base) = workspace_repo(
        "yarn-plain-rc",
        &yarn_root("root", Some(CLASSIC)),
        &[(".yarnrc", "network-timeout 600000\n")],
    );
    assert_eq!(
        why(&scratch.path, &base, "yarn workspace web test", WEB),
        None
    );
}

#[test]
fn a_yarn_berry_workspace_runs_related_tests_in_the_named_package() {
    for (label, manager) in [("yarn-berry-four", BERRY), ("yarn-berry-two", "yarn@2.4.3")] {
        let (scratch, base) = workspace_repo(
            label,
            &yarn_root("root", Some(manager)),
            &[(".yarnrc.yml", "nodeLinker: node-modules\n")],
        );
        let top = &scratch.path;
        let form = "yarn workspace web exec vitest related src/a.ts --run --bail=1 --isolate --passWithNoTests";
        for selected in ["yarn workspace web test", "yarn workspace web run test"] {
            assert_eq!(
                related(top, &base, selected, WEB).as_deref(),
                Some(form),
                "{label}: {selected}"
            );
        }
        assert_eq!(
            related(top, &base, "yarn workspace @acme/api test", API).as_deref(),
            Some("yarn workspace @acme/api test --findRelatedTests src/b.ts --bail"),
            "{label}"
        );
        assert_eq!(
            related(top, &base, "yarn workspace web exec vitest run", WEB).as_deref(),
            Some("yarn workspace web exec vitest related src/a.ts --run --bail=1 --isolate"),
            "{label}"
        );
        // The `exec` form of Yarn 1 is not the form of Yarn 2 or later.
        assert_eq!(
            why(top, &base, "yarn workspace web exec -- -- vitest run", WEB),
            Some(
                "the `yarn workspace` words before the runner are not the `exec` form of the project's Yarn major version"
            ),
            "{label}"
        );
        // Yarn 2 and later match the whole name only, and count the root as a workspace.
        for selected in ["yarn workspace api test", "yarn workspace root test"] {
            assert_eq!(
                why(top, &base, selected, API),
                Some("the workspace value matches no workspace package or more than one"),
                "{label}: {selected}"
            );
        }
    }
    // The core reads only the array form of `workspaces` for Yarn 2 and later.
    let root = json!({"name":"root","private":true,"packageManager":BERRY,"workspaces":{"packages":["packages/*"]}}).to_string();
    let (scratch, base) = workspace_repo("yarn-berry-object", &root, &[]);
    assert_eq!(
        why(&scratch.path, &base, "yarn workspace web test", WEB),
        Some(
            "the root `package.json` has no `workspaces` list of folder patterns that the core reads"
        )
    );
}

/// Each row: the configured command, the changed files, and the command that `build` runs for
/// them, or a part of why there is none (contract §11.1, "Runner-related changes").
#[test]
fn build_relates_typescript_changes_through_the_pack_or_says_why() {
    let root = package(json!({
        "test":"vitest run",
        "quiet":"vitest run --passWithNoTests --silent",
        "jest":"jest",
        "jestok":"jest --passWithNoTests",
    }));
    let (scratch, base) = workspace_repo(
        "build-related-typescript",
        &root,
        &[
            ("pnpm-workspace.yaml", PNPM_WORKSPACE),
            ("src/a.ts", SOURCE),
            ("src/b.ts", SOURCE),
            ("src/a.test.ts", SOURCE),
        ],
    );
    let top = &scratch.path;
    let both = ["src/a.ts", "src/b.ts"];
    let rows: &[(&str, &[&str], Result<&str, &str>)] = &[
        (
            "npx vitest run",
            &both,
            Ok("npx vitest related src/a.ts src/b.ts --run --passWithNoTests"),
        ),
        (
            "vitest run",
            &["src/a.ts", "src/a.test.ts"],
            Ok("vitest related src/a.ts src/a.test.ts --run --passWithNoTests"),
        ),
        (
            "npx jest",
            &both,
            Ok("npx jest --findRelatedTests src/a.ts src/b.ts --passWithNoTests"),
        ),
        (
            "pnpm test",
            &["src/a.ts"],
            Ok("pnpm exec vitest related src/a.ts --run --passWithNoTests"),
        ),
        // A word that the script already has stays once.
        (
            "pnpm quiet",
            &["src/a.ts"],
            Ok("pnpm exec vitest related src/a.ts --run --passWithNoTests --silent"),
        ),
        (
            "npm run jest",
            &["src/a.ts"],
            Ok("npm run jest -- --findRelatedTests src/a.ts --passWithNoTests"),
        ),
        (
            "npm run jestok",
            &["src/a.ts"],
            Ok("npm run jestok -- --findRelatedTests src/a.ts"),
        ),
        (
            "pnpm --filter web test",
            &[WEB],
            Ok("pnpm --dir packages/web exec vitest related src/a.ts --run --passWithNoTests"),
        ),
        ("npx vitest run", &["vitest.config.ts"], Err("build file")),
        (
            "npx vitest run",
            &["src/__mocks__/a.ts"],
            Err("test support"),
        ),
        (
            "npx vitest run",
            &["src/a.ts", "docs/guide.md"],
            Err("no pack owns"),
        ),
        (
            "pnpm --filter web --filter api test",
            &[WEB],
            Err("more than one workspace filter"),
        ),
        (
            "pnpm --filter web test",
            &[API],
            Err("not inside the folder"),
        ),
        ("cargo test", &["src/a.ts"], Err("runner form")),
    ];
    for (selected, files, expected) in rows {
        let files: Vec<String> = files.iter().map(|file| (*file).to_owned()).collect();
        let found = crate::related_build::build_command(
            top,
            &base,
            manifest::builtin().unwrap(),
            selected,
            &files,
        );
        match (expected, found) {
            (Ok(expected), Ok((found, _))) => {
                assert_eq!(&found, expected, "{selected} {files:?}");
                // Mutation maps the kept command back to the configured command, so each file
                // gets its related plan with the switched build (contract, "Mutation: related
                // tests", "A kept command of a build form").
                let candidates = [(*selected).to_owned()];
                for file in &files {
                    let source = crate::mutation::kept_related::source(
                        top,
                        &base,
                        manifest::builtin().unwrap(),
                        &found,
                        &candidates,
                        file,
                    );
                    assert_eq!(source, Some(*selected), "{selected} {file}");
                    let (plans, _) = plans(
                        top,
                        Some(&base),
                        manifest::builtin().unwrap(),
                        selected,
                        &mutants(&[file]),
                    );
                    assert!(plans[file].switch.is_some(), "{selected} {file}");
                }
                // A file that the kept command does not name keeps the kept command.
                let other = crate::mutation::kept_related::source(
                    top,
                    &base,
                    manifest::builtin().unwrap(),
                    &found,
                    &candidates,
                    "src/other.ts",
                );
                assert_eq!(other, None, "{selected}");
            }
            (Err(part), Err(why)) => assert!(why.contains(part), "{selected} {files:?}: {why}"),
            (expected, found) => panic!("{selected} {files:?}: {found:?}, not {expected:?}"),
        }
    }
    // A kept command that no build form made, such as a narrowed run of the changed tests,
    // keeps the kept command.
    let candidates = ["npx vitest run".to_owned()];
    for kept in [
        "npx vitest run src/a.test.ts",
        "npx vitest related src/a.ts --run --passWithNoTests --silent",
        "npx jest --findRelatedTests src/a.ts --passWithNoTests",
    ] {
        let source = crate::mutation::kept_related::source(
            top,
            &base,
            manifest::builtin().unwrap(),
            kept,
            &candidates,
            "src/a.ts",
        );
        assert_eq!(source, None, "{kept}");
    }
}
