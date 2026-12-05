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
        "filter":"vitest run src",
        "path":"./node_modules/.bin/vitest run",
        "npx":"npx vitest run",
        "watch":"vitest",
        "related":"vitest related src/a.ts",
        "config":"jest --config jest.config.js",
        "operand":"jest src",
        "quoted":"jest '--ci'",
        "dashes":"jest --",
        "empty":"",
        "test":"vitest run",
        "later":"vitest run"
    });
    let (scratch, base) = repo("script-unsafe", &[("package.json", &package(scripts))]);
    let top = &scratch.path;
    let mut selected: Vec<String> = [
        "chain", "env", "flag", "filter", "path", "npx", "watch", "related", "config", "operand",
        "quoted", "dashes", "empty", "missing",
    ]
    .iter()
    .map(|name| format!("npm run {name}"))
    .collect();
    selected.extend(
        [
            // The selected command already passes its own arguments.
            "npm test -- --silent",
            "pnpm test --silent",
            // Workspaces the core cannot resolve to one package.json.
            "pnpm --filter web test",
            "pnpm -r test",
            "npm --workspace web test",
            "npm test --workspaces",
            "yarn workspace web test",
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
