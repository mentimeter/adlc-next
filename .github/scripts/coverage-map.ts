// Builds the coverage map: for each source file of the workspace, the tests that run at least one line of it.
// ci-changes.ts reads the map to test only the tests that reach a changed library file. See
// .github/workflows/coverage-map.yml, which runs the steps below every night on main.
//
// 1. scripts/coverage-build.sh builds the test binaries with coverage counters.
// 2. nextest runs every test through scripts/coverage-test.sh, which keeps the counters of each test in its own
//    folder, with the start and the end of the test's run.
// 3. `rows` reads each test's counters with llvm-profdata and llvm-cov and writes the files that the test reached.
//    A process that started with an empty environment wrote its counters to the orphan folder instead. Its counters
//    count for every test that ran while the process wrote them, so no test misses a file that one of its processes
//    reached.
// 4. `map` joins the rows of every shard and the rows of the night before into the map.
//
// Usage:
//   node coverage-map.ts rows <list.json> <counters folder> <orphan folder> <workspace root> > rows.json
//   node coverage-map.ts map <commit> <list.json> <previous rows.json or -> <out folder> <rows.json>...
import { execFile, execFileSync } from "node:child_process";
import { existsSync, mkdirSync, readFileSync, readdirSync, rmSync, statSync, writeFileSync } from "node:fs";
import { availableParallelism } from "node:os";
import { join, normalize, sep } from "node:path";
import { promisify } from "node:util";

// The map that ci-changes.ts reads.
// - `commit`: the main commit whose tests ran. `commits` also names the run whose rows it keeps.
// - `crates`: the crates whose every test ran to its end. Only a row of these crates is complete.
// - `tests`: each test as "<binary id> <test name>". A row holds the indexes of its tests in this list.
// - `files`: each source file, from the repository root, and the tests that reach it.
// - `spans`: each source file's functions, as [first line, last line], merged where they overlap. A change outside
//   them, such as to a constant or a type, can change code in other files, so no row can select its tests.
export type CoverageMap = {
  version: 1;
  commit: string;
  commits: string[];
  crates: string[];
  tests: string[];
  files: Record<string, number[]>;
  spans: Record<string, [number, number][]>;
};

// What one shard found: the tests that ran to their end, with the files that each reached, and the function spans.
export type ShardRows = { tests: Record<string, string[]>; spans: Record<string, [number, number][]> };

// A test's start and end in nanoseconds, from scripts/coverage-test.sh.
type Window = [bigint, bigint];

// An orphan's counters count for each test that ran while its process wrote them: the file's life, from its birth to
// WRITEBACK after its last change, meets the time from the start of the test to GRACE after its end.
// - A process writes its counters to the file while it runs, so a child that outlives its test by less than GRACE
//   still counts for it.
// - The process writes through a shared memory map of the file. Linux sets the file's change time when a clean page
//   gets its first write, and a page stays dirty until the kernel writes it back, about 35 seconds on a default
//   system. Later writes to a dirty page leave the change time as it was, so the last write can come up to WRITEBACK
//   after it.
export const GRACE = 5_000_000_000n;
export const WRITEBACK = 120_000_000_000n;

// The tests whose window meets each orphan's life, by test folder. A file system without a birth time gives 0, and
// then the life starts before every test.
export function attribute(
  orphans: { path: string; born: bigint; written: bigint }[], windows: Map<string, Window>, writeback: bigint = WRITEBACK,
): Map<string, string[]> {
  const found = new Map<string, string[]>();
  for (const { path, born, written } of orphans) {
    const first = born <= written ? born : written;
    for (const [folder, [start, end]] of windows) {
      if (written + writeback >= start && first <= end + GRACE) found.set(folder, [...(found.get(folder) ?? []), path]);
    }
  }
  return found;
}

// The path of `file` from `root`, when `file` is a file of the workspace's crates. llvm-cov names files by the
// path that the build used, which holds `..` when a `#[path]` attribute leaves the folder of its module.
function fromRoot(file: string, root: string): string | undefined {
  const prefix = root.endsWith(sep) ? root : `${root}${sep}`;
  const absolute = normalize(file);
  if (!absolute.startsWith(prefix)) return undefined;
  const path = absolute.slice(prefix.length).split(sep).join("/");
  return path.startsWith("crates/") ? path : undefined;
}

type Export = { data: { files?: { filename: string; summary: { regions: { covered: number } } }[]; functions?: { filenames: string[]; regions: number[][] }[] }[] };

// The workspace files of an `llvm-cov export -summary-only` in which at least one region ran.
export function reachedFiles(report: Export, root: string): string[] {
  const files = new Set<string>();
  for (const data of report.data) {
    for (const file of data.files ?? []) {
      const path = fromRoot(file.filename, root);
      if (path && file.summary.regions.covered > 0) files.add(path);
    }
  }
  return [...files].sort();
}

// The function spans of each workspace file of a full `llvm-cov export`. A region is [line start, column start,
// line end, column end, count, file id, expanded file id, kind]; file id 0 is the function's own file.
export function functionSpans(report: Export, root: string): Record<string, [number, number][]> {
  const spans = new Map<string, [number, number][]>();
  for (const data of report.data) {
    for (const fn of data.functions ?? []) {
      const own = fn.regions.filter((region) => region[5] === 0);
      const path = fromRoot(fn.filenames[0] ?? "", root);
      if (!path || !own.length) continue;
      const span: [number, number] = [Math.min(...own.map((region) => region[0])), Math.max(...own.map((region) => region[2]))];
      spans.set(path, [...(spans.get(path) ?? []), span]);
    }
  }
  return Object.fromEntries([...spans].sort(([a], [b]) => (a < b ? -1 : 1)).map(([path, list]) => [path, merged(list)]));
}

function merged(spans: [number, number][]): [number, number][] {
  const out: [number, number][] = [];
  for (const [first, last] of [...spans].sort((a, b) => a[0] - b[0] || a[1] - b[1])) {
    const top = out.at(-1);
    if (top && first <= top[1]) top[1] = Math.max(top[1], last);
    else out.push([first, last]);
  }
  return out;
}

// The tests of a nextest list (`cargo nextest list --message-format json`) that the run starts, each test binary by
// its binary id, and the other binaries of the build, such as adlc-next, which a test can start.
export function listed(json: string): { tests: string[]; binaries: Record<string, string>; objects: string[] } {
  const list = JSON.parse(json);
  const tests: string[] = [];
  const binaries: Record<string, string> = {};
  const objects: string[] = [];
  for (const suite of Object.values<any>(list["rust-suites"] ?? {})) {
    binaries[suite["binary-id"]] = suite["binary-path"];
    for (const [name, testcase] of Object.entries<any>(suite.testcases ?? {})) {
      if (!testcase.ignored && testcase["filter-match"]?.status === "matches") tests.push(`${suite["binary-id"]} ${name}`);
    }
  }
  const meta = list["rust-build-meta"] ?? {};
  for (const binaries of Object.values<any>(meta["non-test-binaries"] ?? {})) {
    for (const binary of binaries) objects.push(join(meta["target-directory"], binary.path));
  }
  if (!tests.length) throw new Error("The nextest list holds no test. Pass the list of the coverage archive.");
  return { tests: tests.sort(), binaries, objects: objects.filter((path) => existsSync(path)).sort() };
}

// The map of one run, joined with the rows of the run before it. A row keeps the tests of both runs, so a test that
// a flaky run did not take to a file still selects it. A test that no longer exists, and a file that the new build
// does not hold, are left out.
export function buildMap(commit: string, tests: string[], shards: ShardRows[], previous?: { map: CoverageMap; rows: ShardRows }): { map: CoverageMap; rows: ShardRows } {
  const reached = new Map<string, string[]>();
  let spans: Record<string, [number, number][]> = {};
  for (const shard of shards) {
    for (const [test, files] of Object.entries(shard.tests)) reached.set(test, files);
    if (Object.keys(shard.spans).length) spans = shard.spans;
  }
  const crateOf = (test: string) => test.split(" ")[0].split("::")[0];
  const incomplete = new Set(tests.filter((test) => !reached.has(test)).map(crateOf));
  const crates = [...new Set(tests.map(crateOf))].filter((name) => !incomplete.has(name)).sort();
  const index = new Map(tests.map((test, at) => [test, at]));
  const rows = new Map<string, Set<number>>(Object.keys(spans).map((path) => [path, new Set()]));
  const add = (test: string, files: string[]) => {
    const at = index.get(test);
    if (at === undefined) return;
    for (const file of files) rows.get(file)?.add(at);
  };
  for (const [test, files] of reached) add(test, files);
  if (previous) for (const [test, files] of Object.entries(previous.rows.tests)) add(test, files);
  const map: CoverageMap = {
    version: 1,
    commit,
    commits: previous ? [commit, previous.map.commit] : [commit],
    crates,
    tests,
    files: Object.fromEntries([...rows].map(([path, set]) => [path, [...set].sort((a, b) => a - b)])),
    spans,
  };
  return { map, rows: { tests: Object.fromEntries([...reached].filter(([test]) => index.has(test))), spans } };
}

// The folder of the LLVM tools that rustup's llvm-tools component installs for the active toolchain.
function llvmTools(): string {
  const sysroot = execFileSync("rustc", ["--print", "sysroot"], { encoding: "utf8" }).trim();
  const host = execFileSync("rustc", ["-vV"], { encoding: "utf8" }).match(/^host: (\S+)$/m)?.[1];
  const folder = join(sysroot, "lib", "rustlib", host ?? "", "bin");
  if (!existsSync(join(folder, "llvm-cov"))) throw new Error(`No llvm-cov in ${folder}. Run: rustup component add llvm-tools`);
  return folder;
}

const run = promisify(execFile);

// Reads the counters of every test folder in `counters`, with the orphans of `orphans`.
async function shardRows(listJson: string, counters: string, orphans: string, root: string): Promise<ShardRows> {
  const { binaries, objects } = listed(listJson);
  const tools = llvmTools();
  const windows = new Map<string, Window>();
  const names = new Map<string, string>();
  for (const entry of readdirSync(counters)) {
    const folder = join(counters, entry);
    if (!existsSync(join(folder, "test"))) continue;
    names.set(folder, readFileSync(join(folder, "test"), "utf8").trim());
    // A test without a window did not end, as when nextest stopped it, so its counters are not complete.
    if (!existsSync(join(folder, "window"))) continue;
    const [start, end] = readFileSync(join(folder, "window"), "utf8").trim().split(" ").map(BigInt);
    windows.set(folder, [start, end]);
  }
  const loose = existsSync(orphans)
    ? readdirSync(orphans).filter((name) => name.endsWith(".profraw"))
      .map((name) => {
        const stat = statSync(join(orphans, name), { bigint: true });
        return { path: join(orphans, name), born: stat.birthtimeNs, written: stat.mtimeNs };
      })
    : [];
  const extra = attribute(loose, windows);
  // A test's processes run its own test binary and the other binaries of the build, never another test binary.
  const objectArgs = (test: string) => [binaries[test.slice(0, test.indexOf(" "))], ...objects.flatMap((object) => ["-object", object])];
  // The function spans need every binary, so that every file of the build has them.
  const everyObject = [...Object.values(binaries), ...objects].flatMap((object, at) => (at === 0 ? [object] : ["-object", object]));
  const tests: Record<string, string[]> = {};
  let spans: Record<string, [number, number][]> = {};
  let spansTaken = false;
  const pending = [...windows.keys()];
  const worker = async () => {
    for (let folder = pending.pop(); folder !== undefined; folder = pending.pop()) {
      const raw = [
        ...readdirSync(folder).filter((name) => name.endsWith(".profraw")).map((name) => join(folder, name)),
        ...(extra.get(folder) ?? []),
      ];
      const merged = join(folder, "merged.profdata");
      try {
        // Every test process writes counters when it ends. None means that the process did not end normally.
        if (!raw.length) throw new Error("no counters");
        // A process keeps its counters in its file from its start (scripts/coverage-rustc.sh). Only a process that is
        // stopped while the runtime writes the file, before main, leaves a short file, and it ran no code of the
        // workspace. So such a file is left out; the merge fails only when no file reads.
        const merge = await run(join(tools, "llvm-profdata"), ["merge", "-sparse", "--failure-mode=all", "-o", merged, ...raw]);
        const skipped = merge.stderr.split("\n").filter((line) => line.includes("invalid instrumentation profile data")).length;
        if (skipped) console.error(`${names.get(folder)}: left out ${skipped} counter files that a process stopped before main`);
        const objectsOf = objectArgs(names.get(folder)!);
        const summary = await run(join(tools, "llvm-cov"), ["export", "-summary-only", "-instr-profile", merged, ...objectsOf], { maxBuffer: 1 << 30 });
        tests[names.get(folder)!] = reachedFiles(JSON.parse(summary.stdout), root);
        if (!spansTaken) {
          spansTaken = true;
          const full = await run(join(tools, "llvm-cov"), ["export", "-skip-expansions", "-instr-profile", merged, ...everyObject], { maxBuffer: 1 << 30 });
          spans = functionSpans(JSON.parse(full.stdout), root);
        }
      } catch (error) {
        // Another test reads the spans when this one could not.
        if (!Object.keys(spans).length) spansTaken = false;
        // A test whose counters do not read, such as a file that a killed process left half written, is not complete.
        const stderr = (error as { stderr?: string }).stderr?.trim().split("\n").at(-1);
        console.error(`${names.get(folder)} has no row: ${stderr || (error instanceof Error ? error.message.split("\n")[0] : error)}`);
      } finally {
        for (const name of readdirSync(folder)) if (name.endsWith(".profraw") || name.endsWith(".profdata")) rmSync(join(folder, name));
      }
    }
  };
  await Promise.all(Array.from({ length: availableParallelism() }, worker));
  return { tests: Object.fromEntries(Object.entries(tests).sort(([a], [b]) => (a < b ? -1 : 1))), spans };
}

if (import.meta.main) {
  try {
    const [command, ...args] = process.argv.slice(2);
    if (command === "rows" && args.length === 4) {
      const [list, counters, orphans, root] = args;
      process.stdout.write(JSON.stringify(await shardRows(readFileSync(list, "utf8"), counters, orphans, root)));
    } else if (command === "map" && args.length >= 5) {
      const [commit, list, before, out, ...shards] = args;
      if (!/^[0-9a-f]{40}$/.test(commit)) throw new Error("Pass the full commit of the run.");
      const previous = before !== "-" && existsSync(join(before, "map.json")) && existsSync(join(before, "rows.json"))
        ? { map: JSON.parse(readFileSync(join(before, "map.json"), "utf8")), rows: JSON.parse(readFileSync(join(before, "rows.json"), "utf8")) }
        : undefined;
      const { tests } = listed(readFileSync(list, "utf8"));
      const result = buildMap(commit, tests, shards.map((path) => JSON.parse(readFileSync(path, "utf8"))), previous);
      mkdirSync(out, { recursive: true });
      writeFileSync(join(out, "map.json"), JSON.stringify(result.map));
      writeFileSync(join(out, "rows.json"), JSON.stringify(result.rows));
      const missing = result.map.tests.length - Object.keys(result.rows.tests).length;
      console.log(`${result.map.tests.length} tests, ${Object.keys(result.map.files).length} files, complete crates: ${result.map.crates.join(", ") || "none"}. ${missing} tests have no row.`);
    } else {
      throw new Error("Usage: coverage-map.ts rows <list.json> <counters> <orphans> <root> | map <commit> <list.json> <previous or -> <out> <rows.json>...");
    }
  } catch (error) {
    console.error(error instanceof Error ? error.message : "Could not build the coverage map.");
    process.exitCode = 1;
  }
}
