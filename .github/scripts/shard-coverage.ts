import { readFileSync, readdirSync, realpathSync } from "node:fs";
import { join, relative, isAbsolute } from "node:path";

type Shard = { list: string | undefined; junit: string | undefined } | undefined;
type Counts = Map<string, number>;

function add(counts: Counts, identity: string): void {
  counts.set(identity, (counts.get(identity) ?? 0) + 1);
}

function object(value: unknown, context: string): Record<string, unknown> {
  if (typeof value !== "object" || value === null || Array.isArray(value)) {
    throw new Error(`Invalid nextest list JSON: ${context} must be an object.`);
  }
  return value as Record<string, unknown>;
}

export function listTests(json: string): Counts {
  let parsed: unknown;
  try { parsed = JSON.parse(json); } catch { throw new Error("Invalid nextest list JSON."); }
  const suites = object(object(parsed, "root")["rust-suites"], "rust-suites");
  const counts: Counts = new Map();
  for (const value of Object.values(suites)) {
    const suite = object(value, "suite");
    if (typeof suite["binary-id"] !== "string" || !suite["binary-id"]) {
      throw new Error("Invalid nextest list JSON: missing binary-id.");
    }
    const tests = object(suite.testcases, "testcases");
    for (const [name, value] of Object.entries(tests)) {
      const match = object(object(value, "testcase")["filter-match"], "filter-match");
      if (match.status !== "matches" && match.status !== "mismatch") {
        throw new Error("Invalid nextest list JSON: unknown filter-match status.");
      }
      if (match.status === "matches") add(counts, `${suite["binary-id"]} ${name}`);
    }
  }
  if (!counts.size) throw new Error("The nextest list contains zero matching tests.");
  return counts;
}

function unescapeXml(value: string): string {
  return value.replace(/&([^;\s<&]*);|&/g, (entity, name: string | undefined) => {
    const named: Record<string, string> = { amp: "&", lt: "<", gt: ">", quot: '"', apos: "'" };
    if (name && Object.hasOwn(named, name)) return named[name];
    if (name && /^#(?:\d+|x[\da-fA-F]+)$/.test(name)) {
      const number = name[1] === "x" ? parseInt(name.slice(2), 16) : parseInt(name.slice(1), 10);
      if (number === 9 || number === 10 || number === 13 ||
          (number >= 32 && number <= 0xd7ff) || (number >= 0xe000 && number <= 0xfffd) ||
          (number >= 0x10000 && number <= 0x10ffff)) return String.fromCodePoint(number);
    }
    throw new Error(`Invalid JUnit XML entity ${entity}.`);
  });
}

// Nextest writes one testsuite per binary, named by its binary ID, and names each
// testcase by its test name, as checked against nextest 0.9.151 output.
// Each shard also writes a testsuite named "@setup-script:<name>" for every setup script
// that it ran. A setup script is not a test, so it is not counted; a failed one still fails.
const SETUP_SCRIPT = "@setup-script:";
// When times is given, it also collects each test's time attribute in seconds.
export function junitTests(xml: string, times?: Map<string, number>): Counts {
  const counts: Counts = new Map();
  const stack: { name: string; suite?: string }[] = [];
  let rootSeen = false;
  let rootClosed = false;
  let position = 0;
  const tokens = /<!--[\s\S]*?-->|<\?[^?]*(?:\?(?!>)[^?]*)*\?>|<!\[CDATA\[[\s\S]*?\]\]>|<(?:(?:"[^"]*"|'[^']*')|[^'">])*>|[^<]+/g;
  for (const match of xml.matchAll(tokens)) {
    if (match.index !== position) throw new Error("Invalid JUnit XML token.");
    position += match[0].length;
    const token = match[0];
    if (token.startsWith("<!--") || token.startsWith("<?")) continue;
    if (token.startsWith("<![CDATA[")) {
      if (!stack.length) throw new Error("Invalid JUnit XML CDATA outside root.");
      continue;
    }
    if (!token.startsWith("<")) {
      unescapeXml(token);
      if (!stack.length && token.trim()) throw new Error("Invalid JUnit XML text outside root.");
      continue;
    }
    if (token.startsWith("</")) {
      const closing = token.match(/^<\/([\w:.-]+)\s*>$/);
      if (!closing || stack.pop()?.name !== closing[1]) throw new Error("Invalid JUnit XML closing tag.");
      if (!stack.length) rootClosed = true;
      continue;
    }
    const opening = token.match(/^<([\w:.-]+)((?:\s+[\w:.-]+\s*=\s*(?:"[^"]*"|'[^']*'))*)\s*(\/?)>$/);
    if (!opening) throw new Error("Invalid JUnit XML opening tag.");
    const [, name, attributes, selfClosing] = opening;
    const attrs: Record<string, string> = Object.create(null);
    for (const attribute of attributes.matchAll(/\s+([\w:.-]+)\s*=\s*(?:"([^"]*)"|'([^']*)')/g)) {
      if (Object.hasOwn(attrs, attribute[1])) throw new Error("Invalid JUnit XML duplicate attribute.");
      const value = attribute[2] ?? attribute[3];
      if (value.includes("<")) throw new Error("Invalid JUnit XML attribute.");
      attrs[attribute[1]] = unescapeXml(value);
    }
    const parent = stack.at(-1);
    if (!parent) {
      if (rootSeen || rootClosed || name !== "testsuites") throw new Error("Invalid JUnit XML root.");
      rootSeen = true;
    }
    let suite = parent?.suite;
    if (name === "testsuite") {
      if (parent?.name !== "testsuites" || !attrs.name) throw new Error("Invalid JUnit XML testsuite.");
      suite = attrs.name;
    }
    if (name === "testcase") {
      if (parent?.name !== "testsuite" || !suite || !attrs.name) throw new Error("Invalid JUnit XML testcase.");
      if (!suite.startsWith(SETUP_SCRIPT)) {
        const identity = `${suite} ${attrs.name}`;
        add(counts, identity);
        if (times) {
          const seconds = Number(attrs.time);
          if (attrs.time === undefined || !Number.isFinite(seconds) || seconds < 0) {
            throw new Error(`JUnit testcase ${identity} has no valid time attribute.`);
          }
          times.set(identity, (times.get(identity) ?? 0) + seconds);
        }
      }
    }
    if (["failure", "error", "skipped"].includes(name) && parent?.name === "testcase") {
      throw new Error(`JUnit testcase has a ${name} element.`);
    }
    if (!selfClosing) stack.push({ name, suite });
    else if (!parent) rootClosed = true;
  }
  if (position !== xml.length || stack.length || !rootSeen || !rootClosed) throw new Error("Invalid or incomplete JUnit XML.");
  if (!counts.size) throw new Error("JUnit XML contains zero tests.");
  return counts;
}

function difference(expected: Counts, actual: Counts): string | undefined {
  for (const identity of new Set([...expected.keys(), ...actual.keys()])) {
    const want = expected.get(identity) ?? 0;
    const got = actual.get(identity) ?? 0;
    if (want !== got) return `${identity}: expected ${want}, got ${got}`;
  }
}

export function checkCoverage(shards: Shard[], count: number): { expected: number; actual: number; shards: number } {
  if (!Number.isSafeInteger(count) || count < 1 || shards.length !== count) {
    throw new Error(`Shard count mismatch: expected ${count}, got ${shards.length}.`);
  }
  let expected: Counts | undefined;
  const actual: Counts = new Map();
  for (const [index, shard] of shards.entries()) {
    if (!shard || shard.list === undefined || shard.junit === undefined) {
      throw new Error(`Shard ${index + 1} is missing its artifact or list.json or junit.xml.`);
    }
    const listed = listTests(shard.list);
    if (expected) {
      const mismatch = difference(expected, listed);
      if (mismatch) throw new Error(`Shard ${index + 1} list differs: ${mismatch}.`);
    } else {
      expected = listed;
      for (const [identity, n] of expected) {
        if (n !== 1) throw new Error(`Duplicate identity in nextest list: ${identity}.`);
      }
    }
    for (const [identity, n] of junitTests(shard.junit)) actual.set(identity, (actual.get(identity) ?? 0) + n);
  }
  const mismatch = difference(expected!, actual);
  if (mismatch) throw new Error(`Shard coverage mismatch: ${mismatch}.`);
  return { expected: [...expected!.values()].reduce((a, b) => a + b, 0), actual: [...actual.values()].reduce((a, b) => a + b, 0), shards: count };
}

// Reads only files that resolve inside root, so neither the folder argument nor a
// symlinked artifact can point the check at another file.
function inside(root: string, path: string): string {
  const real = realpathSync(path);
  const rel = relative(realpathSync(root), real);
  if (rel === "" || rel.startsWith("..") || isAbsolute(rel)) {
    throw new Error(`Shard artifacts must be inside ${root}; ${path} is outside.`);
  }
  return real;
}

export function readShards(dir: string, count: number, root: string = process.cwd()): Shard[] {
  dir = inside(root, dir);
  const entries = readdirSync(dir);
  const names = entries.filter((name) => name.startsWith("nextest-shard-"));
  // When the pattern matches one artifact only, download-artifact puts its files directly in dir.
  const single = count === 1 && !names.length && entries.includes("list.json") && entries.includes("junit.xml");
  if (!single && names.length !== count) {
    throw new Error(`Shard count mismatch: expected ${count} artifacts, got ${names.length}.`);
  }
  return Array.from({ length: count }, (_, index) => {
    const folder = single ? dir : join(dir, `nextest-shard-${index + 1}`);
    let files: { list: string; junit: string };
    try {
      files = { list: realpathSync(join(folder, "list.json")), junit: realpathSync(join(folder, "junit.xml")) };
    } catch {
      throw new Error(`Shard ${index + 1} is missing its artifact or list.json or junit.xml.`);
    }
    return { list: readFileSync(inside(dir, files.list), "utf8"), junit: readFileSync(inside(dir, files.junit), "utf8") };
  });
}

if (import.meta.main) {
  try {
    const [dir, rawCount, ...extra] = process.argv.slice(2);
    if (!dir || !rawCount || !/^[1-9]\d*$/.test(rawCount) || extra.length) throw new Error("Usage: node .github/scripts/shard-coverage.ts <dir> <shards>");
    const count = Number(rawCount);
    if (!Number.isSafeInteger(count)) throw new Error("Invalid shard count.");
    const result = checkCoverage(readShards(dir, count), count);
    console.log(`Coverage complete: ${result.actual} of ${result.expected} tests across ${result.shards} shards.`);
  } catch (error) {
    console.error(error instanceof Error ? error.message : "Shard coverage check failed.");
    process.exitCode = 1;
  }
}
