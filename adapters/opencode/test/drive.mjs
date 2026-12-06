import { loadPlugin } from "./load-plugin.mjs";
import { createInterface } from "node:readline";
import { fakeContext } from "./fake-context.mjs";
import childProcess from "node:child_process";
import { syncBuiltinESMExports } from "node:module";
import { fileURLToPath } from "node:url";
const nativeTimeout = setTimeout, nativeClear = clearTimeout, nativeNow = Date.now;
const actions = [];
for await (const line of createInterface({ input: process.stdin })) actions.push(JSON.parse(line));
const options = actions[0]?.harness ?? {}, timers = [], core = [];
for (const name of ["GIT_DIR", "GIT_COMMON_DIR", "GIT_CEILING_DIRECTORIES"]) delete process.env[name];
Object.assign(process.env, options.pluginEnv);
let coreReady = Promise.resolve(), slowDone, pending = 0, budget, spawns = 0;
const count = chunk => chunk.toString().split("\n").length - 1;
const waiting = delta => { pending = Math.max(0, pending + delta); budget?.(); };
const spawn = childProcess.spawn;
childProcess.spawn = (bin, args, opts) => {
  opts = { ...opts, env: { ...process.env, ...opts?.env, ...options.coreEnv, ADLC_NEXT_REPOS: "" } };
  if (options.core) {
    const fixture = fileURLToPath(new URL("./fake-core.mjs", import.meta.url));
    // `approve --chat` is a one-shot process; it does not take over the serve child's readiness.
    if (args[0] === "approve") {
      waiting(1);
      const child = spawn(process.execPath, [fixture, options.core, ...args, String(options.chatLatency ?? 0)], { ...opts, stdio: ["pipe", "pipe", "ignore"] });
      let settled = false;
      const finished = () => { if (!settled) { settled = true; waiting(-1); } };
      child.once("close", finished); child.once("error", finished);
      return child;
    }
    const mode = [options.core, ...(options.coreRetries ?? [])][spawns++] ?? options.core;
    const child = spawn(process.execPath, [fixture, mode, String(options.coreLatency ?? 0), String(options.firstReplyLatency ?? 0), JSON.stringify(options.slowReply ?? [])], { ...opts, stdio: ["pipe", "pipe", "ignore", "ipc"] });
    // A core that refuses at start can be stopped before its "ready" message arrives; its exit ends the wait too.
    coreReady = new Promise(resolve => { child.once("message", resolve); child.once("exit", resolve); });
    slowDone = new Promise(resolve => child.on("message", message => { if (message === "slow-done") resolve(); }));
    const write = child.stdin.write;
    child.stdin.write = function(chunk, ...args) {
      const { id, op, wake, replyBudget } = JSON.parse(chunk);
      core.push({ id, op, wake, replyBudget, sent: Date.now() });
      return write.call(this, chunk, ...args);
    };
    createInterface({ input: child.stdout }).on("line", line => {
      try {
        const reply = JSON.parse(line), request = core.find(request => request.id === reply.id);
        if (request && !("replyTimeoutMs" in reply)) request.answered = Date.now();
      } catch { /* Some fake-core modes deliberately send invalid JSON. */ }
    });
    return child;
  }
  const child = spawn(bin, args, opts);
  const write = child.stdin.write;
  child.stdin.write = function(chunk, ...args) { waiting(count(chunk)); return write.call(this, chunk, ...args); };
  createInterface({ input: child.stdout }).on("line", line => {
    try { if (Object.hasOwn(JSON.parse(line), "replyTimeoutMs")) return; } catch { /* Let the plugin handle invalid JSON. */ }
    waiting(-1);
  });
  child.once("exit", () => waiting(-pending)); child.once("error", () => waiting(-pending));
  return child;
};
syncBuiltinESMExports();
const scale = options.clockScale ?? 1, epoch = nativeNow();
const real = new Set(options.realTimeouts ?? []);
let timerCount = 0, manualTime = options.manualClock ? epoch : undefined;
const graceTimers = [];
// Backoff tests advance Date.now() without changing request timers or action deadlines.
Date.now = () => manualTime ?? epoch + (nativeNow() - epoch) / scale;
globalThis.setTimeout = (callback, ms, ...args) => {
  const unscaled = timerCount++ < (options.realFirst ?? 0) || real.has(ms);
  timers.push(ms);
  if (manualTime !== undefined && ms === 30000) {
    const timer = { due: manualTime + ms, fire: () => callback(...args), unrefed: false, unref() { this.unrefed = true; return this; } };
    graceTimers.push(timer);
    return timer;
  }
  if (unscaled) return nativeTimeout(callback, ms, ...args);
  if (manualTime !== undefined || scale === 1) return nativeTimeout(callback, ms * scale, ...args);
  return new ScaledTimer(() => callback(...args), ms);
};
globalThis.clearTimeout = timer => timer instanceof ScaledTimer ? timer.close() : nativeClear(timer);
// A scaled timer is due on the same clock as Date.now(). Node fires a native timer by a whole-millisecond clock
// that is not the one Date.now() reads, so it can fire up to one real millisecond early. At a scale of 0.01 that
// is 100 virtual milliseconds. The timer arms again until Date.now() reaches its due time.
class ScaledTimer {
  #fire; #handle; #due; #referenced = true;
  constructor(fire, ms) { this.#fire = fire; this.#due = Date.now() + ms; this.#arm(ms); }
  #arm(ms) {
    this.#handle = nativeTimeout(() => {
      const left = this.#due - Date.now();
      if (left > 0) this.#arm(left); else this.#fire();
    }, Math.max(0, ms * scale));
    if (!this.#referenced) this.#handle.unref();
  }
  close() { nativeClear(this.#handle); return this; }
  ref() { this.#referenced = true; this.#handle.ref(); return this; }
  unref() { this.#referenced = false; this.#handle.unref(); return this; }
  hasRef() { return this.#handle.hasRef(); }
}
const plugin = await loadPlugin();
// Preserve a supplied project path: process.cwd() already resolves directory symlinks.
const fake = fakeContext(options.directory ?? process.cwd(), { ...options, waitSlowDone: () => slowDone });
const cleanup = await plugin.setup(fake.ctx);
await coreReady;
await fake.installLaterHook();
try {
  for (const action of actions) {
    let deadline, remaining = action.deadline ?? 2000, started;
    try {
      if (action.kind === "advance-clock") {
        if (manualTime === undefined) throw new Error("advance-clock requires manualClock");
        manualTime += action.ms;
        for (let i = graceTimers.length - 1; i >= 0; i--) {
          if (graceTimers[i].due > manualTime) continue;
          const [timer] = graceTimers.splice(i, 1);
          if (!timer.unrefed) throw new Error("The grace timer must not keep the adapter alive");
          timer.fire();
        }
        await new Promise(setImmediate);
      }
      const value = action.kind === "clock" || action.kind === "advance-clock" ? Date.now() : action.kind === "timers" ? timers.splice(0) : action.kind === "core" ? core.splice(0) : await Promise.race([
        action.kind === "serve-spawns" ? spawns : fake.drive(action), new Promise((_, reject) => {
          // Pause the limit only while the real core or the approval child works.
          budget = () => {
            clearTimeout(deadline); if (started !== undefined) remaining -= nativeNow() - started; started = undefined;
            if (!pending) { started = nativeNow(); deadline = nativeTimeout(() => reject(new Error("test deadline: shim did not finish the action")), remaining); }
          };
          budget();
        }),
      ]);
      console.log(JSON.stringify({ id: action.id, value }));
    }
    catch (error) { console.log(JSON.stringify({ id: action.id, value: { decision: "deny", message: error.message } })); }
    finally { budget = undefined; clearTimeout(deadline); }
  }
} finally { fake.stop(); await cleanup?.(); }
