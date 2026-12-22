// Builds the coverage map: for each library file of the workspace, the tests whose code ran it.
// The coverage-map workflow runs the tests once with coverage and the coverage profile of .config/nextest.toml.
// scripts/coverage-wrapper.sh gives each test its own folder of LLVM profiles. ci-changes.ts reads the map.
//
//   node coverage-map.ts rows <profiles folder> <root> <rows.json> [<object>...]
//     Merges and exports the profiles of each test, and writes the source files that ran, by test. Each
//     <object> is a binary that tests start, such as target/debug/adlc-next. The export reads them only for a test whose
//     profiles come from more than one binary. A test folder is deleted when it is read.
//   node coverage-map.ts join <commit> <folder> <rows.json>...
//     Joins the rows of every shard into <folder>/map.json and <folder>/latest.json. When <folder>/latest.json
//     already holds the rows of the run before, each row of map.json is the union of both runs.
import { execFile } from "node:child_process";
import { existsSync, mkdirSync, readFileSync, readdirSync, rmSync, writeFileSync } from "node:fs";
import { availableParallelism } from "node:os";
import { dirname, join, relative, sep } from "node:path";
import { promisify } from "node:util";

// The map. `files` holds each library file by its path from the repository root, and the sorted tests whose code ran
// it, each as "<binary id> <test name>". `commit` is the commit whose code the tests ran.
export type CoverageMap = { commit: string; files: Record<string, string[]> };
// The source files that each test ran, by "<binary id> <test name>".
export type Rows = Record<string, string[]>;

// A library file: a Rust file under crates/<crate>/src/ that is no test code. Test code has rules of its own in
// ci-changes.ts, so the map leaves it out.
export const isLibraryFile = (path: string) =>
  /^crates\/[^/]+\/src\/.+\.rs$/.test(path) && !/(?:^|\/)(?:[^/]*_tests|tests)\.rs$/.test(path);

// The library files of the repository at `root` that ran at least one region, from the JSON of `llvm-cov export
// --summary-only`. A file outside `root`, such as a dependency or the standard library, is left out.
export function filesThatRan(exported: unknown, root: string): string[] {
  const found = new Set<string>();
  const data = (exported as { data?: { files?: { filename?: unknown; summary?: { regions?: { covered?: unknown } } }[] }[] }).data;
  if (!Array.isArray(data)) throw new Error("llvm-cov export gave no data. Check that its version matches the toolchain.");
  for (const part of data) {
    for (const file of part.files ?? []) {
      const covered = file.summary?.regions?.covered;
      if (typeof file.filename !== "string" || typeof covered !== "number" || covered <= 0) continue;
      const path = relative(root, file.filename).split(sep).join("/");
      if (isLibraryFile(path)) found.add(path);
    }
  }
  return [...found].sort();
}

// Inverts rows into the files of a map: each file, and the sorted tests that ran it.
export function invert(rows: Rows): Record<string, string[]> {
  const files = new Map<string, Set<string>>();
  for (const [test, ran] of Object.entries(rows)) {
    for (const file of ran) files.set(file, (files.get(file) ?? new Set()).add(test));
  }
  return Object.fromEntries([...files].sort(([a], [b]) => (a < b ? -1 : 1)).map(([file, tests]) => [file, [...tests].sort()]));
}

// The rows of both runs, test by test. A flaky test that ran a file in only one of two runs keeps that file.
export function union(a: Rows, b: Rows): Rows {
  const joined: Rows = {};
  for (const rows of [a, b]) {
    for (const [test, ran] of Object.entries(rows)) joined[test] = [...new Set([...(joined[test] ?? []), ...ran])].sort();
  }
  return joined;
}

// The folder of llvm-profdata and llvm-cov: $LLVM_BIN, else the llvm-tools component of the active toolchain.
// scripts/coverage-wrapper.sh reads $LLVM_BIN too.
async function llvmBin(): Promise<string> {
  if (process.env.LLVM_BIN) return process.env.LLVM_BIN;
  const run = promisify(execFile);
  const sysroot = (await run("rustc", ["--print", "sysroot"])).stdout.trim();
  const host = (await run("rustc", ["-vV"])).stdout.match(/^host: (.+)$/m)?.[1];
  const bin = join(sysroot, "lib", "rustlib", host ?? "", "bin");
  if (!existsSync(join(bin, "llvm-cov"))) throw new Error("llvm-cov not found. Run `rustup component add llvm-tools`.");
  return bin;
}

async function rows(profiles: string, root: string, out: string, objects: string[]) {
  const bin = await llvmBin();
  const run = promisify(execFile);
  const folders = readdirSync(profiles).filter((name) => existsSync(join(profiles, name, "test")));
  const found: Rows = {};
  let next = 0;
  let failed = 0;
  const started = Date.now();
  const worker = async () => {
    while (next < folders.length) {
      const folder = join(profiles, folders[next++]);
      const [binary, name, path] = readFileSync(join(folder, "test"), "utf8").split("\n");
      // The wrapper merged the profiles of a test that ended into test.profdata. A test that was stopped leaves them raw.
      const raw = readdirSync(folder).filter((file) => /\.profraw$|^test\.profdata$/.test(file)).map((file) => join(folder, file));
      try {
        if (!raw.length) throw new Error("no profile");
        const merged = join(folder, "merged.profdata");
        // A process that a test left running, or one that was stopped, can leave a profile that cannot be read. The
        // other profiles of the test still count.
        await run(join(bin, "llvm-profdata"), ["merge", "-sparse", "--failure-mode=all", "-o", merged, ...raw]);
        // Most tests start no other binary. Reading the objects of the binaries they did not start costs time for nothing.
        const modules = existsSync(join(folder, "modules")) ? readFileSync(join(folder, "modules"), "utf8").split("\n").filter(Boolean).length : 2;
        const others = modules > 1 ? objects.flatMap((object) => ["-object", object]) : [];
        const args = ["export", "-summary-only", "-instr-profile", merged, path, ...others];
        const { stdout } = await run(join(bin, "llvm-cov"), args, { maxBuffer: 256 * 1024 * 1024 });
        found[`${binary} ${name}`] = filesThatRan(JSON.parse(stdout), root);
      } catch (error) {
        failed++;
        console.error(`${binary} ${name}: ${error instanceof Error ? error.message.split("\n")[0] : "export failed"}`);
      }
      rmSync(folder, { recursive: true, force: true });
    }
  };
  await Promise.all(Array.from({ length: availableParallelism() }, worker));
  mkdirSync(dirname(out), { recursive: true });
  writeFileSync(out, JSON.stringify(found));
  console.log(`${Object.keys(found).length} tests exported, ${failed} failed, in ${((Date.now() - started) / 1000).toFixed(0)} s.`);
}

function joinRows(commit: string, folder: string, inputs: string[]) {
  if (!/^[0-9a-f]{40}$/.test(commit)) throw new Error("Give the full commit of the run as the first argument of join.");
  const latest = inputs.reduce<Rows>((all, path) => ({ ...all, ...JSON.parse(readFileSync(path, "utf8")) }), {});
  const before = join(folder, "latest.json");
  const previous: Rows = existsSync(before) ? JSON.parse(readFileSync(before, "utf8")) : {};
  const map: CoverageMap = { commit, files: invert(union(previous, latest)) };
  writeFileSync(join(folder, "map.json"), JSON.stringify(map));
  writeFileSync(before, JSON.stringify(latest));
  const size = readFileSync(join(folder, "map.json")).length;
  console.log(`${Object.keys(latest).length} tests, ${Object.keys(map.files).length} files, ${(size / 1024).toFixed(0)} KiB.`);
}

if (import.meta.main) {
  const [command, ...args] = process.argv.slice(2);
  try {
    if (command === "rows" && args.length >= 3) await rows(args[0], args[1], args[2], args.slice(3));
    else if (command === "join" && args.length >= 2) joinRows(args[0], args[1], args.slice(2));
    else throw new Error("Usage: coverage-map.ts rows <profiles> <root> <rows.json> [<object>...] | join <commit> <folder> <rows.json>...");
  } catch (error) {
    console.error(error instanceof Error ? error.message : "Could not build the coverage map.");
    process.exitCode = 1;
  }
}
