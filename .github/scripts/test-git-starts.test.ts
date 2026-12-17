import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import test from "node:test";
import { existsSync, readFileSync as read } from "node:fs";
import {
  PRODUCT_GIT_ALLOWED,
  PROGRAM_ALLOWED,
  findGitStarts,
  findLocalGitHelpers,
  findProductGitCalls,
  findUncheckedPrograms,
} from "./test-git-starts.ts";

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

test("git started by its exe name, a path, a raw string, or a renamed Command is found", () => {
  const source = [
    "use std::process::Command as Cmd;",
    "fn f() {",
    '    Command::new("git.exe");',
    '    Command::new("/usr/bin/git");',
    '    Command::new(r"C:\\Program Files\\Git\\cmd\\git.exe");',
    '    Command::new(r#"git"#);',
    '    Cmd::new("git");',
    '    Command::new("gitk");',
    '    Command::new("/usr/bin/git-lfs");',
    "}",
  ].join("\n");
  assert.deepEqual(
    find({ "crates/a/tests/repo.rs": source }).map((finding) => finding.line),
    [3, 4, 5, 6, 7],
  );
});

test("a shell that runs git is found, and a shell that only looks git up is not", () => {
  const source = [
    "fn f() {",
    '    Command::new("sh").args(["-c", "git init && git commit -m x"]).status();',
    '    Command::new("bash").arg("-c").arg("cd repo; git add .").status();',
    '    Command::new("cmd").args(["/C", "git status"]).status();',
    '    Command::new("sh").args(["-c", "command -v git"]).output();',
    '    Command::new("sh").args(["-c", "echo legit"]).output();',
    "}",
  ].join("\n");
  assert.deepEqual(
    find({ "crates/a/tests/repo.rs": source }).map((finding) => finding.line),
    [2, 3, 4],
  );
});

test("a test function outside a cfg(test) item, and benches and examples, are test code", () => {
  const files = {
    "crates/a/src/lib.rs": 'pub fn product() { Command::new("git"); }\n#[test]\nfn t() { Command::new("git"); }\n',
    "crates/a/benches/speed.rs": 'fn f() { Command::new("git"); }\n',
    "crates/a/examples/demo.rs": 'fn f() { Command::new("git"); }\n',
  };
  assert.deepEqual(find(files), [
    { path: "crates/a/benches/speed.rs", line: 1 },
    { path: "crates/a/examples/demo.rs", line: 1 },
    { path: "crates/a/src/lib.rs", line: 3 },
  ]);
});

const findUnchecked = (files: Record<string, string>, allowed?: { path: string; program: string }[]) =>
  findUncheckedPrograms(new Map(Object.entries(files)), allowed);

test("a test start of a program in a constant, a variable or an owned string is found", () => {
  const source = [
    'const GIT: &str = "git";',
    "fn f(program: &Path) {",
    "    Command::new(GIT);",
    "    Command::new(program);",
    '    Command::new(String::from("git"));',
    '    Command::new("git".to_string());',
    '    Command::new(format!("{}", "git"));',
    "}",
  ].join("\n");
  assert.deepEqual(
    findUnchecked({ "crates/a/tests/repo.rs": source }).map((finding) => finding.line),
    [3, 4, 5, 6, 7],
  );
});

test("the test binary, a cargo-built binary, an allowed start, and product code are not unchecked", () => {
  const test = [
    "fn f(script: &Path) {",
    "    Command::new(std::env::current_exe().unwrap());",
    '    Command::new(env!("CARGO_BIN_EXE_adlc-next"));',
    "    Command::new(support::BIN);",
    "    Command::new(BIN);",
    "    Command::new(script);",
    '    Command::new("node");',
    "}",
  ].join("\n");
  const files = {
    "crates/a/tests/repo.rs": test,
    "crates/a/src/lib.rs": "pub fn f(program: &Path) { Command::new(program); }\n",
  };
  assert.deepEqual(findUnchecked(files, [{ path: "crates/a/tests/repo.rs", program: "script" }]), []);
  assert.deepEqual(findUnchecked(files, []), [{ path: "crates/a/tests/repo.rs", line: 6 }]);
});

test("each allowed program start names a reason, and is still in its file", () => {
  for (const { path, program, reason } of PROGRAM_ALLOWED) {
    assert.ok(reason.length > 0, `${path} ${program}`);
    const file = new URL(`../../${path}`, import.meta.url);
    assert.ok(existsSync(file), path);
    assert.ok(read(file, "utf8").replace(/\s+/g, "").includes(`::new(${program})`), `${path} ${program}`);
  }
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
    "    use crate::git::{Repo, discover};",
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

test("the sibling product helpers for input and read are found in test code", () => {
  const source = [
    "#[cfg(test)]",
    "mod tests {",
    '    fn a(top: &Path) { crate::git::git_input(top, &["hash-object", "--stdin"], b"x").unwrap(); }',
    '    fn b(top: &Path) { crate::git::git_read(top, &["rev-parse", "HEAD"]).unwrap(); }',
    "    use crate::git::{Repo, git_read_raw};",
    "}",
  ].join("\n");
  assert.deepEqual(
    findProduct({ "crates/adlc-core/src/x.rs": source }).map((finding) => finding.line),
    [3, 4, 5],
  );
});

test("a product helper through a renamed module import is found", () => {
  const source = [
    "#[cfg(test)]",
    "mod tests {",
    "    use crate::git as g;",
    '    fn a(top: &Path) { g::git(top, &["init"]).unwrap(); }',
    '    fn b(top: &Path) { g::discover(top).unwrap(); }',
    "}",
  ].join("\n");
  assert.deepEqual(findProduct({ "crates/adlc-core/src/x.rs": source }), [
    { path: "crates/adlc-core/src/x.rs", line: 4 },
  ]);
});

test("a bare call of a product helper that a test module takes from its parent is found", () => {
  const parent = [
    "use crate::git::{Repo, git, git_input};",
    'pub fn product(top: &Path) { git(top, &["status"]).unwrap(); }',
    "#[cfg(test)]",
    "mod tests {",
    "    use super::*;",
    "    #[test]",
    '    fn t() { git(top, &["commit", "-m", "x"]).unwrap(); git_input(top, &["mktree"], b"").unwrap(); }',
    "}",
    "#[cfg(test)]",
    "mod fixture_tests {",
    "    use super::*;",
    "    use crate::testutil::git;",
    "    #[test]",
    '    fn t() { git(top, &["commit", "-m", "x"]).unwrap(); }',
    "}",
    "#[cfg(test)]",
    "mod file_tests;",
  ].join("\n");
  const files = {
    "crates/adlc-core/src/step.rs": parent,
    "crates/adlc-core/src/step/file_tests.rs": 'use super::*;\nfn t() { git(top, &["init"]).unwrap(); }\n',
    "crates/adlc-core/src/other.rs": 'use crate::git::Repo;\n#[cfg(test)]\nmod tests { use super::*; fn t() { git(top, &["init"]); } }\n',
  };
  assert.deepEqual(findProduct(files), [
    { path: "crates/adlc-core/src/step.rs", line: 7 },
    { path: "crates/adlc-core/src/step/file_tests.rs", line: 2 },
  ]);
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
  // The script runs in an assignment, not inside echo, so its exit status fails the step.
  const hostile = ci.indexOf(
    '          config=$(bash scripts/hostile-git-config.sh "$RUNNER_TEMP/hostile-git" "$HOME/.config")\n' +
      '          echo "GIT_CONFIG_GLOBAL=$config" >> "$GITHUB_ENV"\n',
  );
  assert.doesNotMatch(ci, /echo "[^"\n]*\$\(bash scripts\/hostile-git-config\.sh/, "echo must not hide the exit status of the script");
  const nextest = ci.indexOf("run: cargo nextest run --archive-file");
  assert.ok(hostile !== -1 && nextest !== -1 && hostile < nextest, "the hostile config step must come before cargo nextest");
  assert.match(
    ci,
    /^ {10}ADLC_TEST_REQUIRE_GIT_ISOLATION: 1\n {8}run: cargo nextest run --archive-file "\$RUNNER_TEMP\/nextest-archive\.tar\.zst" [^\n]* --profile ci -E "\$SHARD_FILTER"$/m,
    "the test shards must require the git-isolation setup script",
  );
  const platforms = readFileSync(new URL("../workflows/platforms.yml", import.meta.url), "utf8");
  const runs = platforms.match(/^ {8}run: cargo nextest run .*$/gm) ?? [];
  const required = platforms.match(/^ {10}ADLC_TEST_REQUIRE_GIT_ISOLATION: 1\n {8}run: cargo nextest run .*$/gm) ?? [];
  assert.ok(runs.length > 0, "platforms.yml runs cargo nextest");
  assert.equal(required.length, runs.length, "every nextest step in platforms.yml must require the git-isolation setup script");
});

test("the hostile git config names a global ignore and attributes file, and writes them to the config home", () => {
  const script = readFileSync(new URL("../../scripts/hostile-git-config.sh", import.meta.url), "utf8");
  assert.match(script, /^\texcludesFile = \$dir\/ignore$/m);
  assert.match(script, /^\tattributesFile = \$dir\/attributes$/m);
  assert.match(script, /cp "\$dir\/ignore" "\$dir\/attributes" "\$2\/git\/"/);
});

test("nextest gives every test process the isolated git environment", () => {
  const config = readFileSync(new URL("../../.config/nextest.toml", import.meta.url), "utf8");
  assert.match(config, /^\[scripts\.setup\.git-isolation\]\ncommand = "bash scripts\/test-git-env\.sh"$/m);
  assert.match(
    config,
    /^\[scripts\.setup\.git-isolation-windows\]\ncommand = "powershell -NoProfile -ExecutionPolicy Bypass -File scripts\/test-git-env\.ps1"$/m,
  );
  assert.match(
    config,
    /^\[\[profile\.default\.scripts\]\]\nplatform = "cfg\(not\(windows\)\)"\nfilter = "all\(\)"\nsetup = "git-isolation"$/m,
  );
  assert.match(
    config,
    /^\[\[profile\.default\.scripts\]\]\nplatform = "cfg\(windows\)"\nfilter = "all\(\)"\nsetup = "git-isolation-windows"$/m,
  );
  for (const file of ["test-git-env.sh", "test-git-env.ps1"]) {
    const script = readFileSync(new URL(`../../scripts/${file}`, import.meta.url), "utf8");
    for (const name of ["GIT_CONFIG_GLOBAL", "XDG_CONFIG_HOME", "GIT_CONFIG_NOSYSTEM"]) {
      assert.match(script, new RegExp(`\\b${name}=`), `${file} must set ${name}`);
    }
  }
});
