// Rejects a test that starts git directly, with `Command::new("git")`.
// A test fixture starts git through `adlc_conformance::test_env::git()`, which keeps the computer's
// global and system git config and inherited GIT_* variables out of the test.
// Also rejects test code that names the product git helper `crate::git::git`, which runs git with the
// person's config. A test builds its fixture repository with `crate::testutil::git` instead.
// Also rejects a local git helper in a unit-test module: a helper function or closure that starts
// `test_env::git()` itself. A unit test calls the shared `test_env::git_in` (`crate::testutil::git` in
// the core), or starts `test_env::git()` directly in the test function when it needs the raw command.
// Run it from the repository root: node .github/scripts/test-git-starts.ts
import { execFileSync } from "node:child_process";
import { readFileSync } from "node:fs";
import { dirname, join, posix } from "node:path";

// The helper itself starts git.
const HELPER = "crates/adlc-conformance/src/test_env.rs";

const GIT_START = /Command::new\(\s*"git"\s*\)/g;

// Test files that may name the product git helper. Add a path only with a reason in a comment.
export const PRODUCT_GIT_ALLOWED: readonly string[] = [];

// The product git helper in any spelling: `crate::git::git`, `git::git` after `use crate::git`, a
// closure or a function value that wraps it, and an import such as `use crate::git::{Repo, git}`.
const PRODUCT_GIT = /\bgit\s*::\s*(?:git\b|\{[^{}]*\bgit\b(?!\s*::))/g;

export type Finding = { path: string; line: number };

// The isolating command in any spelling: a call, and an import or a function value that names it.
const RAW_GIT_CALL = /\btest_env\s*::\s*git\s*\(\s*\)/g;
const RAW_GIT_NAME = /\btest_env\s*::\s*(?:git\b(?!\s*\()|\{[^{}]*\bgit\b(?!\s*::))/g;

// The shared test helper files of a crate, which may wrap the isolating command.
const SHARED_HELPER = /^crates\/[^/]+\/src\/testutil(?:\.rs$|\/)/;

// The end of the token that starts at `at`, if `at` starts a string, char, or comment. Otherwise -1.
function skipToken(source: string, at: number): number {
  const rest = source.slice(at, at + 3);
  if (rest.startsWith("//")) {
    const end = source.indexOf("\n", at);
    return end === -1 ? source.length : end;
  }
  if (rest.startsWith("/*")) {
    let depth = 0;
    let i = at;
    while (i < source.length) {
      if (source.startsWith("/*", i)) {
        depth += 1;
        i += 2;
      } else if (source.startsWith("*/", i)) {
        depth -= 1;
        i += 2;
        if (depth === 0) return i;
      } else i += 1;
    }
    return source.length;
  }
  const raw = /^b?r(#*)"/.exec(source.slice(at, at + 260));
  if (raw && !/[A-Za-z0-9_]/.test(source[at - 1] ?? "")) {
    const close = `"${raw[1]}`;
    const end = source.indexOf(close, at + raw[0].length);
    return end === -1 ? source.length : end + close.length;
  }
  if (source[at] === '"' || (source[at] === "b" && source[at + 1] === '"' && !/[A-Za-z0-9_]/.test(source[at - 1] ?? ""))) {
    let i = source.indexOf('"', at) + 1;
    while (i < source.length && source[i] !== '"') i += source[i] === "\\" ? 2 : 1;
    return i + 1;
  }
  if (source[at] === "'") {
    const char = /^'(?:\\(?:u\{[0-9A-Fa-f]+\}|x[0-9A-Fa-f]{2}|.)|[^\\'])'/u.exec(source.slice(at, at + 12));
    if (char) return at + char[0].length;
  }
  return -1;
}

// The index after the brace that closes the brace at `open`.
function closingBrace(source: string, open: number): number {
  let depth = 0;
  let i = open;
  while (i < source.length) {
    const end = skipToken(source, i);
    if (end !== -1) {
      i = end;
      continue;
    }
    if (source[i] === "{") depth += 1;
    if (source[i] === "}") {
      depth -= 1;
      if (depth === 0) return i + 1;
    }
    i += 1;
  }
  return source.length;
}

// Whether the text of a `#[cfg(...)]` attribute turns its item on only in tests.
function testOnly(cfg: string): boolean {
  return /\btest\b/.test(cfg) && !/\bnot\s*\(\s*test\b/.test(cfg);
}

const CFG = /#\[cfg\(([^\]]*)\)\]/g;

// The test-only items in a source file: their ranges, and the names of the module files they declare.
export function testItems(source: string): { ranges: [number, number][]; modules: { name: string; path?: string }[] } {
  const ranges: [number, number][] = [];
  const modules: { name: string; path?: string }[] = [];
  for (const match of source.matchAll(CFG)) {
    if (!testOnly(match[1])) continue;
    const start = match.index;
    if (ranges.some(([from, to]) => start >= from && start < to)) continue;
    // Skip any other attributes and find where the item ends: a `;` or a block.
    let i = start + match[0].length;
    let path: string | undefined;
    for (;;) {
      while (/\s/.test(source[i] ?? "")) i += 1;
      if (!source.startsWith("#[", i)) break;
      const end = source.indexOf("]", i);
      const attribute = source.slice(i, end + 1);
      const named = /^#\[path\s*=\s*"([^"]+)"\]$/.exec(attribute);
      if (named) path = named[1];
      i = end + 1;
    }
    const declared = /^(?:pub(?:\([^)]*\))?\s+)?mod\s+([A-Za-z_][A-Za-z0-9_]*)\s*;/.exec(source.slice(i, i + 200));
    if (declared) {
      modules.push({ name: declared[1], path });
      continue;
    }
    let j = i;
    while (j < source.length && source[j] !== "{" && source[j] !== ";") {
      const end = skipToken(source, j);
      j = end === -1 ? j + 1 : end;
    }
    if (source[j] === "{") ranges.push([start, closingBrace(source, j)]);
  }
  return { ranges, modules };
}

// The folder that holds the files of the modules that `path` declares.
function childFolder(path: string): string {
  const name = posix.basename(path);
  if (name === "mod.rs" || name === "lib.rs" || name === "main.rs") return posix.dirname(path);
  return path.slice(0, -".rs".length);
}

// Whether the index `at` of a file is test code, given every Rust file under crates/ and its source.
function testCode(files: Map<string, string>): (path: string, at: number) => boolean {
  // Files that are test code as a whole: integration tests, and modules declared under cfg(test).
  const testFiles = new Set<string>();
  const testFolders: string[] = [];
  const ranges = new Map<string, [number, number][]>();
  for (const [path, source] of files) {
    if (path.split("/").includes("tests")) testFiles.add(path);
    const items = testItems(source);
    ranges.set(path, items.ranges);
    for (const module of items.modules) {
      if (module.path) {
        testFiles.add(posix.normalize(posix.join(posix.dirname(path), module.path)));
        continue;
      }
      const folder = childFolder(path);
      testFiles.add(`${folder}/${module.name}.rs`);
      testFiles.add(`${folder}/${module.name}/mod.rs`);
      testFolders.push(`${folder}/${module.name}/`);
    }
  }
  return (path, at) =>
    testFiles.has(path) ||
    testFolders.some((folder) => path.startsWith(folder)) ||
    (ranges.get(path) ?? []).some(([from, to]) => at >= from && at < to);
}

// The line of the index `at` in `source`.
function lineOf(source: string, at: number): number {
  return source.slice(0, at).split("\n").length;
}

function sorted(findings: Finding[]): Finding[] {
  return findings.sort((a, b) => a.path.localeCompare(b.path) || a.line - b.line);
}

// The direct git starts in test code, given every Rust file under crates/ and its source.
export function findGitStarts(files: Map<string, string>): Finding[] {
  const isTest = testCode(files);
  const findings: Finding[] = [];
  for (const [path, source] of files) {
    if (path === HELPER) continue;
    for (const match of source.matchAll(GIT_START)) {
      if (isTest(path, match.index)) findings.push({ path, line: lineOf(source, match.index) });
    }
  }
  return sorted(findings);
}

// The ranges of the strings and comments in a source file.
function stringsAndComments(source: string): [number, number][] {
  const ranges: [number, number][] = [];
  let i = 0;
  while (i < source.length) {
    const end = skipToken(source, i);
    if (end === -1) {
      i += 1;
      continue;
    }
    ranges.push([i, end]);
    i = end;
  }
  return ranges;
}

// The uses of the product git helper in test code, given every Rust file under crates/ and its source.
// A use in a string or a comment does not count.
export function findProductGitCalls(
  files: Map<string, string>,
  allowed: readonly string[] = PRODUCT_GIT_ALLOWED,
): Finding[] {
  const isTest = testCode(files);
  const findings: Finding[] = [];
  for (const [path, source] of files) {
    if (allowed.includes(path)) continue;
    const matches = [...source.matchAll(PRODUCT_GIT)].filter((match) => isTest(path, match.index));
    if (matches.length === 0) continue;
    const skipped = stringsAndComments(source);
    for (const match of matches) {
      const at = match.index;
      if (skipped.some(([from, to]) => at >= from && at < to)) continue;
      findings.push({ path, line: lineOf(source, at) });
    }
  }
  return sorted(findings);
}

// The function bodies in a source file, with whether each is a `#[test]` function.
function functions(source: string, skipped: [number, number][]): { from: number; to: number; test: boolean }[] {
  const found: { from: number; to: number; test: boolean }[] = [];
  for (const match of source.matchAll(/\bfn\s+[A-Za-z_][A-Za-z0-9_]*/g)) {
    if (skipped.some(([from, to]) => match.index >= from && match.index < to)) continue;
    let i = match.index + match[0].length;
    while (i < source.length && source[i] !== "{" && source[i] !== ";") {
      const end = skipToken(source, i);
      i = end === -1 ? i + 1 : end;
    }
    if (source[i] !== "{") continue;
    // The attributes of the function stand between the end of the item before it and `fn`.
    let start = match.index;
    while (start > 0 && !";{}".includes(source[start - 1])) start -= 1;
    const head = source.slice(start, match.index);
    found.push({ from: i, to: closingBrace(source, i), test: /#\[\s*test\s*\]/.test(head) });
  }
  return found;
}

// The closure bodies in a source file.
function closures(source: string, skipped: [number, number][]): [number, number][] {
  const found: [number, number][] = [];
  for (const match of source.matchAll(/(?:[=(,]|\bmove)\s*(?:move\s+)?\|[^|]*\|/g)) {
    if (skipped.some(([from, to]) => match.index >= from && match.index < to)) continue;
    let i = match.index + match[0].length;
    while (/\s/.test(source[i] ?? "")) i += 1;
    if (source.startsWith("->", i)) {
      while (i < source.length && source[i] !== "{") i += 1;
    }
    if (source[i] === "{") {
      found.push([i, closingBrace(source, i)]);
      continue;
    }
    // An expression body ends at a `,` or `;` at its own depth, or at the bracket that closes around it.
    let depth = 0;
    let j = i;
    while (j < source.length) {
      const end = skipToken(source, j);
      if (end !== -1) {
        j = end;
        continue;
      }
      const c = source[j];
      if ("([{".includes(c)) depth += 1;
      if (")]}".includes(c)) {
        if (depth === 0) break;
        depth -= 1;
      }
      if ((c === "," || c === ";") && depth === 0) break;
      j += 1;
    }
    found.push([i, j]);
  }
  return found;
}

// The local git helpers in unit-test code, given every Rust file under crates/ and its source: a start of
// `test_env::git()` in a helper function or a closure, and a name of `test_env::git` other than a call.
// Integration tests under a `tests` folder, the isolating helper and a crate's `testutil` are not checked.
export function findLocalGitHelpers(files: Map<string, string>): Finding[] {
  const isTest = testCode(files);
  const findings: Finding[] = [];
  for (const [path, source] of files) {
    if (path === HELPER || SHARED_HELPER.test(path) || path.split("/").includes("tests")) continue;
    const calls = [...source.matchAll(RAW_GIT_CALL)].filter((match) => isTest(path, match.index));
    const names = [...source.matchAll(RAW_GIT_NAME)].filter((match) => isTest(path, match.index));
    if (calls.length === 0 && names.length === 0) continue;
    const skipped = stringsAndComments(source);
    const code = (at: number) => !skipped.some(([from, to]) => at >= from && at < to);
    const bodies = functions(source, skipped);
    const lambdas = closures(source, skipped);
    for (const match of calls) {
      const at = match.index;
      if (!code(at)) continue;
      const inside = bodies.filter(({ from, to }) => at >= from && at < to);
      const own = inside.reduce<(typeof inside)[number] | undefined>(
        (innermost, body) => (innermost === undefined || body.from > innermost.from ? body : innermost),
        undefined,
      );
      const inClosure = own !== undefined && lambdas.some(([from, to]) => from > own.from && at >= from && at < to);
      if (own?.test && !inClosure) continue;
      findings.push({ path, line: lineOf(source, at) });
    }
    for (const match of names) {
      if (code(match.index)) findings.push({ path, line: lineOf(source, match.index) });
    }
  }
  return sorted(findings);
}

function main(): void {
  const root = execFileSync("git", ["rev-parse", "--show-toplevel"], { encoding: "utf8" }).trim();
  const paths = execFileSync("git", ["ls-files", "-z", "--", "crates/*.rs"], { cwd: root, encoding: "utf8" })
    .split("\0")
    .filter((path) => path.endsWith(".rs"));
  const files = new Map(paths.map((path) => [path, readFileSync(join(root, path), "utf8")]));
  const starts = findGitStarts(files);
  const productCalls = findProductGitCalls(files);
  const localHelpers = findLocalGitHelpers(files);
  if (starts.length === 0 && productCalls.length === 0 && localHelpers.length === 0) {
    console.log(
      `No direct git starts, no product git helper and no local git helper in test code (${files.size} Rust files read).`,
    );
    return;
  }
  for (const { path, line } of starts) console.error(`${path}:${line}: starts git directly.`);
  if (starts.length > 0) {
    console.error(
      `${starts.length} test git starts skip the isolating helper. Use adlc_conformance::test_env::git() ` +
        `(or crate::test_env::git() in ${dirname(dirname(HELPER))}) instead of Command::new("git"), ` +
        `so the computer's git config and GIT_* variables stay out of the test.`,
    );
  }
  for (const { path, line } of productCalls) console.error(`${path}:${line}: uses the product git helper.`);
  if (productCalls.length > 0) {
    console.error(
      `${productCalls.length} test uses of crate::git::git run git with the person's config. ` +
        `Build the fixture with crate::testutil::git (or adlc_conformance::test_env::git()) instead. ` +
        `If the test checks the product helper itself, add its file to PRODUCT_GIT_ALLOWED with a reason.`,
    );
  }
  for (const { path, line } of localHelpers) console.error(`${path}:${line}: starts git in a local helper.`);
  if (localHelpers.length > 0) {
    console.error(
      `${localHelpers.length} local git helpers in unit-test code start test_env::git() themselves. ` +
        `Call adlc_conformance::test_env::git_in (crate::testutil::git in the core), or git_in_with_input for ` +
        `standard input. A test function that needs the raw command calls test_env::git() directly, not in a closure.`,
    );
  }
  process.exitCode = 1;
}

if (import.meta.main) main();
