import assert from "node:assert/strict";
import test from "node:test";
import { missingScopeTests } from "./scope-tests.ts";

const config = (scopes: { paths: string[]; command: string }[]) =>
  JSON.stringify({ test: { command: "cargo test --offline", scopes } });
const list = (packages: Record<string, string[]>) => JSON.stringify({
  "rust-suites": Object.fromEntries(Object.entries(packages).map(([name, tests]) => [
    `${name}::lib`,
    {
      "package-name": name,
      "binary-id": `${name}::lib`,
      testcases: Object.fromEntries(tests.map((test) => [test, { "filter-match": { status: "matches" } }])),
    },
  ])),
});
const exact = (packages: string[], names: string[]) =>
  `cargo test --offline ${packages.map((name) => `-p ${name}`).join(" ")} -- --exact ${names.join(" ")}`;
const scope = (path: string, packages: string[], names: string[]) => ({
  paths: [`conformance/vectors/${path}/**`],
  command: exact(packages, names),
});

// Each row: its name, the test.scopes entries, the listed tests, and the expected error lines.
const rows: [string, ReturnType<typeof config>, ReturnType<typeof list>, string[]][] = [
  [
    "an exact name that exists in a named package passes",
    config([scope("a", ["one", "two"], ["tests::one"])]),
    list({ one: ["tests::one"], two: ["tests::two"] }),
    [],
  ],
  [
    "an exact name missing after a rename fails",
    config([scope("a", ["one"], ["tests::old_name"])]),
    list({ one: ["tests::new_name"] }),
    ["test.scopes paths conformance/vectors/a/** names the test `tests::old_name`, which no test in one has."],
  ],
  [
    "an exact name in a package that the command does not name fails",
    config([scope("a", ["one"], ["tests::two"])]),
    list({ one: ["tests::one"], two: ["tests::two"] }),
    ["test.scopes paths conformance/vectors/a/** names the test `tests::two`, which no test in one has."],
  ],
  [
    "an exact name in a package missing from the test list fails",
    config([scope("a", ["one", "missing"], ["tests::one"])]),
    list({ one: ["tests::one"] }),
    ["test.scopes paths conformance/vectors/a/** names the package `missing`, which is not in the test list."],
  ],
  [
    "a command without --exact is not checked",
    config([{ paths: ["conformance/vectors/a/**"], command: "cargo test --offline -p one -- tests::old_name" }]),
    list({ one: ["tests::new_name"] }),
    [],
  ],
  [
    "a workspace command checks every listed package",
    config([{ paths: ["conformance/vectors/a/**"], command: "cargo test --offline --workspace -- --exact tests::old_name" }]),
    list({ one: ["tests::one"] }),
    ["test.scopes paths conformance/vectors/a/** names the test `tests::old_name`, which no test in the workspace has."],
  ],
  [
    "only the missing names are reported",
    config([
      scope("a", ["one"], ["tests::one"]),
      scope("b", ["one"], ["tests::gone"]),
    ]),
    list({ one: ["tests::one"] }),
    ["test.scopes paths conformance/vectors/b/** names the test `tests::gone`, which no test in one has."],
  ],
];

test("every --exact name in test.scopes must exist in its named packages", () => {
  for (const [name, configText, listText, expected] of rows) {
    assert.deepEqual(missingScopeTests(configText, listText), expected, name);
  }
});
