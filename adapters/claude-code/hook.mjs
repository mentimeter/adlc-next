#!/usr/bin/env node
// Claude Code runs this file for each hook: node hook.mjs <event>, with the hook JSON on stdin.
// It forwards the hook to `adlc-next hook <event>` and prints the core's output unchanged.
// The only logic here is the outage rule of contract section 8, because then the core is down, failed or too slow.
import { spawnSync } from "node:child_process";
import { readFileSync, statSync } from "node:fs";
import { delimiter, dirname, isAbsolute, join } from "node:path";
import { fileURLToPath } from "node:url";

const event = process.argv[2] ?? "";
const INSTALL =
  "adlc-next is unavailable: install adlc-next, put it on PATH, then run adlc-next doctor. It retries on the next call.";
// The core must answer before Claude Code cancels this hook: settings.json gives the hook 60 seconds,
// and Claude Code lets a call through when it cancels a hook. A slower core is an outage.
// ADLC_NEXT_HOOK_TIMEOUT_MS can only shorten the deadline.
const DEADLINE = 45_000;
const shorter = Number(process.env.ADLC_NEXT_HOOK_TIMEOUT_MS);
const deadline = shorter > 0 && shorter < DEADLINE ? shorter : DEADLINE;
const SLOW = `adlc-next did not answer within ${Math.ceil(deadline / 1000)} seconds: run adlc-next doctor. It retries on the next call.`;

let input = "";
try {
  input = readFileSync(0, "utf8");
} catch {
  // An unreadable stdin reaches the core as an empty input, which the core refuses.
}

const guard = event === "pre-tool-use";
// In eval mode an outage denies every guarded call, reads included: the guard cannot check the eval
// boundary without the core.
const evalMode = !!process.env.ADLC_NEXT_EVAL;
try {
  // The core is ADLC_NEXT_BIN, else the absolute path that setup pinned beside this file, else
  // adlc-next in an absolute PATH folder. A bare name is never run: Windows would look in the
  // working folder first, which the agent can write.
  const bin = process.env.ADLC_NEXT_BIN || pinned() || onPath();
  const started = Date.now();
  let core = runCore(bin, deadline);
  // A core that failed is tried once more before the outage rule applies. A late core is not: the
  // retry would pass the hook timeout.
  const left = deadline - (Date.now() - started);
  if (!answered(core) && core.error?.code !== "ETIMEDOUT" && left > 1000) core = runCore(bin, left);
  if (answered(core)) {
    process.stdout.write(core.stdout ?? "");
    process.stderr.write(core.stderr ?? "");
    process.exit(core.status);
  }
  outage(core.error?.code === "ETIMEDOUT" ? SLOW : INSTALL);
} catch {
  // An unexpected failure here is an outage too, so it never lets a call through unchecked.
  outage(INSTALL);
}

function runCore(bin, timeout) {
  if (!bin) return { error: new Error("adlc-next is not on PATH") };
  return spawnSync(bin, ["hook", event], {
    input,
    encoding: "utf8",
    maxBuffer: 16 * 1024 * 1024,
    windowsHide: true,
    timeout,
    killSignal: "SIGKILL",
  });
}

// The core exits 0, or 1 for a notice that Claude Code shows and passes over.
// Claude Code passes over a tool call whose hook exits 1, so for the tool guard only exit 0 with nothing
// or a deny decision on stdout is a core answer. Anything else is a failed core.
function answered(core) {
  if (core.error) return false;
  return guard ? core.status === 0 && guardReply(core.stdout) : core.status === 0 || core.status === 1;
}

// The outage rule of contract section 8. Other hooks pass over a failed core. The tool guard lets
// every call pass with a warning, except in eval mode, where it denies every call.
function outage(failure) {
  if (!guard) {
    process.stderr.write(`${failure}\n`);
    process.exit(1);
  }
  const reply = evalMode
    ? { hookSpecificOutput: { hookEventName: "PreToolUse", permissionDecision: "deny", permissionDecisionReason: failure } }
    : { systemMessage: `${failure} Tool calls still pass, but the guard cannot check them until adlc-next answers.` };
  process.stdout.write(`${JSON.stringify(reply)}\n`);
  process.exit(0);
}

// The absolute core path in binary.json beside this file, when it names a regular file.
function pinned() {
  try {
    const file = join(dirname(fileURLToPath(import.meta.url)), "binary.json");
    if (!statSync(file).isFile()) return "";
    const pin = JSON.parse(readFileSync(file, "utf8"));
    return typeof pin === "string" && isAbsolute(pin) && statSync(pin).isFile() ? pin : "";
  } catch {
    return "";
  }
}

// adlc-next in the first absolute PATH folder that holds it. Relative and empty entries name the
// working folder, so they are skipped.
function onPath() {
  const windows = process.platform === "win32";
  // Node runs only a program file without a shell, so a Windows script wrapper is skipped.
  const extensions = windows ? [".exe"] : [""];
  for (const folder of (process.env.PATH || "").split(delimiter)) {
    if (!isAbsolute(folder)) continue;
    for (const extension of extensions) {
      const file = join(folder, `adlc-next${extension}`);
      try {
        if (statSync(file).isFile()) return file;
      } catch {
        // Not here.
      }
    }
  }
  return "";
}

// True for the only replies the core gives the tool guard: empty output, one PreToolUse deny
// decision, a new input without a permission decision, or a message for the person alone. A
// message or a new input carries no permission decision, so Claude Code's own permission check
// still applies to the call.
function guardReply(stdout) {
  const text = (stdout ?? "").trim();
  if (text === "") return true;
  try {
    const reply = JSON.parse(text);
    const keys = Object.keys(reply ?? {});
    if (keys.length === 1 && keys[0] === "systemMessage" && typeof reply.systemMessage === "string") {
      return true;
    }
    const out = reply?.hookSpecificOutput;
    if (keys.length === 1 && out?.hookEventName === "PreToolUse" && out.permissionDecision === undefined) {
      return Object.keys(out).length === 2 && typeof out.updatedInput === "object" && out.updatedInput !== null
        && !Array.isArray(out.updatedInput);
    }
    return out?.hookEventName === "PreToolUse" && out.permissionDecision === "deny";
  } catch {
    return false;
  }
}

