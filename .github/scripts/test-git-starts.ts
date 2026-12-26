// Rejects a test that starts git directly, with `Command::new("git")` in any spelling: a raw string, the
// `.exe` name, a path, a `Command` imported under another name, or a shell that runs git. Also rejects a
// test that starts a program it does not name with a string literal, unless the start is allowed below.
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

// A program name that is git: `git`, `git.exe`, or a path that ends in one of them.
const GIT_PROGRAM = /^(?:.*[\/\\])?git(?:\.exe)?$/i;

// A program name that is a shell, which can start git from its script.
const SHELL_PROGRAM = /^(?:.*[\/\\])?(?:sh|bash|dash|zsh|cmd|powershell|pwsh)(?:\.exe)?$/i;

// A git command in a shell script. A lookup such as `command -v git` does not run git.
const SHELL_GIT = /(?:^|(?<!\b(?:command\s+-v|which|type|hash))[\s;&|(`])git(?:\.exe)?(?:\s|$)/;

// Programs that a test may start without a string literal: the test binary itself, and a binary that
// cargo built for the test.
const BUILT_PROGRAM = /^(?:std::env::current_exe\(\)[\s\S]*|env!\(\s*"CARGO_BIN_EXE_[^"]*"\s*\)|(?:[a-z_]+::)*BIN)$/;

// Other test starts of a program that is not a string literal. Each names its file, the program
// argument as written (spaces removed), and why the program is never git.
export const PROGRAM_ALLOWED: readonly { path: string; program: string; reason: string }[] = [
  {
    path: "crates/adlc-core/src/github_token.rs",
    program: "&gh",
    reason: "a fake gh program that the test writes",
  },
  { path: "crates/adlc-next/tests/cli/cli.rs", program: "&self.installed", reason: "the installed adlc-next binary" },
  { path: "crates/adlc-next/tests/cli/opencode_lifecycle.rs", program: "binary", reason: "the adlc-next binary" },
  { path: "crates/adlc-next/tests/cli/opencode_lifecycle.rs", program: "path", reason: "node, found on PATH" },
  { path: "crates/adlc-next/tests/cli/opencode_lifecycle.rs", program: "&node", reason: "node, found on PATH" },
  { path: "crates/adlc-next/tests/cli/opencode_lifecycle.rs", program: "script", reason: "a fake npm script" },
  { path: "crates/adlc-next/tests/lifecycle/serve.rs", program: "exe", reason: "a test link or copy of the cargo-built adlc-next binary" },
  { path: "crates/adlc-next/tests/lifecycle/serve.rs", program: "&exe", reason: "a test copy of the cargo-built adlc-next binary" },
  { path: "crates/adlc-packs/tests/it/command.rs", program: "perl", reason: "perl, found by the program lookup" },
];

// Test files that may name the product git helper. Add a path only with a reason in a comment.
export const PRODUCT_GIT_ALLOWED: readonly string[] = [];

// The product git helpers: `git`, and the siblings that write input or read.
const PRODUCT_NAMES = "git(?:_input|_read|_read_raw)?";

// The product git helper in any spelling: `crate::git::git`, `git::git` after `use crate::git`, a
// closure or a function value that wraps it, and an import such as `use crate::git::{Repo, git}`.
const PRODUCT_GIT = new RegExp(
  `\\bgit\\s*::\\s*(?:${PRODUCT_NAMES}\\b|\\{[^{}]*\\b${PRODUCT_NAMES}\\b(?!\\s*::))`,
  "g",
);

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
  // Files that are test code as a whole: integration tests, benches, examples, and modules declared
  // under cfg(test). Ranges that are test code: cfg(test) items, and `#[test]` functions anywhere.
  const testFiles = new Set<string>();
  const testFolders: string[] = [];
  const ranges = new Map<string, [number, number][]>();
  for (const [path, source] of files) {
    if (path.split("/").some((part) => part === "tests" || part === "benches" || part === "examples")) {
      testFiles.add(path);
    }
    const items = testItems(source);
    const skipped = /#\[\s*test\s*\]/.test(source) ? stringsAndComments(source) : [];
    const tests = /#\[\s*test\s*\]/.test(source)
      ? functions(source, skipped)
          .filter((body) => body.test)
          .map(({ from, to }): [number, number] => [from, to])
      : [];
    ranges.set(path, [...items.ranges, ...tests]);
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

// A program start in a source file: where it is, its program argument as written, and the statement
// after it.
type Start = { at: number; program: string; rest: string };

// The `Command::new(...)` starts in a source file outside strings and comments, also through a
// `Command` imported under another name.
function starts(source: string, skipped: [number, number][]): Start[] {
  const code = (at: number) => !skipped.some(([from, to]) => at >= from && at < to);
  const names = ["Command"];
  for (const alias of source.matchAll(/\bCommand\s+as\s+([A-Za-z_][A-Za-z0-9_]*)/g)) {
    if (code(alias.index)) names.push(alias[1]);
  }
  const found: Start[] = [];
  for (const match of source.matchAll(new RegExp(`\\b(?:${names.join("|")})\\s*::\\s*new\\s*\\(`, "g"))) {
    if (!code(match.index)) continue;
    const open = match.index + match[0].length - 1;
    const close = closing(source, open, "(", ")");
    // The statement after the start ends at a `;` at its own depth or at the bracket around it.
    let end = close;
    let depth = 0;
    while (end < source.length) {
      const skip = skipToken(source, end);
      if (skip !== -1) {
        end = skip;
        continue;
      }
      const c = source[end];
      if ("([{".includes(c)) depth += 1;
      if (")]}".includes(c)) {
        if (depth === 0) break;
        depth -= 1;
      }
      if (c === ";" && depth === 0) break;
      end += 1;
    }
    found.push({ at: match.index, program: source.slice(open + 1, close - 1).trim(), rest: source.slice(close, end) });
  }
  return found;
}

// The index after the bracket that closes the bracket at `open`.
function closing(source: string, open: number, left: string, right: string): number {
  let depth = 0;
  let i = open;
  while (i < source.length) {
    const end = skipToken(source, i);
    if (end !== -1) {
      i = end;
      continue;
    }
    if (source[i] === left) depth += 1;
    if (source[i] === right) {
      depth -= 1;
      if (depth === 0) return i + 1;
    }
    i += 1;
  }
  return source.length;
}

// The value of a Rust string literal that is the whole of `text`, or undefined.
function literal(text: string): string | undefined {
  const raw = /^r(#*)"([\s\S]*)"\1$/.exec(text);
  if (raw) return raw[2];
  const plain = /^"((?:[^"\\]|\\[\s\S])*)"$/.exec(text);
  return plain ? plain[1].replace(/\\([\\"])/g, "$1") : undefined;
}

// The values of the string literals in `text`.
function literals(text: string): string[] {
  const values: string[] = [];
  let i = 0;
  while (i < text.length) {
    const end = skipToken(text, i);
    if (end === -1) {
      i += 1;
      continue;
    }
    const value = literal(text.slice(i, end));
    if (value !== undefined) values.push(value);
    i = end;
  }
  return values;
}

// The direct git starts in test code, given every Rust file under crates/ and its source: a start of
// git by name or path, and a shell whose script runs git.
export function findGitStarts(files: Map<string, string>): Finding[] {
  const isTest = testCode(files);
  const findings: Finding[] = [];
  for (const [path, source] of files) {
    if (path === HELPER || !/::\s*new\s*\(/.test(source)) continue;
    for (const start of starts(source, stringsAndComments(source))) {
      if (!isTest(path, start.at)) continue;
      const program = literal(start.program);
      if (program === undefined) continue;
      const shellGit = SHELL_PROGRAM.test(program) && literals(start.rest).some((text) => SHELL_GIT.test(text));
      if (GIT_PROGRAM.test(program) || shellGit) findings.push({ path, line: lineOf(source, start.at) });
    }
  }
  return sorted(findings);
}

// The starts in test code of a program that is not a string literal, given every Rust file under
// crates/ and its source. Such a program could be git. A start of the test binary, a cargo-built
// binary, or an entry of `allowed` does not count.
export function findUncheckedPrograms(
  files: Map<string, string>,
  allowed: readonly { path: string; program: string }[] = PROGRAM_ALLOWED,
): Finding[] {
  const isTest = testCode(files);
  const findings: Finding[] = [];
  for (const [path, source] of files) {
    if (path === HELPER || !/::\s*new\s*\(/.test(source)) continue;
    for (const start of starts(source, stringsAndComments(source))) {
      if (!isTest(path, start.at) || literal(start.program) !== undefined) continue;
      const program = start.program.replace(/\s+/g, "");
      if (BUILT_PROGRAM.test(program)) continue;
      if (allowed.some((entry) => entry.path === path && entry.program === program)) continue;
      findings.push({ path, line: lineOf(source, start.at) });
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
  const parents = declaringFiles(files);
  const findings: Finding[] = [];
  for (const [path, source] of files) {
    if (allowed.includes(path)) continue;
    const skipped = stringsAndComments(source);
    const code = (at: number) => !skipped.some(([from, to]) => at >= from && at < to);
    const spellings = [PRODUCT_GIT];
    // A module imported under another name: `use crate::git as g;` and then `g::git(...)`.
    for (const alias of source.matchAll(/\buse\s+(?:crate|adlc_core|super(?:\s*::\s*super)*)\s*::\s*git\s+as\s+([A-Za-z_]\w*)/g)) {
      if (!code(alias.index)) continue;
      spellings.push(new RegExp(`\\b${alias[1]}\\s*::\\s*(?:${PRODUCT_NAMES}\\b|\\{[^{}]*\\b${PRODUCT_NAMES}\\b(?!\\s*::))`, "g"));
    }
    for (const spelling of spellings) {
      for (const match of source.matchAll(spelling)) {
        if (isTest(path, match.index) && code(match.index)) findings.push({ path, line: lineOf(source, match.index) });
      }
    }
    // A test module that takes the product helper from its parent through `use super::*`, and calls it by
    // its bare name.
    for (const { from, to, parent } of globTestModules(path, source, files, parents)) {
      const names = productImports(parent);
      const range = source.slice(from, to);
      for (const name of names) {
        // The module calls its own helper of that name: an import, a function or a binding.
        const rebound = new RegExp(`\\buse\\b[^;]*\\b${name}\\b[^;]*;|\\bfn\\s+${name}\\b|\\blet\\s+(?:mut\\s+)?${name}\\b`);
        if (rebound.test(range)) continue;
        for (const call of range.matchAll(new RegExp(`(?<![\\w:.])${name}\\s*\\(`, "g"))) {
          const at = from + call.index;
          if (code(at)) findings.push({ path, line: lineOf(source, at) });
        }
      }
    }
  }
  return sorted(findings.filter((finding, i) => findings.findIndex((other) => other.path === finding.path && other.line === finding.line) === i));
}

// The product git helpers that a source file imports by their bare names, outside test code.
function productImports(source: string): string[] {
  const names = new Set<string>();
  const skipped = stringsAndComments(source);
  const { ranges } = testItems(source);
  const outside = (at: number) =>
    !skipped.some(([from, to]) => at >= from && at < to) && !ranges.some(([from, to]) => at >= from && at < to);
  for (const use of source.matchAll(/\buse\s+(?:crate|adlc_core|super(?:\s*::\s*super)*)\s*::\s*git\s*::\s*(\{[^{}]*\}|[A-Za-z_]\w*)\s*;/g)) {
    if (!outside(use.index)) continue;
    for (const item of use[1].replace(/[{}]/g, "").split(",")) {
      const name = item.trim();
      if (new RegExp(`^${PRODUCT_NAMES}$`).test(name)) names.add(name);
    }
  }
  return [...names];
}

// For each module file declared under cfg(test), the file that declares it.
function declaringFiles(files: Map<string, string>): Map<string, string> {
  const parents = new Map<string, string>();
  for (const [path, source] of files) {
    for (const module of testItems(source).modules) {
      if (module.path) {
        parents.set(posix.normalize(posix.join(posix.dirname(path), module.path)), path);
        continue;
      }
      const folder = childFolder(path);
      parents.set(`${folder}/${module.name}.rs`, path);
      parents.set(`${folder}/${module.name}/mod.rs`, path);
    }
  }
  return parents;
}

// The test code of a file that glob-imports its parent module, with the source of that parent: each
// inline cfg(test) item with `use super::*`, or the whole file when a parent declares it under
// cfg(test) and it has `use super::*`.
function globTestModules(
  path: string,
  source: string,
  files: Map<string, string>,
  parents: Map<string, string>,
): { from: number; to: number; parent: string }[] {
  const glob = /\buse\s+super\s*::\s*\*\s*;/;
  const parentPath = parents.get(path);
  if (parentPath !== undefined) {
    return glob.test(source) ? [{ from: 0, to: source.length, parent: files.get(parentPath) ?? "" }] : [];
  }
  return testItems(source)
    .ranges.filter(([from, to]) => glob.test(source.slice(from, to)))
    .map(([from, to]) => ({ from, to, parent: source }));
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
  const unchecked = findUncheckedPrograms(files);
  if (starts.length === 0 && productCalls.length === 0 && localHelpers.length === 0 && unchecked.length === 0) {
    console.log(
      `No direct git starts, no unchecked program starts, no product git helper and no local git helper in test code ` +
        `(${files.size} Rust files read).`,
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
  for (const { path, line } of unchecked) console.error(`${path}:${line}: starts a program that is not a string literal.`);
  if (unchecked.length > 0) {
    console.error(
      `${unchecked.length} test program starts name their program with an expression, which could be git. ` +
        `Name the program with a string literal, or add the start to PROGRAM_ALLOWED with the reason it is never git.`,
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
