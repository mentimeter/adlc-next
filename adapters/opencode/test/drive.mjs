import { readFile } from "node:fs/promises";
import { createInterface } from "node:readline";
import { fakeContext } from "./fake-context.mjs";
import childProcess from "node:child_process";
import { syncBuiltinESMExports } from "node:module";
import { fileURLToPath } from "node:url";
const nativeTimeout = setTimeout, nativeNow = Date.now;
const actions = [];
for await (const line of createInterface({ input: process.stdin })) actions.push(JSON.parse(line));
const options = actions[0]?.harness ?? {}, timers = [];
let coreReady = Promise.resolve(), slowDone;
if (options.core) {
  const spawn = childProcess.spawn;
  childProcess.spawn = (_bin, _args, opts) => {
    const child = spawn(process.execPath, [fileURLToPath(new URL("./fake-core.mjs", import.meta.url)), options.core], { ...opts, stdio: ["pipe", "pipe", "ignore", "ipc"] });
    coreReady = new Promise(resolve => child.once("message", resolve));
    slowDone = new Promise(resolve => child.on("message", message => { if (message === "slow-done") resolve(); }));
    return child;
  };
  syncBuiltinESMExports();
}
const scale = options.clockScale ?? 1, epoch = nativeNow();
const real = new Set(options.realTimeouts ?? []);
Date.now = () => epoch + (nativeNow() - epoch) / scale;
globalThis.setTimeout = (callback, ms, ...args) => { timers.push(ms); return nativeTimeout(callback, real.has(ms) ? ms : ms * scale, ...args); };
// A data URL runs plain JavaScript in index.ts on Node without a TS loader.
const source = await readFile(new URL("../index.ts", import.meta.url), "utf8");
const plugin = (await import(`data:text/javascript;base64,${Buffer.from(source).toString("base64")}`)).default;
const fake = fakeContext(process.cwd(), { ...options, waitSlowDone: () => slowDone });
const cleanup = await plugin.setup(fake.ctx);
await coreReady;
await fake.installLaterHook();
try {
  for (const action of actions) {
    let deadline;
    try {
      const value = action.kind === "clock" ? Date.now() : action.kind === "timers" ? timers.splice(0) : await Promise.race([
        fake.drive(action), new Promise((_, reject) => { deadline = nativeTimeout(() => reject(new Error("test deadline: shim did not finish the action")), action.deadline ?? 2000); }),
      ]);
      console.log(JSON.stringify({ id: action.id, value }));
    }
    catch (error) { console.log(JSON.stringify({ id: action.id, value: { decision: "deny", message: error.message } })); }
    finally { clearTimeout(deadline); }
  }
} finally { fake.stop(); await cleanup?.(); }
