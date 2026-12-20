import assert from "node:assert/strict";
import { execFileSync } from "node:child_process";
import { mkdirSync, mkdtempSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import test from "node:test";
import {
  bodySpans, changedFiles, changedLines, code, dataIn, MAP_FILTER_LIMIT, mapFilters, mapUse, packageArgs, plan, readCoverage, readersOf, scriptsIn, withDependents,
  workspaceIn, type Crate, type MapUse, type Scripts, type Workspace,
} from "./ci-changes.ts";
import type { CoverageMap } from "./coverage-map.ts";

const crate = (name: string, deps: string[], library = "", tests: Record<string, string> = {}, modules: Record<string, string[]> = {}): Crate => ({
  name, deps, library, tests: new Map(Object.entries(tests)),
  modules: new Map(Object.entries(modules).map(([target, names]) => [target, new Set(names)])),
});

// A synthetic workspace with the shape of this one: a hub on top that builds the binary, a shared
// middle crate, a leaf, an unrelated crate, test support that every crate uses as a dev dependency, and a crate
// whose spec test module reads the committed run folders. adlc-core's beta module runs a Node test, and the
// conformance library runs a Node driver. leaf's support file includes a sibling file. pair has three targets:
// one includes a module of `it` by a relative path, and one includes another module of `it` from an inline module.
const workspace: Workspace = new Map([
  ["adlc-core", crate("adlc-core", ["middle", "leaf", "adlc-conformance"], 'check("adapters/opencode/entry.ts")', {
    "tests/it/main.rs": "mod alpha;\nmod beta;\n#[path = \"../../../leaf/tests/support/repo.rs\"]\nmod fixture;\n",
    "tests/it/alpha.rs": 'read("docs/contract.md")',
    "tests/it/beta.rs": 'run("adapters/opencode/test/plugin.test.mjs")',
  }, { it: ["alpha", "beta"] })],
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
    'const core = new URL("./fake-core.mjs", import.meta.url);', "const other = new URL(`./${name}.mjs`, import.meta.url);",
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
  ["adapters/opencode/test/fake-context.mjs", 'process.env.ADLC_NEXT_BIN ||= new URL("./fake-core.mjs", import.meta.url);'],
  ["adapters/opencode/test/load-plugin.mjs", 'copyFileSync(new URL("../undo.mjs", import.meta.url), dir);\ncopyFileSync(new URL("../entry.ts", import.meta.url), dir);'],
  ["adapters/opencode/test/unrun.test.mjs", 'import "./only-unrun.mjs";'],
  ["adapters/opencode/test/loop-a.mjs", 'import "./loop-b.mjs";'],
  ["adapters/opencode/test/loop-b.mjs", 'import "./loop-a.mjs";'],
]);
// The data files of that workspace. A config runs a helper by its full path. A workflow and a Markdown file name
// helpers too, but they run no test.
const data: Scripts = new Map([
  ["config/runner.toml", 'command = "node adapters/opencode/test/runner.mjs"'],
  [".github/workflows/node.yml", "run: node adapters/opencode/test/fake-core.mjs"],
  ["notes/helpers.md", "See adapters/opencode/test/fake-context.mjs."],
]);
const pr = (files: string[]) => plan("pull_request", files, workspace, scripts, data);

test("a pull request of docs and run data skips the Rust jobs", () => {
  assert.deepEqual(pr(["docs/how-it-works.md", "docs/decisions/worktrees.md", ".adlc/changes/T-sample/ticket.json"]), {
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
  ["a test module that another target includes by a relative path: that target too", ["crates/pair/tests/it/delta.rs"], ["pair"],
    "(binary_id(=pair::it) & test(/^delta::/)) | binary_id(=pair::more)"],
  ["a doc that an included test module reads: each target that compiles the module", ["docs/delta.md"], ["pair"],
    "(binary_id(=pair::it) & test(/^delta::/)) | binary_id(=pair::more)"],
  ["a test module that a path in an inline module may name: the whole crate", ["crates/pair/tests/it/epsilon.rs"], ["pair"],
    "package(=pair)"],
  ["a file that a support file includes, which another crate includes: that crate's target too",
    ["crates/leaf/tests/support/command.rs"], ["adlc-core", "leaf"], "binary_id(=adlc-core::it) | package(=leaf)"],
  ["a doc that one test module reads: that module", ["docs/contract.md"], ["adlc-core"], "(binary_id(=adlc-core::it) & test(/^alpha::/))"],
  ["a vector that one module names: it and the conformance tests", ["conformance/vectors/lint/rust.jsonl"], ["adlc-conformance", "middle"],
    "package(=adlc-conformance) | (binary_id(=middle::it) & test(/^gamma::/))"],
  ["a vector that the conformance library runs: conformance and the binary's tests",
    ["conformance/vectors/adapter/serve.jsonl"], ["adlc-conformance", "adlc-core"], "package(=adlc-conformance) | package(=adlc-core)"],
  ["a data file that a library includes: that crate and its dependents", ["packs/rust/pack.json"], ["adlc-core", "leaf", "middle"],
    "package(=adlc-core) | package(=leaf) | package(=middle)"],
  ["a library change covers the tests that the other changes need", ["crates/middle/src/lib.rs", "docs/contract.md"],
    ["adlc-core", "middle"], "package(=adlc-core) | package(=middle)"],
  ["a run folder's spec and other run data: only the spec test module",
    [".adlc/changes/T-sample/spec.md", ".adlc/changes/T-sample/ticket.json", ".adlc/changes/T-sample/review-verdicts.json"],
    ["adlc-ticket"], "(binary_id(=adlc-ticket::it) & test(/^spec::/))"],
  ["a test helper that a named test reads, also through another helper: only that test",
    ["adapters/opencode/test/fake-core.mjs"], ["adlc-core"], "(binary_id(=adlc-core::it) & test(/^beta::/))"],
  ["a test helper that a named test imports: only that test", ["adapters/opencode/test/fake-context.mjs"], ["adlc-core"],
    "(binary_id(=adlc-core::it) & test(/^beta::/))"],
  ["a test helper that a named test and the conformance driver read: both", ["adapters/opencode/test/load-plugin.mjs"],
    ["adlc-conformance", "adlc-core"], "package(=adlc-conformance) | package(=adlc-core)"],
  ["an adapter file that a crate's library and a helper of the conformance driver name: the crate and the driver's tests",
    ["adapters/opencode/entry.ts"], ["adlc-conformance", "adlc-core"], "package(=adlc-core) | package(=adlc-conformance)"],
  ["a helper that the driver imports without an extension: the driver's tests too", ["adapters/opencode/test/bare.mjs"],
    ["adlc-conformance", "adlc-core"], "package(=adlc-conformance) | package(=adlc-core)"],
  ["a TypeScript helper that the driver imports as .js: the driver's tests too", ["adapters/opencode/test/typed.ts"],
    ["adlc-conformance", "adlc-core"], "package(=adlc-conformance) | package(=adlc-core)"],
  ["a helper that the driver imports with a query: the driver's tests too", ["adapters/opencode/test/queried.mjs"],
    ["adlc-conformance", "adlc-core"], "package(=adlc-conformance) | package(=adlc-core)"],
  ["a helper that the driver reads from a list of names: the driver's tests too", ["adapters/opencode/test/listed.mjs"],
    ["adlc-conformance", "adlc-core"], "package(=adlc-conformance) | package(=adlc-core)"],
  ["a file of a folder that the driver lists with readdir: the driver's tests too", ["adapters/opencode/test/listed/case.json"],
    ["adlc-conformance", "adlc-core"], "package(=adlc-conformance) | package(=adlc-core)"],
  ["a file of a folder that the driver lists with a glob: the driver's tests too", ["adapters/opencode/test/globbed/case.json"],
    ["adlc-conformance", "adlc-core"], "package(=adlc-conformance) | package(=adlc-core)"],
  ["a helper that a config names by its full path: the config's tests too", ["adapters/opencode/test/runner.mjs"],
    ["adlc-core", "other"], "(binary_id(=adlc-core::it) & test(/^beta::/)) | binary_id(=other::runner)"],
  ["the conformance library: every crate", ["crates/adlc-conformance/src/core.rs"], null, null],
  ["Cargo.lock: every crate", ["crates/adlc-core/src/lib.rs", "Cargo.lock"], null, null],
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

// The workspace above with library sources, a procedural macro crate that adlc-core uses, and a coverage map of it.
// middle's library includes generated.rs and reads template.rs as text, and its test target loads shared.rs with #[path].
// Every file of middle has a row, some of them empty, and plain.rs has two functions: lines 1 to 5 and 7 to 12. The
// map holds every test of adlc-core, derive and middle, none of leaf, and a test of a crate that the head deleted.
const sourced = (base: Crate, sources: Record<string, string>, more: Partial<Crate> = {}): Crate =>
  ({ ...base, ...more, sources: new Map([...base.tests, ...Object.entries(sources)]) });
const fn = "pub fn run() {\n    work();\n}\n";
const mapWorkspace: Workspace = new Map(workspace)
  .set("adlc-core", sourced({ ...workspace.get("adlc-core")!, deps: [...workspace.get("adlc-core")!.deps, "derive"] }, { "src/lib.rs": fn }))
  .set("middle", sourced(workspace.get("middle")!, {
    "src/lib.rs": 'pub mod plain;\ninclude!("generated.rs");\nconst TEMPLATE: &str = include_str!(concat!(env!("CARGO_MANIFEST_DIR"), "/src/template.rs"));\n',
    "tests/it/main.rs": 'mod gamma;\n#[path = "../../src/shared.rs"]\nmod shared;\n', "build.rs": fn, "src/shared.rs": fn,
    "src/plain.rs": fn, "src/wide.rs": fn, "src/empty.rs": fn, "src/new.rs": fn, "src/generated.rs": fn, "src/template.rs": fn,
    "src/macros.rs": "macro_rules! twice {\n    ($e:expr) => { $e; $e };\n}\n", "src/sizes.rs": "pub const fn size() -> usize {\n    4\n}\n",
  }))
  .set("leaf", sourced(workspace.get("leaf")!, { "src/lib.rs": fn }))
  .set("derive", sourced(crate("derive", []), { "src/lib.rs": fn }, { procMacro: true }));
const coverageMap: CoverageMap = {
  version: 1, commit: "c".repeat(40), commits: ["c".repeat(40)], crates: ["adlc-core", "derive", "middle"],
  tests: ["adlc-core adlc_unit", "adlc-core::it alpha::reads", "adlc-core::it beta::runs", "derive derive_unit", "middle middle_unit", "middle::it gamma::loads",
    "gone::it old"],
  files: Object.fromEntries([
    ["crates/middle/src/plain.rs", [1, 5, 6]], ["crates/middle/src/wide.rs", [0, 1, 2, 5]], ["crates/middle/src/empty.rs", []],
    ["crates/middle/src/macros.rs", [5]], ["crates/middle/src/sizes.rs", [5]], ["crates/middle/src/generated.rs", [5]],
    ["crates/middle/src/template.rs", [5]], ["crates/middle/src/gone.rs", [5]], ["crates/middle/src/shared.rs", [5]],
    ["crates/middle/build.rs", [5]], ["crates/middle/Cargo.toml", [5]], ["crates/middle/src/table.json", [5]], ["crates/leaf/src/lib.rs", [2]], ["crates/derive/src/lib.rs", [3]],
  ]),
  spans: {},
};
for (const file of Object.keys(coverageMap.files)) coverageMap.spans[file] = file.endsWith("plain.rs") ? [[1, 5], [7, 12]] : [[1, 9]];
// The selections without a map: middle's library, and each other crate's.
const middleCrates = "package(=adlc-core) | package(=middle)";
// Each row: a name, the changed files, the changed lines by file (every file that the row does not name has line 2
// changed; [n + 0.5, n + 0.5] adds lines after line n), the crates and the filter that the plan selects, whether the
// plan gets no map, and the files that changed between the map's commit and the base.
const mapCases: [string, string[], Record<string, [number, number][]>, string[] | null, string | null, boolean?, string[]?][] = [
  ["the map's row: only the tests that run the file, of the crates that the head has", ["crates/middle/src/plain.rs"], {}, ["adlc-core", "middle"],
    "(binary_id(=adlc-core::it) & (test(=alpha::reads))) | binary_id(=middle::it)"],
  ["a row with every test of a crate: that crate whole", ["crates/middle/src/wide.rs"], {}, ["adlc-core", "middle"],
    "package(=adlc-core) | binary_id(=middle::it)"],
  ["two changed files: both rows", ["crates/middle/src/plain.rs", "crates/middle/src/wide.rs"], {}, ["adlc-core", "middle"],
    "package(=adlc-core) | binary_id(=middle::it)"],
  ["lines added inside a function and a line removed in another: the row", ["crates/middle/src/plain.rs"],
    { "crates/middle/src/plain.rs": [[3.5, 3.5], [9, 9]] }, ["adlc-core", "middle"],
    "(binary_id(=adlc-core::it) & (test(=alpha::reads))) | binary_id(=middle::it)"],
  ["a file whose lines changed back to the map's commit: the row", ["crates/middle/src/plain.rs"], { "crates/middle/src/plain.rs": [] },
    ["adlc-core", "middle"], "(binary_id(=adlc-core::it) & (test(=alpha::reads))) | binary_id(=middle::it)"],
  ["a library change and a test change: the row and the test module", ["crates/middle/src/plain.rs", "crates/adlc-core/tests/it/beta.rs"], {},
    ["adlc-core", "middle"],
    "(binary_id(=adlc-core::it) & (test(=alpha::reads))) | (binary_id(=adlc-core::it) & test(/^beta::/)) | binary_id(=middle::it)"],
  ["no map: whole crates", ["crates/middle/src/plain.rs"], {}, ["adlc-core", "middle"], middleCrates, true],
  ["a line outside every function: whole crates", ["crates/middle/src/plain.rs"], { "crates/middle/src/plain.rs": [[6, 6]] },
    ["adlc-core", "middle"], middleCrates],
  ["lines added between two functions: whole crates", ["crates/middle/src/plain.rs"], { "crates/middle/src/plain.rs": [[5.5, 5.5]] },
    ["adlc-core", "middle"], middleCrates],
  ["a change to a function's first line, such as its name: whole crates", ["crates/middle/src/plain.rs"],
    { "crates/middle/src/plain.rs": [[7, 7]] }, ["adlc-core", "middle"], middleCrates],
  ["a change across two functions: whole crates", ["crates/middle/src/plain.rs"], { "crates/middle/src/plain.rs": [[4, 8]] },
    ["adlc-core", "middle"], middleCrates],
  ["a file whose changed lines are not known: whole crates", ["crates/middle/src/plain.rs"], { "crates/middle/src/plain.rs": undefined! },
    ["adlc-core", "middle"], middleCrates],
  ["a file with no row: whole crates", ["crates/middle/src/new.rs"], {}, ["adlc-core", "middle"], middleCrates],
  ["a file with an empty row: whole crates", ["crates/middle/src/empty.rs"], {}, ["adlc-core", "middle"], middleCrates],
  ["a file that the head deletes: whole crates", ["crates/middle/src/gone.rs"], {}, ["adlc-core", "middle"], middleCrates],
  ["a build script: whole crates", ["crates/middle/build.rs"], {}, ["adlc-core", "middle"], middleCrates],
  ["a manifest: whole crates", ["crates/middle/Cargo.toml"], {}, ["adlc-core", "middle"], middleCrates],
  ["Cargo.lock with a mapped file: every crate", ["crates/middle/src/plain.rs", "Cargo.lock"], {}, null, null],
  ["a file that defines a macro_rules! macro: whole crates", ["crates/middle/src/macros.rs"], {}, ["adlc-core", "middle"], middleCrates],
  ["a file that defines a const fn: whole crates", ["crates/middle/src/sizes.rs"], {}, ["adlc-core", "middle"], middleCrates],
  ["a file that include! reads: whole crates", ["crates/middle/src/generated.rs"], {}, ["adlc-core", "middle"], middleCrates],
  ["a data file under src/: whole crates", ["crates/middle/src/table.json"], {}, ["adlc-core", "middle"], middleCrates],
  ["a file that a test target loads with #[path]: whole crates", ["crates/middle/src/shared.rs"], {}, ["adlc-core", "middle"],
    middleCrates],
  ["a file that include_str! reads: whole crates", ["crates/middle/src/template.rs"], {}, ["adlc-core", "middle"], middleCrates],
  ["a procedural macro crate: it and its dependents", ["crates/derive/src/lib.rs"], {}, ["adlc-core", "derive"],
    "package(=adlc-core) | package(=derive)"],
  ["a crate whose tests the map does not hold: it and its dependents", ["crates/leaf/src/lib.rs"], {}, ["adlc-core", "leaf", "middle"],
    "package(=adlc-core) | package(=leaf) | package(=middle)"],
  ["a test file that changed after the map's commit: the row and that file's tests", ["crates/middle/src/plain.rs"], {}, ["adlc-core", "middle"],
    "(binary_id(=adlc-core::it) & (test(=alpha::reads))) | (binary_id(=adlc-core::it) & test(/^beta::/)) | binary_id(=middle::it)",
    false, ["crates/adlc-core/tests/it/beta.rs"]],
  ["a library file that changed after the map's commit inside a function: both rows", ["crates/middle/src/plain.rs"], {},
    ["adlc-core", "middle"], "package(=adlc-core) | binary_id(=middle::it)", false, ["crates/middle/src/wide.rs"]],
  ["a library file that changed after the map's commit outside a function: whole crates", ["crates/middle/src/plain.rs"],
    { "crates/middle/src/wide.rs": [[0.5, 0.5]] }, ["adlc-core", "middle"], middleCrates, false, ["crates/middle/src/wide.rs"]],
  ["a crate without rows that changed after the map's commit: it and its dependents", ["crates/middle/src/plain.rs"], {},
    ["adlc-core", "leaf", "middle"], "package(=adlc-core) | package(=leaf) | package(=middle)", false, ["crates/leaf/src/lib.rs"]],
  ["files that changed after the map's commit when the map selects no row: no more tests", ["crates/middle/src/new.rs"], {},
    ["adlc-core", "middle"], middleCrates, false, ["crates/leaf/src/lib.rs"]],
];

for (const [name, files, lines, packages, filter, noMap, since] of mapCases) {
  test(`coverage map: ${name}`, () => {
    const changed = new Map([...files, ...since ?? []].map((file): [string, [number, number][]] => [file, [[2, 2]]]));
    for (const [file, list] of Object.entries(lines)) {
      if (list === undefined) changed.delete(file);
      else changed.set(file, list);
    }
    const coverage: MapUse | undefined = noMap ? undefined : { map: coverageMap, lines: changed, since };
    const result = plan("pull_request", files, mapWorkspace, scripts, data, coverage);
    assert.deepEqual([result.packages, result.filter], [packages, filter]);
  });
}

// Each row: a name, the tests that the map holds, the indexes of the selected tests, and the filters by crate.
const long = (count: number) => Array.from({ length: count }, (_, at) => `big::it module_${at}::${"a_long_test_name_".repeat(4)}${at}`);
const filterCases: [string, string[], number[], [string, string][]][] = [
  ["some tests of a binary: those tests", ["one::it a", "one::it b", "one::it c"], [0, 2],
    [["one", "(binary_id(=one::it) & (test(=a) | test(=c)))"]]],
  ["every test of one of two binaries: that binary", ["one a", "one::it b"], [1], [["one", "binary_id(=one::it)"]]],
  ["every test of every binary: the crate", ["one a", "one::it b"], [0, 1], [["one", "package(=one)"]]],
  ["more tests than the limit holds: the binary whole", [...long(1000), "big other"], [...long(999).keys()], [["big", "binary_id(=big::it)"]]],
];

test("the map's tests become filters by crate, under the limit", () => {
  assert.ok(long(999).join(" | ").length > MAP_FILTER_LIMIT);
  for (const [name, tests, selected, filters] of filterCases) {
    assert.deepEqual(mapFilters({ ...coverageMap, tests }, new Set(selected)), filters, name);
  }
});

// Each row: a name, the source, the map's spans, and the spans from the bodies.
const bodyCases: [string, string, [number, number][], [number, number][]][] = [
  ["a signature on one line", "fn a() {\n    one();\n}\n", [[1, 3]], [[1, 3]]],
  ["a signature on four lines: from the brace", "pub fn a(\n    x: u32,\n    y: Vec<Vec<u8>>,\n) -> Result<(), E> {\n    one();\n}\n", [[1, 6]], [[4, 6]]],
  ["a where clause with a closure type", "fn a<F>(f: F)\nwhere\n    F: Fn(&str) -> Option<u32>,\n{\n    f(\"x\");\n}\n", [[1, 6]], [[4, 6]]],
  ["a comment with a brace in the signature", "fn a() // {\n    -> u32 {\n    1\n}\n", [[1, 4]], [[2, 4]]],
  ["a closure in a static: no body found", "static A: Lazy<u32> = Lazy::new(|| {\n    4\n});\n", [[1, 3]], []],
  ["two functions", "fn a() {\n}\nfn b(\n) {\n}\n", [[1, 2], [3, 5]], [[1, 2], [4, 5]]],
  ["a span past the end of the file", "fn a() {\n", [[3, 4]], []],
];

test("a function's span starts at the line of its body's brace", () => {
  for (const [name, text, spans, bodies] of bodyCases) assert.deepEqual(bodySpans(text, spans), bodies, name);
});

test("a pull request uses the coverage map only when its commit holds every file of the base", () => {
  const root = mkdtempSync(join(tmpdir(), "ci-changes-"));
  const git = (...args: string[]) => execFileSync("git", ["-C", root, ...args], {
    encoding: "utf8",
    env: { ...process.env, GIT_CONFIG_GLOBAL: "/dev/null", GIT_CONFIG_NOSYSTEM: "1" },
  }).trim();
  const commit = (files: Record<string, string>) => {
    for (const [path, text] of Object.entries(files)) {
      mkdirSync(join(root, path, ".."), { recursive: true });
      writeFileSync(join(root, path), text);
    }
    git("add", ".");
    git("commit", "--quiet", "-m", "change");
    return git("rev-parse", "HEAD");
  };
  const tree: Workspace = new Map([["a", crate("pkg-a", [])], ["b", crate("pkg-b", [])]]);
  try {
    git("init", "--quiet", "--initial-branch=main");
    git("config", "user.email", "ci@example.invalid");
    git("config", "user.name", "CI");
    const mapped = commit({ "crates/a/src/lib.rs": "fn a() {\n    one();\n}\n\nfn b() {\n    two();\n}\n" });
    const docs = commit({ "docs/new.md": "text\n", "crates/b/src/new.rs": "fn b() {}\n" });
    const added = commit({ "crates/a/src/new.rs": "fn c() {}\n" });
    const write = (map: unknown) => {
      writeFileSync(join(root, "map.json"), typeof map === "string" ? map : JSON.stringify(map));
      return join(root, "map.json");
    };
    const good = { ...coverageMap, commit: mapped, crates: ["pkg-a"] };
    // Each row: a name, the map file's text or undefined for no file, the base, and the commit of the map that
    // readCoverage returns, or the start of the reason that it gives.
    const rows: [string, unknown, string, string][] = [
      ["a map of an ancestor of the base, with files added only outside its crates", good, docs, mapped],
      ["a map of the base itself", good, mapped, mapped],
      ["no map", undefined, docs, "no map was restored"],
      ["a map that is not JSON", "{", docs, `${join(root, "map.json")} is not JSON`],
      ["a map of another version", { ...good, version: 2 }, docs, `${join(root, "map.json")} is not a coverage map`],
      ["a map of a commit after the base", { ...good, commit: docs }, mapped, `its commit ${docs.slice(0, 12)} is not an ancestor`],
      ["a map of a commit that the checkout does not hold", { ...good, commit: "d".repeat(40) }, docs, "its commit dddddddddddd is not an ancestor"],
      ["a map whose crate gained a file before the base", good, added, "crates/a/src/new.rs was added after its commit"],
    ];
    for (const [name, map, base, expected] of rows) {
      rmSync(join(root, "map.json"), { force: true });
      const path = map === undefined ? join(root, "map.json") : write(map);
      const result = readCoverage(path, base, tree, root);
      assert.ok(typeof result === "string" ? result.startsWith(expected) : result.commit === expected, `${name}: ${typeof result === "string" ? result : result.commit}`);
    }
    // The changed lines from the map's commit: an edit in a function, lines added after line 4, a file that did not
    // change, a new file, and a file whose name git quotes in a diff.
    const head = commit({
      "crates/a/src/lib.rs": "fn a() {\n    one(1);\n}\n\nmod x;\nfn b() {\n    two();\n}\n", "crates/a/src/\u00e9 [x].rs": "fn e() {}\n",
    });
    assert.deepEqual(
      [...changedLines(mapped, head, ["crates/a/src/lib.rs", "crates/b/src/missing.rs", "crates/a/src/new.rs", "crates/a/src/\u00e9 [x].rs"], root)],
      [["crates/a/src/lib.rs", [[2, 2], [4.5, 4.5]]], ["crates/b/src/missing.rs", []], ["crates/a/src/new.rs", [[0.5, 0.5]]],
        ["crates/a/src/\u00e9 [x].rs", [[0.5, 0.5]]]],
    );
    // The map's use for a pull request from `added` to `head`: the files that changed after the map's commit, the
    // lines of each library file, and spans from the bodies of the map's commit.
    const use = mapUse({ ...good, spans: { "crates/a/src/lib.rs": [[1, 3], [5, 7]], "crates/a/src/new.rs": [[1, 1]] } }, added, head, ["crates/a/src/lib.rs"], root);
    assert.deepEqual(use.since, ["crates/a/src/new.rs", "crates/b/src/new.rs"]);
    assert.deepEqual([...use.lines.keys()], ["crates/a/src/lib.rs", "crates/a/src/new.rs", "crates/b/src/new.rs"]);
    assert.deepEqual([use.map.spans["crates/a/src/lib.rs"], use.map.spans["crates/a/src/new.rs"]], [[[1, 3], [5, 7]], []]);
  } finally {
    rmSync(root, { recursive: true, force: true });
  }
});

test("a script names a file by a relative path in a quoted string", () => {
  const found = readersOf(scripts);
  assert.deepEqual(found.get("adapters/opencode/test/fake-core.mjs"), [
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

test("this repository's workspace reads, and a change to adlc-core's library tests only adlc-core", () => {
  const real = workspaceIn(join(import.meta.dirname, "..", ".."));
  assert.equal(plan("pull_request", ["crates/adlc-core/src/engine.rs"], real).filter, "package(=adlc-core)");
  // adlc-lint's tests do not use the conformance library, so a change to it does not test adlc-lint.
  const conformance = plan("pull_request", ["crates/adlc-conformance/src/core.rs"], real).packages;
  assert.ok(conformance?.includes("adlc-core") && !conformance.includes("adlc-lint"), String(conformance));
  // A committed spec runs only the test module that reads it. Other run data is no Rust work.
  const spec = ".adlc/changes/T-sample/spec.md";
  assert.equal(plan("pull_request", [spec], real).filter, "(binary_id(=adlc-ticket::it) & test(/^spec::/))");
  assert.equal(plan("pull_request", [".adlc/changes/T-sample/ticket.json"], real).rust, false);
  // When that module no longer reads the run folders, the script cannot tell who does.
  const moved = new Map(real).set("adlc-ticket", { ...real.get("adlc-ticket")!, tests: new Map() });
  assert.equal(plan("pull_request", [spec], moved).packages, null);
});

test("in this repository, a change to an OpenCode test helper tests every test that reads it, and not every crate", () => {
  const root = join(import.meta.dirname, "..", "..");
  const real = workspaceIn(root);
  const scripts = scriptsIn(root);
  const named = readersOf(scripts);
  const filterOf = (file: string) => plan("pull_request", [file], real, scripts).filter;
  // The adapter's entry is named by adlc-core's library, and the conformance driver runs it through a helper.
  assert.match(plan("pull_request", ["adapters/opencode/index.ts"], real, scripts, dataIn(root)).filter ?? "", /package\(=adlc-conformance\)/);
  const folder = "adapters/opencode/test";
  const helpers = [...scripts.keys()].filter((path) => path.startsWith(`${folder}/`) && !path.endsWith(".test.mjs"));
  const tests = [...scripts.keys()].filter((path) => path.startsWith(`${folder}/`) && path.endsWith(".test.mjs"));
  assert.ok(tests.length > 0 && helpers.includes(`${folder}/fake-core.mjs`), String(helpers));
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
//   another module, and a support file that adlc-core includes. tool uses low.
// - adlc-core's tests use terminal, deep, glob_all!, wide and vectors, and include adlc-conformance's test file.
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
    '[package]\nname = "adlc-core"\n\n[dependencies]\nlow = { path = "../low" }\n\n[target.\'cfg(unix)\'.dev-dependencies]\nadlc-conformance = { path = "../conf" }\n',
  "crates/core/src/lib.rs": "pub mod git;\n",
  "crates/core/src/git.rs": "#[cfg(test)]\nmod tests {\n    use adlc_conformance::fixture::Scratch;\n}\n",
  "crates/core/tests/it/main.rs":
    'mod cli;\nmod deep;\nmod globbed;\nmod planning;\nmod serve;\nmod wide;\n#[path = "../../../low/tests/support/shared.rs"]\nmod shared;\n',
  "crates/core/tests/it/deep.rs": "use adlc_conformance::deep;\n",
  "crates/core/tests/it/globbed.rs": "use adlc_conformance::glob_all;\n",
  "crates/core/tests/it/planning.rs": '#[path = "../../../conf/tests/it/contract.rs"]\nmod contract;\n',
  "crates/core/tests/it/wide.rs": "use adlc_conformance::wide;\n",
  "crates/core/tests/it/cli.rs": "use adlc_conformance::terminal::deadline;\n",
  "crates/core/tests/it/serve.rs": "use adlc_conformance::{vectors::{self, Case}};\n",
  "crates/other/Cargo.toml": '[package]\nname = "other"\n\n[dev-dependencies]\nadlc-conformance = { path = "../conf" }\n',
  "crates/other/tests/it.rs": "use adlc_conformance as support;\n",
};

// The filters that many rows share: the tests that use terminal, every test of low that uses fixture, and every
// test of each crate that uses the support crate.
const terminal = "package(=adlc-conformance) | (binary_id(=adlc-core::it) & test(/^cli::/)) | (binary_id(=adlc-core::it) & test(/^deep::/)) | (binary_id(=adlc-core::it) & test(/^planning::/)) | (binary_id(=adlc-core::it) & test(/^wide::/))";
const low = "(binary_id(=low::it) & test(/^paths::/)) | (binary_id(=low::it) & test(/^plain::/)) | binary_id(=low::more)";
const every = "package(=adlc-conformance) | package(=adlc-core) | package(=low) | package(=other)";
// Each row: a name, the changed file, the crates and the filter that the plan selects, and an optional edit of the
// workspace: files to write over supportFiles, or a change to the workspace that workspaceIn read.
const tool = (deps: string) => ({ "crates/tool/Cargo.toml": `[package]\nname = "tool"\n\n${deps}` });
const supportCases: [string, string, string[], string, (Record<string, string> | ((workspace: Workspace) => void))?][] = [
  ["one module: its users' test modules, also through a support-crate test file that another crate includes",
    "crates/conf/src/terminal.rs", ["adlc-conformance", "adlc-core", "other"], `${terminal} | binary_id(=other::it)`],
  ["a module that others use: their users too, through a macro and a unit test", "crates/conf/src/vectors.rs",
    ["adlc-conformance", "adlc-core", "low", "other"],
    `package(=adlc-conformance) | package(=adlc-core) | ${low} | binary_id(=other::it)`],
  ["a module whose macro another module calls: that module's users too", "crates/conf/src/fixture.rs",
    ["adlc-conformance", "adlc-core", "low", "other"],
    `package(=adlc-conformance) | package(=adlc-core) | ${low} | binary_id(=other::it)`],
  ["a module that defines a macro that another module also defines: the users of the macro", "crates/conf/src/glob.rs",
    ["adlc-conformance", "adlc-core", "low", "other"],
    `package(=adlc-conformance) | (binary_id(=adlc-core::it) & test(/^deep::/)) | (binary_id(=adlc-core::it) & test(/^globbed::/)) | (binary_id(=adlc-core::it) & test(/^wide::/)) | ${low} | binary_id(=other::it)`],
  ["a module that only its own users and the glob users use", "crates/conf/src/shim.rs", ["adlc-conformance", "adlc-core", "low", "other"],
    "package(=adlc-conformance) | (binary_id(=adlc-core::it) & test(/^deep::/)) | (binary_id(=adlc-core::it) & test(/^wide::/)) | (binary_id(=low::it) & test(/^plain::/)) | binary_id(=other::it)"],
  ["a file of a module's folder: as its module", "crates/conf/src/terminal/inner.rs", ["adlc-conformance", "adlc-core", "other"],
    `${terminal} | binary_id(=other::it)`],
  ["a module that a shared support file and a $crate path in a macro use: each crate that includes the file, the macro's users",
    "crates/conf/src/test_paths.rs", ["adlc-conformance", "adlc-core", "low", "other"],
    "package(=adlc-conformance) | (binary_id(=adlc-core::it) & test(/^deep::/)) | (binary_id(=adlc-core::it) & test(/^globbed::/)) | (binary_id(=adlc-core::it) & test(/^wide::/)) | binary_id(=adlc-core::it) | package(=low) | binary_id(=other::it)"],
  ["src/lib.rs: the crates whose tests use it, not the crates that depend on those", "crates/conf/src/lib.rs",
    ["adlc-conformance", "adlc-core", "low", "other"], every],
  ["a file that src/lib.rs does not declare: as src/lib.rs", "crates/conf/src/unlisted.rs", ["adlc-conformance", "adlc-core", "low", "other"], every],
  ["a module that src/lib.rs declares at another path: as src/lib.rs", "crates/conf/src/moved.rs",
    ["adlc-conformance", "adlc-core", "low", "other"], every],
  ["build.rs: as src/lib.rs", "crates/conf/build.rs", ["adlc-conformance", "adlc-core", "low", "other"], every],
  ["a crate that the support crate's tests use: not the support crate's users", "crates/ev/src/lib.rs",
    ["adlc-conformance", "adlc-core", "ev", "low", "tool"],
    "package(=adlc-conformance) | package(=adlc-core) | package(=ev) | package(=low) | package(=tool)"],
  ["a crate whose files the script did not read: all its tests", "crates/conf/src/terminal.rs",
    ["adlc-conformance", "adlc-core", "low", "other"], `${terminal} | package(=low) | binary_id(=other::it)`,
    (workspace) => { workspace.get("low")!.sources = undefined; }],
  ["a normal dependency on the support crate: as src/lib.rs, and its dependents", "crates/conf/src/terminal.rs",
    ["adlc-conformance", "adlc-core", "low", "other", "tool"], "package(=adlc-conformance) | package(=adlc-core) | package(=low) | package(=other) | package(=tool)",
    tool('[dependencies]\nadlc-conformance = { path = "../conf" }\n')],
  ["a normal and a dev dependency on the support crate: a normal one", "crates/conf/src/terminal.rs",
    ["adlc-conformance", "adlc-core", "low", "other", "tool"], "package(=adlc-conformance) | package(=adlc-core) | package(=low) | package(=other) | package(=tool)",
    tool('[dependencies]\nadlc-conformance = { path = "../conf" }\n\n[dev-dependencies]\nadlc-conformance = { path = "../conf", features = [] }\n')],
  ["a build dependency on the support crate: a normal one", "crates/conf/src/terminal.rs",
    ["adlc-conformance", "adlc-core", "low", "other", "tool"], "package(=adlc-conformance) | package(=adlc-core) | package(=low) | package(=other) | package(=tool)",
    tool('[build-dependencies]\nadlc-conformance = { path = "../conf" }\n')],
  ["a dev dependency on the support crate by another name: as src/lib.rs", "crates/conf/src/terminal.rs",
    ["adlc-conformance", "adlc-core", "low", "other"], every, {
      "crates/other/Cargo.toml": '[package]\nname = "other"\n\n[dev-dependencies]\nsupport = { package = "adlc-conformance", path = "../conf" }\n',
      "crates/other/tests/it.rs": "use support::fixture;\n",
    }],
  ["a dev dependency in its own table under its own name: the module rule", "crates/conf/src/terminal.rs",
    ["adlc-conformance", "adlc-core", "other"], `${terminal} | binary_id(=other::it)`,
    { "crates/other/Cargo.toml": '[package]\nname = "other"\n\n[dev-dependencies.adlc-conformance]\npath = "../conf"\n' }],
  ["a renamed dev dependency in its own table: as src/lib.rs", "crates/conf/src/terminal.rs",
    ["adlc-conformance", "adlc-core", "low", "other"], every, {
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
