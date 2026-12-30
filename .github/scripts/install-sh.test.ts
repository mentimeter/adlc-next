// Runs install.sh without a terminal, with fake git, cargo, cp, curl, rustc, uname and adlc-next on PATH.
// PATH holds only the fakes and links to the system tools that the script uses, so no real Rust or network is used.
// The fake curl serves the files of a fake GitHub from a folder; tar and the SHA-256 tool are the real ones.
import assert from "node:assert/strict";
import { spawn, spawnSync } from "node:child_process";
import { createHash } from "node:crypto";
import {
  chmodSync, existsSync, lstatSync, mkdirSync, mkdtempSync, readdirSync, readFileSync, rmSync, statSync, symlinkSync,
  writeFileSync,
} from "node:fs";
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

const systemTools = [
  "sh", "mktemp", "rm", "mkdir", "mv", "chmod", "cat", "sed", "head", "tail", "cut", "awk", "tr", "grep", "dirname", "sleep",
  "tar",
];
const which = (tool: string) => spawnSync("sh", ["-c", `command -v ${tool}`], { encoding: "utf8" }).stdout.trim();
// GNU tar runs gzip for -z. A computer has sha256sum, shasum or both.
const optionalTools = ["gzip", "sha256sum", "shasum"].filter((tool) => which(tool).startsWith("/"));
assert.ok(optionalTools.some((tool) => tool.startsWith("sha")), "the test needs sha256sum or shasum on PATH");
const realCp = which("cp");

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
if [ -n "\${FAKE_CARGO_WAIT:-}" ]; then : > "$LOG/cargo-started"; sleep 30; fi
root=
while [ $# -gt 0 ]; do if [ "$1" = --root ]; then root=$2; fi; shift; done
mkdir -p "$root/bin"
sed -e "s/@COMMIT@/$ADLC_BUILD_COMMIT/g" -e "s/@VERSION@/\${FAKE_BUILT_VERSION:-0.0.0}/" -e "s/@TIME@/\${FAKE_BUILT_TIME:-}/" \
  "$FAKE_CORE" > "$root/bin/adlc-next"
chmod 755 "$root/bin/adlc-next"`,
  // The real cp, which can then wait, as a slow disk would, between the copy and the rename. Or another process makes
  // a folder at the target in that moment.
  cp: `"$REAL_CP" "$@" || exit
if [ -n "\${FAKE_CP_WAIT:-}" ]; then : > "$LOG/cp-started"; sleep 30; fi
if [ -n "\${FAKE_CP_OCCUPY:-}" ]; then mkdir "$HOME/.local/bin/adlc-next"; fi`,
  // Serves https://<host>/<path> from $SERVER/<host>/<path>, as curl -f does: a missing file is an HTTP 404.
  curl: `out= url=
while [ $# -gt 0 ]; do
  case $1 in -o) out=$2; shift ;; https://*) url=$1 ;; esac
  shift
done
printf '%s\\n' "$url" >> "$LOG/curl"
if [ -n "\${FAKE_CURL_EXIT:-}" ]; then echo "curl: ($FAKE_CURL_EXIT) Could not resolve host: api.github.com" >&2; exit "$FAKE_CURL_EXIT"; fi
file="$SERVER/\${url#https://}"
if [ ! -f "$file" ]; then echo "curl: (22) The requested URL returned error: 404" >&2; exit 22; fi
"$REAL_CP" "$file" "$out"`,
};

// The adlc-next binary that the fake cargo builds. @COMMIT@ becomes the commit that the build got, @VERSION@ its version and
// @TIME@ its build time, such as ", 2026-11-22 20:33 UTC", or nothing. The script reads the version line in UTC.
const core = `#!/bin/sh
case $1 in
  --version) echo "adlc-next @VERSION@ (@COMMIT@@TIME@) https://github.com/mentimeter/adlc-next/commit/@COMMIT@" ;;
  doctor)
    if [ -t 0 ] || [ -t 1 ]; then echo terminal >> "$LOG/doctor"; fi
    echo "$0" >> "$LOG/doctor"
    # The real doctor fails when PATH finds no adlc-next.
    command -v adlc-next >> "$LOG/doctor-path" || echo none >> "$LOG/doctor-path"
    printf '%b' "\${FAKE_DOCTOR:-plugin: up to date (/config/plugins/adlc-next)\\nOK\\n}"
    exit "\${FAKE_DOCTOR_EXIT:-0}" ;;
  setup)
    echo "$*" >> "$LOG/setup"
    printf '%b' "\${FAKE_DETECT:-no harness}" ;;
  *) exit 90 ;;
esac
`;

type Run = {
  status: number | null;
  out: string;
  home: string;
  temp: string;
  calls: (name: string) => string | undefined;
};
// A release build: its version line is `adlc-next <version>`, without build info.
type Installed = { folder: string; commit: string; version?: string; time?: string; release?: boolean };
// The newest published release on the fake GitHub. The list also holds a newer draft and a tag that is not a version.
type Published = {
  version?: string;
  // The targets that have an archive. All three by default.
  targets?: string[];
  // A SHA256SUMS with another checksum for each archive, one that lists other files only, or none in the release.
  sums?: "bad" | "unlisted" | "none";
  // An archive that holds a second file, or whose only entry is a link to a binary that would pass every other check.
  archive?: "extra" | "link";
  // Serve the release list indented. GitHub serves it on one line or indented, by the client.
  pretty?: boolean;
  // The version that the binary in the archive prints, when it is not the release's.
  prints?: string;
  // The commit time of the release's tag, as the GitHub API gives it.
  committed?: string;
  // The release is a draft too, so no release is published.
  draft?: boolean;
};
type Row = {
  name: string;
  env?: Record<string, string>;
  args?: string[];
  without?: string[];
  // Install a core for `commit` before the run, in `folder` under HOME, and put that folder on PATH.
  installed?: Installed;
  // Run without ADLC_REF, so that the script installs a release. Other rows build main from source.
  release?: Published;
  // Empty folders under HOME that come first on PATH.
  onPath?: string[];
  // A link to a working core, or a folder, at `folder`/adlc-next under HOME, with `folder` first on PATH.
  occupied?: { folder: string; kind: "link" | "folder" };
  code: number;
  check?: (run: Run) => void;
};

const refs = (lines: [string, string][]) => lines.map(([sha, name]) => `${sha}\\t${name}\\n`).join("");

const releaseCore = (version: string) => core.replace(/--version\) echo "[^\n]*" ;;/, `--version) echo "adlc-next ${version}" ;;`);

const installedCore = (row: Installed) =>
  row.release
    ? releaseCore(row.version ?? "0.0.0")
    : core.replaceAll("@COMMIT@", row.commit).replace("@VERSION@", row.version ?? "0.0.0").replace("@TIME@", row.time ?? "");

const targets = ["aarch64-apple-darwin", "aarch64-unknown-linux-musl", "x86_64-unknown-linux-musl"];
const api = "api.github.com/repos/mentimeter/adlc-next";
const download = (tag: string, name: string) => `${url}/releases/download/${tag}/${name}`;
const sha256 = (bytes: Buffer | string) => createHash("sha256").update(bytes).digest("hex");

// Writes the fake GitHub of `release` into `server`, with real archives that tar made.
function publish(server: string, root: string, release: Published) {
  const version = release.version ?? "0.2.0";
  const tag = `v${version}`;
  const folder = join(server, "github.com/mentimeter/adlc-next/releases/download", tag);
  mkdirSync(folder, { recursive: true });
  const input = join(root, "archive-input");
  mkdirSync(input);
  const binary = releaseCore(release.prints ?? version);
  const entries = ["adlc-next"];
  if (release.archive === "link") {
    writeFileSync(join(root, "outside"), binary);
    chmodSync(join(root, "outside"), 0o755);
    symlinkSync(join(root, "outside"), join(input, "adlc-next"));
  } else {
    writeFileSync(join(input, "adlc-next"), binary);
    chmodSync(join(input, "adlc-next"), 0o755);
  }
  if (release.archive === "extra") {
    writeFileSync(join(input, "README"), "more\n");
    entries.push("README");
  }
  const sums: string[] = [];
  const names = (release.targets ?? targets).map((target) => `adlc-next-${version}-${target}.tar.gz`);
  for (const name of names) {
    const made = spawnSync("tar", ["-czf", join(folder, name), "-C", input, ...entries], {
      env: { ...process.env, COPYFILE_DISABLE: "1" }, encoding: "utf8",
    });
    assert.equal(made.status, 0, made.stderr);
    const sum = release.sums === "bad" ? sha256(`not ${name}`) : sha256(readFileSync(join(folder, name)));
    sums.push(`${sum}  ${release.sums === "unlisted" ? `other-${name}` : name}\n`);
  }
  if (release.sums !== "none") writeFileSync(join(folder, "SHA256SUMS"), sums.join(""));
  const asset = (name: string) => ({ name, browser_download_url: download(tag, name), uploader: { login: "bot", name: "x" } });
  const list = [
    { tag_name: "v9.0.0", draft: true, prerelease: false, assets: [asset("adlc-next-9.0.0-x86_64-unknown-linux-musl.tar.gz")] },
    { tag_name: "nightly", draft: false, prerelease: true, assets: [] },
    {
      author: { login: "bot", tag_name: "v8.0.0" },
      tag_name: tag,
      draft: release.draft ?? false,
      prerelease: true,
      body: 'Notes with "tag_name": "v7.0.0", {braces} and [brackets].',
      assets: [...names, ...(release.sums === "none" ? [] : ["SHA256SUMS"])].map(asset),
    },
  ];
  mkdirSync(join(server, api, "commits"), { recursive: true });
  writeFileSync(join(server, api, "releases?per_page=20"), release.pretty ? JSON.stringify(list, null, 2) : JSON.stringify(list));
  if (release.committed) {
    const commit = { sha: tagged, commit: { author: { date: "2000-01-01T00:00:00Z" }, committer: { date: release.committed } } };
    writeFileSync(join(server, api, "commits", tag), JSON.stringify(commit));
  }
}

type Setup = { root: string; home: string; temp: string; log: string; env: Record<string, string> };

function setup(t: { after: (fn: () => void) => void }, row: Pick<Row, "env" | "without" | "installed" | "release" | "onPath" | "occupied">): Setup {
  const root = mkdtempSync(join(tmpdir(), "install-sh-"));
  t.after(() => rmSync(root, { recursive: true, force: true }));
  const [fake, system, log, home, temp, server] = ["fake", "system", "log", "home", "tmp", "server"].map((name) => join(root, name));
  for (const folder of [fake, system, log, home, temp, server]) mkdirSync(folder);
  for (const tool of [...systemTools, ...optionalTools]) {
    if (row.without?.includes(tool)) continue;
    const found = which(tool);
    assert.ok(found.startsWith("/"), `the test needs ${tool} on PATH`);
    symlinkSync(found, join(system, tool));
  }
  if (row.release) publish(server, root, row.release);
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
    writeFileSync(join(folder, "adlc-next"), installedCore(row.installed));
    chmodSync(join(folder, "adlc-next"), 0o755);
    path = `${folder}:${path}`;
  }
  for (const name of row.onPath ?? []) {
    mkdirSync(join(home, name), { recursive: true });
    path = `${join(home, name)}:${path}`;
  }
  if (row.occupied) {
    const folder = join(home, row.occupied.folder);
    mkdirSync(folder, { recursive: true });
    if (row.occupied.kind === "folder") {
      mkdirSync(join(folder, "adlc-next"));
    } else {
      writeFileSync(join(root, "linked"), installedCore({ folder: "", commit: "", version: "0.1.0", release: true }));
      chmodSync(join(root, "linked"), 0o755);
      symlinkSync(join(root, "linked"), join(folder, "adlc-next"));
    }
    path = `${folder}:${path}`;
  }
  const env: Record<string, string> = {
    PATH: path, HOME: home, TMPDIR: temp, LOG: log, FAKE_CORE: template, REAL_CP: realCp, SERVER: server,
    FAKE_REFS: refs([[main, "refs/heads/main"]]),
    ...(row.release ? {} : { ADLC_REF: "main" }),
    ...row.env,
  };
  return { root, home, temp, log, env };
}

const reader = (log: string) => (name: string) =>
  existsSync(join(log, name)) ? readFileSync(join(log, name), "utf8") : undefined;

function run(t: { after: (fn: () => void) => void }, row: Row): Run {
  const { root, home, temp, log, env } = setup(t, row);
  const result = spawnSync("sh", [script, ...(row.args ?? [])], {
    cwd: root, env, encoding: "utf8", timeout: 20_000, stdio: ["ignore", "pipe", "pipe"],
  });
  assert.ifError(result.error);
  return { status: result.status, out: result.stdout + result.stderr, home, temp, calls: reader(log) };
}

const facts = (out: string) => out.split("\n").filter((line) => line.startsWith("adlc-next: "));

const rows: Row[] = [
  {
    name: "ADLC_REF=main builds the newest commit of main with cargo install --locked and runs doctor",
    code: 0,
    check: ({ out, home, calls }) => {
      assert.ok(calls("git")?.startsWith(`ls-remote ${url} refs/heads/main `));
      assert.match(calls("cargo") ?? "", new RegExp(`^install --locked --git ${url} --rev ${main} --root \\S+ adlc-next\\n$`));
      assert.equal(calls("cargo-env"), `main ${main}\n`);
      const binary = join(home, ".cargo/bin/adlc-next");
      assert.equal(calls("doctor"), `${binary}\n`);
      // A build keeps the PATH of the script for doctor.
      assert.equal(calls("doctor-path"), "none\n");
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
  {
    name: "a doctor that replaced a plugin that cannot reload says to restart OpenCode once",
    env: { FAKE_DOCTOR: "plugin: updated, restart OpenCode once (/config/plugins/adlc-next)\\nOK\\n" },
    code: 0,
    check: ({ out }) => assert.ok(facts(out).some((line) => /^adlc-next: next: restart OpenCode once/.test(line))),
  },
  {
    name: "an updated plugin that reloads needs no restart",
    env: { FAKE_DOCTOR: "plugin: updated (/config/plugins/adlc-next)\\nOK\\n" },
    code: 0,
    check: ({ out }) => assert.match(facts(out).at(-1) ?? "", /^adlc-next: next: none\./),
  },
  {
    name: "a build of an older version than the installed core is refused and installs nothing",
    installed: { folder: ".local/bin", commit: "9".repeat(40), version: "0.2.0" },
    env: { FAKE_BUILT_VERSION: "0.1.0" },
    code: 9,
    check: ({ out, home, calls }) => {
      assert.match(readFileSync(join(home, ".local/bin/adlc-next"), "utf8"), /0\.2\.0/);
      assert.equal(calls("doctor"), undefined);
      assert.ok(facts(out).some((line) => line.startsWith("adlc-next: next: ") && line.includes("/adlc-next-update main")));
    },
  },
  {
    name: "a build of the same version from an earlier commit time is refused",
    installed: { folder: ".local/bin", commit: "9".repeat(40), version: "0.1.0", time: ", 2026-11-22 20:33 UTC" },
    env: { FAKE_BUILT_VERSION: "0.1.0", FAKE_BUILT_TIME: ", 2026-11-21 20:33 UTC" },
    code: 9,
    check: ({ home }) => assert.match(readFileSync(join(home, ".local/bin/adlc-next"), "utf8"), /9{40}/),
  },
  {
    name: "a build of the same version from a later commit time replaces the installed core",
    installed: { folder: ".local/bin", commit: "9".repeat(40), version: "0.1.0-alpha.9", time: ", 2026-11-21 20:33 UTC" },
    env: { FAKE_BUILT_VERSION: "0.1.0-alpha.10", FAKE_BUILT_TIME: ", 2026-11-20 20:33 UTC" },
    code: 0,
    check: ({ home }) => assert.match(readFileSync(join(home, ".local/bin/adlc-next"), "utf8"), new RegExp(main)),
  },
  {
    name: "with no harness set up and no terminal, the agent is told to ask which harnesses to set up",
    env: {
      FAKE_DOCTOR: "plugin: not set up, so doctor wrote nothing under /config. Fix: run adlc-next setup opencode\\nOK\\n",
      FAKE_DETECT: '{\\n  "found": [\\n    "claude-code",\\n    "opencode"\\n  ]\\n}\\n',
    },
    code: 0,
    check: ({ out, calls }) => {
      // Setup only detects: without a terminal, nothing is set up without the person's choice.
      assert.equal(calls("setup"), "setup --detect\n");
      assert.match(
        facts(out).at(-1) ?? "",
        /^adlc-next: next: no agent harness is set up\. Ask the person which of these to set up: claude-code, opencode\. .*adlc-next setup claude-code opencode$/,
      );
    },
  },
  {
    name: "with no harness set up and none found, the reader is told to install one",
    env: { FAKE_DOCTOR: "plugin: not set up, so doctor wrote nothing under /config.\\nOK\\n" },
    code: 0,
    check: ({ out }) => assert.match(facts(out).at(-1) ?? "", /^adlc-next: next: .*none was found\. Install OpenCode or Claude Code/),
  },
  {
    name: "an updated Claude Code adapter says to start a new session",
    env: { FAKE_DOCTOR: "plugin: not set up, so doctor wrote nothing.\\nclaude-code-adapter: updated; start a new Claude Code session to load it (/h/.claude/adlc-next)\\nOK\\n" },
    code: 0,
    check: ({ out, calls }) => {
      assert.equal(calls("setup"), undefined);
      assert.match(facts(out).at(-1) ?? "", /^adlc-next: next: start a new Claude Code session/);
    },
  },
  { name: "an Intel Mac is not supported", env: { FAKE_OS: "Darwin", FAKE_ARCH: "x86_64" }, code: 3 },
  { name: "a shell under Rosetta on Apple silicon is supported", env: { FAKE_OS: "Darwin", FAKE_ARCH: "x86_64", FAKE_ARM64: "1" }, code: 0 },
  { name: "Windows is not supported", env: { FAKE_OS: "MINGW64_NT-10.0" }, code: 3 },
  { name: "an argument is a usage error", args: ["main"], code: 2 },
  { name: "a ref with .. is a usage error", env: { ADLC_REF: "a/../b" }, code: 2 },
  {
    name: "a fresh install without Rust and without adlc-next on PATH installs the newest release into ~/.local/bin",
    release: {},
    without: ["git", "cargo", "rustc"],
    code: 0,
    check: ({ out, home, calls }) => {
      assert.deepEqual(calls("curl")?.split("\n"), [
        `https://${api}/releases?per_page=20`,
        download("v0.2.0", "adlc-next-0.2.0-x86_64-unknown-linux-musl.tar.gz"),
        download("v0.2.0", "SHA256SUMS"),
        "",
      ]);
      const folder = join(home, ".local/bin");
      const binary = join(folder, "adlc-next");
      assert.match(readFileSync(binary, "utf8"), /echo "adlc-next 0\.2\.0"/);
      assert.equal(statSync(folder).mode & 0o777, 0o755);
      assert.equal(existsSync(join(home, ".cargo")), false);
      // Doctor finds the new binary on its PATH, so it passes and the setup offer comes next.
      assert.equal(calls("doctor"), `${binary}\n`);
      assert.equal(calls("doctor-path"), `${binary}\n`);
      assert.ok(facts(out).includes("adlc-next: installed adlc-next 0.2.0"));
      assert.ok(facts(out).includes("adlc-next: doctor OK"));
      assert.ok(facts(out).some((line) => line.startsWith(`adlc-next: path: ${folder} is not on PATH.`) &&
        line.endsWith(`export PATH="${folder}:$PATH"`)));
      assert.match(facts(out).at(-1) ?? "", /^adlc-next: next: none\./);
      // The JSON reader prints nothing on stderr, such as an awk warning about an escape in its pattern.
      assert.doesNotMatch(out, /awk/i);
    },
  },
  {
    name: "a fresh install with no harness set up offers setup by the full path of the new binary",
    release: {},
    env: {
      FAKE_DOCTOR: "plugin: not set up, so doctor wrote nothing under /config.\\nOK\\n",
      FAKE_DETECT: '{"found": ["opencode"]}\\n',
    },
    code: 0,
    check: ({ out, home }) =>
      assert.ok((facts(out).at(-1) ?? "").endsWith(`for example: ${join(home, ".local/bin/adlc-next")} setup opencode`)),
  },
  {
    name: "a release into a ~/.local/bin that is on PATH prints no export line",
    release: {},
    onPath: [".local/bin"],
    code: 0,
    check: ({ out, home, calls }) => {
      assert.equal(calls("doctor-path"), `${join(home, ".local/bin/adlc-next")}\n`);
      assert.equal(facts(out).some((line) => line.startsWith("adlc-next: path: ")), false);
    },
  },
  {
    name: "a release on Linux arm64 installs the arm64 archive, from an indented release list",
    release: { pretty: true },
    env: { FAKE_ARCH: "aarch64" },
    code: 0,
    check: ({ calls }) => assert.match(calls("curl") ?? "", /adlc-next-0\.2\.0-aarch64-unknown-linux-musl\.tar\.gz\n/),
  },
  {
    name: "a release with no download for this computer exits with the computer code and downloads nothing",
    release: { targets: ["x86_64-unknown-linux-musl"] },
    env: { FAKE_OS: "Darwin", FAKE_ARCH: "arm64" },
    code: 3,
    check: ({ home, calls }) => {
      assert.equal(calls("curl"), `https://${api}/releases?per_page=20\n`);
      assert.equal(existsSync(join(home, ".local")), false);
    },
  },
  {
    name: "a release archive that does not match SHA256SUMS installs nothing",
    release: { sums: "bad" },
    installed: { folder: ".local/bin", commit: "9".repeat(40), version: "0.1.0" },
    code: 7,
    check: ({ home, calls }) => {
      assert.match(readFileSync(join(home, ".local/bin/adlc-next"), "utf8"), /9{40}/);
      assert.equal(calls("doctor"), undefined);
    },
  },
  {
    name: "a release binary that prints another version installs nothing",
    release: { prints: "0.1.9" },
    code: 7,
    check: ({ home }) => assert.equal(existsSync(join(home, ".local/bin/adlc-next")), false),
  },
  {
    name: "an unreachable GitHub exits with the unreachable code",
    release: {},
    env: { FAKE_CURL_EXIT: "6" },
    code: 6,
    check: ({ out }) => assert.ok(facts(out).some((line) => line.includes("Could not resolve host"))),
  },
  { name: "a repository with only draft releases exits with the release code", release: { draft: true }, code: 5 },
  {
    name: "a release archive with a second file installs nothing",
    release: { archive: "extra" },
    code: 7,
    check: ({ home, calls }) => {
      assert.equal(existsSync(join(home, ".local/bin/adlc-next")), false);
      assert.equal(calls("doctor"), undefined);
    },
  },
  {
    name: "a release archive whose only entry is a link installs nothing",
    release: { archive: "link" },
    code: 7,
    check: ({ home }) => assert.equal(existsSync(join(home, ".local/bin/adlc-next")), false),
  },
  {
    name: "a SHA256SUMS that does not list the archive installs nothing",
    release: { sums: "unlisted" },
    code: 7,
    check: ({ home }) => assert.equal(existsSync(join(home, ".local/bin/adlc-next")), false),
  },
  {
    name: "a release without SHA256SUMS is refused before the download",
    release: { sums: "none" },
    code: 7,
    check: ({ home, calls }) => {
      assert.equal(calls("curl"), `https://${api}/releases?per_page=20\n`);
      assert.equal(existsSync(join(home, ".local")), false);
    },
  },
  {
    name: "a release install without curl exits with the tool code",
    release: {},
    without: ["curl"],
    code: 4,
    check: ({ calls }) => assert.equal(calls("curl"), undefined),
  },
  {
    name: "a release install without a SHA-256 tool exits with the tool code before the download",
    release: {},
    without: ["sha256sum", "shasum"],
    code: 4,
    check: ({ calls }) => assert.equal(calls("curl"), undefined),
  },
  {
    name: "a release replaces a writable adlc-next that PATH finds outside ~/.local/bin",
    release: {},
    installed: { folder: ".cargo/bin", commit: "", version: "0.1.0", release: true },
    code: 0,
    check: ({ out, home, calls }) => {
      const binary = join(home, ".cargo/bin/adlc-next");
      assert.match(readFileSync(binary, "utf8"), /echo "adlc-next 0\.2\.0"/);
      assert.equal(existsSync(join(home, ".local")), false);
      assert.equal(calls("doctor-path"), `${binary}\n`);
      assert.equal(facts(out).some((line) => line.startsWith("adlc-next: path: ")), false);
    },
  },
  {
    name: "a link at ~/.local/bin/adlc-next is refused before the download and stays",
    release: {},
    occupied: { folder: ".local/bin", kind: "link" },
    code: 7,
    check: ({ home, calls }) => {
      assert.equal(calls("curl"), `https://${api}/releases?per_page=20\n`);
      assert.ok(lstatSync(join(home, ".local/bin/adlc-next")).isSymbolicLink());
      assert.deepEqual(readdirSync(join(home, ".local/bin")), ["adlc-next"]);
    },
  },
  {
    name: "a folder that appears at the target between the copy and the rename is not replaced",
    release: {},
    env: { FAKE_CP_OCCUPY: "1" },
    code: 7,
    check: ({ home, calls }) => {
      assert.deepEqual(readdirSync(join(home, ".local/bin")), ["adlc-next"]);
      assert.deepEqual(readdirSync(join(home, ".local/bin/adlc-next")), []);
      assert.equal(calls("doctor"), undefined);
    },
  },
  {
    name: "a folder at ~/.cargo/bin/adlc-next is refused before the build and stays empty",
    occupied: { folder: ".cargo/bin", kind: "folder" },
    code: 7,
    check: ({ home, calls }) => {
      assert.equal(calls("cargo"), undefined);
      assert.deepEqual(readdirSync(join(home, ".cargo/bin/adlc-next")), []);
    },
  },
  {
    name: "a release older than the installed core is refused before the download",
    release: {},
    installed: { folder: ".local/bin", commit: "9".repeat(40), version: "0.3.0" },
    code: 9,
    check: ({ out, home, calls }) => {
      assert.equal(calls("curl"), `https://${api}/releases?per_page=20\n`);
      assert.match(readFileSync(join(home, ".local/bin/adlc-next"), "utf8"), /9{40}/);
      assert.ok(facts(out).some((line) => line.startsWith("adlc-next: next: ") && line.includes("/adlc-next-update release v0.2.0")));
    },
  },
  {
    name: "a release whose tag is older than a build of the same version is refused",
    release: { committed: "2026-11-21T20:33:00Z" },
    installed: { folder: ".local/bin", commit: "9".repeat(40), version: "0.2.0", time: ", 2026-11-22 20:33 UTC" },
    code: 9,
    check: ({ calls }) => assert.match(calls("curl") ?? "", new RegExp(`/commits/v0\\.2\\.0\\n$`)),
  },
  {
    name: "a release whose tag is newer than a build of the same version replaces it",
    release: { committed: "2026-11-23T20:33:00Z" },
    installed: { folder: ".local/bin", commit: "9".repeat(40), version: "0.2.0", time: ", 2026-11-22 20:33 UTC" },
    code: 0,
    check: ({ home }) => assert.match(readFileSync(join(home, ".local/bin/adlc-next"), "utf8"), /echo "adlc-next 0\.2\.0"/),
  },
  {
    name: "an installed release of the newest version is not downloaded again",
    release: {},
    installed: { folder: ".local/bin", commit: "", version: "0.2.0", release: true },
    code: 0,
    check: ({ home, calls }) => {
      assert.equal(calls("curl"), `https://${api}/releases?per_page=20\n`);
      assert.equal(calls("doctor"), `${join(home, ".local/bin/adlc-next")}\n`);
    },
  },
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

// A download that `curl | sh` cuts off runs nothing: no lookup, no build, no binary.
test("install.sh piped into sh runs nothing when the download stops early", { skip }, (t) => {
  const { root, home, log, env } = setup(t, {});
  const text = readFileSync(script, "utf8");
  assert.ok(text.endsWith('main "$@"\n'), "install.sh ends with the call of main");
  const cuts = new Set<number>();
  for (let at = text.indexOf("\n"); at !== -1 && at < text.length - 1; at = text.indexOf("\n", at + 1)) cuts.add(at + 1);
  // Every cut inside the call of main. A cut after `main` or `main ` calls main with the whole script read, which is
  // the whole install, so the whole download below covers it.
  const call = text.lastIndexOf("\n", text.length - 2) + 1;
  for (let at = call; at < text.length - 1; at++) if (!/^main ?$/.test(text.slice(call, at))) cuts.add(at);
  for (const cut of cuts) {
    const result = spawnSync("sh", [], { cwd: root, env, input: text.slice(0, cut), encoding: "utf8", timeout: 20_000 });
    assert.ifError(result.error);
    assert.deepEqual(readdirSync(log), [], `a download cut at byte ${cut} ran a command: ${result.stdout}${result.stderr}`);
    assert.equal(existsSync(join(home, ".cargo")), false, `a download cut at byte ${cut} wrote a binary`);
  }
  // The whole download runs.
  const whole = spawnSync("sh", [], { cwd: root, env, input: text, encoding: "utf8", timeout: 20_000 });
  assert.equal(whole.status, 0, whole.stdout + whole.stderr);
});

type Stop = { name: string; env: Record<string, string>; started: string; signal: NodeJS.Signals; code: number };

const stops: Stop[] = [
  { name: "a stop during the build", env: { FAKE_CARGO_WAIT: "1" }, started: "cargo-started", signal: "SIGTERM", code: 143 },
  { name: "a stop during the build by Ctrl-C", env: { FAKE_CARGO_WAIT: "1" }, started: "cargo-started", signal: "SIGINT", code: 130 },
  { name: "a stop between the copy and the rename", env: { FAKE_CP_WAIT: "1" }, started: "cp-started", signal: "SIGTERM", code: 143 },
];

// The signal goes to the whole process group, as Ctrl-C in a terminal or a harness that stops a command does.
test("install.sh stopped by a signal keeps the installed binary and leaves no temporary files", { skip }, async (t) => {
  for (const stop of stops) {
    await t.test(stop.name, async (t) => {
      const old = "9".repeat(40);
      const { root, home, temp, log, env } = setup(t, { env: stop.env, installed: { folder: ".local/bin", commit: old } });
      const child = spawn("sh", [script], { cwd: root, env, detached: true, stdio: ["ignore", "pipe", "pipe"] });
      let out = "";
      child.stdout.on("data", (chunk) => (out += chunk));
      child.stderr.on("data", (chunk) => (out += chunk));
      const exited = new Promise<number | null>((resolve) => child.on("exit", (code) => resolve(code)));
      const deadline = Date.now() + 15_000;
      while (!existsSync(join(log, stop.started))) {
        assert.ok(Date.now() < deadline, `the script never reached the wait: ${out}`);
        await new Promise((resolve) => setTimeout(resolve, 20));
      }
      process.kill(-child.pid!, stop.signal);
      const code = await exited;
      assert.equal(code, stop.code, out);
      const folder = join(home, ".local/bin");
      assert.deepEqual(readdirSync(folder), ["adlc-next"], "a staged copy stayed beside the binary");
      assert.match(readFileSync(join(folder, "adlc-next"), "utf8"), new RegExp(old));
      assert.deepEqual(readdirSync(temp), [], "the temporary folder stayed");
      assert.equal(reader(log)("doctor"), undefined);
      assert.ok(facts(out).some((line) => line.startsWith("adlc-next: stopped.")), out);
    });
  }
});
