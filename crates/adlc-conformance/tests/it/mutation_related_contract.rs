use adlc_conformance::vectors;
use serde_json::{Value, json};
use std::fs;

#[test]
fn scoped_related_contract_matches_typescript_pack() {
    let root = vectors::repo_root();
    let contract = fs::read_to_string(root.join("docs/contract.md")).unwrap();
    let pack: Value =
        serde_json::from_slice(&fs::read(root.join("packs/typescript/pack.json")).unwrap())
            .unwrap();
    for prefix in [
        json!(["pnpm", "--dir", "{dir}", "exec"]),
        json!(["pnpm", "--dir", "{dir}", "exec", "--"]),
        json!(["pnpm", "-C", "{dir}", "exec"]),
        json!(["pnpm", "-C", "{dir}", "exec", "--"]),
    ] {
        assert!(
            pack["mutation"]["relatedPrefixes"]
                .as_array()
                .unwrap()
                .contains(&prefix),
            "{prefix}"
        );
    }
    for prefix in [
        json!(["yarn", "--cwd", "{dir}", "exec"]),
        json!(["yarn", "--cwd", "{dir}", "exec", "--"]),
    ] {
        assert!(
            !pack["mutation"]["relatedPrefixes"]
                .as_array()
                .unwrap()
                .contains(&prefix),
            "{prefix}"
        );
    }
    for text in [
        "pnpm --dir <dir> exec",
        "pnpm -C <dir> exec",
        "On Windows, the folder check always fails, so scoped forms run the selected command.",
        "file path relative to `<dir>`",
        "symbolic link",
        "mutant runs the selected command",
        "`{dir}` once",
    ] {
        assert!(contract.contains(text), "contract must describe {text}");
    }
}

#[test]
fn recheck_contract_matches_typescript_pack() {
    let root = vectors::repo_root();
    let contract = fs::read_to_string(root.join("docs/contract.md")).unwrap();
    let pack: Value =
        serde_json::from_slice(&fs::read(root.join("packs/typescript/pack.json")).unwrap())
            .unwrap();
    let vitest = pack["mutation"]["related"]
        .as_array()
        .unwrap()
        .iter()
        .find(|form| form["endsWith"] == json!(["vitest", "run"]))
        .unwrap();
    // Both the related run and the recheck force file isolation, so a file's result alone is
    // its result inside the related run.
    assert_eq!(
        vitest["args"],
        json!(["related", "{file}", "--run", "--bail=1", "--isolate"])
    );
    assert_eq!(
        vitest["recheck"],
        json!({"args":["run","{file}","--isolate"],"project":["--project","{project}"]})
    );
    for form in pack["mutation"]["related"].as_array().unwrap() {
        if form["endsWith"] != json!(["vitest", "run"]) {
            assert!(form.get("recheck").is_none(), "{form}");
        }
    }
    for text in [
        "`vitest related <file> --run --bail=1 --isolate`",
        "`vitest run <file> --isolate`",
        "#### Mutation: rechecking earlier kills",
        "`lineSha256`",
        "A match must be unique in both results.",
        "lists exactly\n  the killing file",
        "at most a quarter of\nthe time left",
        "the mutant stays\n`pending`",
        "A recheck never makes a survivor",
        "| `rechecked` |",
        "| `new` |",
        "`mutation.related[].recheck`",
        "`recheck` for a kill by the killing file\nalone, `related` or `selected` for a full run",
        "A plan whose killing file no longer exists runs in full",
    ] {
        assert!(contract.contains(text), "contract must describe {text}");
    }
}

#[test]
fn script_related_contract_matches_typescript_pack() {
    let root = vectors::repo_root();
    let contract = fs::read_to_string(root.join("docs/contract.md")).unwrap();
    let pack: Value =
        serde_json::from_slice(&fs::read(root.join("packs/typescript/pack.json")).unwrap())
            .unwrap();
    let related = pack["mutation"]["related"].as_array().unwrap();
    let options = |ends_with: Value| {
        related
            .iter()
            .find(|form| form["endsWith"] == ends_with)
            .unwrap()["scriptOptions"]
            .clone()
    };
    assert_eq!(
        options(json!(["vitest", "run"])),
        json!(["--passWithNoTests", "--silent", "--no-color"])
    );
    assert_eq!(
        options(json!(["jest"])),
        json!(["--passWithNoTests", "--silent", "--ci", "--colors"])
    );
    // Each `exec` form that the core writes must be a related prefix of the pack.
    for prefix in [
        json!(["npm", "exec", "--no", "--"]),
        json!(["npm", "-w", "{dir}", "exec", "--no", "--"]),
        json!(["pnpm", "exec"]),
        json!(["pnpm", "--dir", "{dir}", "exec"]),
        json!(["yarn", "exec", "--"]),
        json!(["yarn", "workspace", "{workspace}", "exec", "--", "--"]),
        json!(["yarn", "workspace", "{workspace}", "exec"]),
        json!(["bunx", "--no-install"]),
    ] {
        assert!(
            pack["mutation"]["relatedPrefixes"]
                .as_array()
                .unwrap()
                .contains(&prefix),
            "{prefix}"
        );
    }
    for text in [
        "| `vitest run` | `--passWithNoTests`, `--silent`, `--no-color` |",
        "| `jest` | `--passWithNoTests`, `--silent`, `--ci`, `--colors` |",
        "The script's text is the same at the run base and in the working tree.",
        "The text holds only plain words and sets no variables.",
        "`npm test -- --findRelatedTests <file> --bail`",
        "`npm exec --no --`, `npm -w <dir> exec --no --`, `pnpm exec`, `pnpm --dir <dir> exec`,",
        "`yarn exec --` or `bunx --no-install`",
        "`--no` and `--no-install` stop npm and bun from fetching a runner that the project lacks.",
        "The script must have no `pre` or `post` script, because `exec` leaves it out.",
        "yarn and bun have no `exec` form for another folder, and npm has one only for a workspace.",
        "| `npm -w <dir> exec --no --` |",
        "| `pnpm --dir <folder> exec` |",
        "The core uses the folder only when the match is certain.",
        "The value matches no package or more than one.",
        "A pnpm filter is a selector, not a plain name or `./<dir>`",
        "The command runs the script in more than one package or in the root",
        "A workspace pattern uses negation",
        "The mutated file is outside the selected folder.",
        "`mutation.related[].scriptOptions`",
        "the `exec` form is `yarn workspace <name> exec -- --` with Yarn 1",
        "and `yarn workspace <name> exec` with Yarn 2 or later.",
        "| `yarn workspace <name> <script>`, `yarn workspace <name> run <script>` |",
        "| `yarn workspace <name> exec -- --` for Yarn 1, `yarn workspace <name> exec` for Yarn 2 or later |",
        "the core uses a yarn form only when it is certain",
        "The root `package.json` `packageManager` field is `yarn@<major>.<rest>`",
        "Yarn 1 takes the first `--` after `exec` itself, so its `exec` form has two.",
        "Yarn 2 or later needs none.",
        "as `yarn workspaces foreach` or `yarn workspaces run`.",
        "The Yarn major version is not certain.",
        "`{workspace}` once instead, as the third word right after `workspace`",
    ] {
        assert!(contract.contains(text), "contract must describe {text}");
    }
}

#[test]
fn rust_related_contract_matches_the_rust_pack() {
    let root = vectors::repo_root();
    let contract = fs::read_to_string(root.join("docs/contract.md")).unwrap();
    let pack: Value =
        serde_json::from_slice(&fs::read(root.join("packs/rust/pack.json")).unwrap()).unwrap();
    let cargo = pack["mutation"]["related"]
        .as_array()
        .unwrap()
        .iter()
        .find(|form| form["endsWith"] == json!(["cargo", "test"]))
        .unwrap();
    assert_eq!(cargo["args"], json!(["test", "-p", "{package}"]));
    assert_eq!(
        cargo["options"],
        json!({"keep":["--offline","--locked","--frozen"],"select":["-p","--package"],"selectAll":["--workspace"]})
    );
    assert_eq!(
        cargo["dependents"],
        json!({
            "roots":["tree","-q","--depth","0","--prefix","none","-f","{p}"],
            "args":["tree","-q","-i","{package}","-e","normal,build,dev","--prefix","none","-f","{p}"],
            "each":["-p","{package}"]
        })
    );
    for text in [
        "| `--offline`, `--locked`, `--frozen` | The related command and its checks keep them, at the end. |",
        "| `-p <name>`, `--package <name>` |",
        "| `--workspace` | It picks every package of the workspace. |",
        "| Tested packages | `cargo tree -q --depth 0 --prefix none -f '{p}'` |",
        "| Dependents | `cargo tree -q -i <package> -e normal,build,dev --prefix none -f '{p}'` |",
        "The dependency\ncan be normal, build or dev, and direct or through other packages.",
        "So the related command leaves out no test that links it.",
        "A related run is a subset of the selected command's tests, so a mutant it does not kill is `survived`.",
        "Estimated time left: about <M> min for <N> pending mutants",
    ] {
        assert!(contract.contains(text), "contract must describe {text}");
    }
}

#[test]
fn stop_at_contract_matches_the_rust_pack() {
    let root = vectors::repo_root();
    let contract = fs::read_to_string(root.join("docs/contract.md")).unwrap();
    let pack: Value =
        serde_json::from_slice(&fs::read(root.join("packs/rust/pack.json")).unwrap()).unwrap();
    assert_eq!(
        pack["mutation"]["stopAt"],
        json!({"prefix":"test ","suffix":" ... FAILED","passed":" ... ok","alone":["--","--exact","{test}"]})
    );
    for text in [
        "| `alone` | `-- --exact {test}` |",
        "A baseline that prints a failed-test line keeps no names",
        "The\n  kill holds only when that run exits with a failure and prints the same line.",
        "A survivor prints no failed-test line, so it always runs every selected test.",
        "the time left is shorter than the longest finished time",
        "The first mutant of a call always starts.",
    ] {
        assert!(contract.contains(text), "contract must describe {text}");
    }
}

/// The plain-text literals of `related.rs` that name why a file has no related command. A
/// reason is a sentence: it starts with a lowercase letter and has at least four words.
fn reasons_in_source(source: &str) -> Vec<String> {
    let mut reasons = Vec::new();
    for line in source
        .lines()
        .filter(|line| !line.trim_start().starts_with("//"))
    {
        for (i, part) in line.split('"').enumerate() {
            let is_reason = i % 2 == 1
                && part.starts_with(|c: char| c.is_ascii_lowercase())
                && part.split(' ').count() >= 4
                && !part.contains(['{', '\\']);
            if is_reason {
                reasons.push(part.to_owned());
            }
        }
    }
    reasons
}

#[test]
fn related_unavailable_contract_names_every_reason() {
    let root = vectors::repo_root();
    let contract = fs::read_to_string(root.join("docs/contract.md")).unwrap();
    let start = contract.find("#### Mutation: related tests").unwrap();
    let end = start
        + contract[start..]
            .find("#### Mutation: switched build")
            .unwrap();
    // A line break in a sentence does not hide it.
    let section = contract[start..end]
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ");
    for text in [
        "`relatedUnavailable`",
        "`related unavailable: <reason>`",
        "the summary has no such line",
        "conformance/vectors/mutator/related-unavailable.jsonl",
        "related_unavailable_vectors_hold",
    ] {
        assert!(section.contains(text), "the section must name {text}");
    }
    // Each reason that the core can give is a row of the table, and each vector reason too.
    let source =
        fs::read_to_string(root.join("crates/adlc-packs/src/mutation/related.rs")).unwrap();
    let reasons = reasons_in_source(&source);
    assert!(reasons.len() >= 18, "{reasons:?}");
    let row = |reason: &str| {
        section.contains(&format!("| `{reason}` |"))
            || section.contains(&format!("| ``{reason}`` |"))
    };
    for reason in &reasons {
        assert!(row(reason), "the table must name `{reason}`");
    }
    let cases = vectors::load("mutator/related-unavailable.jsonl").unwrap();
    assert!(cases.iter().any(|case| case.value["expect"].is_null()));
    for case in &cases {
        if let Some(reason) = case.value["expect"].as_str() {
            assert!(reasons.iter().any(|r| r == reason), "{}", case.at());
        }
    }
}
