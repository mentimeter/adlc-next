// Decides which CI jobs a pull request needs, from the paths it changes.
// Only a pull request can skip work. Every other event runs every job.
// The result jobs in ci.yml always run and report, so a skipped job never leaves a required check missing.
//
// A pull request that runs the Rust jobs tests only what it can change:
// - a change to a crate's library tests that crate and every crate that depends on it;
// - a change to test code, or to a file that only test code reads, tests only those tests: one
//   test module when the file is a module of an integration test target, else the whole target or crate.
// When the script cannot tell what a path affects, the pull request tests every crate.
// Pushes to main always test every crate, so main still catches what a pull request did not run.
import { execFileSync } from "node:child_process";
import { appendFileSync, existsSync, readFileSync, readdirSync } from "node:fs";
import { join } from "node:path";

// What the Rust tests of a run select. `packages` lists the crates to build, sorted, or is null
// for the whole workspace. `filter` is the nextest filterset of the tests to run, or null for every
// test of those crates. `reason` says in one line why.
export type Plan = { rust: boolean; site: boolean; packages: string[] | null; filter: string | null; reason: string };

// One workspace crate: its package name, the crates it depends on (normal, build and dev), its
// library code, and its test code by path from the crate folder. Comment lines are left out.
// `sources` holds every Rust file of the crate by its path from the crate folder, to follow `mod` lines.
export type Crate = {
  name: string;
  deps: string[];
  library: string;
  tests: Map<string, string>;
  modules: Map<string, Set<string>>;
  sources?: Map<string, string>;
};
// Crates by their folder under crates/.
export type Workspace = Map<string, Crate>;

const everything = (reason: string): Plan => ({ rust: true, site: true, packages: null, filter: null, reason });

// A change to these files changes how CI decides, so it runs every job.
const SELF = [".github/workflows/ci.yml", ".github/scripts/ci-changes.ts"];

// Paths that no Rust build or test reads. A pull request that changes only these skips the Rust jobs.
// A path stays Rust work when a Rust file names it.
const RUST_FREE = [/^apps\//, /^docs\/.+\.md$/, /^[^/]+\.md$/];

// Paths that the site build reads: its own files, the workspace, the documents, the lint rule data, the schemas and
// the core's step rules. apps/site/scripts/generate.ts lists the same sources.
const SITE = [
  /^apps\//,
  /^docs\//,
  /^package\.json$/,
  /^pnpm-workspace\.yaml$/,
  /^pnpm-lock\.yaml$/,
  /^crates\/adlc-lint\/rules\//,
  /^crates\/[^/]+\/schema\//,
  /^packs\/[^/]+\/lint\.json$/,
  /^crates\/adlc-signals\/src\/steps\.rs$/,
];

// The conformance crate is test support. Its own tests read every vector, so a vector change always
// runs them. Its library runs vectors against the adlc-next binary, which adlc-core builds and whose
// tests call those runners. So a data file that only its library names runs the conformance and
// adlc-core tests, not every crate that uses the crate as a dev dependency.
const VECTORS = /^conformance\/vectors\//;
const CONFORMANCE = "adlc-conformance";
const BINARY = "adlc-core";

// Test code: a file under a crate's tests/ folder, or a *_tests.rs or tests.rs module.
const isTestCode = (relative: string) =>
  relative.startsWith("tests/") || /(?:^|\/)(?:[^/]*_tests|tests)\.rs$/.test(relative);

// The spellings of `path` that Rust code can use. A crate folder's own files are also named by the part
// after crates/, as a #[path = "../../../<crate>/tests/…"] module names them. A conformance vector is
// also named by the part after conformance/vectors/, as a test joins it to the vectors folder.
function spellings(path: string): string[] {
  for (const root of ["crates/", "conformance/vectors/"]) {
    if (path.startsWith(root)) return [path, path.slice(root.length)];
  }
  return [path];
}

// Whether `parent` declares `mod <name>;` as a plain module: no #[path] attribute on its line or above it.
// A #[cfg(test)] line above it is fine.
function declares(parent: string | undefined, name: string): boolean {
  if (parent === undefined) return false;
  let above = "";
  for (const line of parent.split("\n")) {
    const trimmed = line.trim();
    if (new RegExp(`^(?:pub(?:\\([a-z]+\\))? )?mod ${name};$`).test(trimmed) && !above.includes("#[path")) return true;
    if (trimmed) above = trimmed;
  }
  return false;
}

// The library module path of src/<a>/<b>.rs, such as `a::b`, when every parent file declares the next
// module with a plain `mod` line from src/lib.rs down. Otherwise undefined: the file may sit at another path.
export function libraryModule(crate: Crate, relative: string): string | undefined {
  const parts = relative.replace(/\.rs$/, "").split("/");
  if (parts[0] !== "src" || parts.length < 2 || !crate.sources) return undefined;
  const path = parts.slice(1);
  if (path.at(-1) === "mod") path.pop();
  if (!path.length || path[0] === "lib" || path[0] === "main") return undefined;
  for (let depth = 0; depth < path.length; depth++) {
    const ancestors = path.slice(0, depth);
    const parents = depth === 0
      ? ["src/lib.rs"]
      : [`src/${ancestors.join("/")}.rs`, `src/${ancestors.join("/")}/mod.rs`];
    if (!parents.some((parent) => declares(crate.sources!.get(parent), path[depth]))) return undefined;
  }
  return path.join("::");
}

// The tests that one test file of a crate holds, as a nextest filterset.
// - tests/<target>/<module>.rs that <target>/main.rs declares as `mod <module>;`: that module.
// - tests/<target>.rs or any other file of tests/<target>/: the whole target.
// - src/<a>/<b>_tests.rs that the library declares down from src/lib.rs: the unit tests of module a::b_tests.
// - any other test file, such as a fixture: every test of the crate.
export function testsOf(crate: Crate, relative: string): string {
  const module = libraryModule(crate, relative);
  if (module) return `(binary_id(=${crate.name}) & test(/^${module}::/))`;
  const parts = relative.split("/");
  if (parts[0] === "tests" && parts.length === 2 && parts[1].endsWith(".rs")) {
    return `binary_id(=${crate.name}::${parts[1].slice(0, -3)})`;
  }
  if (parts[0] === "tests" && parts.length >= 3 && crate.modules.has(parts[1])) {
    const target = `binary_id(=${crate.name}::${parts[1]})`;
    const module = parts.length === 3 && parts[2].endsWith(".rs") ? parts[2].slice(0, -3) : undefined;
    if (module && module !== "main" && crate.modules.get(parts[1])!.has(module)) return `(${target} & test(/^${module}::/))`;
    return target;
  }
  return `package(=${crate.name})`;
}

// Every crate in `start`, and every crate that depends on one of them, transitively.
export function withDependents(workspace: Workspace, start: Iterable<string>): string[] {
  const dependents = new Map<string, string[]>();
  for (const crate of workspace.values()) {
    for (const dep of crate.deps) dependents.set(dep, [...(dependents.get(dep) ?? []), crate.name]);
  }
  const seen = new Set<string>();
  const pending = [...start];
  while (pending.length) {
    const name = pending.pop()!;
    if (seen.has(name)) continue;
    seen.add(name);
    pending.push(...(dependents.get(name) ?? []));
  }
  return [...seen].sort();
}

// Whether a CI run of this event tests everything. Only a pull request selects tests, so the release gate
// (release-gate.ts) uses the same rule to decide which runs count as full.
export function isFullRun(event: string): boolean {
  return event !== "pull_request";
}

export function plan(event: string, files: string[], workspace: Workspace): Plan {
  if (isFullRun(event)) return everything(`A ${event || "manual"} run tests every crate.`);
  // An empty diff gives no evidence, so run every job.
  if (files.length === 0) return everything("The diff is empty.");
  const self = files.find((file) => SELF.includes(file));
  if (self) return everything(`${self} changes how CI decides.`);
  const site = files.some((file) => SITE.some((pattern) => pattern.test(file)));
  const byName = new Map([...workspace.values()].map((crate) => [crate.name, crate]));
  // Crates whose library changed: they and their dependents run every test.
  const changed = new Set<string>();
  // Tests that read a changed test file or data file, by crate.
  const tests = new Map<string, Set<string>>();
  const addTests = (name: string, filter: string) => tests.set(name, (tests.get(name) ?? new Set()).add(filter));
  let unknown: string | undefined;
  for (const file of files) {
    const names = (text: string) => spellings(file).some((spelling) => text.includes(spelling));
    const folder = file.match(/^crates\/([^/]+)\//)?.[1];
    let named = false;
    for (const crate of workspace.values()) {
      if (names(crate.library)) {
        named = true;
        if (crate.name === CONFORMANCE && folder === undefined) {
          addTests(CONFORMANCE, `package(=${CONFORMANCE})`);
          if (byName.has(BINARY)) addTests(BINARY, `package(=${BINARY})`);
        } else {
          changed.add(crate.name);
        }
      }
      for (const [relative, text] of crate.tests) {
        if (names(text)) {
          named = true;
          addTests(crate.name, testsOf(crate, relative));
        }
      }
    }
    if (folder !== undefined) {
      const owner = workspace.get(folder);
      const relative = file.slice(`crates/${folder}/`.length);
      if (!owner) unknown ??= file;
      else if (isTestCode(relative)) addTests(owner.name, testsOf(owner, relative));
      else changed.add(owner.name);
    } else if (VECTORS.test(file) && named && byName.has(CONFORMANCE)) {
      addTests(CONFORMANCE, `package(=${CONFORMANCE})`);
    } else if (!RUST_FREE.some((pattern) => pattern.test(file)) && !named) {
      // A Rust-relevant path that no crate owns or names, such as Cargo.lock, the toolchain or the
      // nextest config, can change any test.
      unknown ??= file;
    }
  }
  if (unknown) return { rust: true, site, packages: null, filter: null, reason: `No single crate owns ${unknown}.` };
  if (!changed.size && !tests.size) {
    return { rust: false, site, packages: [], filter: null, reason: "No changed path is Rust work." };
  }
  const whole = withDependents(workspace, changed);
  const parts = whole.map((name) => `package(=${name})`);
  for (const [name, filters] of [...tests].sort(([a], [b]) => (a < b ? -1 : 1))) {
    if (!whole.includes(name)) parts.push(...[...filters].sort());
  }
  const packages = [...new Set([...whole, ...tests.keys()])].sort();
  const why = [
    changed.size ? `Library changed: ${[...changed].sort().join(", ")}, so they and their dependents run every test.` : "",
    [...tests.keys()].some((name) => !whole.includes(name))
      ? `Only some tests read the other changes: ${[...tests.keys()].filter((name) => !whole.includes(name)).sort().join(", ")}.`
      : "",
  ].filter(Boolean).join(" ");
  if (whole.length === workspace.size) return { rust: true, site, packages: null, filter: null, reason: `Every crate is affected. ${why}` };
  return { rust: true, site, packages, filter: parts.join(" | "), reason: why };
}

function rustFiles(dir: string): string[] {
  return readdirSync(dir, { withFileTypes: true }).flatMap((entry) => {
    const path = join(dir, entry.name);
    if (entry.isDirectory()) return rustFiles(path);
    return entry.isFile() && entry.name.endsWith(".rs") ? [path] : [];
  });
}

// Rust source without its comment lines: a path in a doc comment is no file that the code reads.
export function code(source: string): string {
  return source.split("\n").filter((line) => !line.trimStart().startsWith("//")).join("\n");
}

// The standalone test modules of each integration test target: the modules that tests/<target>/main.rs
// declares with a plain `mod <name>;` line, and that no other file of the target uses.
// - A module line with an attribute on it or above it, such as #[path] or #[cfg], is no test module.
// - A module that another file names as `<name>::`, `crate::<name>`, `super::<name>` or `self::<name>` is
//   shared code, such as a helper: a change to it can change the tests of the whole target.
function testModules(folder: string): Map<string, Set<string>> {
  const modules = new Map<string, Set<string>>();
  const tests = join(folder, "tests");
  if (!existsSync(tests)) return modules;
  for (const entry of readdirSync(tests, { withFileTypes: true })) {
    const target = join(tests, entry.name);
    const main = join(target, "main.rs");
    if (!entry.isDirectory() || !existsSync(main)) continue;
    const names = new Set<string>();
    let above = "";
    for (const line of readFileSync(main, "utf8").split("\n")) {
      const module = line.trim().match(/^mod ([A-Za-z_][A-Za-z0-9_]*);$/)?.[1];
      if (module && !line.startsWith(" ") && !above.trim().startsWith("#[")) names.add(module);
      if (line.trim()) above = line;
    }
    const files = rustFiles(target).map((file) => [file, code(readFileSync(file, "utf8"))] as const);
    for (const name of [...names]) {
      const own = [join(target, `${name}.rs`), join(target, name, "mod.rs")];
      const uses = new RegExp(`(?:^|[^A-Za-z0-9_:])(?:(?:crate|super|self)::)?${name}::|(?:crate|super|self)::${name}\\b`, "m");
      if (files.some(([file, text]) => !own.includes(file) && uses.test(text))) names.delete(name);
      // A module that is a folder holds more files than one test module.
      if (existsSync(join(target, name))) names.delete(name);
    }
    modules.set(entry.name, names);
  }
  return modules;
}

// Reads each crates/<folder>/Cargo.toml: the package name, and every path dependency `../<folder>`,
// in any dependency table. A manifest that the script cannot read fails the job, so CI never guesses.
export function workspaceIn(root: string): Workspace {
  const crates = join(root, "crates");
  const folders = readdirSync(crates, { withFileTypes: true })
    .filter((entry) => entry.isDirectory() && existsSync(join(crates, entry.name, "Cargo.toml")))
    .map((entry) => entry.name);
  const names = new Map<string, string>();
  const manifests = new Map<string, string>();
  for (const folder of folders) {
    const manifest = readFileSync(join(crates, folder, "Cargo.toml"), "utf8");
    const name = manifest.match(/^\[package\][^[]*?^name\s*=\s*"([^"]+)"/m)?.[1];
    if (!name) throw new Error(`crates/${folder}/Cargo.toml has no package name.`);
    // Test targets are named after their file or folder, so a test file maps to its nextest binary.
    for (const table of manifest.split(/^\[\[test\]\]\s*$/m).slice(1)) {
      const body = table.split(/^\[/m)[0];
      const target = body.match(/^name\s*=\s*"([^"]+)"/m)?.[1];
      const path = body.match(/^path\s*=\s*"([^"]+)"/m)?.[1];
      if (!target || (path !== undefined && path !== `tests/${target}/main.rs` && path !== `tests/${target}.rs`)) {
        throw new Error(`crates/${folder}/Cargo.toml has a [[test]] target whose name is not its file or folder under tests/.`);
      }
    }
    names.set(folder, name);
    manifests.set(folder, manifest);
  }
  const workspace: Workspace = new Map();
  for (const folder of folders) {
    const deps = new Set<string>();
    for (const match of manifests.get(folder)!.matchAll(/path\s*=\s*"\.\.\/([^"/]+)"/g)) {
      const dep = names.get(match[1]);
      if (!dep) throw new Error(`crates/${folder}/Cargo.toml names ../${match[1]}, which is no workspace crate.`);
      deps.add(dep);
    }
    const library: string[] = [];
    const tests = new Map<string, string>();
    const sources = new Map<string, string>();
    const base = join(crates, folder);
    for (const file of rustFiles(base)) {
      const relative = file.slice(base.length + 1).split("\\").join("/");
      const text = code(readFileSync(file, "utf8"));
      sources.set(relative, text);
      if (isTestCode(relative)) tests.set(relative, text);
      else library.push(text);
    }
    workspace.set(folder, {
      name: names.get(folder)!,
      deps: [...deps].sort(),
      library: library.join("\n"),
      tests,
      modules: testModules(base),
      sources,
    });
  }
  return workspace;
}

export function changedFiles(base: string, head: string, cwd: string = process.cwd()): string[] {
  // Three dots: the changes since the merge base, as the pull request shows them.
  // --no-renames lists both sides of a rename, so a moved file counts where it was and where it is.
  const output = execFileSync("git", ["diff", "--name-only", "--no-renames", "-z", `${base}...${head}`], {
    cwd,
    encoding: "utf8",
    maxBuffer: 64 * 1024 * 1024,
  });
  return output.split("\0").filter(Boolean);
}

// The cargo arguments that select the planned crates.
export function packageArgs(plan: Plan): string {
  return plan.packages === null ? "--workspace" : plan.packages.map((name) => `-p ${name}`).join(" ");
}

if (import.meta.main) {
  try {
    const event = process.env.EVENT_NAME ?? "";
    let files: string[] = [];
    if (event === "pull_request") {
      const base = process.env.BASE_SHA ?? "";
      const head = process.env.HEAD_SHA ?? "";
      if (!/^[0-9a-f]{40}$/.test(base) || !/^[0-9a-f]{40}$/.test(head)) {
        throw new Error("Set BASE_SHA and HEAD_SHA to the pull request's base and head commits.");
      }
      files = changedFiles(base, head);
      console.log(`${files.length} changed paths:\n${files.join("\n")}`);
    }
    const result = plan(event, files, workspaceIn(process.cwd()));
    const packages = packageArgs(result);
    const filter = result.filter ?? "all()";
    console.log(`rust=${result.rust}\nsite=${result.site}\npackages=${packages}\nfilter=${filter}\n${result.reason}`);
    const output = process.env.GITHUB_OUTPUT;
    if (output) appendFileSync(output, `rust=${result.rust}\nsite=${result.site}\npackages=${packages}\nfilter=${filter}\n`);
    const summary = process.env.GITHUB_STEP_SUMMARY;
    if (summary && result.rust) {
      const tested = result.filter === null ? "every test of every crate" : `the tests that \`${result.filter}\` selects`;
      appendFileSync(summary, `### Rust tests\n\nThis run tests ${tested}. ${result.reason}\n`);
    }
  } catch (error) {
    console.error(error instanceof Error ? error.message : "Could not decide which CI jobs to run.");
    process.exitCode = 1;
  }
}
