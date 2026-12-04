import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import test from "node:test";
import { PRODUCT_GIT_ALLOWED, findGitStarts, findLocalGitHelpers, findProductGitCalls } from "./test-git-starts.ts";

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

const findProduct = (files: Record<string, string>, allowed?: string[]) =>
  findProductGitCalls(new Map(Object.entries(files)), allowed);

test("a test module that commits through the product git helper is found", () => {
  // The shape of a unit test that ran the person's pre-commit hook: its fixture commit used the product helper.
  const source = [
    "pub fn product() {}",
    "#[cfg(test)]",
    "mod tests {",
    "    #[test]",
    "    fn recovery() {",
    '        let repo = crate::testutil::temp_repo("recover");',
    "        let top: &std::path::Path = &repo;",
    "        let commit = |message: &str| {",
    '            crate::git::git(top, &["commit", "-q", "--allow-empty", "-m", message]).unwrap();',
    "        };",
    '        commit("Base");',
    "    }",
    "}",
  ].join("\n");
  assert.deepEqual(findProduct({ "crates/adlc-core/src/reopen.rs": source }), [
    { path: "crates/adlc-core/src/reopen.rs", line: 9 },
  ]);
});

test("every spelling of the product git helper in test code is found", () => {
  const source = [
    "#[cfg(test)]",
    "mod tests {",
    '    fn a(top: &Path) { git::git(top, &["commit"]).unwrap(); }',
    "    fn b(top: &Path) { let git = |args: &[&str]| crate::git::git(top, args).unwrap(); }",
    "    fn c(top: &Path) { let run = crate :: git :: git; }",
    "    use crate::git::{Repo, git};",
    "    use crate::git::git as product;",
    "    fn d() { std::process::exit(0); }",
    "}",
  ].join("\n");
  assert.deepEqual(
    findProduct({ "crates/adlc-core/src/x.rs": source }).map((finding) => finding.line),
    [3, 4, 5, 6, 7],
  );
});

test("an integration test and a cfg(test) module file that name the product helper are found", () => {
  const files = {
    "crates/adlc-core/tests/repo.rs": 'fn f() { adlc_core::git::git(top, &["init"]); }\n',
    "crates/adlc-core/src/lib.rs": "#[cfg(test)]\nmod testutil;\n",
    "crates/adlc-core/src/testutil.rs": 'fn f() { crate::git::git(top, &["init"]); }\n',
  };
  assert.deepEqual(findProduct(files), [
    { path: "crates/adlc-core/src/testutil.rs", line: 1 },
    { path: "crates/adlc-core/tests/repo.rs", line: 1 },
  ]);
});

test("product code may use the product git helper", () => {
  const source = [
    "use crate::git::{self, Repo, git_input};",
    "use crate::git::git;",
    "pub fn base_line(top: &Path) {",
    '    match crate::git::git(top, &["status", "--porcelain"]) {}',
    '    let remote = git::git(top, &["remote"]);',
    "}",
    "#[cfg(not(test))]",
    'fn g(top: &Path) { crate::git::git(top, &["remote"]); }',
  ].join("\n");
  assert.deepEqual(findProduct({ "crates/adlc-core/src/base_tests.rs": source }), []);
});

test("the fixture helpers, strings, and comments are not the product git helper", () => {
  const source = [
    "#[cfg(test)]",
    "mod tests {",
    "    use crate::testutil::git;",
    "    use crate::git::{Repo, git_input};",
    "    use crate::git::fixtures::{Repo, git};",
    "    /// It has the shape of [`crate::git::git`], which runs the person's git.",
    "    // git::git(top, args) would read the global config.",
    "    /* crate::git::git */",
    '    const TEXT: &str = "crate::git::git";',
    '    fn f(top: &Path) { crate::testutil::git(top, &["init"]).unwrap(); git(top, &["add"]); }',
    "    fn g() { adlc_conformance::test_env::git(); git_quiet::git_status(); }",
    "}",
  ].join("\n");
  assert.deepEqual(findProduct({ "crates/adlc-core/src/x.rs": source }), []);
});

test("an allowed file may name the product git helper", () => {
  const files = { "crates/adlc-core/tests/git_helper.rs": 'fn f() { crate::git::git(top, &["init"]); }\n' };
  assert.equal(findProduct(files).length, 1);
  assert.deepEqual(findProduct(files, ["crates/adlc-core/tests/git_helper.rs"]), []);
});

test("no test file may name the product git helper today", () => {
  assert.deepEqual(PRODUCT_GIT_ALLOWED, []);
});

const findLocal = (files: Record<string, string>) => findLocalGitHelpers(new Map(Object.entries(files)));

test("a local helper function in a unit-test module that starts the isolating command is found", () => {
  const source = [
    "pub fn product() { adlc_conformance::test_env::git(); }",
    "#[cfg(test)]",
    "mod tests {",
    "    fn git(dir: &Path, args: &[&str]) {",
    "        let status = adlc_conformance::test_env::git()",
    "            .args(args)",
    "            .current_dir(dir)",
    "            .status()",
    "            .unwrap();",
    "        assert!(status.success());",
    "    }",
    "}",
  ].join("\n");
  assert.deepEqual(findLocal({ "crates/a/src/step.rs": source }), [{ path: "crates/a/src/step.rs", line: 5 }]);
});

test("a closure in a test function that starts the isolating command is found", () => {
  const source = [
    "#[cfg(test)]",
    "mod tests {",
    "    #[test]",
    "    fn block() {",
    "        let git = |args: &[&str]| {",
    "            adlc_conformance::test_env::git().args(args).output().unwrap()",
    "        };",
    "    }",
    "    #[test]",
    "    fn expression() {",
    "        let commit = move || test_env::git().arg(\"commit\").status().unwrap();",
    "        let all: Vec<_> = names.iter().map(|name| test_env::git().arg(name).output()).collect();",
    "    }",
    "}",
  ].join("\n");
  assert.deepEqual(
    findLocal({ "crates/a/src/step.rs": source }).map((finding) => finding.line),
    [6, 11, 12],
  );
});

test("a test function may start the isolating command directly", () => {
  const source = [
    "#[cfg(test)]",
    "mod tests {",
    "    #[cfg(unix)]",
    "    #[test]",
    "    fn exit_code() {",
    "        let out = adlc_conformance::test_env::git().args([\"diff\", \"--quiet\"]).output().unwrap();",
    "        assert!(ok || adlc_conformance::test_env::git().status().unwrap().success());",
    "        let git = |args: &[&str]| crate::testutil::git(top, args).unwrap();",
    "    }",
    "}",
  ].join("\n");
  assert.deepEqual(findLocal({ "crates/a/src/step.rs": source }), []);
});

test("a helper in a module file declared under cfg(test) is found", () => {
  const files = {
    "crates/a/src/lib.rs": "#[cfg(test)]\nmod lib_tests;\n",
    "crates/a/src/lib_tests.rs": "fn git() -> String { test_env::git().output(); }\n",
  };
  assert.deepEqual(findLocal(files), [{ path: "crates/a/src/lib_tests.rs", line: 1 }]);
});

test("an import or a function value of the isolating command in a unit-test module is found", () => {
  const source = [
    "#[cfg(test)]",
    "mod tests {",
    "    use adlc_conformance::test_env::git;",
    "    use adlc_conformance::test_env::{git, init_repo};",
    "    use adlc_conformance::test_env::git as raw;",
    "    use adlc_conformance::test_env::{git_in, git_in_with_input, skip};",
    "    use adlc_conformance::test_env::git_in as git;",
    "    fn f() { let start = test_env::git; }",
    "}",
  ].join("\n");
  assert.deepEqual(
    findLocal({ "crates/a/src/step.rs": source }).map((finding) => finding.line),
    [3, 4, 5, 8],
  );
});

test("integration tests, the shared helpers, product code, strings and comments are not local helpers", () => {
  const helper = "fn git() { test_env::git().output(); }\n";
  const unit = [
    "#[cfg(test)]",
    "mod tests {",
    "    // fn git() { test_env::git() }",
    "    const TEXT: &str = \"fn git() { test_env::git() }\";",
    "}",
  ].join("\n");
  const files = {
    "crates/a/tests/repo.rs": helper,
    "crates/a/tests/support/mod.rs": helper,
    "crates/adlc-conformance/src/test_env.rs": `#[cfg(test)]\nmod t { ${helper} }\n`,
    "crates/adlc-core/src/lib.rs": "#[cfg(test)]\nmod testutil;\n",
    "crates/adlc-core/src/testutil.rs": helper,
    "crates/a/src/product.rs": helper,
    "crates/a/src/unit.rs": unit,
  };
  assert.deepEqual(findLocal(files), []);
});

test("CI runs this check, and runs the test shards with a hostile global git config", () => {
  const ci = readFileSync(new URL("../workflows/ci.yml", import.meta.url), "utf8");
  assert.match(ci, /^ {8}run: node \.github\/scripts\/test-git-starts\.ts$/m);
  const hostile = ci.indexOf('GIT_CONFIG_GLOBAL=$(bash scripts/hostile-git-config.sh "$RUNNER_TEMP/hostile-git")');
  const nextest = ci.indexOf("run: cargo nextest run --locked --workspace --profile ci --partition");
  assert.ok(hostile !== -1 && nextest !== -1 && hostile < nextest, "the hostile config step must come before cargo nextest");
});
