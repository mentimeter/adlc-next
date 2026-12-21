#![cfg(unix)]
//! The TypeScript pack's switched build (contract, "Mutation: switched build"): every mutant
//! is written once into a private copy, behind a switch, and each test file is a unit. A small
//! stand-in for the runner runs each test file in its own Node process and prints a report in
//! the runner's default form, so the switches run as real TypeScript.
use crate::support;

use adlc_packs::mutation::mutate_reply;
use serde_json::{Value, json};
use std::{collections::BTreeMap, fs, path::Path, sync::OnceLock};

const RELATED: &str = "node vitest related src/fees.ts --run --bail=1 --isolate";

/// The stand-in runner. `run <files>` runs those files, any other call runs every test file.
/// Each file runs in its own process with Node's type stripping, as an isolated runner does.
const RUNNER: &str = r#"const { spawnSync } = require("node:child_process");
const fs = require("node:fs");
const words = process.argv.slice(2).filter((word) => !word.startsWith("--"));
const files = words[0] === "run" && words.length > 1
  ? words.slice(1)
  : fs.readdirSync("tests").filter((name) => name.endsWith(".test.ts")).sort().map((name) => "tests/" + name);
const results = files.map((file) => {
  const ran = spawnSync(process.execPath, ["--experimental-strip-types", "--no-warnings", file], { stdio: ["ignore", "ignore", "pipe"] });
  return { file, ok: ran.status === 0 };
});
const failed = results.filter((result) => !result.ok);
const passed = results.length - failed.length;
const lines = ["", " RUN  v3.2.4 " + process.cwd(), ""];
for (const { file, ok } of results) {
  lines.push(ok ? " ✓ " + file + " (1 test) 1ms" : " ❯ " + file + " (1 test | 1 failed) 1ms");
}
if (failed.length > 0) {
  lines.push("", "⎯⎯⎯ Failed Tests " + failed.length + " ⎯⎯⎯", "");
  failed.forEach(({ file }, index) => {
    lines.push(" FAIL  " + file + " > checks", "AssertionError: the checks failed", "", "⎯⎯⎯[" + (index + 1) + "/" + failed.length + "]⎯", "");
  });
}
const counts = (failed.length > 0 ? failed.length + " failed | " : "") + passed + " passed (" + results.length + ")";
lines.push("", " Test Files  " + counts, "      Tests  " + counts, "");
console.log(lines.join("\n"));
process.exit(failed.length > 0 ? 1 : 0);
"#;

/// `fee` is checked by `tests/fees.test.ts`, and run without a check by `tests/weak.test.ts`.
/// No test runs `unused`. `label` is checked by `tests/fees.test.ts`. A mutant that returns
/// `undefined` or `0` where the function returns another type does not type-check behind its
/// switch.
const SOURCE: &str = "export function fee(amount: number): number {
  if (amount > 100) {
    return amount - 10;
  }
  return amount;
}

export function unused(x: number): number {
  return x * 2;
}

export function label(amount: number): string {
  return amount > 0 ? \"paid\" : \"free\";
}
";

const FEES: &str = "import assert from \"node:assert/strict\";
import { fee, label } from \"../src/fees.ts\";

assert.equal(fee(150), 140);
assert.equal(fee(100), 100);
assert.equal(fee(50), 50);
assert.equal(label(5), \"paid\");
assert.equal(label(0), \"free\");
";

const WEAK: &str = "import assert from \"node:assert/strict\";
import { fee } from \"../src/fees.ts\";

assert.ok(fee(200) > 0);
";

/// The ways the compiler is installed: as itself, or under a package alias that ships
/// only `bin/tsc6` and names it in the `bin` field.
const INSTALLS: [&str; 2] = ["tsc", "tsc6"];

fn repository(name: &str, install: &str) -> adlc_conformance::fixture::Scratch {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let scratch = adlc_conformance::fixture::Scratch::new(&root.join("target/tmp"), name).unwrap();
    let top = &scratch.path;
    for dir in ["src", "tests", "node_modules"] {
        fs::create_dir_all(top.join(dir)).unwrap();
    }
    fs::write(top.join("vitest"), RUNNER).unwrap();
    fs::write(top.join("src/fees.ts"), SOURCE).unwrap();
    fs::write(top.join("tests/fees.test.ts"), FEES).unwrap();
    fs::write(top.join("tests/weak.test.ts"), WEAK).unwrap();
    fs::write(
        top.join("package.json"),
        "{ \"name\": \"switched-fixture\", \"private\": true }\n",
    )
    .unwrap();
    fs::write(
        top.join("tsconfig.json"),
        r#"{ "compilerOptions": { "target": "ES2024", "module": "NodeNext", "strict": true, "noEmit": true, "allowImportingTsExtensions": true, "types": ["node"] }, "include": ["src/**/*.ts", "tests/**/*.ts"] }
"#,
    )
    .unwrap();
    // The installed tools of the fixture repository, as an installed folder of this one.
    let installed = support::typescript_repo()
        .join("node_modules")
        .canonicalize()
        .unwrap();
    std::os::unix::fs::symlink(installed.join("@types"), top.join("node_modules/@types")).unwrap();
    if install == "tsc6" {
        let package = top.join("node_modules/typescript");
        fs::create_dir_all(package.join("bin")).unwrap();
        fs::write(
            package.join("package.json"),
            "{\"name\":\"@example/typescript6\",\"version\":\"6.0.2\",\"bin\":{\"tsc6\":\"bin/tsc6\"}}\n",
        )
        .unwrap();
        let compiler = installed.join("typescript/lib/tsc.js");
        fs::write(
            package.join("bin/tsc6"),
            format!("require({:?});\n", compiler.to_str().unwrap()),
        )
        .unwrap();
    } else {
        std::os::unix::fs::symlink(
            installed.join("typescript"),
            top.join("node_modules/typescript"),
        )
        .unwrap();
    }
    fs::write(top.join(".gitignore"), "node_modules\n").unwrap();
    adlc_conformance::test_env::init_repo(top);
    scratch
}

/// One run of the switched path for each install, shared by the tests.
fn results() -> Option<&'static [(&'static str, Value)]> {
    static RESULTS: OnceLock<Option<Vec<(&'static str, Value)>>> = OnceLock::new();
    RESULTS
        .get_or_init(|| {
            if !support::needs_node("mutation_switched_typescript", true) {
                return None;
            }
            let run = |name: &str, install: &str, switched: bool| {
                let scratch = repository(name, install);
                let result = mutate_reply(&json!({
                    "repo": scratch.path, "pack": "typescript", "testCommand": "node vitest run",
                    "switched": switched, "changed": [{"file": "src/fees.ts", "lines": null}],
                }));
                assert!(result["mutants"].is_array(), "{result}");
                // The switched path never writes the source.
                assert_eq!(
                    fs::read_to_string(scratch.path.join("src/fees.ts")).unwrap(),
                    SOURCE
                );
                result
            };
            Some(
                INSTALLS
                    .iter()
                    .map(|install| (*install, run(&format!("switched-{install}"), install, true)))
                    .collect(),
            )
        })
        .as_deref()
}

fn by_id(result: &Value) -> BTreeMap<&str, &Value> {
    result["mutants"]
        .as_array()
        .unwrap()
        .iter()
        .map(|mutant| (mutant["id"].as_str().unwrap(), mutant))
        .collect()
}

#[test]
fn typescript_mutants_are_written_once_and_decided_by_the_test_files_that_reach_them() {
    let Some(results) = results() else {
        return;
    };
    for (install, result) in results {
        let record = &result["switched"];
        assert_eq!(record["status"], "ready", "{install}: {result}");
        assert_eq!(record["status"], "ready", "{result}");
        let saved = &record["commands"][RELATED];
        // Each test file of the runner's report is a unit, and the type check ran first.
        assert_eq!(
            saved["units"],
            json!([["tests/fees.test.ts"], ["tests/weak.test.ts"]])
        );
        assert_eq!(
            record["checked"],
            json!(["node node_modules/typescript/bin/tsc --noEmit"])
        );
        // The run that listed the files was the baseline of the whole command.
        assert_eq!(saved["baseline"]["wholeCommand"], true);
        assert_eq!(
            saved["baseline"]["passedTests"],
            json!(["tests/fees.test.ts", "tests/weak.test.ts"])
        );
        assert_eq!(saved["reach"]["complete"], true);
        let mutants = by_id(result);
        // A kill on the switched build names the failed test file.
        let killed = mutants["src/fees.ts:2:14:gt-to-gte"];
        assert_eq!(killed["outcome"], "killed", "{killed}");
        assert_eq!(killed["path"], "switch");
        assert_eq!(killed["killingFile"], json!({"file": "tests/fees.test.ts"}));
        assert_eq!(killed["reach"]["units"], 2);
        // The reach record names the command of every test file that reaches the mutant.
        assert_eq!(
            killed["reach"]["command"],
            "node vitest run tests/fees.test.ts tests/weak.test.ts --isolate"
        );
        // A mutant that only a weak test file reaches survives on the units that reach it.
        let survived = mutants["src/fees.ts:2:16:integer-plus-one"];
        assert_eq!(survived["outcome"], "survived", "{survived}");
        assert_eq!(survived["path"], "switch");
        // No test file reaches `unused`, so its mutant survives without a run.
        let unreached = mutants["src/fees.ts:9:12:multiply-to-add"];
        assert_eq!(unreached["outcome"], "survived", "{unreached}");
        assert_eq!(unreached["path"], "switch");
        assert_eq!(unreached["reach"], json!({"units": 0, "complete": true}));
    }
}

#[test]
fn typescript_mutant_that_does_not_type_check_behind_its_switch_runs_the_classic_way() {
    let Some(results) = results() else {
        return;
    };
    // The aliased compiler checks the types as the real one does.
    for (install, result) in results {
        let record = &result["switched"];
        let mutants = by_id(result);
        for id in [
            "src/fees.ts:3:12:return-undefined",
            "src/fees.ts:13:10:return-zero",
        ] {
            assert!(
                record["dropped"][id]
                    .as_str()
                    .is_some_and(|reason| reason.starts_with("does not compile behind a switch")),
                "{install} {id}: {record}"
            );
            assert!(record["numbers"].get(id).is_none(), "{install} {id}");
            assert_eq!(mutants[id]["path"], "classic", "{install} {id}");
        }
        // Only the switch that holds the error is dropped: its neighbour on the line keeps its own.
        assert!(record["numbers"]["src/fees.ts:3:19:subtract-to-add"].is_u64());
    }
}
