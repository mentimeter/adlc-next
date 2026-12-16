// Runs install.sh without a terminal, with fake git, cargo, rustc, uname and adlc-next on PATH.
// PATH holds only the fakes and links to the system tools that the script uses, so no real Rust or network is used.
import assert from "node:assert/strict";
import { spawnSync } from "node:child_process";
import { chmodSync, existsSync, mkdirSync, mkdtempSync, readFileSync, rmSync, symlinkSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { fileURLToPath } from "node:url";
import test from "node:test";

const script = fileURLToPath(new URL("../../install.sh", import.meta.url));
const skip = process.platform === "win32" ? "install.sh needs a POSIX shell" : false;
const url = "https://github.com/mentimeter/adlc-next";
const main = "1".repeat(40);
const tagObject = "2".repeat(40);
const tagged = "3".repeat(40);
const pinned = "ABCDEF".padEnd(40, "4");

// The oldest Rust that the script must accept: the workspace's rust-version.
const cargoToml = readFileSync(fileURLToPath(new URL("../../Cargo.toml", import.meta.url)), "utf8");
const minRust = cargoToml.match(/^rust-version = "(\d+)\.(\d+)"/m);
assert.ok(minRust, "the workspace Cargo.toml sets rust-version");
const [major, minor] = [Number(minRust[1]), Number(minRust[2])];

const systemTools = ["sh", "mktemp", "rm", "mkdir", "cp", "mv", "chmod", "cat", "sed", "head", "tail", "cut", "awk", "tr", "grep", "dirname"];

const fakes: Record<string, string> = {
  uname: `case $1 in -s) echo "\${FAKE_OS:-Linux}" ;; -m) echo "\${FAKE_ARCH:-x86_64}" ;; *) exit 90 ;; esac`,
  sysctl: `echo "\${FAKE_ARM64:-0}"`,
  rustc: `echo "\${FAKE_RUSTC:-rustc ${major}.${minor}.0 (0000000 2026-01-01)}"`,
  git: `printf '%s\\n' "$*" >> "$LOG/git"
[ "$1" = ls-remote ] || exit 90
if [ -n "\${FAKE_GIT_EXIT:-}" ]; then echo "fatal: unable to access the repository" >&2; exit "$FAKE_GIT_EXIT"; fi
printf '%b' "\${FAKE_REFS:-}"`,
  cargo: `if [ "$1" = --version ]; then echo "cargo ${major}.${minor}.0"; exit 0; fi
printf '%s\\n' "$*" > "$LOG/cargo"
printf '%s %s\\n' "\${ADLC_BUILD_BRANCH-unset}" "\${ADLC_BUILD_COMMIT-unset}" > "$LOG/cargo-env"
if [ -n "\${FAKE_CARGO_FAIL:-}" ]; then echo "error: could not compile" >&2; exit 101; fi
root=
while [ $# -gt 0 ]; do if [ "$1" = --root ]; then root=$2; fi; shift; done
mkdir -p "$root/bin"
sed "s/@COMMIT@/$ADLC_BUILD_COMMIT/g" "$FAKE_CORE" > "$root/bin/adlc-next"
chmod 755 "$root/bin/adlc-next"`,
};

// The core that the fake cargo builds. @COMMIT@ becomes the commit that the build got.
const core = `#!/bin/sh
case $1 in
  --version) echo "adlc-next 0.0.0 (@COMMIT@) https://github.com/mentimeter/adlc-next/commit/@COMMIT@" ;;
  doctor)
    if [ -t 0 ] || [ -t 1 ]; then echo terminal >> "$LOG/doctor"; fi
    echo "$0" >> "$LOG/doctor"
    printf '%b' "\${FAKE_DOCTOR:-plugin: up to date (/config/plugins/adlc-next)\\nOK\\n}"
    exit "\${FAKE_DOCTOR_EXIT:-0}" ;;
  *) exit 90 ;;
esac
`;

type Run = { status: number | null; out: string; home: string; calls: (name: string) => string | undefined };
type Row = {
  name: string;
  env?: Record<string, string>;
  args?: string[];
  without?: string[];
  // Install a core for `commit` before the run, in `folder` under HOME, and put that folder on PATH.
  installed?: { folder: string; commit: string };
  code: number;
  check?: (run: Run) => void;
};

const refs = (lines: [string, string][]) => lines.map(([sha, name]) => `${sha}\\t${name}\\n`).join("");

function run(t: { after: (fn: () => void) => void }, row: Row): Run {
  const root = mkdtempSync(join(tmpdir(), "install-sh-"));
  t.after(() => rmSync(root, { recursive: true, force: true }));
  const [fake, system, log, home, temp] = ["fake", "system", "log", "home", "tmp"].map((name) => join(root, name));
  for (const folder of [fake, system, log, home, temp]) mkdirSync(folder);
  for (const tool of systemTools) {
    const found = spawnSync("sh", ["-c", `command -v ${tool}`], { encoding: "utf8" }).stdout.trim();
    assert.ok(found.startsWith("/"), `the test needs ${tool} on PATH`);
    symlinkSync(found, join(system, tool));
  }
  for (const [name, body] of Object.entries(fakes)) {
    if (row.without?.includes(name)) continue;
    writeFileSync(join(fake, name), `#!/bin/sh\n${body}\n`);
    chmodSync(join(fake, name), 0o755);
  }
  const template = join(root, "core");
  writeFileSync(template, core);
  let path = `${fake}:${system}`;
  if (row.installed) {
    const folder = join(home, row.installed.folder);
    mkdirSync(folder, { recursive: true });
    writeFileSync(join(folder, "adlc-next"), core.replaceAll("@COMMIT@", row.installed.commit));
    chmodSync(join(folder, "adlc-next"), 0o755);
    path = `${folder}:${path}`;
  }
  const env: Record<string, string> = {
    PATH: path, HOME: home, TMPDIR: temp, LOG: log, FAKE_CORE: template,
    FAKE_REFS: refs([[main, "refs/heads/main"]]),
    ...row.env,
  };
  const result = spawnSync("sh", [script, ...(row.args ?? [])], {
    cwd: root, env, encoding: "utf8", timeout: 20_000, stdio: ["ignore", "pipe", "pipe"],
  });
  assert.ifError(result.error);
  const calls = (name: string) => (existsSync(join(log, name)) ? readFileSync(join(log, name), "utf8") : undefined);
  return { status: result.status, out: result.stdout + result.stderr, home, calls };
}

const facts = (out: string) => out.split("\n").filter((line) => line.startsWith("adlc-next: "));

const rows: Row[] = [
  {
    name: "builds the newest commit of main with cargo install --locked and runs doctor",
    code: 0,
    check: ({ out, home, calls }) => {
      assert.ok(calls("git")?.startsWith(`ls-remote ${url} refs/heads/main `));
      assert.match(calls("cargo") ?? "", new RegExp(`^install --locked --git ${url} --rev ${main} --root \\S+ adlc-core\\n$`));
      assert.equal(calls("cargo-env"), `main ${main}\n`);
      const binary = join(home, ".cargo/bin/adlc-next");
      assert.equal(calls("doctor"), `${binary}\n`);
      assert.ok(facts(out).includes(`adlc-next: installed adlc-next 0.0.0 (${main}) ${url}/commit/${main}`));
      assert.ok(facts(out).includes("adlc-next: doctor OK"));
      assert.ok(facts(out).some((line) => line.startsWith(`adlc-next: path: ${join(home, ".cargo/bin")} is not on PATH.`)));
      assert.match(facts(out).at(-1) ?? "", /^adlc-next: next: none\. .*no restart/);
    },
  },
  {
    name: "a first install says to restart OpenCode once",
    env: { FAKE_DOCTOR: "plugin: installed (/config/plugins/adlc-next)\\nOK\\n" },
    code: 0,
    check: ({ out }) => {
      assert.ok(facts(out).some((line) => /^adlc-next: next: restart OpenCode once/.test(line)));
      assert.ok(facts(out).some((line) => line.startsWith("adlc-next: restart OpenCode: ")));
    },
  },
  {
    name: "a first install on macOS prints a restart command for OpenChamber that parses",
    env: { FAKE_OS: "Darwin", FAKE_ARCH: "arm64", FAKE_DOCTOR: "plugin: installed (/config/plugins/adlc-next)\\nOK\\n" },
    code: 0,
    check: ({ out }) => {
      const prefix = "adlc-next: restart OpenChamber (app and background server): ";
      const command = facts(out).find((line) => line.startsWith(prefix))?.slice(prefix.length);
      assert.ok(command);
      const parsed = spawnSync("sh", ["-n", "-c", command], { encoding: "utf8" });
      assert.equal(parsed.status, 0, parsed.stderr);
      assert.match(command, /pkill -a -u \$u -f/);
      assert.match(command, /open -a OpenChamber/);
    },
  },
  {
    name: "a missing cargo exits with the toolchain code and suggests rustup",
    without: ["cargo"],
    code: 4,
    check: ({ out, calls }) => {
      assert.match(out, /https:\/\/sh\.rustup\.rs \| sh -s -- -y/);
      assert.equal(calls("cargo"), undefined);
      assert.equal(calls("git"), undefined);
    },
  },
  {
    name: "a missing rustc exits with the toolchain code",
    without: ["rustc"],
    code: 4,
  },
  {
    name: "a rustc older than the workspace's rust-version exits with the toolchain code",
    env: { FAKE_RUSTC: `rustc ${major}.${minor - 1}.9 (0000000 2025-01-01)` },
    code: 4,
    check: ({ calls }) => assert.equal(calls("cargo"), undefined),
  },
  {
    name: "a newer nightly rustc builds",
    env: { FAKE_RUSTC: `rustc ${major}.${minor + 1}.0-nightly (0000000 2026-01-01)` },
    code: 0,
  },
  {
    name: "a ref that names no branch or tag exits with the ref code",
    env: { ADLC_REF: "no-such-branch", FAKE_REFS: "" },
    code: 5,
    check: ({ calls }) => assert.equal(calls("cargo"), undefined),
  },
  {
    name: "a short commit exits with the ref code",
    env: { ADLC_REF: "1111111", FAKE_REFS: "" },
    code: 5,
  },
  {
    name: "an unreachable repository exits with its own code",
    env: { FAKE_GIT_EXIT: "128" },
    code: 6,
    check: ({ calls }) => assert.equal(calls("cargo"), undefined),
  },
  {
    name: "an annotated tag builds the commit that it points to",
    env: { ADLC_REF: "v1.0.0", FAKE_REFS: refs([[tagObject, "refs/tags/v1.0.0"], [tagged, "refs/tags/v1.0.0^{}"]]) },
    code: 0,
    check: ({ calls }) => {
      assert.match(calls("cargo") ?? "", new RegExp(` --rev ${tagged} `));
      assert.equal(calls("cargo-env"), `v1.0.0 ${tagged}\n`);
    },
  },
  {
    name: "a full commit builds without a lookup and without a branch name",
    env: { ADLC_REF: pinned },
    code: 0,
    check: ({ calls }) => {
      assert.equal(calls("git"), undefined);
      assert.match(calls("cargo") ?? "", new RegExp(` --rev ${pinned.toLowerCase()} `));
      assert.equal(calls("cargo-env"), `unset ${pinned.toLowerCase()}\n`);
    },
  },
  {
    name: "a failed build exits with the build code and installs nothing",
    env: { FAKE_CARGO_FAIL: "1" },
    code: 7,
    check: ({ home, calls }) => {
      assert.equal(existsSync(join(home, ".cargo/bin/adlc-next")), false);
      assert.equal(calls("doctor"), undefined);
    },
  },
  {
    name: "a failed doctor exits with the doctor code",
    env: { FAKE_DOCTOR: "doctor: cannot read the config\\n", FAKE_DOCTOR_EXIT: "1" },
    code: 8,
    check: ({ out }) => assert.ok(facts(out).some((line) => line.startsWith("adlc-next: doctor failed with exit code 1"))),
  },
  {
    name: "a second run at the same commit does not build again",
    installed: { folder: ".local/bin", commit: main },
    code: 0,
    check: ({ home, calls }) => {
      assert.equal(calls("cargo"), undefined);
      assert.equal(calls("doctor"), `${join(home, ".local/bin/adlc-next")}\n`);
    },
  },
  {
    name: "a new commit replaces the adlc-next that PATH finds",
    installed: { folder: ".local/bin", commit: "9".repeat(40) },
    code: 0,
    check: ({ out, home, calls }) => {
      const binary = join(home, ".local/bin/adlc-next");
      assert.match(readFileSync(binary, "utf8"), new RegExp(main));
      assert.equal(calls("doctor"), `${binary}\n`);
      assert.equal(facts(out).some((line) => line.startsWith("adlc-next: path: ")), false);
    },
  },
  { name: "an Intel Mac is not supported", env: { FAKE_OS: "Darwin", FAKE_ARCH: "x86_64" }, code: 3 },
  { name: "a shell under Rosetta on Apple silicon is supported", env: { FAKE_OS: "Darwin", FAKE_ARCH: "x86_64", FAKE_ARM64: "1" }, code: 0 },
  { name: "Windows is not supported", env: { FAKE_OS: "MINGW64_NT-10.0" }, code: 3 },
  { name: "an argument is a usage error", args: ["main"], code: 2 },
  { name: "a ref with .. is a usage error", env: { ADLC_REF: "a/../b" }, code: 2 },
];

test("install.sh runs without a terminal and exits with the code of each case", { skip }, async (t) => {
  for (const row of rows) {
    await t.test(row.name, (t) => {
      const result = run(t, row);
      assert.equal(result.status, row.code, result.out);
      // The fake doctor records a terminal on its stdin or stdout. The script never gives it one.
      assert.doesNotMatch(result.calls("doctor") ?? "", /terminal/);
      row.check?.(result);
    });
  }
});
