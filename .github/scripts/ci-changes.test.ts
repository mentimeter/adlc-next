import assert from "node:assert/strict";
import { execFileSync } from "node:child_process";
import { mkdirSync, mkdtempSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import test from "node:test";
import {
  changedFiles, code, coverageIn, dataIn, MAX_MAP_AGE_DAYS, packageArgs, plan, readersOf, scriptsIn, withDependents, workspaceIn, type Coverage, type Crate,
  type Scripts, type Workspace,
} from "./ci-changes.ts";

const crate = (name: string, deps: string[], library = "", tests: Record<string, string> = {}, modules: Record<string, string[]> = {}): Crate => ({
  name, deps, library, tests: new Map(Object.entries(tests)),
  modules: new Map(Object.entries(modules).map(([target, names]) => [target, new Set(names)])),
});

// A synthetic workspace with the shape of this one: a hub on top that builds the binary, a shared
// middle crate, a leaf, an unrelated crate, test support that every crate uses as a dev dependency, and a crate
// whose spec test module reads the committed run folders. adlc-next's beta module runs a Node test, and the
// conformance library runs a Node driver. leaf's support file includes a sibling file. pair has three targets:
// one includes a module of `it` by a relative path, and one includes another module of `it` from an inline module.
const workspace: Workspace = new Map([
  ["adlc-next", crate("adlc-next", ["middle", "leaf", "adlc-conformance"], 'check("adapters/opencode/entry.ts")', {
    "tests/suite/main.rs": "mod alpha;\nmod beta;\n#[path = \"../support/helper.rs\"]\nmod helper;\n#[path = \"../../../leaf/tests/support/repo.rs\"]\nmod fixture;\n",
    "tests/suite/alpha.rs": 'read("docs/contract.md")',
    "tests/suite/beta.rs": 'run("adapters/opencode/test/plugin.test.mjs")',
    "tests/support/helper.rs": "",
  }, { suite: ["alpha", "beta"] })],
  ["middle", crate("middle", ["leaf", "adlc-conformance"], "", { "tests/it/main.rs": "mod gamma;\n", "tests/it/gamma.rs": 'load("lint/rust.jsonl")' }, { it: ["gamma"] })],
  ["leaf", crate("leaf", ["adlc-conformance"], 'include_str!("../../../packs/rust/pack.json")', {
    "tests/support/repo.rs": '#[path = "command.rs"]\nmod command;\n',
  })],
  ["other", crate("other", ["adlc-conformance"], "", { "tests/runner.rs": 'read("config/runner.toml")' })],
  ["adlc-conformance", crate("adlc-conformance", [], 'vectors::load("adapter/serve.jsonl");\nnode("adapters/opencode/test/drive.mjs")')],
  ["adlc-ticket", crate("adlc-ticket", ["adlc-conformance"], "", {
    "tests/it/main.rs": "mod spec;\n", "tests/it/spec.rs": 'root.join("../../.adlc/changes")',
  }, { it: ["spec"] })],
  ["pair", crate("pair", ["adlc-conformance"], "", {
    "tests/it/main.rs": "mod delta;\nmod epsilon;\n",
    "tests/it/delta.rs": 'read("docs/delta.md")',
    "tests/more/main.rs": '#[path = "../it/delta.rs"]\nmod delta;\n',
    "tests/nested/main.rs": 'mod inline {\n    #[path = "../../it/epsilon.rs"]\n    mod epsilon;\n}\n',
  }, { it: ["delta", "epsilon"], more: [], nested: [] })],
]);
// The scripts of that workspace. The Node test reads three helpers; the driver reads one. A test that no crate runs
// reads one more helper, two helpers read each other, and a path that the Node test builds names no file.
// The Node test also names six more helpers, which the driver reads in other ways: without an extension, as .js
// for a .ts file, with a ?query, from a list of names, and by listing a folder with readdir or a glob.
const scripts: Scripts = new Map([
  ["adapters/opencode/test/plugin.test.mjs", [
    'import { fakeContext } from "./fake-context.mjs";', "import { loadPlugin } from './load-plugin.mjs';",
    'const core = new URL("./fake-adlc.mjs", import.meta.url);', "const other = new URL(`./${name}.mjs`, import.meta.url);",
    'import "./bare.mjs";', 'import "./typed.ts";', 'import "./queried.mjs";', 'import "./listed.mjs";',
    'read(new URL("./listed/case.json", import.meta.url));', 'read(new URL("./globbed/case.json", import.meta.url));',
    'import "./runner.mjs";',
  ].join("\n")],
  ["adapters/opencode/test/drive.mjs", [
    'import { loadPlugin } from "./load-plugin.mjs";', 'import "./bare";', 'import "./typed.js";', 'import "./queried.mjs?fresh=1";',
    'for (const name of ["listed.mjs"]) copyFileSync(new URL(`./${name}`, import.meta.url), dir);',
    'const cases = new URL("./listed/", import.meta.url);', "for (const name of readdirSync(cases)) run(name);",
    'globSync("*.json", { cwd: new URL("./globbed/", import.meta.url) });', "readdirSync(mkdtempSync(tmp));",
  ].join("\n")],
  ["adapters/opencode/test/fake-context.mjs", 'process.env.ADLC_NEXT_BIN ||= new URL("./fake-adlc.mjs", import.meta.url);'],
  ["adapters/opencode/test/load-plugin.mjs", 'copyFileSync(new URL("../undo.mjs", import.meta.url), dir);\ncopyFileSync(new URL("../entry.ts", import.meta.url), dir);'],
  ["adapters/opencode/test/unrun.test.mjs", 'import "./only-unrun.mjs";'],
  ["adapters/opencode/test/loop-a.mjs", 'import "./loop-b.mjs";'],
  ["adapters/opencode/test/loop-b.mjs", 'import "./loop-a.mjs";'],
]);
// The data files of that workspace. A config runs a helper by its full path. A workflow and a Markdown file name
// helpers too, but they run no test.
const data: Scripts = new Map([
  ["config/runner.toml", 'command = "node adapters/opencode/test/runner.mjs"'],
  [".github/workflows/node.yml", "run: node adapters/opencode/test/fake-adlc.mjs"],
  ["notes/helpers.md", "See adapters/opencode/test/fake-context.mjs."],
]);
const pr = (files: string[]) => plan("pull_request", files, workspace, scripts, data);

test("a pull request of docs and run data skips the Rust jobs", () => {
  assert.deepEqual(pr(["docs/how-it-works.md", "docs/decisions/worktrees.md", ".adlc/changes/T-sample/ticket.json"]), {
    rust: false, site: true, packages: [], filter: null, reason: "No changed path is Rust work.",
  });
});

test("a pull request that only changes the OpenChamber extension skips the Rust jobs", () => {
  assert.deepEqual(pr(["apps/openchamber/package.json", "apps/openchamber/kit/cases.json", "apps/openchamber/service/main.ts"]), {
    rust: false, site: false, packages: [], filter: null, reason: "No changed path is Rust work.",
  });
});

test("a site-only pull request skips the Rust jobs", () => {
  const result = pr(["apps/site/src/pages/index.astro"]);
  assert.equal(result.rust, false);
  assert.equal(result.site, true);
});

test("a Rust pull request skips the site build", () => {
  assert.equal(pr(["crates/adlc-next/src/lib.rs"]).site, false);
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
  ["the top crate's library: only that crate", ["crates/adlc-next/src/lib.rs", "docs/glossary.md"], ["adlc-next"], "package(=adlc-next)"],
  ["a shared crate: it and its dependents", ["crates/middle/src/lib.rs"], ["adlc-next", "middle"], "package(=adlc-next) | package(=middle)"],
  ["a manifest: it and its dependents", ["crates/leaf/Cargo.toml"], ["adlc-next", "leaf", "middle"],
    "package(=adlc-next) | package(=leaf) | package(=middle)"],
  ["one test module: only that module", ["crates/adlc-next/tests/suite/beta.rs"], ["adlc-next"], "(binary_id(=adlc-next::suite) & test(/^beta::/))"],
  ["the target's main.rs: the whole target", ["crates/adlc-next/tests/suite/main.rs"], ["adlc-next"], "binary_id(=adlc-next::suite)"],
  ["test support: every test of the crate", ["crates/middle/tests/support/mod.rs"], ["middle"], "package(=middle)"],
  ["a support file another crate includes: that crate's target too", ["crates/leaf/tests/support/repo.rs"], ["adlc-next", "leaf"],
    "binary_id(=adlc-next::suite) | package(=leaf)"],
  ["a support file a target includes: only that target", ["crates/adlc-next/tests/support/helper.rs"], ["adlc-next"],
    "binary_id(=adlc-next::suite)"],
  ["a test module that another target includes by a relative path: that target too", ["crates/pair/tests/it/delta.rs"], ["pair"],
    "(binary_id(=pair::it) & test(/^delta::/)) | binary_id(=pair::more)"],
  ["a doc that an included test module reads: each target that compiles the module", ["docs/delta.md"], ["pair"],
    "(binary_id(=pair::it) & test(/^delta::/)) | binary_id(=pair::more)"],
  ["a test module that a path in an inline module may name: the whole crate", ["crates/pair/tests/it/epsilon.rs"], ["pair"],
    "package(=pair)"],
  ["a file that a support file includes, which another crate includes: that crate's target too",
    ["crates/leaf/tests/support/command.rs"], ["adlc-next", "leaf"], "binary_id(=adlc-next::suite) | package(=leaf)"],
  ["a doc that one test module reads: that module", ["docs/contract.md"], ["adlc-next"], "(binary_id(=adlc-next::suite) & test(/^alpha::/))"],
  ["a vector that one module names: it and the conformance tests", ["conformance/vectors/lint/rust.jsonl"], ["adlc-conformance", "middle"],
    "package(=adlc-conformance) | (binary_id(=middle::it) & test(/^gamma::/))"],
  ["a vector that the conformance library runs: conformance and the binary's tests",
    ["conformance/vectors/adapter/serve.jsonl"], ["adlc-conformance", "adlc-next"], "package(=adlc-conformance) | package(=adlc-next)"],
  ["a data file that a library includes: that crate and its dependents", ["packs/rust/pack.json"], ["adlc-next", "leaf", "middle"],
    "package(=adlc-next) | package(=leaf) | package(=middle)"],
  ["a library change covers the tests that the other changes need", ["crates/middle/src/lib.rs", "docs/contract.md"],
    ["adlc-next", "middle"], "package(=adlc-next) | package(=middle)"],
  ["a run folder's spec and other run data: only the spec test module",
    [".adlc/changes/T-sample/spec.md", ".adlc/changes/T-sample/ticket.json", ".adlc/changes/T-sample/review-verdicts.json"],
    ["adlc-ticket"], "(binary_id(=adlc-ticket::it) & test(/^spec::/))"],
  ["a test helper that a named test reads, also through another helper: only that test",
    ["adapters/opencode/test/fake-adlc.mjs"], ["adlc-next"], "(binary_id(=adlc-next::suite) & test(/^beta::/))"],
  ["a test helper that a named test imports: only that test", ["adapters/opencode/test/fake-context.mjs"], ["adlc-next"],
    "(binary_id(=adlc-next::suite) & test(/^beta::/))"],
  ["a test helper that a named test and the conformance driver read: both", ["adapters/opencode/test/load-plugin.mjs"],
    ["adlc-conformance", "adlc-next"], "package(=adlc-conformance) | package(=adlc-next)"],
  ["an adapter file that a crate's library and a helper of the conformance driver name: the crate and the driver's tests",
    ["adapters/opencode/entry.ts"], ["adlc-conformance", "adlc-next"], "package(=adlc-next) | package(=adlc-conformance)"],
  ["a helper that the driver imports without an extension: the driver's tests too", ["adapters/opencode/test/bare.mjs"],
    ["adlc-conformance", "adlc-next"], "package(=adlc-conformance) | package(=adlc-next)"],
  ["a TypeScript helper that the driver imports as .js: the driver's tests too", ["adapters/opencode/test/typed.ts"],
    ["adlc-conformance", "adlc-next"], "package(=adlc-conformance) | package(=adlc-next)"],
  ["a helper that the driver imports with a query: the driver's tests too", ["adapters/opencode/test/queried.mjs"],
    ["adlc-conformance", "adlc-next"], "package(=adlc-conformance) | package(=adlc-next)"],
  ["a helper that the driver reads from a list of names: the driver's tests too", ["adapters/opencode/test/listed.mjs"],
    ["adlc-conformance", "adlc-next"], "package(=adlc-conformance) | package(=adlc-next)"],
  ["a file of a folder that the driver lists with readdir: the driver's tests too", ["adapters/opencode/test/listed/case.json"],
    ["adlc-conformance", "adlc-next"], "package(=adlc-conformance) | package(=adlc-next)"],
  ["a file of a folder that the driver lists with a glob: the driver's tests too", ["adapters/opencode/test/globbed/case.json"],
    ["adlc-conformance", "adlc-next"], "package(=adlc-conformance) | package(=adlc-next)"],
  ["a helper that a config names by its full path: the config's tests too", ["adapters/opencode/test/runner.mjs"],
    ["adlc-next", "other"], "(binary_id(=adlc-next::suite) & test(/^beta::/)) | binary_id(=other::runner)"],
  ["the conformance library: every crate", ["crates/adlc-conformance/src/core.rs"], null, null],
  ["Cargo.lock: every crate", ["crates/adlc-next/src/lib.rs", "Cargo.lock"], null, null],
  ["the toolchain: every crate", ["rust-toolchain.toml"], null, null],
  ["the nextest config: every crate", [".config/nextest.toml"], null, null],
  ["a vector that no crate names: every crate", ["conformance/vectors/new/area.jsonl"], null, null],
  ["an adapter file that no crate names: every crate", ["adapters/opencode/index.ts"], null, null],
  ["a helper that only a test that no crate runs reads: every crate", ["adapters/opencode/test/only-unrun.mjs"], null, null],
  ["helpers that only read each other: every crate", ["adapters/opencode/test/loop-a.mjs"], null, null],
  ["a file that a script names only through a built path: every crate", ["adapters/opencode/test/other.mjs"], null, null],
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

test("a script names a file by a relative path in a quoted string", () => {
  const found = readersOf(scripts);
  assert.deepEqual(found.get("adapters/opencode/test/fake-adlc.mjs"), [
    "adapters/opencode/test/fake-context.mjs", "adapters/opencode/test/plugin.test.mjs",
  ]);
  assert.deepEqual(found.get("adapters/opencode/undo.mjs"), ["adapters/opencode/test/load-plugin.mjs"]);
  assert.equal(pr(["adapters/opencode/test/only-unrun.mjs"]).reason,
    "No single crate owns adapters/opencode/test/unrun.test.mjs, a script that reads adapters/opencode/test/only-unrun.mjs.");
});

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
    const result = plan(event, ["crates/adlc-next/src/lib.rs"], workspace);
    assert.equal(result.rust && result.site, true, event);
    assert.equal(result.packages, null, event);
    assert.equal(result.filter, null, event);
  }
});

test("dependents are found transitively and each crate once", () => {
  assert.deepEqual(withDependents(workspace, ["leaf", "leaf"]), ["adlc-next", "leaf", "middle"]);
  assert.deepEqual(withDependents(workspace, []), []);
});

test("the cargo arguments select the planned crates or the workspace", () => {
  assert.equal(packageArgs(pr(["crates/middle/src/lib.rs"])), "-p adlc-next -p middle");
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
    write("crates/b/src/lib.rs", '#[cfg(all(test, unix))]\n#[path = "../tests/support/unit.rs"]\nmod unit;\n#[path = "../tests/support/shipped.rs"]\nmod shipped;\n');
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
    // A library file that includes a test file under #[cfg(test)] runs its crate's tests; without it, the library changes.
    assert.equal(plan("pull_request", ["crates/b/tests/support/unit.rs"], found).filter, "package(=pkg-b)");
    assert.equal(plan("pull_request", ["crates/b/tests/support/shipped.rs"], found).filter, "package(=pkg-a) | package(=pkg-b)");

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

test("this repository's workspace reads, and a change to adlc's library tests adlc and adlc-next", () => {
  const real = workspaceIn(join(import.meta.dirname, "..", ".."));
  assert.equal(plan("pull_request", ["crates/adlc/src/engine.rs"], real).filter, "package(=adlc) | package(=adlc-next)");
  // adlc-lint's tests do not use the conformance library, so a change to it does not test adlc-lint.
  const conformance = plan("pull_request", ["crates/adlc-conformance/src/core.rs"], real).packages;
  assert.ok(conformance?.includes("adlc") && !conformance.includes("adlc-lint"), String(conformance));
  // A vector that only the schema registry declares tests the schema and conformance suites, not its dependents.
  const vector = plan("pull_request", ["conformance/vectors/retroactive/entry.jsonl"], real);
  assert.deepEqual(vector.packages, ["adlc-conformance", "adlc-schema"]);
  assert.equal(vector.filter, "package(=adlc-conformance) | package(=adlc-schema)");
  // A committed spec runs only the test module that reads it. Other run data is no Rust work.
  const spec = ".adlc/changes/T-sample/spec.md";
  assert.equal(plan("pull_request", [spec], real).filter, "(binary_id(=adlc-ticket::it) & test(/^spec::/))");
  assert.equal(plan("pull_request", [".adlc/changes/T-sample/ticket.json"], real).rust, false);
  // When that module no longer reads the run folders, the script cannot tell who does.
  const moved = new Map(real).set("adlc-ticket", { ...real.get("adlc-ticket")!, tests: new Map() });
  assert.equal(plan("pull_request", [spec], moved).packages, null);
});

// A workspace where the conformance library depends on the schema library. The schema library declares two
// vectors in its SPECS registry: lint/rust.jsonl, which middle's gamma test module also names, and
// packs/only-schema.jsonl, which no other crate names. It also reads real/read.jsonl in code as well as declares it.
const schemaWorkspace: Workspace = new Map([
  ["adlc-conformance", crate("adlc-conformance", ["adlc-schema"], 'vectors::load("adapter/serve.jsonl")')],
  ["adlc-schema", crate("adlc-schema", [], [
    'pub const SPECS: &[Spec] = &[',
    '    Spec { file: "lint/rust.jsonl", check: |_| Ok(()) },',
    '    Spec { file: "packs/only-schema.jsonl", check: |_| Ok(()) },',
    '    Spec { file: "real/read.jsonl", check: |_| Ok(()) },',
    '];',
    'pub fn raw() -> &\'static str { include_str!("../../../conformance/vectors/real/read.jsonl") }',
  ].join("\n"))],
  ["middle", crate("middle", ["adlc-conformance"], "", { "tests/it/main.rs": "mod gamma;\n", "tests/it/gamma.rs": 'load("lint/rust.jsonl")' }, { it: ["gamma"] })],
  ["leaf", crate("leaf", ["adlc-conformance"], "", { "tests/runner.rs": 'read("config/runner.toml")' })],
]);

test("a vector that the schema registry declares", () => {
  const extraDep = new Map(schemaWorkspace).set("extra", crate("extra", ["adlc-schema"]));
  const devOnly = new Map(schemaWorkspace).set("extra", {
    ...crate("extra", ["adlc-conformance", "adlc-schema"]), devDeps: ["adlc-schema"],
  });
  const cases: [string, Workspace, string[], string[] | null, string | null][] = [
    ["that only the registry declares: the schema and conformance tests", schemaWorkspace,
      ["conformance/vectors/packs/only-schema.jsonl"], ["adlc-conformance", "adlc-schema"],
      "package(=adlc-conformance) | package(=adlc-schema)"],
    ["that the registry declares and one test module names: that module, the schema and conformance tests",
      schemaWorkspace, ["conformance/vectors/lint/rust.jsonl"], ["adlc-conformance", "adlc-schema", "middle"],
      "package(=adlc-conformance) | package(=adlc-schema) | (binary_id(=middle::it) & test(/^gamma::/))"],
    ["that the schema library reads in code as well as declares: every crate", schemaWorkspace,
      ["conformance/vectors/real/read.jsonl"], null, null],
    ["when another crate depends on the schema library: every crate", extraDep,
      ["conformance/vectors/packs/only-schema.jsonl"], null, null],
    ["when another crate uses the schema library only in its tests: the schema and conformance tests", devOnly,
      ["conformance/vectors/packs/only-schema.jsonl"], ["adlc-conformance", "adlc-schema"],
      "package(=adlc-conformance) | package(=adlc-schema)"],
  ];
  for (const [name, ws, files, packages, filter] of cases) {
    const result = plan("pull_request", files, ws);
    assert.equal(result.rust, true, name);
    assert.deepEqual(result.packages, packages, name);
    assert.equal(result.filter, filter, name);
  }
});

test("in this repository, a change to an OpenCode test helper tests every test that reads it, and not every crate", () => {
  const root = join(import.meta.dirname, "..", "..");
  const real = workspaceIn(root);
  const scripts = scriptsIn(root);
  const named = readersOf(scripts);
  const filterOf = (file: string) => plan("pull_request", [file], real, scripts).filter;
  // The adapter's entry is named by adlc's library, and the conformance driver runs it through a helper.
  assert.match(plan("pull_request", ["adapters/opencode/index.ts"], real, scripts, dataIn(root)).filter ?? "", /package\(=adlc-conformance\)/);
  const folder = "adapters/opencode/test";
  const helpers = [...scripts.keys()].filter((path) => path.startsWith(`${folder}/`) && !path.endsWith(".test.mjs"));
  const tests = [...scripts.keys()].filter((path) => path.startsWith(`${folder}/`) && path.endsWith(".test.mjs"));
  assert.ok(tests.length > 0 && helpers.includes(`${folder}/fake-adlc.mjs`), String(helpers));
  for (const helper of helpers) {
    const selected = plan("pull_request", [helper], real, scripts);
    assert.ok(selected.filter !== null && !selected.packages?.includes("adlc-lint"), `${helper}: ${selected.reason}`);
    // Each test that reads the helper, directly or through another helper, is selected when the helper changes.
    const readers = (file: string, seen = new Set<string>()): string[] =>
      (named.get(file) ?? []).filter((path) => !seen.has(path) && seen.add(path))
        .flatMap((path) => [path, ...readers(path, seen)]);
    for (const reader of readers(helper)) {
      const own = filterOf(reader);
      assert.ok(own !== null, `${reader} maps to no test`);
      const parts = selected.filter.split(" | ");
      for (const part of own.split(" | ")) {
        const whole = `package(=${part.match(/=([a-z0-9-]+)/)?.[1]})`;
        assert.ok(parts.includes(part) || parts.includes(whole), `${helper} misses ${part} of ${reader}`);
      }
    }
  }
});

// A workspace on disk with test support that other crates use as a dev dependency:
// - adlc-conformance has the modules deep, fixture, glob, schema, shim, terminal, test_paths, vectors and wide,
//   and a module at another path. fixture uses schema, and schema uses vectors and an item that build.rs writes.
//   fixture exports the macro scratch!, glob defines one more scratch!, and shim calls it without a path.
//   glob's macro glob_all! names test_paths through $crate. deep has a file that names super::super, and wide
//   imports super::*, so both use every module. A test file of adlc-conformance uses terminal.
// - low uses ev. Its tests use scratch! in a module that a second target includes through cfg_attr, shim in
//   another module, and a support file that adlc-next includes. tool uses low.
// - adlc-next's tests use terminal, deep, glob_all!, wide and vectors, and include adlc-conformance's test file.
//   One of its library files uses fixture in a unit test.
// - other names the support crate through an alias, so any change to it can change other's tests.
// - adlc-conformance's tests use ev, as a dev dependency.
const supportFiles: Record<string, string> = {
  "crates/conf/Cargo.toml": '[package]\nname = "adlc-conformance"\n\n[dev-dependencies]\nev = { path = "../ev" }\n',
  "crates/conf/build.rs": 'fn main() {\n    write("pub const PACKS: &[&str] = &[];");\n}\n',
  "crates/conf/src/lib.rs":
    "pub mod deep;\n#[macro_use]\npub mod fixture;\npub mod glob;\npub mod schema;\npub mod shim;\npub mod terminal;\npub mod test_paths;\npub mod vectors;\npub mod wide;\n#[path = \"elsewhere.rs\"]\npub mod moved;\ninclude!(\"packs.rs\");\n",
  "crates/conf/src/deep.rs": "mod inner;\n",
  "crates/conf/src/deep/inner.rs": "use super::super::vectors;\n",
  "crates/conf/src/glob.rs": "#[macro_export]\nmacro_rules! glob_all {\n    () => {\n        $crate::test_paths::root()\n    };\n}\nmacro_rules! scratch {\n    () => {};\n}\n",
  "crates/conf/src/wide.rs": "use super::*;\n",
  "crates/conf/src/shim.rs": "pub fn run() {\n    scratch!();\n}\n",
  "crates/conf/src/fixture.rs": "use crate::{\n    schema,\n    vectors::{self, Case},\n};\n#[macro_export]\nmacro_rules! scratch {\n    () => {\n        $crate::fixture::new()\n    };\n}\n",
  "crates/conf/src/schema.rs": "pub fn check() -> usize {\n    crate::vectors::load(crate::PACKS)\n}\n",
  "crates/conf/src/terminal.rs": "pub fn deadline() {}\n#[cfg(test)]\nmod tests {\n    use super::*;\n}\n",
  "crates/conf/src/test_paths.rs": "pub fn root() {}\n",
  "crates/conf/src/vectors.rs": "pub fn load() {}\n",
  "crates/conf/src/unlisted.rs": "pub fn loose() {}\n",
  "crates/conf/tests/it/main.rs": "mod contract;\nmod schema;\n",
  "crates/conf/tests/it/contract.rs": "use adlc_conformance::terminal;\n",
  "crates/conf/tests/it/schema.rs": "use adlc_conformance::schema;\n",
  "crates/ev/Cargo.toml": '[package]\nname = "ev"\n',
  "crates/ev/src/lib.rs": "pub fn digest() {}\n",
  "crates/low/Cargo.toml": '[package]\nname = "low"\n\n[dependencies]\nev = { path = "../ev" }\n\n[dev-dependencies]\nadlc-conformance = { path = "../conf" }\n',
  "crates/low/src/lib.rs": "pub fn low() {}\n",
  "crates/low/tests/it/main.rs": "mod paths;\nmod plain;\n",
  "crates/low/tests/it/paths.rs": "use adlc_conformance::scratch;\n",
  "crates/low/tests/it/plain.rs": "use adlc_conformance::shim::run;\n",
  "crates/low/tests/more/main.rs": '#[cfg_attr(unix, path = "../it/paths.rs")]\nmod paths;\n',
  "crates/low/tests/support/shared.rs": "use adlc_conformance::test_paths::root;\n",
  "crates/tool/Cargo.toml": '[package]\nname = "tool"\n\n[dependencies]\nlow = { path = "../low" }\n',
  "crates/tool/src/lib.rs": "pub fn tool() {}\n",
  "crates/core/Cargo.toml":
    '[package]\nname = "adlc-next"\n\n[dependencies]\nlow = { path = "../low" }\n\n[target.\'cfg(unix)\'.dev-dependencies]\nadlc-conformance = { path = "../conf" }\n',
  "crates/core/src/lib.rs": "pub mod git;\n",
  "crates/core/src/git.rs": "#[cfg(test)]\nmod tests {\n    use adlc_conformance::fixture::Scratch;\n}\n",
  "crates/core/tests/suite/main.rs":
    'mod cli;\nmod deep;\nmod globbed;\nmod planning;\nmod serve;\nmod wide;\n#[path = "../../../low/tests/support/shared.rs"]\nmod shared;\n',
  "crates/core/tests/suite/deep.rs": "use adlc_conformance::deep;\n",
  "crates/core/tests/suite/globbed.rs": "use adlc_conformance::glob_all;\n",
  "crates/core/tests/suite/planning.rs": '#[path = "../../../conf/tests/it/contract.rs"]\nmod contract;\n',
  "crates/core/tests/suite/wide.rs": "use adlc_conformance::wide;\n",
  "crates/core/tests/suite/cli.rs": "use adlc_conformance::terminal::deadline;\n",
  "crates/core/tests/suite/serve.rs": "use adlc_conformance::{vectors::{self, Case}};\n",
  "crates/other/Cargo.toml": '[package]\nname = "other"\n\n[dev-dependencies]\nadlc-conformance = { path = "../conf" }\n',
  "crates/other/tests/it.rs": "use adlc_conformance as support;\n",
};

// The filters that many rows share: the tests that use terminal, every test of low that uses fixture, and every
// test of each crate that uses the support crate.
const terminal = "package(=adlc-conformance) | (binary_id(=adlc-next::suite) & test(/^cli::/)) | (binary_id(=adlc-next::suite) & test(/^deep::/)) | (binary_id(=adlc-next::suite) & test(/^planning::/)) | (binary_id(=adlc-next::suite) & test(/^wide::/))";
const low = "(binary_id(=low::it) & test(/^paths::/)) | (binary_id(=low::it) & test(/^plain::/)) | binary_id(=low::more)";
const every = "package(=adlc-conformance) | package(=adlc-next) | package(=low) | package(=other)";
// Each row: a name, the changed file, the crates and the filter that the plan selects, and an optional edit of the
// workspace: files to write over supportFiles, or a change to the workspace that workspaceIn read.
const tool = (deps: string) => ({ "crates/tool/Cargo.toml": `[package]\nname = "tool"\n\n${deps}` });
const supportCases: [string, string, string[], string, (Record<string, string> | ((workspace: Workspace) => void))?][] = [
  ["one module: its users' test modules, also through a support-crate test file that another crate includes",
    "crates/conf/src/terminal.rs", ["adlc-conformance", "adlc-next", "other"], `${terminal} | binary_id(=other::it)`],
  ["a module that others use: their users too, through a macro and a unit test", "crates/conf/src/vectors.rs",
    ["adlc-conformance", "adlc-next", "low", "other"],
    `package(=adlc-conformance) | package(=adlc-next) | ${low} | binary_id(=other::it)`],
  ["a module whose macro another module calls: that module's users too", "crates/conf/src/fixture.rs",
    ["adlc-conformance", "adlc-next", "low", "other"],
    `package(=adlc-conformance) | package(=adlc-next) | ${low} | binary_id(=other::it)`],
  ["a module that defines a macro that another module also defines: the users of the macro", "crates/conf/src/glob.rs",
    ["adlc-conformance", "adlc-next", "low", "other"],
    `package(=adlc-conformance) | (binary_id(=adlc-next::suite) & test(/^deep::/)) | (binary_id(=adlc-next::suite) & test(/^globbed::/)) | (binary_id(=adlc-next::suite) & test(/^wide::/)) | ${low} | binary_id(=other::it)`],
  ["a module that only its own users and the glob users use", "crates/conf/src/shim.rs", ["adlc-conformance", "adlc-next", "low", "other"],
    "package(=adlc-conformance) | (binary_id(=adlc-next::suite) & test(/^deep::/)) | (binary_id(=adlc-next::suite) & test(/^wide::/)) | (binary_id(=low::it) & test(/^plain::/)) | binary_id(=other::it)"],
  ["a file of a module's folder: as its module", "crates/conf/src/terminal/inner.rs", ["adlc-conformance", "adlc-next", "other"],
    `${terminal} | binary_id(=other::it)`],
  ["a module that a shared support file and a $crate path in a macro use: each crate that includes the file, the macro's users",
    "crates/conf/src/test_paths.rs", ["adlc-conformance", "adlc-next", "low", "other"],
    "package(=adlc-conformance) | (binary_id(=adlc-next::suite) & test(/^deep::/)) | (binary_id(=adlc-next::suite) & test(/^globbed::/)) | (binary_id(=adlc-next::suite) & test(/^wide::/)) | binary_id(=adlc-next::suite) | package(=low) | binary_id(=other::it)"],
  ["src/lib.rs: the crates whose tests use it, not the crates that depend on those", "crates/conf/src/lib.rs",
    ["adlc-conformance", "adlc-next", "low", "other"], every],
  ["a file that src/lib.rs does not declare: as src/lib.rs", "crates/conf/src/unlisted.rs", ["adlc-conformance", "adlc-next", "low", "other"], every],
  ["a module that src/lib.rs declares at another path: as src/lib.rs", "crates/conf/src/moved.rs",
    ["adlc-conformance", "adlc-next", "low", "other"], every],
  ["build.rs: as src/lib.rs", "crates/conf/build.rs", ["adlc-conformance", "adlc-next", "low", "other"], every],
  ["a crate that the support crate's tests use: not the support crate's users", "crates/ev/src/lib.rs",
    ["adlc-conformance", "adlc-next", "ev", "low", "tool"],
    "package(=adlc-conformance) | package(=adlc-next) | package(=ev) | package(=low) | package(=tool)"],
  ["a crate whose files the script did not read: all its tests", "crates/conf/src/terminal.rs",
    ["adlc-conformance", "adlc-next", "low", "other"], `${terminal} | package(=low) | binary_id(=other::it)`,
    (workspace) => { workspace.get("low")!.sources = undefined; }],
  ["a normal dependency on the support crate: as src/lib.rs, and its dependents", "crates/conf/src/terminal.rs",
    ["adlc-conformance", "adlc-next", "low", "other", "tool"], "package(=adlc-conformance) | package(=adlc-next) | package(=low) | package(=other) | package(=tool)",
    tool('[dependencies]\nadlc-conformance = { path = "../conf" }\n')],
  ["a normal and a dev dependency on the support crate: a normal one", "crates/conf/src/terminal.rs",
    ["adlc-conformance", "adlc-next", "low", "other", "tool"], "package(=adlc-conformance) | package(=adlc-next) | package(=low) | package(=other) | package(=tool)",
    tool('[dependencies]\nadlc-conformance = { path = "../conf" }\n\n[dev-dependencies]\nadlc-conformance = { path = "../conf", features = [] }\n')],
  ["a build dependency on the support crate: a normal one", "crates/conf/src/terminal.rs",
    ["adlc-conformance", "adlc-next", "low", "other", "tool"], "package(=adlc-conformance) | package(=adlc-next) | package(=low) | package(=other) | package(=tool)",
    tool('[build-dependencies]\nadlc-conformance = { path = "../conf" }\n')],
  ["a dev dependency on the support crate by another name: as src/lib.rs", "crates/conf/src/terminal.rs",
    ["adlc-conformance", "adlc-next", "low", "other"], every, {
      "crates/other/Cargo.toml": '[package]\nname = "other"\n\n[dev-dependencies]\nsupport = { package = "adlc-conformance", path = "../conf" }\n',
      "crates/other/tests/it.rs": "use support::fixture;\n",
    }],
  ["a dev dependency in its own table under its own name: the module rule", "crates/conf/src/terminal.rs",
    ["adlc-conformance", "adlc-next", "other"], `${terminal} | binary_id(=other::it)`,
    { "crates/other/Cargo.toml": '[package]\nname = "other"\n\n[dev-dependencies.adlc-conformance]\npath = "../conf"\n' }],
  ["a renamed dev dependency in its own table: as src/lib.rs", "crates/conf/src/terminal.rs",
    ["adlc-conformance", "adlc-next", "low", "other"], every, {
      "crates/other/Cargo.toml": '[package]\nname = "other"\n\n[dev-dependencies.support]\npackage = "adlc-conformance"\npath = "../conf"\n',
      "crates/other/tests/it.rs": "use support::fixture;\n",
    }],
];

test("a change to the support crate tests only the tests that can use the change", () => {
  const write = (edit?: Record<string, string>) => {
    const root = mkdtempSync(join(tmpdir(), "ci-changes-"));
    for (const [path, text] of Object.entries({ ...supportFiles, ...edit })) {
      mkdirSync(join(root, path, ".."), { recursive: true });
      writeFileSync(join(root, path), text);
    }
    return root;
  };
  const roots = [write()];
  try {
    const found = workspaceIn(roots[0]);
    assert.deepEqual(found.get("core")!.devDeps, ["adlc-conformance"]);
    assert.deepEqual(found.get("low")!.devDeps, ["adlc-conformance"]);
    for (const [name, file, packages, filter, edit] of supportCases) {
      const root = write(typeof edit === "function" ? undefined : edit);
      roots.push(root);
      const workspace = workspaceIn(root);
      if (typeof edit === "function") edit(workspace);
      const result = plan("pull_request", [file], workspace);
      assert.deepEqual([result.packages, result.filter], [packages, filter], name);
    }
  } finally {
    for (const root of roots) rmSync(root, { recursive: true, force: true });
  }
});

// A workspace for the coverage map: adlc uses base and derive, a procedural macro crate. The map has a row for
// each library file of base and adlc but new.rs, which is new, and one for the build script of base. lib.rs of adlc reads table.rs with
// include_str!, and macros.rs defines a macro. gone.rs was deleted. The unit test module engine::replay_tests reads a
// fixture with include_str!, and the map's row of engine.rs does not list its tests.
const sourced = (name: string, deps: string[], sources: Record<string, string>, procMacro = false): Crate => {
  const files = new Map(Object.entries(sources));
  const isTest = (path: string) => /^tests\/|(?:^|\/)(?:[^/]*_tests|tests)\.rs$/.test(path);
  const tests = new Map([...files].filter(([path]) => isTest(path)));
  const library = [...files].filter(([path]) => !isTest(path)).map(([, text]) => text).join("\n");
  return { name, deps, devDeps: [], library, tests, modules: new Map([["it", new Set(["cli", "plan"])]]), sources: files, procMacro };
};
const mapped: Workspace = new Map([
  ["core", sourced("adlc", ["base", "derive"], {
    "src/lib.rs": 'mod engine;\nmod macros;\nmod new;\nconst TABLE: &str = include_str!("table.rs");\n',
    "src/engine.rs": "pub fn run() {}\n#[cfg(test)]\nmod replay_tests;\n",
    "src/engine/replay_tests.rs": 'const RECORDED: &str = include_str!("../../tests/fixtures/recorded.jsonl");\n', "src/macros.rs": "macro_rules! step {\n    () => {};\n}\n", "src/new.rs": "pub fn later() {}\n",
    "src/table.rs": "pub fn rows() {}\n", "tests/it/main.rs": "mod cli;\nmod plan;\n", "tests/it/cli.rs": "#[test]\nfn runs() {}\n",
  })],
  ["base", sourced("base", [], { "src/lib.rs": "mod parse;\n", "src/parse.rs": "pub fn parse() {}\n", "build.rs": "fn main() {}\n" })],
  ["derive", sourced("derive", [], { "src/lib.rs": "pub fn derive() {}\n" }, true)],
]);
const coverage: Coverage = {
  commit: "c".repeat(40),
  files: new Map(Object.entries({
    "crates/core/src/engine.rs": ["adlc engine::tests::unit", "adlc::it cli::runs"],
    "crates/core/src/macros.rs": ["adlc::it plan::steps"],
    "crates/core/src/table.rs": ["adlc::it plan::steps"],
    "crates/core/src/gone.rs": ["adlc::it plan::steps"],
    "crates/base/src/lib.rs": ["base parse::tests::reads"],
    "crates/base/build.rs": ["base parse::tests::reads"],
    "crates/base/src/parse.rs": ["base parse::tests::reads", "adlc::it plan::steps", "adlc::it plan::r#loop"],
    "crates/derive/src/lib.rs": ["adlc::it cli::runs"],
  })),
};
// The map with a row so long that its filter would pass the limit.
const crowded: Coverage = {
  ...coverage,
  files: new Map([...coverage.files, ["crates/core/src/engine.rs", Array.from({ length: 6000 }, (_, i) => `adlc::it cli::case_${i}`)]]),
};
const engineTests = "(binary_id(=adlc) & test(/^(?:engine::tests::unit)$/)) | (binary_id(=adlc::it) & test(/^(?:cli::runs)$/))";
const wholeBase = "package(=adlc) | package(=base)";
// Each row: a name, the changed files, the map (or none), and the crates and the filter that the plan selects.
const coverageCases: [string, string[], Coverage | undefined, string[] | null, string | null][] = [
  ["map used: a library file runs the tests in its row", ["crates/core/src/engine.rs"], coverage, ["adlc"], engineTests],
  ["map used: a file of a dependency runs its row's tests in each crate, not every test of its dependents", ["crates/base/src/parse.rs"],
    coverage, ["adlc", "base"],
    "(binary_id(=adlc::it) & test(/^(?:plan::r#loop|plan::steps)$/)) | (binary_id(=base) & test(/^(?:parse::tests::reads)$/))"],
  ["map used, with a test change: the row's tests and the changed test module", ["crates/core/src/engine.rs", "crates/core/tests/it/plan.rs"],
    coverage, ["adlc"], `(binary_id(=adlc::it) & test(/^plan::/)) | ${engineTests}`],
  ["a row whose filter is too long: each of its test binaries", ["crates/core/src/engine.rs", "crates/base/src/parse.rs"], crowded,
    ["adlc", "base"], "binary_id(=adlc::it) | binary_id(=base)"],
  ["no map, or a map older than the base that does not fit it: whole crates", ["crates/core/src/engine.rs"], undefined, ["adlc"],
    "package(=adlc)"],
  ["a file with no row: its crate", ["crates/core/src/new.rs"], coverage, ["adlc"], "package(=adlc)"],
  ["a deleted file: its crate", ["crates/core/src/gone.rs"], coverage, ["adlc"], "package(=adlc)"],
  ["a file with no row and a file with one: the crate covers the row", ["crates/core/src/new.rs", "crates/core/src/engine.rs"], coverage,
    ["adlc"], "package(=adlc)"],
  ["a build file: its crate and its dependents", ["crates/base/build.rs"], coverage, ["adlc", "base"], wholeBase],
  ["a manifest: its crate and its dependents", ["crates/base/Cargo.toml"], coverage, ["adlc", "base"], wholeBase],
  ["Cargo.lock: every crate", ["Cargo.lock", "crates/core/src/engine.rs"], coverage, null, null],
  ["a file that include_str! reads: its crate", ["crates/core/src/table.rs"], coverage, ["adlc"], "package(=adlc)"],
  ["a file that defines a macro: its crate", ["crates/core/src/macros.rs"], coverage, ["adlc"], "package(=adlc)"],
  ["map used, with a change to a unit test module that reads a fixture: the row's tests and that module",
    ["crates/core/src/engine.rs", "crates/core/src/engine/replay_tests.rs"], coverage, ["adlc"],
    `(binary_id(=adlc) & test(/^engine::replay_tests::/)) | ${engineTests}`],
  ["a fixture that a unit test module reads: its crate", ["crates/core/tests/fixtures/recorded.jsonl"], coverage, ["adlc"],
    "package(=adlc)"],
  ["a procedural macro crate: it and its dependents", ["crates/derive/src/lib.rs"], coverage, ["adlc", "derive"],
    "package(=adlc) | package(=derive)"],
];

test("with a coverage map, a library change tests only the tests whose code ran the file", () => {
  for (const [name, files, map, packages, filter] of coverageCases) {
    const result = plan("pull_request", files, mapped, new Map(), new Map(), map);
    assert.deepEqual([result.packages, result.filter], [packages, filter], name);
  }
  assert.equal(plan("push", ["crates/core/src/engine.rs"], mapped, new Map(), new Map(), coverage).packages, null);
  // A map older than a crate rename names a package that the workspace lacks; the row's crate runs whole tests.
  const renamed: Coverage = {
    commit: "c".repeat(40),
    files: new Map([["crates/core/src/engine.rs", ["old-name::it cli::runs"]]]),
  };
  const result = plan("pull_request", ["crates/core/src/engine.rs"], mapped, new Map(), new Map(), renamed);
  assert.deepEqual([result.packages, result.filter], [["adlc"], "package(=adlc)"]);
});

test("a coverage map row for a split test target maps each test to the target that now declares its module", () => {
  const split = new Map(mapped).set("core", {
    ...mapped.get("core")!,
    tests: new Map([["tests/first/cli.rs", "#[test]\nfn runs() {}\n"], ["tests/second/plan.rs", "#[test]\nfn steps() {}\n"]]),
    modules: new Map([["first", new Set(["cli"])], ["second", new Set(["plan"])]]),
  });
  const old: Coverage = {
    commit: "c".repeat(40),
    files: new Map([["crates/core/src/engine.rs", ["adlc::it cli::runs", "adlc::it plan::steps"]]]),
  };
  const result = plan("pull_request", ["crates/core/src/engine.rs"], split, new Map(), new Map(), old);
  assert.deepEqual([result.packages, result.filter], [["adlc"],
    "(binary_id(=adlc::first) & test(/^(?:cli::runs)$/)) | (binary_id(=adlc::second) & test(/^(?:plan::steps)$/))"]);
  // A test whose module no target declares runs the whole package, never a filter for the missing binary.
  const unknown: Coverage = {
    commit: "c".repeat(40),
    files: new Map([["crates/core/src/engine.rs", ["adlc::it gone::missing"]]]),
  };
  const fallback = plan("pull_request", ["crates/core/src/engine.rs"], split, new Map(), new Map(), unknown);
  assert.deepEqual([fallback.packages, fallback.filter], [["adlc"], "package(=adlc)"]);
});

// Each row: a name, the commit of the map and the commit of the base, by name, and whether the map fits.
const fitCases: [string, string, string, boolean | RegExp][] = [
  ["map used: its commit is the base", "added", "added", true],
  ["map used: older than the base, which changed only files", "added", "changed", true],
  ["map used: older than the base, which added a file outside crates/", "changed", "docs", true],
  ["map used: older than the base, where main added a file under crates/ since", "first", "added", true],
  ["map used: as old as the age limit allows", "docs", "limit", true],
  ["a map older than the age limit", "changed", "limit", new RegExp(`${MAX_MAP_AGE_DAYS + 1} days older than the base, more than ${MAX_MAP_AGE_DAYS}`)],
  ["a map newer than the base", "changed", "first", /no ancestor of the base/],
  ["a map of another branch", "side", "changed", /no ancestor of the base/],
  ["a map of an unknown commit", "unknown", "changed", /no ancestor of the base/],
];

test("a coverage map fits a base only when its commit is an ancestor and not older than the age limit", () => {
  const root = mkdtempSync(join(tmpdir(), "ci-changes-"));
  const git = (...args: string[]) => execFileSync("git", ["-C", root, ...args], {
    encoding: "utf8",
    env: { ...process.env, GIT_CONFIG_GLOBAL: "/dev/null", GIT_CONFIG_NOSYSTEM: "1" },
  }).trim();
  // Each commit is `day` days after the first one.
  const commit = (path: string, text: string, day: number) => {
    mkdirSync(join(root, path, ".."), { recursive: true });
    writeFileSync(join(root, path), text);
    git("add", ".");
    const date = `${1_800_000_000 + day * 86400} +0000`;
    execFileSync("git", ["-C", root, "commit", "--quiet", "-m", path], {
      env: { ...process.env, GIT_CONFIG_GLOBAL: "/dev/null", GIT_CONFIG_NOSYSTEM: "1", GIT_AUTHOR_DATE: date, GIT_COMMITTER_DATE: date },
    });
    return git("rev-parse", "HEAD");
  };
  try {
    git("init", "--quiet", "--initial-branch=main");
    git("config", "user.email", "ci@example.invalid");
    git("config", "user.name", "CI");
    const commits: Record<string, string> = { unknown: "d".repeat(40) };
    commits.first = commit("crates/a/src/lib.rs", "pub fn a() {}\n", 0);
    commits.added = commit("crates/a/src/new.rs", "pub fn b() {}\n", 1);
    commits.changed = commit("crates/a/src/lib.rs", "pub fn a() { b() }\n", 2);
    commits.docs = commit("docs/notes.md", "Notes.\n", 3);
    // The age limit after docs, and one day more after changed.
    commits.limit = commit("docs/later.md", "Later.\n", 3 + MAX_MAP_AGE_DAYS);
    git("switch", "--quiet", "-c", "side", commits.first);
    commits.side = commit("crates/a/src/side.rs", "pub fn c() {}\n", 1);
    const path = join(root, "map.json");
    for (const [name, mapAt, baseAt, fits] of fitCases) {
      writeFileSync(path, JSON.stringify({ commit: commits[mapAt], files: { "crates/a/src/lib.rs": ["a a::tests::one"] } }));
      const found = coverageIn(path, commits[baseAt], root);
      if (fits === true) assert.deepEqual(found, { commit: commits[mapAt], files: new Map([["crates/a/src/lib.rs", ["a a::tests::one"]]]) }, name);
      else assert.match(String(found), fits as RegExp, name);
    }
    assert.match(String(coverageIn(join(root, "none.json"), commits.changed, root)), /No coverage map/);
    for (const map of [{ commit: commits.first, files: { "crates/a/src/lib.rs": "a a::tests::one" } }, { commit: "main", files: {} }]) {
      writeFileSync(path, JSON.stringify(map));
      assert.match(String(coverageIn(path, commits.changed, root)), /does not have the shape/, JSON.stringify(map));
    }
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
