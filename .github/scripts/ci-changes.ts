// Decides which CI jobs a pull request needs, from the paths it changes.
// Only a pull request can skip work. Every other event runs every job.
// The result jobs in ci.yml always run and report, so a skipped job never leaves a required check missing.
//
// A pull request that runs the Rust jobs tests only what it can change:
// - a change to a crate's library tests that crate and every crate that depends on it. A dev dependency
//   builds only into the tests of the crate that lists it, so the script does not follow it further;
// - with a usable coverage map, a change inside the functions of a library file tests only the tests that run that
//   file. See byMap and readCoverage;
// - a change to one module of the conformance library tests only the test files that use that module;
// - a change to test code, or to a file that only test code reads, tests only those tests: one
//   test module when the file is a module of an integration test target, else the whole target or crate. The
//   tests of each file that includes such a file with #[path] or include!, transitively, run too. See includesIn;
// - a change to a data file that a test reads through a path joined at run time tests only that test's module.
//   See READERS;
// - a change to a file outside crates/ that scripts read, such as a test helper that a Node test imports, also tests
//   what a change to each of those scripts tests, whether a Rust file names the file or not. A script reads a file
//   that it names by a relative path, or by a path that it builds in a folder that it lists or from a name that it
//   holds. A data file, such as a config, reads a script that it names in full. See readersOf and buildsPathTo.
// When the script cannot tell what a path affects, the pull request tests every crate.
// Pushes to main always test every crate, so main still catches what a pull request did not run.
import { execFileSync } from "node:child_process";
import { appendFileSync, existsSync, lstatSync, readFileSync, readdirSync } from "node:fs";
import { join, posix } from "node:path";
import type { CoverageMap } from "./coverage-map.ts";

// What the Rust tests of a run select. `packages` lists the crates to build, sorted, or is null
// for the whole workspace. `filter` is the nextest filterset of the tests to run, or null for every
// test of those crates. `reason` says in one line why.
export type Plan = { rust: boolean; site: boolean; packages: string[] | null; filter: string | null; reason: string };

// One workspace crate: its package name, the crates it depends on (normal, build and dev), its
// library code, and its test code by path from the crate folder. Comment lines are left out.
// `devDeps` holds the deps that only its tests use: a crate that it lists only as a dev dependency.
// `renamed` holds the deps that its code may name by another name, such as `x = { package = "y" }`.
// `sources` holds every Rust file of the crate by its path from the crate folder, to follow `mod` lines.
// `procMacro` is true for a procedural macro crate, whose code runs only while the compiler builds its users.
export type Crate = {
  name: string;
  deps: string[];
  devDeps?: string[];
  renamed?: string[];
  procMacro?: boolean;
  library: string;
  tests: Map<string, string>;
  modules: Map<string, Set<string>>;
  sources?: Map<string, string>;
};
// Crates by their folder under crates/.
export type Workspace = Map<string, Crate>;
// The text of each JavaScript or TypeScript file of the repository, by its path from the root.
export type Scripts = Map<string, string>;

// A coverage map that this pull request can use, and the lines of each changed file that differ between the map's
// commit and the head of the pull request, as [first, last] line ranges of the map's commit. Lines that are only
// added after line n are the point [n + 0.5, n + 0.5]. `since` holds the crate files that changed between the map's
// commit and the base. See readCoverage, changedLines and mapUse.
export type MapUse = { map: CoverageMap; lines: Map<string, [number, number][]>; since?: string[] };

// The longest filterset that the map may add. A longer filterset can pass the limit of one command argument.
// Above it, the binaries with the most selected tests run whole.
export const MAP_FILTER_LIMIT = 60_000;

const everything = (reason: string): Plan => ({ rust: true, site: true, packages: null, filter: null, reason });

// A change to these files changes how CI decides, so it runs every job.
const SELF = [".github/workflows/ci.yml", ".github/scripts/ci-changes.ts"];

// Paths that no Rust build or test reads. A pull request that changes only these skips the Rust jobs.
// A path stays Rust work when a Rust file names it, or when a reader below reads it.
const RUST_FREE = [/^apps\//, /^docs\/.+\.md$/, /^[^/]+\.md$/, /^\.adlc\/changes\//];

// Data files that one test module reads through a path that it joins at run time, so no text match finds them.
// Each reader: the paths that it reads, the crate folder, the test target and the module that reads them, and the
// path piece that the module's code names. When the module no longer names that piece, the script cannot tell
// who reads the paths, so a change to one of them tests every crate.
type Reader = { paths: RegExp; folder: string; target: string; module: string; names: string };
const READERS: Reader[] = [
  // committed_specs_use_the_current_shape parses every committed .adlc/changes/<run>/spec.md.
  { paths: /^\.adlc\/changes\/.+\/spec\.md$/, folder: "adlc-ticket", target: "it", module: "spec", names: ".adlc/changes" },
];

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

// Every crate in `start`, every crate that depends on one of them, transitively, and every crate whose
// tests use one of those crates. A dev dependency builds only into the tests of the crate that lists it,
// never into its library, so the crates that depend on that crate do not change.
export function withDependents(workspace: Workspace, start: Iterable<string>): string[] {
  const dependents = new Map<string, string[]>();
  const testUsers = new Map<string, string[]>();
  for (const crate of workspace.values()) {
    for (const dep of crate.deps) {
      const edges = crate.devDeps?.includes(dep) ? testUsers : dependents;
      edges.set(dep, [...(edges.get(dep) ?? []), crate.name]);
    }
  }
  const seen = new Set<string>();
  const pending = [...start];
  while (pending.length) {
    const name = pending.pop()!;
    if (seen.has(name)) continue;
    seen.add(name);
    pending.push(...(dependents.get(name) ?? []));
  }
  for (const name of [...seen]) for (const user of testUsers.get(name) ?? []) seen.add(user);
  return [...seen].sort();
}

// The first path segments that `text` names after `root::`: `fixture` in `root::fixture::Scratch`, and
// `core` and `vectors` in `root::{core::Serve, vectors::{self, Case}}`. A `root` that no `::` follows,
// such as an alias, gives "*" when `bare` is true. "*" also stands for a glob import.
function namesAfter(text: string, root: string, bare: boolean): string[] {
  const names: string[] = [];
  const escaped = root.replace(/[$]/g, "\\$&");
  for (const match of text.matchAll(new RegExp(`(?<![A-Za-z0-9_$])${escaped}\\b(\\s*::\\s*)?`, "g"))) {
    const at = match.index + match[0].length;
    if (!match[1]) {
      if (bare) names.push("*");
      continue;
    }
    if (text[at] !== "{") {
      names.push(text.slice(at).match(/^(?:[A-Za-z_][A-Za-z0-9_]*|\*)/)?.[0] ?? "*");
      continue;
    }
    let depth = 0;
    let entry = "";
    for (const char of text.slice(at + 1)) {
      if (depth === 0 && (char === "," || char === "}")) {
        const name = entry.trim().match(/^(?:[A-Za-z_][A-Za-z0-9_]*|\*)/)?.[0];
        if (name) names.push(name === "self" ? "*" : name);
        entry = "";
        if (char === "}") break;
        continue;
      }
      if (char === "{") depth++;
      if (char === "}") depth--;
      entry += char;
    }
  }
  return names;
}

// The conformance library's top modules that a change to src/<file> can change: the module that holds
// the file and every module that uses it, transitively. Undefined when the script cannot tell, such as
// for src/lib.rs, a file that no plain `mod` line of src/lib.rs declares, or a crate without sources.
// - A module uses another when its code names `crate::<module>`, `$crate::<module>`, at the start of a
//   line `super::<module>` or `super::*`, or calls a macro that the other module exports. An inner `super::`
//   names its own file's module.
// - A macro name counts as each module that defines a macro of that name. A name that is no module, no
//   macro and no item of src/lib.rs or build.rs can be anything, so it counts as every module.
type Support = { reached: (file: string) => Set<string> | undefined; resolve: (name: string) => string[] };
function supportModules(conformance: Crate): Support | undefined {
  const sources = conformance.sources;
  const lib = sources?.get("src/lib.rs");
  if (!sources || lib === undefined) return undefined;
  const modules = new Set(
    [...lib.matchAll(/^\s*(?:pub(?:\([a-z]+\))? )?mod ([A-Za-z_][A-Za-z0-9_]*);$/gm)].map((match) => match[1]).filter((name) => declares(lib, name)),
  );
  const topOf = (relative: string) => relative.match(/^src\/([A-Za-z_][A-Za-z0-9_]*)(?:\.rs|\/)/)?.[1];
  const macros = new Map<string, Set<string>>();
  for (const [relative, text] of sources) {
    const top = topOf(relative);
    if (top && modules.has(top)) for (const match of text.matchAll(/macro_rules!\s*([A-Za-z_][A-Za-z0-9_]*)/g)) {
      macros.set(match[1], (macros.get(match[1]) ?? new Set()).add(top));
    }
  }
  // Items of src/lib.rs, and the public items that build.rs writes for src/lib.rs to include.
  const item = (pub: string) => new RegExp(`\\b${pub}(?:const|static|fn|struct|enum|type|trait|union)\\s+([A-Za-z_][A-Za-z0-9_]*)`, "g");
  const items = new Set([
    ...[...lib.matchAll(item(""))].map((match) => match[1]),
    ...[...(sources.get("build.rs") ?? "").matchAll(item("pub "))].map((match) => match[1]),
  ]);
  const every = [...modules];
  const resolve = (name: string): string[] => {
    if (modules.has(name)) return [name];
    if (macros.has(name)) return [...macros.get(name)!];
    if (items.has(name)) return [];
    return every;
  };
  const users = new Map<string, Set<string>>();
  for (const [relative, text] of sources) {
    const top = topOf(relative);
    if (!top || !modules.has(top)) continue;
    const named = [...namesAfter(text, "crate", false), ...namesAfter(text, "$crate", false)];
    if (relative === `src/${top}.rs`) {
      const outer = text.split("\n").filter((line) => /^\S/.test(line)).join("\n");
      named.push(...namesAfter(outer, "super", false));
      named.push(...namesAfter(text, "super", false).filter((name) => modules.has(name)));
    } else if (/\bsuper\s*::\s*super\b/.test(text)) {
      named.push("*");
    }
    // A #[macro_use] module line lets later modules call a macro without a path.
    for (const name of macros.keys()) if (new RegExp(`(?<![A-Za-z0-9_:])${name}!`).test(text)) named.push(name);
    for (const used of named.flatMap(resolve)) {
      if (used !== top) users.set(used, (users.get(used) ?? new Set()).add(top));
    }
  }
  const reached = (file: string) => {
    const top = topOf(file);
    if (!top || !modules.has(top) || !file.endsWith(".rs")) return undefined;
    const seen = new Set<string>();
    const pending = [top];
    while (pending.length) {
      const name = pending.pop()!;
      if (seen.has(name)) continue;
      seen.add(name);
      pending.push(...(users.get(name) ?? []));
    }
    return seen;
  };
  return { reached, resolve };
}

// One #[path = "…"], #[cfg_attr(…, path = "…")] or include!("…") value in a Rust file of a crate.
// - `target` is the path from the repository root that the value names. A value is relative to the folder of its
//   file. A #[path] on an indented line sits inside an inline module, whose folder the script does not compute, so
//   its target is undefined.
// - `test` is true when the attribute group of the value holds #[cfg(test)] or #[cfg(all(test, …))].
type Include = { folder: string; relative: string; value: string; target?: string; test: boolean };

const TEST_ONLY = /#\[cfg\((?:test|all\((?:[^()]*,\s*)?test\s*[,)])/;

// Every include of the workspace's Rust files. A crate without `sources` gives the includes of its test code.
function includesIn(workspace: Workspace): Include[] {
  const found: Include[] = [];
  for (const [folder, crate] of workspace) {
    for (const [relative, text] of crate.sources ?? crate.tests) {
      for (const match of text.matchAll(/#\[(?:cfg_attr\([^\]]*?\b)?path\s*=\s*"([^"]+)"|\binclude!\s*\(\s*"([^"]+)"/g)) {
        const value = match[1] ?? match[2];
        const start = text.lastIndexOf("\n", match.index - 1) + 1;
        const lines = text.slice(0, start).split("\n").slice(0, -1);
        const group = [text.slice(start, match.index)];
        while (lines.length && lines.at(-1)!.trim().startsWith("#[")) group.push(lines.pop()!);
        const known = match[2] !== undefined || !/^\s/.test(text.slice(start, match.index));
        found.push({
          folder, relative, value, test: group.some((line) => TEST_ONLY.test(line)),
          target: known && !value.startsWith("/") ? posix.join(posix.dirname(`crates/${folder}/${relative}`), value) : undefined,
        });
      }
    }
  }
  return found;
}

// Whether a Rust file of the workspace can read `path` with include!, include_str! or include_bytes!: the
// arguments of the call hold the file name of `path`. A name such as mod.rs matches more files than it reads.
function readAsText(workspace: Workspace, path: string): boolean {
  const name = posix.basename(path);
  for (const crate of workspace.values()) {
    for (const text of (crate.sources ?? crate.tests).values()) {
      for (const match of text.matchAll(/\binclude(?:_str|_bytes)?!\s*\(/g)) {
        // The arguments end at the parenthesis that closes the call.
        let end = match.index + match[0].length;
        for (let depth = 1; end < text.length && depth > 0; end++) depth += text[end] === "(" ? 1 : text[end] === ")" ? -1 : 0;
        if (text.slice(match.index, end).includes(name)) return true;
      }
    }
  }
  return false;
}

// Whether an include can name `path`: its target is `path`, its value holds a spelling of `path`, or its target is
// unknown and `path` ends with the value without its leading ../ parts, which every target of the value does.
function canName(include: Include, path: string): boolean {
  if (include.target === path || spellings(path).some((spelling) => include.value.includes(spelling))) return true;
  const tail = posix.normalize(include.value).replace(/^(?:\.\.?\/|\/)+/, "");
  return include.target === undefined && tail !== "" && (path === tail || path.endsWith(`/${tail}`));
}

// The includes through which a file of a crate compiles one of `starts`, transitively.
function includersOf(includes: Include[], starts: string[]): Include[] {
  const found: Include[] = [];
  const seen = new Set<string>();
  const pending = [...starts];
  while (pending.length) {
    const path = pending.pop()!;
    if (seen.has(path)) continue;
    seen.add(path);
    for (const include of includes) {
      if (!canName(include, path)) continue;
      found.push(include);
      pending.push(`crates/${include.folder}/${include.relative}`);
    }
  }
  return found;
}

// The files that an import of `path` can load: `path` without its ?query or #hash; with each script extension, or
// as a folder's index file, when it has no extension; and the TypeScript file that a .js, .mjs or .cjs name stands
// for.
const EXTENSIONS = [".ts", ".tsx", ".mts", ".cts", ".js", ".jsx", ".mjs", ".cjs"];
function importTargets(path: string): string[] {
  const bare = path.replace(/[?#].*$/, "");
  const name = posix.basename(bare);
  if (!name.includes(".")) return [bare, ...EXTENSIONS.flatMap((ext) => [`${bare}${ext}`, `${bare}/index${ext}`])];
  const typed = { ".js": [".ts", ".tsx"], ".jsx": [".tsx"], ".mjs": [".mts"], ".cjs": [".cts"] }[posix.extname(bare)] ?? [];
  return [bare, ...typed.map((ext) => bare.slice(0, -posix.extname(bare).length) + ext)];
}

// The scripts that name each file by a relative path in a quoted string, such as `import "./helper.mjs"`,
// `import "./helper"` or `new URL("../index.ts", import.meta.url)`: the file's path maps to the sorted paths of
// those scripts. A path that a script builds at run time is not in this map. See buildsPathTo.
export function readersOf(scripts: Scripts): Map<string, string[]> {
  const readers = new Map<string, Set<string>>();
  for (const [script, text] of scripts) {
    for (const match of text.matchAll(/(["'`])(\.\.?\/[^"'`\s$]+)\1/g)) {
      for (const target of importTargets(posix.join(posix.dirname(script), match[2]))) {
        if (target !== script) readers.set(target, (readers.get(target) ?? new Set()).add(script));
      }
    }
  }
  return new Map([...readers].map(([target, names]) => [target, [...names].sort()]));
}

// A folder in which a script builds paths at run time: `folder` from the repository root, "" for the root, the
// fixed text before and after the built part of each path, and whether the script lists the folder.
type Built = { folder: string; head: string; tail: string; lists: boolean };

const OWN_FOLDER = /\bimport\.meta\.dirname\b|\b__dirname\b|dirname\(\s*fileURLToPath\(\s*import\.meta\.url/;

// Each folder in which `script` builds a path at run time:
// - a template string such as `../${name}.mjs` builds a path in its fixed folder, here `..`;
// - a relative folder string such as "../workflows/" or "..", and import.meta.dirname or __dirname, name a folder
//   that the script can join a name to;
// - a call of readdir, opendir or glob lists the folder that its argument names: a relative path string, the
//   script's own folder, or a variable bound to one of those. A call on any other folder, such as a temporary
//   folder, lists no file of the repository.
function builtPaths(script: string, text: string): Built[] {
  const here = posix.dirname(script);
  const folderOf = (relative: string) => {
    const folder = posix.normalize(posix.join(here, relative)).replace(/\/$/, "");
    return folder === "." ? "" : folder;
  };
  const built: Built[] = [];
  for (const match of text.matchAll(/`(\.\.?\/[^`]*?\$\{[^`]*)`/g)) {
    const fixed = match[1].slice(0, match[1].indexOf("${"));
    const cut = fixed.lastIndexOf("/") + 1;
    built.push({ folder: folderOf(fixed.slice(0, cut)), head: fixed.slice(cut), tail: match[1].slice(match[1].lastIndexOf("}") + 1), lists: false });
  }
  for (const match of text.matchAll(/(["'`])(\.\.?(?:\/[^"'`\s$]*)?)\1/g)) {
    if (/(?:^|\/)\.?\.?$/.test(match[2])) built.push({ folder: folderOf(match[2]), head: "", tail: "", lists: false });
  }
  if (OWN_FOLDER.test(text)) built.push({ folder: folderOf("."), head: "", tail: "", lists: false });
  // The folder that an expression names, following one variable binding.
  const named = (expression: string, depth: number): string | undefined => {
    const relative = expression.match(/(["'`])(\.\.?(?:\/[^"'`\s$]*)?)\1/)?.[2];
    if (relative !== undefined) return folderOf(relative.endsWith("/") || /(?:^|\/)\.\.?$/.test(relative) ? relative : posix.dirname(relative));
    if (OWN_FOLDER.test(expression)) return folderOf(".");
    const variable = expression.match(/^\s*([A-Za-z_$][A-Za-z0-9_$]*)\s*[,)]/)?.[1];
    if (!variable || depth > 2) return undefined;
    const bound = text.match(new RegExp(`\\b(?:const|let|var)\\s+${variable.replace(/\$/g, "\\$")}\\s*=\\s*([^;\\n]+)`))?.[1];
    return bound === undefined ? undefined : named(`${bound})`, depth + 1);
  };
  for (const match of text.matchAll(/\b(?:readdir|readdirSync|opendir|opendirSync|glob|globSync)\s*\(([^\n]*)/g)) {
    const folder = named(match[1], 0);
    if (folder !== undefined) built.push({ folder, head: "", tail: "", lists: true });
  }
  return built;
}

// The folders in which a script builds paths, and the strings that it holds.
type Builds = { built: Built[]; strings: Set<string> };
const builds = (script: string, text: string): Builds => ({
  built: builtPaths(script, text),
  strings: new Set([...text.matchAll(/(["'`])([^"'`\s$]+)\1/g)].map((match) => match[2])),
});

// Whether `script` can read `path` through a path that it builds at run time in a folder that holds `path`: it lists
// that folder, or it holds the built part of the path as a string, such as a name in a list of names.
function buildsPathTo(script: string, { built, strings }: Builds, path: string): boolean {
  if (script === path) return false;
  return built.some(({ folder, head, tail, lists }) => {
    if (folder !== "" && !path.startsWith(`${folder}/`)) return false;
    const rest = folder === "" ? path : path.slice(folder.length + 1);
    if (rest.length < head.length + tail.length || !rest.startsWith(head) || !rest.endsWith(tail)) return false;
    return lists || strings.has(rest.slice(head.length, rest.length - tail.length));
  });
}

// Whether a path is a script that a data file can run: a JavaScript, TypeScript, shell or PowerShell file.
const isScript = (path: string) => [...EXTENSIONS, ".sh", ".bash", ".ps1"].includes(posix.extname(path));

// Whether a data file's text names `path` in full, from the repository root, such as a config that runs a script.
function namesInFull(text: string, path: string): boolean {
  const escaped = path.replace(/[.*+?^${}()|[\]\\]/g, "\\$&");
  return new RegExp(`(?<![A-Za-z0-9_./-])${escaped}(?![A-Za-z0-9_/-]|\\.[A-Za-z0-9])`).test(text);
}

// Whether a CI run of this event tests everything. Only a pull request selects tests, so the release gate
// (release-gate.ts) uses the same rule to decide which runs count as full.
export function isFullRun(event: string): boolean {
  return event !== "pull_request";
}

// `scripts` holds the repository's scripts and `data` its data files, as scriptsIn and dataIn read them. `coverage`
// is the coverage map, when the pull request can use it.
export function plan(
  event: string, files: string[], workspace: Workspace, scripts: Scripts = new Map(), data: Scripts = new Map(), coverage?: MapUse,
): Plan {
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
  const conformance = byName.get(CONFORMANCE);
  // The module rule needs every user of the conformance library to use it only in tests, by its own name.
  const support = conformance && ![...workspace.values()].some((crate) =>
      (crate.deps.includes(CONFORMANCE) && !crate.devDeps?.includes(CONFORMANCE)) || crate.renamed?.includes(CONFORMANCE))
    ? supportModules(conformance)
    : undefined;
  const includes = includesIn(workspace);
  // Selects the tests of a file that compiles a changed file through `include`. `testOnly` is true when the change
  // can reach only test code, such as code that uses a dev dependency.
  // - a library file whose include is not under #[cfg(test)] changes the library;
  // - an include whose target the script cannot tell runs every test of the crate;
  // - else the tests of the including file, as a change to it selects them.
  const addIncluder = (include: Include, testOnly: boolean) => {
    const crate = workspace.get(include.folder)!;
    const test = isTestCode(include.relative);
    if (!test && !include.test && !testOnly) changed.add(crate.name);
    else if (include.target === undefined || !test) addTests(crate.name, `package(=${crate.name})`);
    else addTests(crate.name, testsOf(crate, include.relative));
  };
  // A change to one module of the conformance library changes only the tests of the files that compile
  // code that uses the module: the files of any crate that name it, and the files that include one of
  // those with #[path], #[cfg_attr(..., path)] or include!, transitively. A library file that uses it is test code under
  // #[cfg(test)], and it can serve every test of its crate. A file that only reads such a file as text
  // does not change. A crate whose files the script did not read runs every test.
  const supportChange = (reached: Set<string>) => {
    const users: string[] = [];
    for (const [folder, crate] of workspace) {
      if (!crate.sources && crate.deps.includes(CONFORMANCE)) addTests(crate.name, `package(=${crate.name})`);
      for (const [relative, text] of crate.sources ?? []) {
        if (crate.name === CONFORMANCE && relative.startsWith("src/")) continue;
        const names = namesAfter(text, CONFORMANCE.replaceAll("-", "_"), true);
        if (!names.some((name) => support!.resolve(name).some((module) => reached.has(module)))) continue;
        users.push(`crates/${folder}/${relative}`);
        addTests(crate.name, isTestCode(relative) ? testsOf(crate, relative) : `package(=${crate.name})`);
      }
    }
    for (const include of includersOf(includes, users)) addIncluder(include, true);
  };
  // The map's tests that the changed library files select, by their index in the map, and those files.
  const mapped = new Set<number>();
  const mapFiles: string[] = [];
  // Selects the tests of the map's row of a changed library file of `owner`, and returns true, when the row can hold
  // every test that the change can reach. Else it returns false, and the crate's library counts as changed:
  // - only a Rust file under src/: no build.rs, manifest or data file. Code that only the compiler runs, such as a
  //   build script, a procedural macro, a macro_rules! macro, a const fn or a file that include! or #[path] reads
  //   into another file, runs in no test, so coverage does not see it;
  // - the map holds every test of the crate and of each crate that its tests or library reach;
  // - the file has a row that is not empty, and every changed line is inside the body of one function of the map's
  //   commit, after the line of the body's opening brace (see bodySpans). A change to a constant, a type, an attribute
  //   or a function's name or signature changes the code that uses it, and a renamed test is not in the map.
  const byMap = (owner: Crate, relative: string, file: string): boolean => {
    if (!coverage || !relative.startsWith("src/") || owner.procMacro) return false;
    const { map, lines } = coverage;
    // Only a Rust file has sources; a file that the head deletes has none.
    const text = owner.sources?.get(relative);
    if (text === undefined || /\bmacro_rules!|\bconst\s+(?:unsafe\s+)?fn\b/.test(text)) return false;
    if (includersOf(includes, [file]).length || readAsText(workspace, file)) return false;
    if (withDependents(workspace, [owner.name]).some((name) => !map.crates.includes(name))) return false;
    const row = map.files[file];
    const spans = map.spans[file] ?? [];
    const changes = lines.get(file);
    if (!row?.length || !changes || !changes.every(([first, last]) => spans.some(([start, end]) => start < first && last <= end))) {
      return false;
    }
    for (const at of row) mapped.add(at);
    mapFiles.push(file);
    return true;
  };
  let unknown: string | undefined;
  const readers = readersOf(scripts);
  const built = new Map([...scripts].map(([script, text]) => [script, builds(script, text)]));
  const done = new Set<string>();
  // Selects the tests that a change to `file` can change. `via` holds the files whose readers led here.
  const visit = (file: string, via: string[]) => {
    if (done.has(file)) return;
    done.add(file);
    const names = (text: string) => spellings(file).some((spelling) => text.includes(spelling));
    const folder = file.match(/^crates\/([^/]+)\//)?.[1];
    let named = false;
    // The file and the test files that name it. A file that includes one of them compiles it too.
    const starts = [file];
    for (const [crateFolder, crate] of workspace) {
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
          starts.push(`crates/${crateFolder}/${relative}`);
        }
      }
    }
    for (const include of includersOf(includes, starts)) {
      named = true;
      addIncluder(include, false);
    }
    const reader = READERS.find((entry) => entry.paths.test(file));
    if (reader) {
      const crate = workspace.get(reader.folder);
      // The module reads the file as data, so only the tests of that module can change.
      if (crate?.tests.get(`tests/${reader.target}/${reader.module}.rs`)?.includes(reader.names)) {
        addTests(crate.name, `(binary_id(=${crate.name}::${reader.target}) & test(/^${reader.module}::/))`);
      } else unknown ??= file;
    } else if (folder !== undefined) {
      const owner = workspace.get(folder);
      const relative = file.slice(`crates/${folder}/`.length);
      const reached = owner?.name === CONFORMANCE ? support?.reached(relative) : undefined;
      if (!owner) unknown ??= file;
      else if (isTestCode(relative)) addTests(owner.name, testsOf(owner, relative));
      else if (reached) {
        addTests(CONFORMANCE, `package(=${CONFORMANCE})`);
        supportChange(reached);
      } else if (!byMap(owner, relative, file)) changed.add(owner.name);
    } else {
      if (VECTORS.test(file) && named && byName.has(CONFORMANCE)) addTests(CONFORMANCE, `package(=${CONFORMANCE})`);
      if (RUST_FREE.some((pattern) => pattern.test(file))) return;
      // A file that scripts read, such as a test helper or an adapter source, also changes the tests that run those
      // scripts, whether a Rust file names it or not. A script is also read by each data file that names its full
      // path, such as a config that runs it. A reader in `via` already leads here, so it is no other reader.
      const others = new Set([
        ...(readers.get(file) ?? []),
        ...[...built].filter(([script, found]) => buildsPathTo(script, found, file)).map(([script]) => script),
        ...(isScript(file) ? [...data].filter(([path, text]) => path !== file && isData(path) && namesInFull(text, file)).map(([path]) => path) : []),
      ]);
      const thatRead = [...others].filter((reader) => !via.includes(reader)).sort();
      // A Rust-relevant path that no crate owns or names and nothing reads, such as Cargo.lock, the toolchain or the
      // nextest config, can change any test.
      if (!named && !thatRead.length) unknown ??= via.length ? `${file}, a ${scripts.has(file) ? "script" : "file"} that reads ${via[0]}` : file;
      for (const reader of thatRead) visit(reader, [...via, file]);
    }
  };
  for (const file of files) visit(file, []);
  // A file that changed between the map's commit and the base can be a test that the map does not hold, or lead a
  // test to a file whose row it is not in. Once the map selects a row, each such file counts as changed too.
  if (mapFiles.length) for (const file of coverage?.since ?? []) visit(file, []);
  if (coverage) {
    // A crate that the head deleted has no tests to run.
    for (const [name, filter] of mapFilters(coverage.map, mapped)) if (byName.has(name)) addTests(name, filter);
  }
  if (unknown) return { rust: true, site, packages: null, filter: null, reason: `No single crate owns ${unknown}.` };
  if (!changed.size && !tests.size) {
    return { rust: false, site, packages: [], filter: null, reason: "No changed path is Rust work." };
  }
  const whole = withDependents(workspace, changed);
  const parts = whole.map((name) => `package(=${name})`);
  for (const [name, filters] of [...tests].sort(([a], [b]) => (a < b ? -1 : 1))) {
    if (whole.includes(name)) continue;
    // A crate whose every test runs needs no narrower filter.
    parts.push(...(filters.has(`package(=${name})`) ? [`package(=${name})`] : [...filters].sort()));
  }
  const packages = [...new Set([...whole, ...tests.keys()])].sort();
  const why = [
    changed.size ? `Library changed: ${[...changed].sort().join(", ")}, so they and their dependents run every test.` : "",
    [...tests.keys()].some((name) => !whole.includes(name))
      ? `Only some tests read the other changes: ${[...tests.keys()].filter((name) => !whole.includes(name)).sort().join(", ")}.`
      : "",
    mapFiles.length ? `The coverage map of ${coverage!.map.commit.slice(0, 12)} selects the tests that run ${mapFiles.sort().join(", ")}.` : "",
    mapFiles.length && coverage?.since?.length ? `${coverage.since.length} crate files that changed after the map's commit count as changed.` : "",
  ].filter(Boolean).join(" ");
  if (whole.length === workspace.size) return { rust: true, site, packages: null, filter: null, reason: `Every crate is affected. ${why}` };
  return { rust: true, site, packages, filter: parts.join(" | "), reason: why };
}

// The filters of the map's tests at `selected`, by crate. A crate or a binary whose every test is selected runs whole.
// When the filters pass MAP_FILTER_LIMIT, the binary with the most selected tests runs whole, until they fit.
export function mapFilters(map: CoverageMap, selected: Set<number>): [string, string][] {
  const binaryOf = (test: string) => test.slice(0, test.indexOf(" "));
  const crateOf = (binary: string) => binary.split("::")[0];
  const totals = new Map<string, number>();
  for (const test of map.tests) totals.set(binaryOf(test), (totals.get(binaryOf(test)) ?? 0) + 1);
  const chosen = new Map<string, string[]>();
  for (const at of [...selected].sort((a, b) => a - b)) {
    const test = map.tests[at];
    chosen.set(binaryOf(test), [...(chosen.get(binaryOf(test)) ?? []), test.slice(test.indexOf(" ") + 1)]);
  }
  const whole = new Set([...chosen].filter(([binary, names]) => names.length === totals.get(binary)).map(([binary]) => binary));
  const filterOf = (binary: string) => whole.has(binary)
    ? `binary_id(=${binary})`
    : `(binary_id(=${binary}) & (${chosen.get(binary)!.map((name) => `test(=${name})`).join(" | ")}))`;
  const length = () => [...chosen.keys()].reduce((sum, binary) => sum + filterOf(binary).length + 3, 0);
  while (length() > MAP_FILTER_LIMIT) {
    const [largest] = [...chosen].filter(([binary]) => !whole.has(binary)).sort((a, b) => b[1].length - a[1].length)[0];
    whole.add(largest);
  }
  const byCrate = new Map<string, string[]>();
  for (const binary of [...chosen.keys()].sort()) byCrate.set(crateOf(binary), [...(byCrate.get(crateOf(binary)) ?? []), binary]);
  const filters: [string, string][] = [];
  for (const [name, binaries] of byCrate) {
    const all = [...totals.keys()].filter((binary) => crateOf(binary) === name);
    if (all.every((binary) => whole.has(binary) && chosen.has(binary))) filters.push([name, `package(=${name})`]);
    else filters.push(...binaries.map((binary): [string, string] => [name, filterOf(binary)]));
  }
  return filters;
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
    // A dev dependency sits in a table whose name holds `dev-dependencies`, such as
    // [target.'cfg(unix)'.dev-dependencies] or [dev-dependencies.name].
    // A dependency's key is the name that its code uses: the start of its line, or the last part of a
    // [dependencies.<key>] table. A key that differs from the package name, or that the script cannot
    // read, puts the dependency in `renamed`.
    const normal = new Set<string>();
    const renamed = new Set<string>();
    let dev = false;
    let tableKey: string | undefined;
    for (const line of manifests.get(folder)!.split("\n")) {
      const table = line.match(/^\s*\[+([^\]]*)\]/)?.[1];
      if (table !== undefined) {
        dev = /(?:^|\.)dev-dependencies(?:\.|$)/.test(table.trim());
        tableKey = table.trim().match(/dependencies\.([A-Za-z0-9_-]+)$/)?.[1];
      }
      for (const match of line.matchAll(/path\s*=\s*"\.\.\/([^"/]+)"/g)) {
        const dep = names.get(match[1]);
        if (!dep) throw new Error(`crates/${folder}/Cargo.toml names ../${match[1]}, which is no workspace crate.`);
        deps.add(dep);
        if (!dev) normal.add(dep);
        const key = tableKey ?? line.match(/^\s*([A-Za-z0-9_-]+)\s*=\s*\{/)?.[1];
        if (key?.replaceAll("-", "_") !== dep.replaceAll("-", "_")) renamed.add(dep);
      }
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
      devDeps: [...deps].filter((dep) => !normal.has(dep)).sort(),
      renamed: [...renamed].sort(),
      library: library.join("\n"),
      tests,
      modules: testModules(base),
      sources,
      procMacro: /^\s*proc[-_]macro\s*=\s*true\b/m.test(manifests.get(folder)!),
    });
  }
  return workspace;
}

// Reads every JavaScript and TypeScript file that git tracks under `root`.
export function scriptsIn(root: string): Scripts {
  const output = execFileSync("git", ["ls-files", "-z", "--", "*.js", "*.mjs", "*.cjs", "*.ts", "*.mts", "*.cts"], {
    cwd: root,
    encoding: "utf8",
    maxBuffer: 64 * 1024 * 1024,
  });
  const paths = output.split("\0").filter((path) => path && existsSync(join(root, path)));
  return new Map(paths.map((path) => [path, readFileSync(join(root, path), "utf8")]));
}

// Whether a tracked path is a data file that can run or read a script by its full path, such as a config: a file
// outside crates/ that is no script, no Markdown, no workflow and no RUST_FREE path. The crates' own files reach
// their tests through the workspace, and a workflow runs no Rust test that the plan selects.
const isData = (path: string) =>
  !path.startsWith("crates/") && !path.endsWith(".md") && !path.startsWith(".github/workflows/") &&
  !EXTENSIONS.includes(posix.extname(path)) && !RUST_FREE.some((pattern) => pattern.test(path));

// Reads every data file that git tracks under `root`, without binary files. A tracked symbolic link is skipped, so
// the script reads only files inside the checkout.
export function dataIn(root: string): Scripts {
  const output = execFileSync("git", ["ls-files", "-z"], { cwd: root, encoding: "utf8", maxBuffer: 64 * 1024 * 1024 });
  const data: Scripts = new Map();
  for (const path of output.split("\0")) {
    if (!path || !isData(path) || !existsSync(join(root, path)) || !lstatSync(join(root, path)).isFile()) continue;
    const text = readFileSync(join(root, path), "utf8");
    if (!text.includes("\0")) data.set(path, text);
  }
  return data;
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

// The coverage map at `path`, when a pull request whose base is `base` can use it, or why it cannot:
// - the map reads, in the form that coverage-map.ts writes;
// - its commit is an ancestor of the base, so the base holds every file that the map's tests ran;
// - no commit between the two adds a file to a crate whose tests the map holds. A new file has no row, and a test
//   can reach it from a file that has one.
// Run it in a checkout that holds both commits.
export function readCoverage(path: string, base: string, workspace: Workspace, cwd: string = process.cwd()): CoverageMap | string {
  if (!existsSync(path)) return "no map was restored.";
  let map: CoverageMap;
  try {
    map = JSON.parse(readFileSync(path, "utf8"));
  } catch {
    return `${path} is not JSON.`;
  }
  const lists = (value: unknown) => typeof value === "object" && value !== null && !Array.isArray(value) &&
    Object.values(value).every((list) => Array.isArray(list) && list.every((item) => Array.isArray(item) || Number.isInteger(item)));
  if (map?.version !== 1 || typeof map.commit !== "string" || !/^[0-9a-f]{40}$/.test(map.commit) || !Array.isArray(map.crates) ||
      !Array.isArray(map.tests) || !map.tests.every((test) => typeof test === "string" && test.includes(" ")) ||
      !lists(map.files) || !lists(map.spans)) {
    return `${path} is not a coverage map of version 1. Run the coverage map workflow again.`;
  }
  try {
    execFileSync("git", ["merge-base", "--is-ancestor", map.commit, base], { cwd, stdio: "ignore" });
  } catch {
    return `its commit ${map.commit.slice(0, 12)} is not an ancestor of the base ${base.slice(0, 12)}.`;
  }
  const added = execFileSync("git", ["diff", "--name-only", "--no-renames", "--diff-filter=A", "-z", map.commit, base, "--", "crates/"], {
    cwd, encoding: "utf8", maxBuffer: 64 * 1024 * 1024,
  }).split("\0").filter(Boolean);
  const covered = added.find((file) => map.crates.includes(workspace.get(file.split("/")[1])?.name ?? ""));
  if (covered) return `${covered} was added after its commit ${map.commit.slice(0, 12)}.`;
  return map;
}

// The changed lines of each of `files` between `from` and `to`, as MapUse holds them. A file that did not change has
// an empty list; a file that is added has its lines after line 0, where no function is. Each file has its own diff,
// so no path needs to be read back from git's output.
export function changedLines(from: string, to: string, files: string[], cwd: string = process.cwd()): Map<string, [number, number][]> {
  const lines = new Map<string, [number, number][]>();
  for (const file of files) {
    const diff = execFileSync("git", ["--literal-pathspecs", "diff", "--unified=0", "--no-renames", "--no-color", "--no-ext-diff", from, to, "--", file], {
      cwd, encoding: "utf8", maxBuffer: 256 * 1024 * 1024,
    });
    const ranges: [number, number][] = [];
    for (const hunk of diff.matchAll(/^@@ -(\d+)(?:,(\d+))? \+\d+(?:,\d+)? @@/gm)) {
      const first = Number(hunk[1]);
      const count = hunk[2] === undefined ? 1 : Number(hunk[2]);
      ranges.push(count === 0 ? [first + 0.5, first + 0.5] : [first, first + count - 1]);
    }
    lines.set(file, ranges);
  }
  return lines;
}

// The spans of `text`'s functions from the line of each body's opening brace, so that a changed line of a signature
// that takes more than one line is outside them. A span whose body this does not find is left out.
export function bodySpans(text: string, spans: [number, number][]): [number, number][] {
  const starts = [0];
  for (let at = text.indexOf("\n"); at !== -1; at = text.indexOf("\n", at + 1)) starts.push(at + 1);
  const bodies: [number, number][] = [];
  for (const [first, last] of spans) {
    let depth = 0;
    let body: number | undefined;
    for (let at = starts[first - 1] ?? text.length, line = first; at < (starts[last] ?? text.length) && body === undefined; at++) {
      const char = text[at];
      if (char === "\n") line++;
      else if (char === "/" && text[at + 1] === "/") at = (starts[line] ?? text.length) - 2;
      else if ("([<".includes(char)) depth++;
      else if (")]".includes(char) || (char === ">" && !"-=".includes(text[at - 1]))) depth--;
      else if (char === "{" && depth === 0) body = line;
    }
    if (body !== undefined) bodies.push([body, last]);
  }
  return bodies;
}

// The MapUse of `map` for a pull request from `base` to `head` that changes `files`: the changed lines of each library
// file from the map's commit, the crate files that changed between the map's commit and the base, and the map's spans
// of those files from their bodies.
export function mapUse(map: CoverageMap, base: string, head: string, files: string[], cwd: string = process.cwd()): MapUse {
  const since = changedFiles(map.commit, base, cwd).filter((file) => file.startsWith("crates/"));
  const rust = [...new Set([...files, ...since])].filter((file) => /^crates\/[^/]+\/src\/.+\.rs$/.test(file)).sort();
  const spans = { ...map.spans };
  for (const file of rust) {
    let text = "";
    try {
      text = execFileSync("git", ["show", `${map.commit}:${file}`], { cwd, encoding: "utf8", maxBuffer: 256 * 1024 * 1024, stdio: ["ignore", "pipe", "ignore"] });
    } catch {
      // A file that the map's commit does not hold has no spans.
    }
    spans[file] = bodySpans(text, map.spans[file] ?? []);
  }
  return { map: { ...map, spans }, lines: changedLines(map.commit, head, rust, cwd), since };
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
    const pull = event === "pull_request";
    const workspace = workspaceIn(process.cwd());
    // The coverage map that the changes job restored, when there is one. Without it, a library change tests whole crates.
    let coverage: MapUse | undefined;
    if (pull && process.env.COVERAGE_MAP) {
      const map = readCoverage(process.env.COVERAGE_MAP, process.env.BASE_SHA!, workspace);
      if (typeof map === "string") console.log(`The coverage map is not used: ${map}`);
      else {
        coverage = mapUse(map, process.env.BASE_SHA!, process.env.HEAD_SHA!, files);
        console.log(`The coverage map of ${map.commit} holds ${map.tests.length} tests of ${map.crates.join(", ")}.`);
      }
    }
    const result = plan(event, files, workspace, pull ? scriptsIn(process.cwd()) : new Map(), pull ? dataIn(process.cwd()) : new Map(), coverage);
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
