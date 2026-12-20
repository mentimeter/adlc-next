import assert from "node:assert/strict";
import { execFileSync } from "node:child_process";
import { mkdirSync, mkdtempSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import test from "node:test";
import { changedFiles, code, packageArgs, plan, withDependents, workspaceIn, type Crate, type Workspace } from "./ci-changes.ts";

const crate = (name: string, deps: string[], library = "", tests: Record<string, string> = {}, modules: Record<string, string[]> = {}): Crate => ({
  name, deps, library, tests: new Map(Object.entries(tests)),
  modules: new Map(Object.entries(modules).map(([target, names]) => [target, new Set(names)])),
});

// A synthetic workspace with the shape of this one: a hub on top that builds the binary, a shared
// middle crate, a leaf, an unrelated crate, and test support that every crate uses as a dev dependency.
const workspace: Workspace = new Map([
  ["adlc-core", crate("adlc-core", ["middle", "leaf", "adlc-conformance"], "", {
    "tests/it/main.rs": "mod alpha;\nmod beta;\n#[path = \"../../../leaf/tests/support/repo.rs\"]\nmod fixture;\n",
    "tests/it/alpha.rs": 'read("docs/contract.md")',
    "tests/it/beta.rs": "",
  }, { it: ["alpha", "beta"] })],
  ["middle", crate("middle", ["leaf", "adlc-conformance"], "", { "tests/it/main.rs": "mod gamma;\n", "tests/it/gamma.rs": 'load("lint/rust.jsonl")' }, { it: ["gamma"] })],
  ["leaf", crate("leaf", ["adlc-conformance"], 'include_str!("../../../packs/rust/pack.json")')],
  ["other", crate("other", ["adlc-conformance"])],
  ["adlc-conformance", crate("adlc-conformance", [], 'vectors::load("adapter/serve.jsonl")')],
]);
const pr = (files: string[]) => plan("pull_request", files, workspace);

test("a docs-only pull request skips the Rust jobs", () => {
  assert.deepEqual(pr(["docs/how-it-works.md", "docs/decisions/worktrees.md"]), {
    rust: false, site: true, packages: [], filter: null, reason: "No changed path is Rust work.",
  });
});

test("a site-only pull request skips the Rust jobs", () => {
  const result = pr(["apps/site/src/pages/index.astro"]);
  assert.equal(result.rust, false);
  assert.equal(result.site, true);
});

test("a Rust pull request skips the site build", () => {
  assert.equal(pr(["crates/adlc-core/src/lib.rs"]).site, false);
});

test("a change to lint rule data, a schema or the workspace builds the site", () => {
  for (const file of [
    "crates/adlc-lint/rules/common.json", "packs/rust/lint.json", "crates/adlc-packs/schema/adlc.pack-1.schema.json",
    "package.json", "pnpm-workspace.yaml", "pnpm-lock.yaml", "crates/adlc-signals/src/steps.rs",
  ]) {
    assert.equal(pr([file]).site, true, file);
  }
  for (const file of ["packs/rust/pack.json", "crates/adlc-lint/src/lib.rs", "crates/adlc-lint/README.md", "crates/adlc-signals/src/lib.rs"]) {
    assert.equal(pr([file]).site, false, file);
  }
});

const cases: [string, string[], string[] | null, string | null][] = [
  ["the top crate's library: only that crate", ["crates/adlc-core/src/lib.rs", "docs/glossary.md"], ["adlc-core"], "package(=adlc-core)"],
  ["a shared crate: it and its dependents", ["crates/middle/src/lib.rs"], ["adlc-core", "middle"], "package(=adlc-core) | package(=middle)"],
  ["a manifest: it and its dependents", ["crates/leaf/Cargo.toml"], ["adlc-core", "leaf", "middle"],
    "package(=adlc-core) | package(=leaf) | package(=middle)"],
  ["one test module: only that module", ["crates/adlc-core/tests/it/beta.rs"], ["adlc-core"], "(binary_id(=adlc-core::it) & test(/^beta::/))"],
  ["the target's main.rs: the whole target", ["crates/adlc-core/tests/it/main.rs"], ["adlc-core"], "binary_id(=adlc-core::it)"],
  ["test support: every test of the crate", ["crates/middle/tests/support/mod.rs"], ["middle"], "package(=middle)"],
  ["a support file another crate includes: that crate's target too", ["crates/leaf/tests/support/repo.rs"], ["adlc-core", "leaf"],
    "binary_id(=adlc-core::it) | package(=leaf)"],
  ["a doc that one test module reads: that module", ["docs/contract.md"], ["adlc-core"], "(binary_id(=adlc-core::it) & test(/^alpha::/))"],
  ["a vector that one module names: it and the conformance tests", ["conformance/vectors/lint/rust.jsonl"], ["adlc-conformance", "middle"],
    "package(=adlc-conformance) | (binary_id(=middle::it) & test(/^gamma::/))"],
  ["a vector that the conformance library runs: conformance and the binary's tests",
    ["conformance/vectors/adapter/serve.jsonl"], ["adlc-conformance", "adlc-core"], "package(=adlc-conformance) | package(=adlc-core)"],
  ["a data file that a library includes: that crate and its dependents", ["packs/rust/pack.json"], ["adlc-core", "leaf", "middle"],
    "package(=adlc-core) | package(=leaf) | package(=middle)"],
  ["a library change covers the tests that the other changes need", ["crates/middle/src/lib.rs", "docs/contract.md"],
    ["adlc-core", "middle"], "package(=adlc-core) | package(=middle)"],
  ["the conformance library: every crate", ["crates/adlc-conformance/src/core.rs"], null, null],
  ["Cargo.lock: every crate", ["crates/adlc-core/src/lib.rs", "Cargo.lock"], null, null],
  ["the toolchain: every crate", ["rust-toolchain.toml"], null, null],
  ["the nextest config: every crate", [".config/nextest.toml"], null, null],
  ["a vector that no crate names: every crate", ["conformance/vectors/new/area.jsonl"], null, null],
  ["an adapter file that no crate names: every crate", ["adapters/opencode/index.ts"], null, null],
  ["CI scripts: every crate", [".github/scripts/shard-plan.ts"], null, null],
  ["an unknown crate folder: every crate", ["crates/unknown/src/lib.rs"], null, null],
];

for (const [name, files, packages, filter] of cases) {
  test(`selection: ${name}`, () => {
    const result = pr(files);
    assert.equal(result.rust, true);
    assert.deepEqual(result.packages, packages);
    assert.equal(result.filter, filter);
  });
}

test("a change to how CI decides runs every job", () => {
  for (const file of [".github/workflows/ci.yml", ".github/scripts/ci-changes.ts"]) {
    assert.deepEqual(pr(["docs/glossary.md", file]), {
      rust: true, site: true, packages: null, filter: null, reason: `${file} changes how CI decides.`,
    }, file);
  }
});

test("an empty diff runs every job", () => {
  assert.equal(pr([]).packages, null);
  assert.equal(pr([]).rust, true);
});

test("every event other than a pull request runs every job and every crate", () => {
  for (const event of ["push", "merge_group", "workflow_dispatch", ""]) {
    const result = plan(event, ["crates/adlc-core/src/lib.rs"], workspace);
    assert.equal(result.rust && result.site, true, event);
    assert.equal(result.packages, null, event);
    assert.equal(result.filter, null, event);
  }
});

test("dependents are found transitively and each crate once", () => {
  assert.deepEqual(withDependents(workspace, ["leaf", "leaf"]), ["adlc-core", "leaf", "middle"]);
  assert.deepEqual(withDependents(workspace, []), []);
});

test("the cargo arguments select the planned crates or the workspace", () => {
  assert.equal(packageArgs(pr(["crates/middle/src/lib.rs"])), "-p adlc-core -p middle");
  assert.equal(packageArgs(pr(["Cargo.lock"])), "--workspace");
});

test("a path in a comment is no file that the code reads", () => {
  assert.equal(code("//! See docs/contract.md.\n  /// docs/x.md\nlet a = \"docs/y.md\";"), 'let a = "docs/y.md";');
});

test("the workspace comes from each crate's manifest and Rust files", () => {
  const root = mkdtempSync(join(tmpdir(), "ci-changes-"));
  const write = (path: string, text: string) => {
    mkdirSync(join(root, path, ".."), { recursive: true });
    writeFileSync(join(root, path), text);
  };
  try {
    write("crates/a/Cargo.toml", '[package]\nname = "pkg-a"\n\n[dependencies]\npkg-b = { path = "../b" }\n\n[dev-dependencies]\npkg-a = { path = ".", features = ["x"] }\npkg-c = { path = "../c" }\n');
    write("crates/a/src/lib.rs", "//! docs/glossary.md\npub fn x() {}\nmod deep;\n#[cfg(test)]\nmod parse_tests;\n");
    write("crates/a/src/parse_tests.rs", 'include_str!("../../../docs/contract.md");\n');
    write("crates/a/src/deep/mod.rs", "#[cfg(test)]\nmod inner_tests;\n#[path = \"elsewhere.rs\"]\nmod moved_tests;\n");
    write("crates/a/src/deep/inner_tests.rs", 'read("docs/inner.md");\n');
    write("crates/a/src/deep/moved_tests.rs", 'read("docs/moved.md");\n');
    write("crates/a/src/loose_tests.rs", 'read("docs/loose.md");\n');
    write("crates/a/tests/it/main.rs", "mod one;\nmod two;\nmod helper;\n#[path = \"../support/mod.rs\"]\nmod support;\n#[cfg(unix)]\nmod unix;\n");
    write("crates/a/tests/it/one.rs", "#[test]\nfn works() {}\n");
    write("crates/a/tests/it/two.rs", "use crate::helper::build;\n#[test]\nfn builds() { build(); }\n");
    write("crates/a/tests/it/helper.rs", "pub fn build() {}\n");
    write("crates/b/Cargo.toml", '[package]\nname = "pkg-b"\nautotests = false\n\n[[test]]\nname = "it"\npath = "tests/it/main.rs"\n');
    write("crates/c/Cargo.toml", '[package]\nname = "pkg-c"\n');
    mkdirSync(join(root, "crates", "not-a-crate"));
    const found = workspaceIn(root);
    assert.deepEqual([...found.keys()].sort(), ["a", "b", "c"]);
    assert.deepEqual(found.get("a")!.deps, ["pkg-b", "pkg-c"]);
    assert.deepEqual(found.get("b")!.deps, []);
    // helper is shared code that two uses, so a change to it runs the whole target.
    assert.deepEqual([...found.get("a")!.modules.get("it")!].sort(), ["one", "two"]);
    assert.equal(plan("pull_request", ["crates/a/tests/it/two.rs"], found).filter, "(binary_id(=pkg-a::it) & test(/^two::/))");
    assert.equal(plan("pull_request", ["crates/a/tests/it/helper.rs"], found).filter, "binary_id(=pkg-a::it)");
    assert.deepEqual([...found.get("a")!.tests.keys()].sort(), [
      "src/deep/inner_tests.rs", "src/deep/moved_tests.rs", "src/loose_tests.rs", "src/parse_tests.rs",
      "tests/it/helper.rs", "tests/it/main.rs", "tests/it/one.rs", "tests/it/two.rs",
    ]);
    // A unit test module that the library declares runs alone; one at another path, or not declared, runs the crate.
    assert.equal(plan("pull_request", ["docs/contract.md"], found).filter, "(binary_id(=pkg-a) & test(/^parse_tests::/))");
    assert.equal(plan("pull_request", ["docs/inner.md"], found).filter, "(binary_id(=pkg-a) & test(/^deep::inner_tests::/))");
    assert.equal(plan("pull_request", ["docs/moved.md"], found).filter, "package(=pkg-a)");
    assert.equal(plan("pull_request", ["docs/loose.md"], found).filter, "package(=pkg-a)");
    assert.equal(plan("pull_request", ["docs/glossary.md"], found).rust, false);

    write("crates/d/Cargo.toml", '[package]\nname = "pkg-d"\n\n[dependencies]\nx = { path = "../missing" }\n');
    assert.throws(() => workspaceIn(root), /no workspace crate/);
    write("crates/d/Cargo.toml", "[lib]\n");
    assert.throws(() => workspaceIn(root), /has no package name/);
    write("crates/d/Cargo.toml", '[package]\nname = "pkg-d"\n\n[[test]]\nname = "all"\npath = "tests/it/main.rs"\n');
    assert.throws(() => workspaceIn(root), /not its file or folder/);
  } finally {
    rmSync(root, { recursive: true, force: true });
  }
});

test("this repository's workspace reads, and a change to adlc-core's library tests only adlc-core", () => {
  const real = workspaceIn(join(import.meta.dirname, "..", ".."));
  assert.equal(plan("pull_request", ["crates/adlc-core/src/engine.rs"], real).filter, "package(=adlc-core)");
  // adlc-lint's tests do not use the conformance library, so a change to it does not test adlc-lint.
  const conformance = plan("pull_request", ["crates/adlc-conformance/src/core.rs"], real).packages;
  assert.ok(conformance?.includes("adlc-core") && !conformance.includes("adlc-lint"), String(conformance));
});

// A workspace on disk with test support that other crates use as a dev dependency:
// - adlc-conformance has the modules terminal, test_paths, fixture, schema and vectors. fixture uses schema,
//   schema uses vectors and an item that build.rs writes. fixture exports the macro scratch!, and shim calls it.
// - low uses ev. Its tests use scratch! in a module that a second target includes, shim in another module,
//   and a support file that adlc-core includes. tool uses low.
// - adlc-core's tests use terminal and vectors, and one of its library files uses fixture in a unit test.
// - other names the support crate through an alias, so any change to it can change other's tests.
// - adlc-conformance's tests use ev, as a dev dependency.
const supportFiles: Record<string, string> = {
  "crates/conf/Cargo.toml": '[package]\nname = "adlc-conformance"\n\n[dev-dependencies]\nev = { path = "../ev" }\n',
  "crates/conf/build.rs": 'fn main() {\n    write("pub const PACKS: &[&str] = &[];");\n}\n',
  "crates/conf/src/lib.rs":
    "#[macro_use]\npub mod fixture;\npub mod schema;\npub mod shim;\npub mod terminal;\npub mod test_paths;\npub mod vectors;\ninclude!(\"packs.rs\");\n",
  "crates/conf/src/shim.rs": "pub fn run() {\n    scratch!();\n}\n",
  "crates/conf/src/fixture.rs": "use crate::{\n    schema,\n    vectors::{self, Case},\n};\n#[macro_export]\nmacro_rules! scratch {\n    () => {\n        $crate::fixture::new()\n    };\n}\n",
  "crates/conf/src/schema.rs": "pub fn check() -> usize {\n    crate::vectors::load(crate::PACKS)\n}\n",
  "crates/conf/src/terminal.rs": "pub fn deadline() {}\n#[cfg(test)]\nmod tests {\n    use super::*;\n}\n",
  "crates/conf/src/test_paths.rs": "pub fn root() {}\n",
  "crates/conf/src/vectors.rs": "pub fn load() {}\n",
  "crates/conf/src/unlisted.rs": "pub fn loose() {}\n",
  "crates/conf/tests/it/main.rs": "mod schema;\n",
  "crates/conf/tests/it/schema.rs": "use adlc_conformance::schema;\n",
  "crates/ev/Cargo.toml": '[package]\nname = "ev"\n',
  "crates/ev/src/lib.rs": "pub fn digest() {}\n",
  "crates/low/Cargo.toml": '[package]\nname = "low"\n\n[dependencies]\nev = { path = "../ev" }\n\n[dev-dependencies]\nadlc-conformance = { path = "../conf" }\n',
  "crates/low/src/lib.rs": "pub fn low() {}\n",
  "crates/low/tests/it/main.rs": "mod paths;\nmod plain;\n",
  "crates/low/tests/it/paths.rs": "use adlc_conformance::scratch;\n",
  "crates/low/tests/it/plain.rs": "use adlc_conformance::shim::run;\n",
  "crates/low/tests/more/main.rs": '#[path = "../it/paths.rs"]\nmod paths;\n',
  "crates/low/tests/support/shared.rs": "use adlc_conformance::test_paths::root;\n",
  "crates/tool/Cargo.toml": '[package]\nname = "tool"\n\n[dependencies]\nlow = { path = "../low" }\n',
  "crates/tool/src/lib.rs": "pub fn tool() {}\n",
  "crates/core/Cargo.toml":
    '[package]\nname = "adlc-core"\n\n[dependencies]\nlow = { path = "../low" }\n\n[target.\'cfg(unix)\'.dev-dependencies]\nadlc-conformance = { path = "../conf" }\n',
  "crates/core/src/lib.rs": "pub mod git;\n",
  "crates/core/src/git.rs": "#[cfg(test)]\nmod tests {\n    use adlc_conformance::fixture::Scratch;\n}\n",
  "crates/core/tests/it/main.rs": 'mod cli;\nmod serve;\n#[path = "../../../low/tests/support/shared.rs"]\nmod shared;\n',
  "crates/core/tests/it/cli.rs": "use adlc_conformance::terminal::deadline;\n",
  "crates/core/tests/it/serve.rs": "use adlc_conformance::{vectors::{self, Case}};\n",
  "crates/other/Cargo.toml": '[package]\nname = "other"\n\n[dev-dependencies]\nadlc-conformance = { path = "../conf" }\n',
  "crates/other/tests/it.rs": "use adlc_conformance as support;\n",
};

const supportCases: [string, string, string[], string][] = [
  ["one module: its users' test modules", "crates/conf/src/terminal.rs", ["adlc-conformance", "adlc-core", "other"],
    "package(=adlc-conformance) | (binary_id(=adlc-core::it) & test(/^cli::/)) | binary_id(=other::it)"],
  ["a module that others use: their users too, through a macro and a unit test", "crates/conf/src/vectors.rs",
    ["adlc-conformance", "adlc-core", "low", "other"],
    "package(=adlc-conformance) | package(=adlc-core) | (binary_id(=low::it) & test(/^paths::/)) | (binary_id(=low::it) & test(/^plain::/)) | binary_id(=low::more) | binary_id(=other::it)"],
  ["a module whose macro another module calls: that module's users too", "crates/conf/src/fixture.rs",
    ["adlc-conformance", "adlc-core", "low", "other"],
    "package(=adlc-conformance) | package(=adlc-core) | (binary_id(=low::it) & test(/^paths::/)) | (binary_id(=low::it) & test(/^plain::/)) | binary_id(=low::more) | binary_id(=other::it)"],
  ["a module that only its own users use", "crates/conf/src/shim.rs", ["adlc-conformance", "low", "other"],
    "package(=adlc-conformance) | (binary_id(=low::it) & test(/^plain::/)) | binary_id(=other::it)"],
  ["a file of a module's folder: as its module", "crates/conf/src/terminal/inner.rs", ["adlc-conformance", "adlc-core", "other"],
    "package(=adlc-conformance) | (binary_id(=adlc-core::it) & test(/^cli::/)) | binary_id(=other::it)"],
  ["a module that a shared support file uses: each crate that includes the file", "crates/conf/src/test_paths.rs",
    ["adlc-conformance", "adlc-core", "low", "other"],
    "package(=adlc-conformance) | binary_id(=adlc-core::it) | package(=low) | binary_id(=other::it)"],
  ["src/lib.rs: the crates whose tests use it, not the crates that depend on those", "crates/conf/src/lib.rs",
    ["adlc-conformance", "adlc-core", "low", "other"],
    "package(=adlc-conformance) | package(=adlc-core) | package(=low) | package(=other)"],
  ["a file that src/lib.rs does not declare: as src/lib.rs", "crates/conf/src/unlisted.rs",
    ["adlc-conformance", "adlc-core", "low", "other"],
    "package(=adlc-conformance) | package(=adlc-core) | package(=low) | package(=other)"],
  ["build.rs: as src/lib.rs", "crates/conf/build.rs", ["adlc-conformance", "adlc-core", "low", "other"],
    "package(=adlc-conformance) | package(=adlc-core) | package(=low) | package(=other)"],
  ["a crate that the support crate's tests use: not the support crate's users", "crates/ev/src/lib.rs",
    ["adlc-conformance", "adlc-core", "ev", "low", "tool"],
    "package(=adlc-conformance) | package(=adlc-core) | package(=ev) | package(=low) | package(=tool)"],
];

test("a change to the support crate tests only the tests that can use the change", () => {
  const root = mkdtempSync(join(tmpdir(), "ci-changes-"));
  try {
    for (const [path, text] of Object.entries(supportFiles)) {
      mkdirSync(join(root, path, ".."), { recursive: true });
      writeFileSync(join(root, path), text);
    }
    const found = workspaceIn(root);
    assert.deepEqual(found.get("core")!.devDeps, ["adlc-conformance"]);
    assert.deepEqual(found.get("low")!.devDeps, ["adlc-conformance"]);
    for (const [name, file, packages, filter] of supportCases) {
      const result = plan("pull_request", [file], found);
      assert.deepEqual([result.packages, result.filter], [packages, filter], name);
    }
    // When a crate uses the support crate as a normal dependency, a change to it tests its dependents too.
    writeFileSync(join(root, "crates/tool/Cargo.toml"), '[package]\nname = "tool"\n\n[dependencies]\nadlc-conformance = { path = "../conf" }\n');
    assert.deepEqual(plan("pull_request", ["crates/conf/src/terminal.rs"], workspaceIn(root)).packages, [
      "adlc-conformance", "adlc-core", "low", "other", "tool",
    ]);
  } finally {
    rmSync(root, { recursive: true, force: true });
  }
});

test("the diff lists both sides of a rename and only changes since the merge base", () => {
  const root = mkdtempSync(join(tmpdir(), "ci-changes-"));
  const git = (...args: string[]) => execFileSync("git", ["-C", root, ...args], {
    encoding: "utf8",
    env: { ...process.env, GIT_CONFIG_GLOBAL: "/dev/null", GIT_CONFIG_NOSYSTEM: "1" },
  }).trim();
  try {
    git("init", "--quiet", "--initial-branch=main");
    git("config", "user.email", "ci@example.invalid");
    git("config", "user.name", "CI");
    mkdirSync(join(root, "docs"));
    writeFileSync(join(root, "docs/old.md"), "Synthetic text that stays the same.\n".repeat(20));
    git("add", ".");
    git("commit", "--quiet", "-m", "base");
    git("switch", "--quiet", "-c", "topic");
    git("mv", "docs/old.md", "docs/new.md");
    git("commit", "--quiet", "-m", "rename");
    const head = git("rev-parse", "HEAD");
    git("switch", "--quiet", "main");
    writeFileSync(join(root, "main-only.txt"), "later on main\n");
    git("add", ".");
    git("commit", "--quiet", "-m", "main moves on");
    const base = git("rev-parse", "HEAD");
    assert.deepEqual(changedFiles(base, head, root).sort(), ["docs/new.md", "docs/old.md"]);
  } finally {
    rmSync(root, { recursive: true, force: true });
  }
});
