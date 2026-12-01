#!/usr/bin/env node
// Claude Code runs this file for each hook: node hook.mjs <event>, with the hook JSON on stdin.
// It forwards the hook to `adlc-next hook <event>` and prints the core's output unchanged.
// The only logic here is the outage rule of contract section 8, because then the core is down.
import { spawnSync } from "node:child_process";
import { lstatSync, readFileSync, readdirSync, realpathSync, statSync } from "node:fs";
import { dirname, join, resolve } from "node:path";

const event = process.argv[2] ?? "";
const READS = new Set(["Read", "Glob", "Grep", "LS"]);
const INSTALL =
  "adlc-next is unavailable: install adlc-next, put it on PATH, then run adlc-next doctor. It retries on the next call.";

let input = "";
try {
  input = readFileSync(0, "utf8");
} catch {
  // An unreadable stdin reaches the core as an empty input, which the core refuses.
}

const core = spawnSync(process.env.ADLC_NEXT_BIN || "adlc-next", ["hook", event], {
  input,
  encoding: "utf8",
  maxBuffer: 16 * 1024 * 1024,
  windowsHide: true,
});

// The core exits 0, or 1 for a notice that Claude Code shows and passes over.
if (!core.error && (core.status === 0 || core.status === 1)) {
  process.stdout.write(core.stdout ?? "");
  process.stderr.write(core.stderr ?? "");
  process.exit(core.status);
}

if (event !== "pre-tool-use") {
  // Only the tool guard must fail closed. Other hooks pass over a failed core.
  process.stderr.write(`${INSTALL}\n`);
  process.exit(1);
}

let tool = "";
try {
  tool = JSON.parse(input).tool_name ?? "";
} catch {
  // An unknown tool is not a known read.
}
if (READS.has(tool) || !openRun(process.env.CLAUDE_PROJECT_DIR || process.cwd())) {
  process.exit(0);
}
process.stdout.write(
  `${JSON.stringify({
    hookSpecificOutput: {
      hookEventName: "PreToolUse",
      permissionDecision: "deny",
      permissionDecisionReason: INSTALL,
    },
  })}\n`,
);
process.exit(0);

// True when a run entry exists, or when the check cannot prove that none does.
function openRun(start) {
  const present = (path) => !!lstatSync(path, { throwIfNoEntry: false });
  const text = (path) => {
    if (!statSync(path).isFile()) throw new Error("Not a file");
    return readFileSync(path, "utf8").trim();
  };
  const directory = (base, path) => {
    if (!path) throw new Error("Missing Git directory");
    const dir = realpathSync(resolve(base, path));
    if (!statSync(dir).isDirectory()) throw new Error("Not a Git directory");
    return dir;
  };
  try {
    if (process.env.GIT_DIR !== undefined || process.env.GIT_COMMON_DIR !== undefined) return true;
    let dir = realpathSync(start);
    let dot = join(dir, ".git");
    while (!present(dot)) {
      const up = dirname(dir);
      if (up === dir) return false;
      dir = up;
      dot = join(dir, ".git");
    }
    const git = directory(dir, statSync(dot).isDirectory() ? dot : /^gitdir: (.+)$/.exec(text(dot))?.[1]);
    const common = join(git, "commondir");
    const runs = join(present(common) ? directory(git, text(common)) : git, "adlc-next", "runs");
    return present(runs) && readdirSync(runs).some((name) => /^T-[0-7][0-9A-HJKMNP-TV-Z]{25}$/.test(name));
  } catch {
    return true;
  }
}
