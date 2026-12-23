use adlc_conformance::vectors;
use serde_json::{Value, json};
use std::fs;

#[test]
fn scoped_related_contract_matches_typescript_pack() {
    let root = vectors::repo_root();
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
}

#[test]
fn recheck_contract_matches_typescript_pack() {
    let root = vectors::repo_root();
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
}

#[test]
fn script_related_contract_matches_typescript_pack() {
    let root = vectors::repo_root();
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
}

#[test]
fn rust_related_contract_matches_the_rust_pack() {
    let root = vectors::repo_root();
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
            "each":["-p","{package}"],
            "programPaths":["src/main.rs","src/bin","examples"],
            "programTables":["[[bin]]","[[example]]"],
            "programStarts":["CARGO_BIN_EXE_"],
            "buildFiles":[
                "**/Cargo.toml","**/Cargo.lock","**/rust-toolchain","**/rust-toolchain.toml",
                "**/.cargo/**"
            ]
        })
    );
}

#[test]
fn stop_at_contract_matches_the_rust_pack() {
    let root = vectors::repo_root();
    let pack: Value =
        serde_json::from_slice(&fs::read(root.join("packs/rust/pack.json")).unwrap()).unwrap();
    assert_eq!(
        pack["mutation"]["stopAt"],
        json!({"prefix":"test ","suffix":" ... FAILED","passed":" ... ok","alone":["--","--exact","{test}"]})
    );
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
