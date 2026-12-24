use adlc_packs::manifest::{builtin, parse};
use serde_json::{Value, json};

const RUST: &str = include_str!("../../../../packs/rust/pack.json");
const GO: &str = include_str!("../../../../packs/go/pack.json");

#[test]
fn javascript_tests_are_test_first_paths_without_typescript_ownership() {
    let packs = builtin().unwrap();
    let pack = packs.iter().find(|pack| pack.id == "typescript").unwrap();
    for file in [
        "a.test.js",
        "a.spec.mjs",
        "x/a.test.cjs",
        "a.spec.js",
        "x/a.test.mjs",
        "a.spec.cjs",
    ] {
        assert!(pack.is_test(file), "{file}");
        assert!(!pack.owns(file), "{file}");
        assert!(
            adlc_packs::steps::may_write_test_first()
                .iter()
                .any(|pattern| adlc_paths::glob::matches(pattern, file)),
            "{file}"
        );
    }
    assert!(!pack.owns("src/a.mjs"));
}

#[test]
fn only_the_go_pack_names_a_format_check() {
    // `gofmt` is the one formatter of Go, so the Go pack names it. Any other language leaves
    // the formatter to the repository (contract §11.1, "Static checks").
    let mut formats = Vec::new();
    for pack in builtin().unwrap() {
        let value: Value = serde_json::from_slice(
            adlc_packs::manifest::builtin_file(&pack.id, "pack.json").unwrap(),
        )
        .unwrap();
        for check in value["staticChecks"].as_array().unwrap() {
            if check["kind"] == "format" {
                formats.push(format!("{}/{}", pack.id, check["id"].as_str().unwrap()));
            }
        }
        for check in &pack.static_checks {
            assert_eq!(
                check.format,
                pack.id == "go" && check.id == "format",
                "{}/{}",
                pack.id,
                check.id
            );
        }
    }
    assert_eq!(formats, ["go/format"]);
    let mut value: Value = serde_json::from_str(RUST).unwrap();
    value["staticChecks"] = json!([{"id":"format","command":"git --version","kind":"format"}]);
    assert!(parse("rust", &value.to_string()).unwrap().static_checks[0].format);
}

#[test]
fn test_first_static_check_manifest_rejects_unknown_keys_and_lint_allow() {
    let mut value: Value = serde_json::from_str(RUST).unwrap();
    for (check, field) in [
        (
            json!({"id":"typecheck","command":"typecheck","testFirst":{"unknown":[]}}),
            "unknown",
        ),
        (
            json!({"id":"typecheck","command":"typecheck","testFirst":{"allow":[""]}}),
            "allow",
        ),
        (
            json!({"id":"security-lint","lint":"lint.json","testFirst":{"allow":[]}}),
            "allow",
        ),
    ] {
        value["staticChecks"] = json!([check]);
        let error = parse("rust", &value.to_string()).unwrap_err();
        assert!(
            error.message.contains("testFirst") && error.message.contains(field),
            "{error}"
        );
    }
}

#[test]
fn only_checks_that_run_no_project_code_run_beside_tests() {
    let packs = builtin().unwrap();
    let beside: Vec<String> = packs
        .iter()
        .flat_map(|pack| {
            pack.static_checks
                .iter()
                .filter(|check| check.beside_tests)
                .map(move |check| format!("{}/{}", pack.id, check.id))
        })
        .collect();
    // Cargo check compiles the project and runs its build scripts, so it never runs beside tests.
    assert_eq!(beside, ["typescript/typecheck"]);
}

#[test]
fn rust_pack_globs_grammar_and_rules() {
    let packs = builtin().unwrap();
    let rust = packs.iter().find(|p| p.id == "rust").unwrap();
    assert!(rust.owns("src/lib.rs"));
    assert!(!rust.owns("notes.md"));
    for file in ["tests/a.rs", "crates/example/tests/a.rs"] {
        assert!(rust.is_test(file), "{file}");
    }
    assert!(!rust.is_test("src/lib.rs"));
    assert!(rust.test.command.is_none());
    assert!(rust.test.results.is_none());
    assert_eq!(rust.grammars.len(), 1);
    assert_eq!(rust.grammars[0].files, ["**/*.rs"]);
    assert_eq!(rust.grammars[0].wasm, "rust.wasm");
    assert_eq!(rust.rules.as_deref(), Some("rules.json"));
    assert!(rust.syntax_check.as_ref().unwrap().contains("cargo check"));
    let check = rust
        .static_checks
        .iter()
        .find(|check| check.id == "check")
        .unwrap();
    assert_eq!(
        check.compiles_like,
        [
            vec!["cargo", "check"],
            vec!["cargo", "clippy"],
            vec!["cargo", "build"]
        ]
    );
    assert_eq!(rust.copies.env.len(), 1);
    assert_eq!(rust.copies.env[0].name, "CARGO_TARGET_DIR");
    assert_eq!(rust.copies.env[0].value, "{build}");
    assert!(rust.copies.keep.is_empty());
    let expected: std::collections::BTreeSet<_> = packs
        .iter()
        .flat_map(|pack| pack.test_files.iter().map(String::as_str))
        .collect();
    let actual: std::collections::BTreeSet<_> = adlc_packs::steps::may_write_test_first()
        .iter()
        .copied()
        .collect();
    assert_eq!(
        actual, expected,
        "test-first mayWrite is exactly the union of testFiles"
    );
}

#[test]
fn invalid_manifest_fields_name_the_field_and_next_action() {
    let original: Value = serde_json::from_str(RUST).unwrap();
    let mut cases = Vec::new();
    for (field, value) in [
        ("unknown", json!(true)),
        ("schema", json!("adlc.pack/2")),
        ("id", json!("other")),
        ("testMarkers", json!(["marker"])),
        ("files", json!(["../*.rs"])),
        ("testFiles", json!(["/tests/**"])),
    ] {
        let mut changed = original.clone();
        changed[field] = value;
        cases.push((field, changed));
    }
    let mut changed = original.clone();
    changed.as_object_mut().unwrap().remove("files");
    cases.push(("files", changed));
    let mut changed = original.clone();
    changed["test"]["command"] = json!("cargo test");
    cases.push(("command", changed));
    let mut changed = original.clone();
    changed["staticChecks"] = json!([{"id":"same","command":"a"},{"id":"same","command":"b"}]);
    cases.push(("staticChecks", changed));
    for (field, value) in cases {
        let error = parse("rust", &value.to_string()).unwrap_err();
        assert!(error.message.contains(field), "{error}");
        assert!(!error.next.trim().is_empty(), "{error}");
    }
}

#[test]
fn mutation_manifest_accepts_literal_related_forms_and_added_test_globs() {
    let mut value: Value = serde_json::from_str(RUST).unwrap();
    value["mutation"] = json!({
        "relatedPrefixes":[["wrapper","exec"]],
        "related":[
            {"endsWith":["runner","check"],"args":["related","{file}"],"requireTest":true},
            {"endsWith":["suite"],"args":["--include","{file}"],"requireTest":false},
            {"endsWith":["suite"],"args":["--each"],"requireTest":false,"options":{"keep":["-q"]},
             "leaveOut":{"package":{"manifest":"unit.toml","table":"unit","key":"name"},
                         "dependencies":[{"table":"unit","key":"needs"},{"table":"groups.extra"}],
                         "each":["--skip={dir}"]},
             "build":{"leaveOut":true}}
        ],
        "addedTestNames":["*.case.*"],
        "addedTestForbiddenDirs":["__fakes__"],
        "parallel":{"shared":{"dir":"deps","nextTo":"deps.toml","ownDirs":[".cache"]}}
    });
    assert!(parse("rust", &value.to_string()).is_ok());
    for (pointer, invalid) in [
        ("/mutation/unknown", json!(true)),
        ("/mutation/related/0/unknown", json!(true)),
        ("/mutation/related/0/endsWith", json!([])),
        ("/mutation/related/0/args", json!(["related"])),
        ("/mutation/related/0/args", json!(["{file}", "{file}"])),
        ("/mutation/related/0/args", json!(["{file}", "a\nb"])),
        ("/mutation/related/0/requireTest", json!("yes")),
        ("/mutation/related/2/args", json!(["--each", "{file}"])),
        ("/mutation/related/2/options", json!({"select": ["-p"]})),
        (
            "/mutation/related/2",
            json!({"endsWith":["suite"],"args":["--each"],"requireTest":false,
                   "sameBuild":[{"selected":["a"],"related":["b"]}],
                   "leaveOut":{"package":{"manifest":"unit.toml","table":"unit","key":"name"},
                               "dependencies":[{"table":"unit"}],"each":["{dir}"]}}),
        ),
        (
            "/mutation/related/2/leaveOut",
            json!({"package":{"manifest":"unit.toml","table":"unit","key":"name"},"dependencies":[{"table":"unit"}],"each":["--skip"]}),
        ),
        (
            "/mutation/related/2/leaveOut",
            json!({"package":{"manifest":"unit.toml","table":"unit","key":"name"},"dependencies":[{"table":"unit"}],"each":["--skip={dir}","{dir}"]}),
        ),
        (
            "/mutation/related/2/leaveOut",
            json!({"package":{"manifest":"unit.toml","table":"unit","key":"name"},"dependencies":[{"table":"a b"}],"each":["{dir}"]}),
        ),
        ("/mutation/related/2/leaveOut/dependencies", json!([])),
        (
            "/mutation/related/2/build",
            json!({"leaveOut":true,"args":["{files}"]}),
        ),
        ("/mutation/related/2/build", json!({"leaveOut":false})),
        (
            "/mutation/related/0",
            json!({"endsWith":["runner","check"],"args":["related","{file}"],"requireTest":true,
                   "build":{"leaveOut":true}}),
        ),
        (
            "/mutation/related/2",
            json!({"endsWith":["suite"],"args":["--each"],"requireTest":false,
                   "build":{"args":["{files}"]},
                   "leaveOut":{"package":{"manifest":"unit.toml","table":"unit","key":"name"},
                               "dependencies":[{"table":"unit"}],"each":["{dir}"]}}),
        ),
        (
            "/mutation/related/2/leaveOut",
            json!({"package":{"manifest":"a/unit.toml","table":"unit","key":"name"},"dependencies":[{"table":"unit"}],"each":["{dir}"]}),
        ),
        ("/mutation/relatedPrefixes/0", json!([])),
        ("/mutation/addedTestNames", json!(["../*.case.*"])),
        ("/mutation/addedTestForbiddenDirs", json!(["a/b"])),
        ("/mutation/addedTestForbiddenDirs", json!([""])),
        ("/mutation/parallel", json!(true)),
        ("/mutation/parallel/unknown", json!(true)),
        ("/mutation/parallel/shared/dir", json!("a/b")),
        ("/mutation/parallel/shared/nextTo", json!("..")),
        ("/mutation/parallel/shared/ownDirs", json!(["a/b"])),
    ] {
        let mut changed = value.clone();
        if pointer.ends_with("/unknown") {
            let (parent, _) = pointer.rsplit_once('/').unwrap();
            changed.pointer_mut(parent).unwrap()["unknown"] = invalid;
        } else {
            *changed.pointer_mut(pointer).unwrap() = invalid;
        }
        let error = parse("rust", &changed.to_string()).unwrap_err();
        assert!(error.message.contains(pointer), "{error}");
    }
}

#[test]
fn mutation_related_prefix_dir_placeholder_is_one_noninitial_word() {
    let mut value: Value = serde_json::from_str(RUST).unwrap();
    for prefix in [
        json!(["wrapper", "{dir}", "exec"]),
        json!(["wrapper", "exec"]),
    ] {
        value["mutation"] = json!({"relatedPrefixes": [prefix]});
        assert!(parse("rust", &value.to_string()).is_ok());
    }
    for prefix in [
        json!(["{dir}", "exec"]),
        json!(["wrapper", "{dir}", "{dir}"]),
        json!(["wrapper", "--dir={dir}"]),
        json!(["wrapper", "{dir}{dir}"]),
    ] {
        value["mutation"] = json!({"relatedPrefixes": [prefix]});
        let error = parse("rust", &value.to_string()).unwrap_err();
        assert!(error.message.contains("relatedPrefixes/0"), "{error}");
    }
}

#[test]
fn mutation_package_form_uses_its_own_placeholder_and_same_build_checks() {
    let mut value: Value = serde_json::from_str(RUST).unwrap();
    value["mutation"] = json!({"related":[{
        "endsWith":["runner","check"],
        "args":["check","--unit","{package}"],
        "requireTest":false,
        "package":{"manifest":"unit.conf","table":"unit","key":"name"},
        "sameBuild":[
            {"selected":["graph"],"related":["graph","--unit","{package}"],"ignoreLinesEndingWith":" (seen)"},
            {"selected":["roots"],"related":["roots"]}
        ],
        "dependents":{
            "roots":["roots"],"args":["users","{package}"],"each":["--unit","{package}"],
            "programPaths":["main.src","tools/bin"],"programTables":["[[tool]]"],
            "programStarts":["CARGO_BIN_EXE_"],
            "buildFiles":["**/unit.conf"]
        }
    }]});
    assert!(parse("rust", &value.to_string()).is_ok());
    for (pointer, invalid) in [
        (
            "/mutation/related/0/dependents/programPaths",
            json!(["../main.src"]),
        ),
        (
            "/mutation/related/0/dependents/programPaths",
            json!(["/main.src"]),
        ),
        (
            "/mutation/related/0/dependents/programPaths",
            json!(["tools//bin"]),
        ),
        ("/mutation/related/0/dependents/programTables", json!([])),
        ("/mutation/related/0/dependents/programStarts", json!([])),
        (
            "/mutation/related/0/dependents/buildFiles",
            json!(["/unit.conf"]),
        ),
        (
            "/mutation/related/0/dependents/buildFiles",
            json!(["a\\unit.conf"]),
        ),
        ("/mutation/related/0/package/unknown", json!(true)),
        ("/mutation/related/0/package/manifest", json!("a/unit.conf")),
        ("/mutation/related/0/package/manifest", json!("..")),
        ("/mutation/related/0/package/table", json!("unit]")),
        ("/mutation/related/0/package/key", json!("")),
        ("/mutation/related/0/args", json!(["check", "{file}"])),
        (
            "/mutation/related/0/args",
            json!(["check", "{package}", "{package}"]),
        ),
        (
            "/mutation/related/0/args",
            json!(["check", "--unit={package}"]),
        ),
        ("/mutation/related/0/sameBuild", json!([])),
        ("/mutation/related/0/sameBuild/0/unknown", json!(true)),
        (
            "/mutation/related/0/sameBuild/0/selected",
            json!(["graph", "{package}"]),
        ),
        (
            "/mutation/related/0/sameBuild/0/related",
            json!(["graph", "{package}", "{package}"]),
        ),
        (
            "/mutation/related/0/sameBuild/0/related",
            json!(["graph", "{file}"]),
        ),
        (
            "/mutation/related/0/sameBuild/0/ignoreLinesEndingWith",
            json!(""),
        ),
    ] {
        let mut changed = value.clone();
        if pointer.ends_with("/unknown") {
            let (parent, _) = pointer.rsplit_once('/').unwrap();
            changed.pointer_mut(parent).unwrap()["unknown"] = invalid;
        } else {
            *changed.pointer_mut(pointer).unwrap() = invalid;
        }
        let error = parse("rust", &changed.to_string()).unwrap_err();
        assert!(
            error.message.contains("/mutation/related/0"),
            "{pointer}: {error}"
        );
    }
    // A form without a package keeps {file}, and cannot name {package}.
    value["mutation"] = json!({"related":[{
        "endsWith":["suite"],"args":["--include","{file}","{package}"],"requireTest":false
    }]});
    let error = parse("rust", &value.to_string()).unwrap_err();
    assert!(
        error.message.contains("/mutation/related/0/args"),
        "{error}"
    );
}

#[test]
fn mutation_coverage_form_is_checked() {
    let mut value: Value = serde_json::from_str(RUST).unwrap();
    let coverage = json!({
        "env":[{"name":"COVERAGE_DIR","value":"{dir}/raw"}],
        "list":["list"],
        "units":[{"kind":"test","select":["--unit","{name}"]},{"kind":"lib","select":["--lib"]}],
        "objects":["bin"],
        "object":["--object","{object}"],
        "tools":{"dir":["where"],"relative":"bin"},
        "merge":["merge","{profile}","{raw}"],
        "report":["report","{profile}","{objects}","--sources","{sources}"],
        "fix":"Install the programs."
    });
    value["mutation"] = json!({"related":[{
        "endsWith":["runner","check"],
        "args":["check","--unit","{package}"],
        "requireTest":false,
        "package":{"manifest":"unit.conf","table":"unit","key":"name"},
        "coverage":coverage
    }]});
    assert!(parse("rust", &value.to_string()).is_ok());
    // The shipped pack has a coverage form.
    assert!(
        serde_json::from_str::<Value>(RUST).unwrap()["mutation"]["related"][0]["coverage"]
            .is_object()
    );
    // Only a form with package has coverage.
    let mut without_package = value.clone();
    without_package["mutation"]["related"][0] = json!({
        "endsWith":["runner","check"],"args":["check","{file}"],"requireTest":false,
        "coverage":coverage
    });
    assert!(parse("rust", &without_package.to_string()).is_err());
    let field = "/mutation/related/0/coverage";
    for (pointer, invalid) in [
        ("/unknown", json!(true)),
        ("/env", json!([])),
        ("/env/0/name", json!("lower")),
        ("/env/0/value", json!("{raw}")),
        ("/env/0/value", json!("a\nb")),
        ("/list", json!([])),
        ("/list", json!(["{name}"])),
        ("/units", json!([])),
        ("/units/0/select", json!(["--unit={name}"])),
        ("/units/0/select", json!(["{name}", "{name}"])),
        ("/units/0/select", json!(["{object}"])),
        ("/object", json!(["--object"])),
        ("/object", json!(["{object}", "{object}"])),
        ("/tools/dir", json!(["where", "{dir}"])),
        ("/tools/relative", json!("")),
        ("/tools/unknown", json!(true)),
        ("/merge", json!(["merge", "{profile}"])),
        ("/merge", json!(["{profile}", "{raw}"])),
        (
            "/merge",
            json!(["merge", "{profile}", "{raw}", "{sources}"]),
        ),
        ("/report", json!(["report", "{profile}", "{objects}"])),
        ("/report", json!(["{sources}", "{profile}", "{objects}"])),
        (
            "/report",
            json!(["report", "{profile}", "{objects}", "x={sources}"]),
        ),
        ("/fix", json!("")),
    ] {
        let mut changed = value.clone();
        let pointer = format!("{field}{pointer}");
        if pointer.ends_with("/unknown") {
            let (parent, _) = pointer.rsplit_once('/').unwrap();
            changed.pointer_mut(parent).unwrap()["unknown"] = invalid.clone();
        } else {
            *changed.pointer_mut(&pointer).unwrap() = invalid.clone();
        }
        assert!(
            parse("rust", &changed.to_string()).is_err(),
            "{pointer}: {invalid}"
        );
    }
    // Each required field is required.
    for name in ["env", "list", "units", "object", "merge", "report", "fix"] {
        let mut changed = value.clone();
        changed
            .pointer_mut(field)
            .unwrap()
            .as_object_mut()
            .unwrap()
            .remove(name);
        assert!(parse("rust", &changed.to_string()).is_err(), "{name}");
    }
}

#[test]
fn mutation_package_form_options_and_dependents_are_checked() {
    let mut value: Value = serde_json::from_str(RUST).unwrap();
    value["mutation"] = json!({"related":[{
        "endsWith":["runner","check"],
        "args":["check","--unit","{package}"],
        "requireTest":false,
        "package":{"manifest":"unit.conf","table":"unit","key":"name"},
        "options":{"keep":["--quiet"],"select":["--unit"],"selectAll":["--all"]},
        "dependents":{"roots":["roots"],"args":["users","{package}"],"each":["--unit","{package}"]}
    }]});
    assert!(parse("rust", &value.to_string()).is_ok());
    for (pointer, invalid) in [
        ("/mutation/related/0/options/unknown", json!(true)),
        ("/mutation/related/0/options/keep", json!([])),
        ("/mutation/related/0/options/keep", json!(["quiet"])),
        ("/mutation/related/0/options/select", json!(["--{package}"])),
        ("/mutation/related/0/dependents/unknown", json!(true)),
        (
            "/mutation/related/0/dependents/roots",
            json!(["roots", "{package}"]),
        ),
        ("/mutation/related/0/dependents/args", json!(["users"])),
        (
            "/mutation/related/0/dependents/args",
            json!(["users", "{file}", "{package}"]),
        ),
        ("/mutation/related/0/dependents/each", json!(["--unit"])),
        (
            "/mutation/related/0/dependents/each",
            json!(["--unit={package}"]),
        ),
    ] {
        let mut changed = value.clone();
        if pointer.ends_with("/unknown") {
            let (parent, _) = pointer.rsplit_once('/').unwrap();
            changed.pointer_mut(parent).unwrap()["unknown"] = invalid;
        } else {
            *changed.pointer_mut(pointer).unwrap() = invalid;
        }
        let error = parse("rust", &changed.to_string()).unwrap_err();
        assert!(
            error.message.contains("/mutation/related/0"),
            "{pointer}: {error}"
        );
    }
    // Options and dependents name packages, so a form without a package has neither.
    for field in ["options", "dependents"] {
        let mut changed = value.clone();
        let form = changed["mutation"]["related"][0].as_object_mut().unwrap();
        form.remove("package");
        form.insert("args".into(), json!(["check", "{file}"]));
        form.remove(if field == "options" {
            "dependents"
        } else {
            "options"
        });
        let error = parse("rust", &changed.to_string()).unwrap_err();
        assert!(
            error
                .message
                .contains(&format!("/mutation/related/0/{field}")),
            "{field}: {error}"
        );
    }
}

#[test]
fn mutation_stop_at_names_each_line_and_runs_one_test_alone() {
    let mut value: Value = serde_json::from_str(RUST).unwrap();
    let valid =
        json!({"prefix":"case ","suffix":" failed","passed":" passed","alone":["--only","{test}"]});
    value["mutation"]["stopAt"] = valid.clone();
    assert!(parse("rust", &value.to_string()).is_ok());
    for (key, invalid) in [
        ("unknown", json!(true)),
        ("prefix", json!("case\n")),
        ("suffix", json!(" ")),
        ("passed", json!("ok\n")),
        ("alone", json!([])),
        ("alone", json!(["--only"])),
        ("alone", json!(["{test}", "{test}"])),
        ("alone", json!(["--only={test}"])),
    ] {
        let mut changed = value.clone();
        changed["mutation"]["stopAt"][key] = invalid;
        let error = parse("rust", &changed.to_string()).unwrap_err();
        assert!(error.message.contains("/mutation/stopAt"), "{key}: {error}");
    }
    // A runner whose test lines start with the test's name has no prefix.
    let mut no_prefix = value.clone();
    no_prefix["mutation"]["stopAt"]["prefix"] = json!("");
    assert!(parse("rust", &no_prefix.to_string()).is_ok());
    let mut missing = value.clone();
    missing["mutation"]["stopAt"]
        .as_object_mut()
        .unwrap()
        .remove("alone");
    assert!(parse("rust", &missing.to_string()).is_err());
}

#[test]
fn mutation_recheck_form_names_its_file_and_project_once() {
    let mut value: Value = serde_json::from_str(RUST).unwrap();
    value["mutation"] = json!({"related":[{
        "endsWith":["runner","check"],"args":["related","{file}","--alone"],"requireTest":true,
        "recheck":{"args":["check","{file}","--alone"],"project":["--project","{project}"]}
    }]});
    assert!(parse("rust", &value.to_string()).is_ok());
    let mut without_project = value.clone();
    without_project["mutation"]["related"][0]["recheck"]
        .as_object_mut()
        .unwrap()
        .remove("project");
    assert!(parse("rust", &without_project.to_string()).is_ok());
    for (pointer, invalid) in [
        ("/mutation/related/0/recheck/unknown", json!(true)),
        ("/mutation/related/0/recheck/args", json!([])),
        ("/mutation/related/0/recheck/args", json!(["check"])),
        (
            "/mutation/related/0/recheck/args",
            json!(["{file}", "{file}"]),
        ),
        ("/mutation/related/0/recheck/args", json!(["--only={file}"])),
        (
            "/mutation/related/0/recheck/args",
            json!(["{file}", "{project}"]),
        ),
        (
            "/mutation/related/0/recheck/args",
            json!(["{file}", "{package}"]),
        ),
        (
            "/mutation/related/0/recheck/args",
            json!(["{file}", "a\nb"]),
        ),
        ("/mutation/related/0/recheck/project", json!([])),
        ("/mutation/related/0/recheck/project", json!(["--project"])),
        (
            "/mutation/related/0/recheck/project",
            json!(["--project={project}"]),
        ),
        (
            "/mutation/related/0/recheck/project",
            json!(["{project}", "{file}"]),
        ),
    ] {
        let mut changed = value.clone();
        if pointer.ends_with("/unknown") {
            let (parent, _) = pointer.rsplit_once('/').unwrap();
            changed.pointer_mut(parent).unwrap()["unknown"] = invalid;
        } else {
            *changed.pointer_mut(pointer).unwrap() = invalid;
        }
        let error = parse("rust", &changed.to_string()).unwrap_err();
        assert!(
            error.message.contains("/mutation/related/0/recheck"),
            "{pointer}: {error}"
        );
    }
    // A package form runs a whole package, so it has no killing file to recheck.
    value["mutation"]["related"][0]["args"] = json!(["check", "{package}"]);
    value["mutation"]["related"][0]["package"] =
        json!({"manifest":"unit.conf","table":"unit","key":"name"});
    let error = parse("rust", &value.to_string()).unwrap_err();
    assert!(
        error.message.contains("/mutation/related/0/recheck"),
        "{error}"
    );
}

#[test]
fn typescript_vitest_forms_isolate_files_and_jest_has_no_recheck() {
    let pack: Value =
        serde_json::from_str(include_str!("../../../../packs/typescript/pack.json")).unwrap();
    let forms = pack["mutation"]["related"].as_array().unwrap();
    let vitest = forms
        .iter()
        .find(|form| form["endsWith"] == json!(["vitest", "run"]))
        .unwrap();
    assert!(
        vitest["args"]
            .as_array()
            .unwrap()
            .contains(&json!("--isolate"))
    );
    assert_eq!(
        vitest["recheck"],
        json!({"args":["run","{file}","--isolate"],"project":["--project","{project}"]})
    );
    let jest = forms
        .iter()
        .find(|form| form["endsWith"] == json!(["jest"]))
        .unwrap();
    assert!(jest.get("recheck").is_none());
    let packs = builtin().unwrap();
    let typescript = packs.iter().find(|p| p.id == "typescript").unwrap();
    let dirs: Vec<&str> = typescript
        .copies
        .keep
        .iter()
        .map(|keep| keep.dir.as_str())
        .collect();
    assert_eq!(
        dirs,
        [
            "node_modules/.cache",
            "node_modules/.vite",
            "node_modules/.vitest"
        ]
    );
    for keep in &typescript.copies.keep {
        assert_eq!(keep.next_to, ["package.json"]);
    }
    let typecheck = typescript
        .static_checks
        .iter()
        .find(|check| check.id == "typecheck")
        .unwrap();
    assert_eq!(typecheck.compiles_like, [vec!["tsc"], vec!["vue-tsc"]]);
}

#[test]
fn nearest_check_form_names_its_manifest_once() {
    let mut value: Value = serde_json::from_str(RUST).unwrap();
    assert!(parse("rust", &value.to_string()).is_ok());
    let nearest = "/staticChecks/0/nearest";
    for (pointer, invalid) in [
        ("/staticChecks/0/nearest/unknown", json!(true)),
        (
            "/staticChecks/0/nearest/package/manifest",
            json!("a/Cargo.toml"),
        ),
        ("/staticChecks/0/nearest/package/table", json!("package]")),
        ("/staticChecks/0/nearest/command", json!("cargo check")),
        (
            "/staticChecks/0/nearest/command",
            json!("cargo check --manifest-path {manifest} {manifest}"),
        ),
        (
            "/staticChecks/0/nearest/command",
            json!("cargo check --manifest-path={manifest}"),
        ),
    ] {
        let mut changed = value.clone();
        if pointer.ends_with("/unknown") {
            changed.pointer_mut(nearest).unwrap()["unknown"] = invalid;
        } else {
            *changed.pointer_mut(pointer).unwrap() = invalid;
        }
        let error = parse("rust", &changed.to_string()).unwrap_err();
        // The schema names the index; the loader names the check id.
        assert!(
            error.message.contains(nearest)
                || error.message.contains("/staticChecks/check/nearest"),
            "{pointer}: {error}"
        );
    }
    // Only a command check that is not a format check can run for the nearest package.
    let check_nearest = value["staticChecks"][0]["nearest"].clone();
    value["staticChecks"] = json!([
        {"id":"format","command":"git --version","kind":"format"},
        {"id":"check","command":"cargo check --offline --all-targets","nearest":check_nearest}
    ]);
    value["staticChecks"][0]["nearest"] = value["staticChecks"][1]["nearest"].clone();
    let error = parse("rust", &value.to_string()).unwrap_err();
    assert!(
        error.message.contains("/staticChecks/format/nearest"),
        "{error}"
    );
}

#[test]
fn only_a_command_check_can_cover_the_syntax_check() {
    let value: Value = serde_json::from_str(RUST).unwrap();
    let rust = parse("rust", &value.to_string()).unwrap();
    let covering: Vec<_> = rust
        .static_checks
        .iter()
        .filter(|check| check.covers_syntax_check)
        .map(|check| check.id.as_str())
        .collect();
    assert_eq!(covering, ["check"]);
    // The index of each check in the shipped Rust pack: check, security-lint.
    for (index, invalid, named) in [
        (0, json!(false), "/staticChecks/0/coversSyntaxCheck"),
        (
            1,
            json!(true),
            "/staticChecks/security-lint/coversSyntaxCheck",
        ),
    ] {
        let mut changed = value.clone();
        changed["staticChecks"][index]["coversSyntaxCheck"] = invalid;
        let error = parse("rust", &changed.to_string()).unwrap_err();
        assert!(error.message.contains(named), "{index}: {error}");
    }
    // A format check cannot cover the syntax check.
    let mut changed = value.clone();
    changed["staticChecks"] = json!([
        {"id":"format","command":"git --version","kind":"format","coversSyntaxCheck":true},
        value["staticChecks"][0].clone(),
        value["staticChecks"][1].clone()
    ]);
    let error = parse("rust", &changed.to_string()).unwrap_err();
    assert!(
        error
            .message
            .contains("/staticChecks/format/coversSyntaxCheck"),
        "{error}"
    );
}

#[test]
fn configured_by_names_root_files_tables_and_keys_of_a_command_check() {
    let value: Value = serde_json::from_str(RUST).unwrap();
    // The index of each check in the shipped Rust pack: check, security-lint. The
    // markers, and the error that the loader or the schema gives, or `None` for a pass.
    for (index, markers, error) in [
        (0, json!([{"file": "clippy.toml"}]), None),
        (
            0,
            json!([{"file": "Cargo.toml", "table": "lints.clippy"}]),
            None,
        ),
        (
            0,
            json!([{"file": "setup.cfg", "table": "mypy", "key": "files"}]),
            None,
        ),
        (
            1,
            json!([{"file": "lint.toml"}]),
            Some("/staticChecks/security-lint/configuredBy"),
        ),
        (0, json!([]), Some("configuredBy")),
        (
            0,
            json!([{"file": "src/clippy.toml"}]),
            Some("configuredBy"),
        ),
        (0, json!([{"file": "../clippy.toml"}]), Some("configuredBy")),
        (
            0,
            json!([{"file": "Cargo.toml", "key": "name"}]),
            Some("configuredBy"),
        ),
        (
            0,
            json!([{"file": "Cargo.toml", "table": "lints..clippy"}]),
            Some("configuredBy"),
        ),
        (
            0,
            json!([{"file": "Cargo.toml", "table": "a b"}]),
            Some("configuredBy"),
        ),
        (
            0,
            json!([{"file": "Cargo.toml", "other": 1}]),
            Some("configuredBy"),
        ),
    ] {
        let mut changed = value.clone();
        changed["staticChecks"][index]["configuredBy"] = markers.clone();
        match (parse("rust", &changed.to_string()), error) {
            (Ok(pack), None) => assert_eq!(
                pack.static_checks[index].configured_by.len(),
                markers.as_array().unwrap().len()
            ),
            (Err(found), Some(error)) => {
                assert!(found.message.contains(error), "{markers}: {found}")
            }
            (found, error) => panic!("{markers}: expected {error:?}, got {found:?}"),
        }
    }
    let python = builtin()
        .unwrap()
        .iter()
        .find(|pack| pack.id == "python")
        .unwrap();
    assert!(
        python
            .static_checks
            .iter()
            .all(|check| !check.configured_by.is_empty())
    );
}

#[test]
fn set_aside_by_names_root_markers_for_the_command_checks_of_a_pack() {
    let value: Value = serde_json::from_str(RUST).unwrap();
    // The markers, and the error that the loader or the schema gives, or `None` for a pass.
    for (markers, error) in [
        (json!([{"file": "other.toml"}]), None),
        (json!([{"file": "a.json"}, {"file": "a.jsonc"}]), None),
        (json!([{"file": "Cargo.toml", "table": "other"}]), None),
        (json!([]), Some("setAsideBy")),
        (json!([{"file": "src/other.toml"}]), Some("setAsideBy")),
        (
            json!([{"file": "Cargo.toml", "key": "name"}]),
            Some("setAsideBy"),
        ),
        (
            json!([{"file": "Cargo.toml", "other": 1}]),
            Some("setAsideBy"),
        ),
    ] {
        let mut changed = value.clone();
        changed["setAsideBy"] = markers.clone();
        match (parse("rust", &changed.to_string()), error) {
            (Ok(pack), None) => {
                let count = markers.as_array().unwrap().len();
                assert_eq!(pack.set_aside_by.len(), count, "{markers}");
                // The core runs a lint check itself, so only command checks step aside.
                for check in &pack.static_checks {
                    let want = if check.lint.is_some() { 0 } else { count };
                    assert_eq!(check.set_aside_by.len(), want, "{markers}: {}", check.id);
                }
            }
            (Err(found), Some(error)) => {
                assert!(found.message.contains(error), "{markers}: {found}")
            }
            (found, error) => panic!("{markers}: expected {error:?}, got {found:?}"),
        }
    }
}

#[test]
fn check_outputs_are_exact_relative_paths() {
    let rust = builtin()
        .unwrap()
        .iter()
        .find(|pack| pack.id == "rust")
        .unwrap();
    assert_eq!(rust.check_outputs, ["Cargo.lock"]);
    let mut value: Value = serde_json::from_str(RUST).unwrap();
    value["checkOutputs"] = json!(["Cargo.lock", "sub/out-1.lock"]);
    assert_eq!(
        parse("rust", &value.to_string()).unwrap().check_outputs,
        ["Cargo.lock", "sub/out-1.lock"]
    );
    for invalid in [
        "*.lock",
        "target/",
        "/Cargo.lock",
        "../Cargo.lock",
        "./Cargo.lock",
        "a//b",
        "a b",
    ] {
        value["checkOutputs"] = json!([invalid]);
        let error = parse("rust", &value.to_string()).unwrap_err();
        assert!(
            error.message.contains("/checkOutputs"),
            "{invalid}: {error}"
        );
    }
}

#[test]
fn version_checks_name_plain_programs() {
    use adlc_packs::manifest::VersionCheck;
    let packs = builtin().unwrap();
    let checks = |id: &str| {
        packs
            .iter()
            .find(|pack| pack.id == id)
            .unwrap()
            .version_checks
            .clone()
    };
    let programs =
        |id: &str| -> Vec<String> { checks(id).into_iter().map(|check| check.program).collect() };
    assert!(programs("rust").is_empty());
    assert!(checks("rust").is_empty());
    let node = &checks("typescript")[0];
    assert_eq!(node.program, "node");
    assert_eq!(node.minimum_major, Some(24));

    let mut value: Value = serde_json::from_str(RUST).unwrap();
    value["versionChecks"] = json!([{"program": "tool", "missing": "the tool", "fix": "Install it.", "minimumMajor": 3}]);
    assert_eq!(
        parse("rust", &value.to_string()).unwrap().version_checks,
        [VersionCheck {
            program: "tool".into(),
            missing: "the tool".into(),
            fix: "Install it.".into(),
            minimum_major: Some(3),
            minimum_minor: None,
            version_args: vec!["--version".into()],
        }]
    );
    for invalid in ["bin/tool", "./tool", "..\\tool", ".tool", ""] {
        value["versionChecks"] =
            json!([{"program": invalid, "missing": "the tool", "fix": "Install it."}]);
        let error = parse("rust", &value.to_string()).unwrap_err();
        assert!(
            error.message.contains("/versionChecks"),
            "{invalid}: {error}"
        );
    }
}

#[test]
fn focus_and_skip_markers_match_at_identifier_boundaries() {
    let packs = builtin().unwrap();
    let ts = packs.iter().find(|pack| pack.id == "typescript").unwrap();
    for text in [
        "it.only(",
        "describe.only (",
        "test.skip(",
        "xit(",
        "fit (",
        "xtest(",
        "xdescribe(",
        "fdescribe(",
        "exit(); xit(",
    ] {
        assert!(ts.has_test_focus_skip_marker(text), "{text}");
    }
    for text in [
        "exit(",
        "fitness(",
        "it.skipped(",
        "it.only_one(",
        "$fit(",
        "éxit(",
    ] {
        assert!(!ts.has_test_focus_skip_marker(text), "{text}");
    }

    let rust = packs.iter().find(|pack| pack.id == "rust").unwrap();
    assert!(rust.has_test_focus_skip_marker("#[ignore]\n"));
    assert!(rust.has_test_focus_skip_marker("#[ignore = \"not ready\"]"));
    assert!(!rust.has_test_focus_skip_marker("#[ignored]"));
    assert!(!rust.has_test_focus_skip_marker("test.skip("));
}

#[test]
fn manifest_accepts_optional_test_focus_skip_markers() {
    let mut value: Value = serde_json::from_str(RUST).unwrap();
    value
        .as_object_mut()
        .unwrap()
        .remove("testFocusSkipMarkers");
    let pack = parse("rust", &value.to_string()).unwrap();
    assert!(!pack.has_test_focus_skip_marker("#[ignore]"));

    value["testFocusSkipMarkers"] = json!(["#[ignore", "custom"]);
    let pack = parse("rust", &value.to_string()).unwrap();
    assert!(pack.has_test_focus_skip_marker("custom("));
    assert!(pack.has_test_focus_skip_marker("#[ignore]"));
    for invalid in [json!(null), json!("custom"), json!([1]), json!([""])] {
        value["testFocusSkipMarkers"] = invalid;
        let error = parse("rust", &value.to_string()).unwrap_err();
        assert!(error.message.contains("testFocusSkipMarkers"), "{error}");
    }
}

#[test]
fn lint_checks_require_exactly_one_source_and_embed_their_data() {
    let mut value: Value = serde_json::from_str(RUST).unwrap();
    for check in [
        json!({"id":"security-lint"}),
        json!({"id":"security-lint","command":"git --version","lint":"lint.json"}),
    ] {
        value["staticChecks"] = json!([check]);
        let error = parse("rust", &value.to_string()).unwrap_err();
        assert!(error.message.contains("exactly one"), "{error}");
        assert!(error.next.contains("pack.json"));
    }
    value["staticChecks"] = json!([{"id":"security-lint","lint":"lint.json"}]);
    let pack = parse("rust", &value.to_string()).unwrap();
    assert_eq!(pack.static_checks[0].lint.as_deref(), Some("lint.json"));
    assert_eq!(pack.static_checks[0].command, "adlc-lint lint.json");
    for pack in builtin().unwrap() {
        for check in &pack.static_checks {
            if let Some(file) = &check.lint {
                assert!(adlc_packs::manifest::builtin_file(&pack.id, file).is_some());
            }
        }
    }
}

#[test]
fn setup_dependencies_is_a_plain_folder_next_to_the_package_file() {
    let mut text: Value = serde_json::from_str(RUST).unwrap();
    text["setup"] = json!({"tools":["bin/tool"],"missing":["not found"],"fix":"Install the tools.",
        "packageFile":"pkg.toml","dependencies":"deps"});
    let pack = parse("rust", &text.to_string()).unwrap();
    assert_eq!(pack.setup.unwrap().dependencies.as_deref(), Some("deps"));
    let typescript = builtin().unwrap().iter().find(|p| p.id == "typescript");
    let setup = typescript.unwrap().setup.as_ref().unwrap();
    assert_eq!(setup.dependencies.as_deref(), Some("node_modules"));
    assert_eq!(setup.package_file.as_deref(), Some("package.json"));
    for (folder, package_file, expected) in [
        (json!("a/deps"), json!("pkg.toml"), "/setup/dependencies"),
        (json!(".."), json!("pkg.toml"), "/setup/dependencies"),
        (json!("deps"), Value::Null, "/setup/packageFile"),
        (json!(""), json!("pkg.toml"), "dependencies"),
    ] {
        let mut changed = text.clone();
        changed["setup"]["dependencies"] = folder;
        if package_file.is_null() {
            changed["setup"]
                .as_object_mut()
                .unwrap()
                .remove("packageFile");
        }
        let error = parse("rust", &changed.to_string()).unwrap_err();
        assert!(error.message.contains(expected), "{error}");
        assert!(!error.next.trim().is_empty(), "{error}");
    }
}

#[test]
fn setup_bins_name_a_listed_tool_a_relative_package_file_and_a_plain_name() {
    let mut text: Value = serde_json::from_str(RUST).unwrap();
    text["setup"] = json!({"tools":["vendor/check/bin/check"],"missing":["not found"],
        "fix":"Install the tools.","bins":[{"tool":"vendor/check/bin/check",
        "manifest":"vendor/check/package.json","name":"check"}]});
    let pack = parse("rust", &text.to_string()).unwrap();
    assert_eq!(pack.setup.unwrap().bins[0].name, "check");
    let typescript = builtin().unwrap().iter().find(|p| p.id == "typescript");
    let setup = typescript.unwrap().setup.as_ref().unwrap();
    assert_eq!(setup.bins.len(), 1);
    assert!(setup.tools.contains(&setup.bins[0].tool));
    // (field, bad value)
    for (field, value) in [
        ("tool", "vendor/other/bin/check"),
        ("manifest", "../check/package.json"),
        ("manifest", "vendor\\check\\package.json"),
        ("manifest", "/vendor/check/package.json"),
        ("name", "bin/check"),
    ] {
        let mut changed = text.clone();
        changed["setup"]["bins"][0][field] = json!(value);
        let error = parse("rust", &changed.to_string()).unwrap_err();
        assert!(error.message.contains("/setup/bins"), "{field}: {error}");
        assert!(!error.next.trim().is_empty(), "{error}");
    }
}

#[test]
fn static_check_covers_names_another_non_lint_check_of_the_pack() {
    let mut value: Value = serde_json::from_str(RUST).unwrap();
    value["staticChecks"] = json!([
        {"id":"check","command":"cargo check --offline --all-targets"},
        {"id":"clippy","command":"cargo clippy --offline --all-targets","covers":["rust/check"]},
        {"id":"format","command":"fmt --check","kind":"format"},
        {"id":"format-fix","command":"fmt --fix","kind":"format","covers":["rust/format"]}
    ]);
    let pack = parse("rust", &value.to_string()).unwrap();
    assert_eq!(pack.static_checks[1].covers, ["rust/check"]);
    assert_eq!(pack.static_checks[3].covers, ["rust/format"]);

    let invalid = [
        (
            "empty covers",
            json!([{"id":"check","command":"cargo check","covers":[]}]),
            "/staticChecks/check/covers",
            "",
        ),
        (
            "duplicate covers",
            json!([
                {"id":"check","command":"cargo check"},
                {"id":"clippy","command":"cargo clippy","covers":["rust/check","rust/check"]}
            ]),
            "/staticChecks/clippy/covers",
            "rust/check",
        ),
        (
            "unknown check id",
            json!([
                {"id":"check","command":"cargo check"},
                {"id":"clippy","command":"cargo clippy","covers":["rust/missing"]}
            ]),
            "/staticChecks/clippy/covers",
            "rust/missing",
        ),
        (
            "check of another pack",
            json!([
                {"id":"check","command":"cargo check"},
                {"id":"clippy","command":"cargo clippy","covers":["typescript/typecheck"]}
            ]),
            "/staticChecks/clippy/covers",
            "typescript/typecheck",
        ),
        (
            "key without a pack",
            json!([
                {"id":"check","command":"cargo check"},
                {"id":"clippy","command":"cargo clippy","covers":["check"]}
            ]),
            "/staticChecks/clippy/covers",
            "`check`",
        ),
        (
            "self cover",
            json!([{"id":"check","command":"cargo check","covers":["rust/check"]}]),
            "/staticChecks/check/covers",
            "rust/check",
        ),
        (
            "lint check covered",
            json!([
                {"id":"check","command":"cargo check"},
                {"id":"lint","lint":"lint.json"},
                {"id":"clippy","command":"cargo clippy","covers":["rust/lint"]}
            ]),
            "/staticChecks/clippy/covers",
            "rust/lint",
        ),
        (
            "format check covers a non-format check",
            json!([
                {"id":"fmt","command":"fmt","kind":"format","covers":["rust/check"]},
                {"id":"check","command":"cargo check"}
            ]),
            "/staticChecks/fmt/covers",
            "rust/check",
        ),
        (
            "non-format check covers a format check",
            json!([
                {"id":"fmt","command":"fmt","kind":"format"},
                {"id":"check","command":"cargo check","covers":["rust/fmt"]}
            ]),
            "/staticChecks/check/covers",
            "rust/fmt",
        ),
        (
            "cover cycle",
            json!([
                {"id":"a","command":"a","covers":["rust/b"]},
                {"id":"b","command":"b","covers":["rust/a"]}
            ]),
            "/staticChecks/b/covers",
            "rust/a",
        ),
    ];
    for (row, checks, field, entry) in invalid {
        let mut changed = value.clone();
        changed["staticChecks"] = checks;
        let error = parse("rust", &changed.to_string()).unwrap_err();
        assert!(error.message.contains(field), "{row}: {error}");
        if !entry.is_empty() {
            assert!(error.message.contains(entry), "{row}: {error}");
        }
        assert!(!error.next.trim().is_empty(), "{row}: {error}");
    }
}

#[test]
fn static_check_compiles_like_lists_plain_command_words() {
    let mut value: Value = serde_json::from_str(RUST).unwrap();
    value["staticChecks"] = json!([{
        "id":"check",
        "command":"cargo check",
        "compilesLike":[["cargo","check"],["cargo","clippy"],["cargo","build"],["tool-1","a.b/c"]]
    }]);
    let pack = parse("rust", &value.to_string()).unwrap();
    assert_eq!(
        pack.static_checks[0].compiles_like,
        [
            vec!["cargo", "check"],
            vec!["cargo", "clippy"],
            vec!["cargo", "build"],
            vec!["tool-1", "a.b/c"]
        ]
    );
    for (row, compiles, word) in [
        ("empty list", json!([]), ""),
        ("empty word list", json!([[]]), ""),
        ("empty word", json!([["cargo", ""]]), ""),
        (
            "whitespace in word",
            json!([["cargo check"]]),
            "cargo check",
        ),
        ("invalid character", json!([["cargo", "a$b"]]), "a$b"),
    ] {
        let mut changed = value.clone();
        changed["staticChecks"][0]["compilesLike"] = compiles;
        let error = parse("rust", &changed.to_string()).unwrap_err();
        assert!(
            error.message.contains("/staticChecks/check/compilesLike"),
            "{row}: {error}"
        );
        if !word.is_empty() {
            assert!(error.message.contains(word), "{row}: {error}");
        }
        assert!(!error.next.trim().is_empty(), "{row}: {error}");
    }
}

#[test]
fn copies_names_env_variables_and_kept_folders() {
    let mut value: Value = serde_json::from_str(RUST).unwrap();
    value["copies"] = json!({
        "env":[{"name":"BUILD_DIR","value":"{build}/out"},{"name":"_FLAG","value":"1"}],
        "keep":[
            {"dir":".cache","nextTo":["package.json"]},
            {"dir":"deps/build","nextTo":["Cargo.toml","package.json"]}
        ]
    });
    let pack = parse("rust", &value.to_string()).unwrap();
    assert_eq!(pack.copies.env.len(), 2);
    assert_eq!(pack.copies.env[0].name, "BUILD_DIR");
    assert_eq!(pack.copies.env[0].value, "{build}/out");
    assert_eq!(pack.copies.env[1].name, "_FLAG");
    assert_eq!(pack.copies.keep.len(), 2);
    assert_eq!(pack.copies.keep[0].dir, ".cache");
    assert_eq!(pack.copies.keep[0].next_to, ["package.json"]);
    assert_eq!(pack.copies.keep[1].dir, "deps/build");
    assert_eq!(pack.copies.keep[1].next_to, ["Cargo.toml", "package.json"]);

    let mut absent: Value = serde_json::from_str(RUST).unwrap();
    absent.as_object_mut().unwrap().remove("copies");
    let pack = parse("rust", &absent.to_string()).unwrap();
    assert!(pack.copies.env.is_empty());
    assert!(pack.copies.keep.is_empty());

    value["copies"] = json!({"env":[],"keep":[]});
    assert!(parse("rust", &value.to_string()).is_ok());

    for (row, copies, field) in [
        (
            "env name starts with a digit",
            json!({"env":[{"name":"1BAD","value":"1"}]}),
            "/copies/env/0/name",
        ),
        (
            "env name with a hyphen",
            json!({"env":[{"name":"BAD-NAME","value":"1"}]}),
            "/copies/env/0/name",
        ),
        (
            "empty env value",
            json!({"env":[{"name":"BUILD_DIR","value":""}]}),
            "/copies/env/0/value",
        ),
        (
            "env value with a newline",
            json!({"env":[{"name":"BUILD_DIR","value":"a\nb"}]}),
            "/copies/env/0/value",
        ),
        (
            "unknown copies field",
            json!({"other":true}),
            "/copies/other",
        ),
        (
            "unknown env field",
            json!({"env":[{"name":"BUILD_DIR","value":"1","other":true}]}),
            "/copies/env/0/other",
        ),
        (
            "keep dir with a parent part",
            json!({"keep":[{"dir":"../x","nextTo":["package.json"]}]}),
            "/copies/keep/0/dir",
        ),
        (
            "keep dir is absolute",
            json!({"keep":[{"dir":"/x","nextTo":["package.json"]}]}),
            "/copies/keep/0/dir",
        ),
        (
            "keep dir with a backslash",
            json!({"keep":[{"dir":"a\\b","nextTo":["package.json"]}]}),
            "/copies/keep/0/dir",
        ),
        (
            "keep dir with an empty part",
            json!({"keep":[{"dir":"a//b","nextTo":["package.json"]}]}),
            "/copies/keep/0/dir",
        ),
        (
            "empty nextTo",
            json!({"keep":[{"dir":".cache","nextTo":[]}]}),
            "/copies/keep/0/nextTo",
        ),
        (
            "nextTo with a slash",
            json!({"keep":[{"dir":".cache","nextTo":["a/package.json"]}]}),
            "/copies/keep/0/nextTo",
        ),
        (
            "nextTo with two dots",
            json!({"keep":[{"dir":".cache","nextTo":[".."]}]}),
            "/copies/keep/0/nextTo",
        ),
        (
            "unknown keep field",
            json!({"keep":[{"dir":".cache","nextTo":["package.json"],"other":true}]}),
            "/copies/keep/0/other",
        ),
    ] {
        let mut changed = value.clone();
        changed["copies"] = copies;
        let error = parse("rust", &changed.to_string()).unwrap_err();
        assert!(error.message.contains(field), "{row}: {error}");
        assert!(!error.next.trim().is_empty(), "{row}: {error}");
    }
}

#[test]
fn go_manifest_fields_for_imports_results_and_version_probes_are_checked() {
    assert!(parse("go", GO).is_ok());
    // Each row: the field to set, its value and the text that the error names.
    let rows: [(&str, Value, &str); 12] = [
        (
            "/test/imports/manifest",
            json!("sub/go.mod"),
            "/test/imports",
        ),
        (
            "/test/imports/words",
            json!(["-go", "test"]),
            "/test/imports",
        ),
        ("/test/imports/all", json!("{files}"), "/test/imports"),
        ("/test/imports/keep", json!(["race"]), "/test/imports"),
        (
            "/test/imports/buildFiles",
            json!(["/go.mod"]),
            "/test/imports",
        ),
        // The go-json form holds no `{results}`; any other format holds it once.
        (
            "/test/runners/forms/0/args",
            json!(["-json", "{results}"]),
            "/test/runners",
        ),
        (
            "/test/runners/forms/0/results",
            json!("jest-json"),
            "/test/runners",
        ),
        (
            "/versionChecks/0/minimumMinor",
            json!("21"),
            "/versionChecks",
        ),
        // A folder option is one option that takes its folder as the next word or after `=`.
        (
            "/test/runners/forms/0/folderOption",
            json!("C"),
            "folderOption",
        ),
        (
            "/test/runners/forms/0/folderOption",
            json!("-C={dir}"),
            "folderOption",
        ),
        (
            "/test/runners/forms/0/folderOption",
            json!("--"),
            "folderOption",
        ),
        (
            "/test/runners/forms/0/words",
            json!(["go"]),
            "/test/runners",
        ),
    ];
    for (pointer, value, names) in rows {
        let mut changed: Value = serde_json::from_str(GO).unwrap();
        *changed.pointer_mut(pointer).unwrap() = value;
        let error = parse("go", &changed.to_string()).unwrap_err();
        assert!(error.message.contains(names), "{pointer}: {error}");
    }
}
