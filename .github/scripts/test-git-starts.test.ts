import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import test from "node:test";
import { findGitStarts } from "./test-git-starts.ts";

const find = (files: Record<string, string>) => findGitStarts(new Map(Object.entries(files)));

test("an integration test that starts git directly is found", () => {
  assert.deepEqual(find({ "crates/a/tests/repo.rs": 'fn f() {\n    Command::new("git");\n}\n' }), [
    { path: "crates/a/tests/repo.rs", line: 2 },
  ]);
});

test("a git start split over lines and a full path are found", () => {
  assert.deepEqual(find({ "crates/a/tests/repo.rs": 'std::process::Command::new(\n    "git"\n);\n' }), [
    { path: "crates/a/tests/repo.rs", line: 1 },
  ]);
});

test("production code may start git", () => {
  assert.deepEqual(find({ "crates/a/src/lib.rs": 'pub fn f() {\n    Command::new("git");\n}\n' }), []);
});

test("a cfg(test) module in a source file is test code, and the code after it is not", () => {
  const source = [
    'fn before() { Command::new("git"); }',
    "#[cfg(test)]",
    "mod tests {",
    '    const BRACE: &str = "}";',
    "    const CHAR: char = '}';",
    '    const RAW: &str = r#"}"}"#;',
    "    // }",
    "    /* } */",
    "    fn f<'a>(x: &'a str) {",
    '        Command::new("git");',
    "    }",
    "}",
    'fn after() { Command::new("git"); }',
  ].join("\n");
  assert.deepEqual(find({ "crates/a/src/lib.rs": source }), [{ path: "crates/a/src/lib.rs", line: 10 }]);
});

test("a test-only function and an all(test, unix) module are test code", () => {
  const source = [
    "#[cfg(test)]",
    "#[allow(dead_code)]",
    'fn helper() { Command::new("git"); }',
    "#[cfg(all(test, unix))]",
    'mod unix { fn f() { Command::new("git"); } }',
  ].join("\n");
  assert.deepEqual(find({ "crates/a/src/lib.rs": source }), [
    { path: "crates/a/src/lib.rs", line: 3 },
    { path: "crates/a/src/lib.rs", line: 5 },
  ]);
});

test("a not(test) item is production code", () => {
  const source = '#[cfg(not(test))]\nfn f() { Command::new("git"); }\n';
  assert.deepEqual(find({ "crates/a/src/lib.rs": source }), []);
});

test("a module file declared under cfg(test) is test code, with its child modules", () => {
  const files = {
    "crates/a/src/lib.rs": "#[cfg(test)]\nmod lib_tests;\nmod step;\n",
    "crates/a/src/lib_tests.rs": 'fn f() { Command::new("git"); }\n',
    "crates/a/src/step.rs": "#[cfg(test)]\nmod tests;\n",
    "crates/a/src/step/tests.rs": 'fn f() { Command::new("git"); }\n',
    "crates/a/src/step/tests/deep.rs": 'fn f() { Command::new("git"); }\n',
    "crates/a/src/other.rs": 'fn f() { Command::new("git"); }\n',
  };
  assert.deepEqual(
    find(files).map((finding) => finding.path),
    ["crates/a/src/lib_tests.rs", "crates/a/src/step/tests.rs", "crates/a/src/step/tests/deep.rs"],
  );
});

test("a module file named with a path attribute is test code", () => {
  const files = {
    "crates/a/src/x/mod.rs": '#[cfg(test)]\n#[path = "../shared_tests.rs"]\nmod shared;\n',
    "crates/a/src/shared_tests.rs": 'fn f() { Command::new("git"); }\n',
  };
  assert.deepEqual(find(files), [{ path: "crates/a/src/shared_tests.rs", line: 1 }]);
});

test("the isolating helper may start git", () => {
  const source = '#[cfg(test)]\nmod t { fn f() { Command::new("git"); } }\npub fn git() { Command::new("git"); }\n';
  assert.deepEqual(find({ "crates/adlc-conformance/src/test_env.rs": source }), []);
});

test("the helper call is not a direct git start", () => {
  assert.deepEqual(find({ "crates/a/tests/repo.rs": "adlc_conformance::test_env::git().arg(\"init\");\n" }), []);
});

test("CI runs this check, and runs the test shards with a hostile global git config", () => {
  const ci = readFileSync(new URL("../workflows/ci.yml", import.meta.url), "utf8");
  assert.match(ci, /^ {8}run: node \.github\/scripts\/test-git-starts\.ts$/m);
  const hostile = ci.indexOf('GIT_CONFIG_GLOBAL=$(bash scripts/hostile-git-config.sh "$RUNNER_TEMP/hostile-git")');
  const nextest = ci.indexOf("run: cargo nextest run --locked --workspace --profile ci --partition");
  assert.ok(hostile !== -1 && nextest !== -1 && hostile < nextest, "the hostile config step must come before cargo nextest");
});
