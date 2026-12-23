import assert from "node:assert/strict";
import childProcess from "node:child_process";
import { syncBuiltinESMExports } from "node:module";
import { fileURLToPath } from "node:url";
import test from "node:test";
import { fakeContext } from "./fake-context.mjs";
import { loadPlugin } from "./load-plugin.mjs";

const fixture = fileURLToPath(new URL("./fake-core.mjs", import.meta.url));
const spawn = childProcess.spawn;

test("posts a waiting child's leader notice to the leader chat", { timeout: 30000 }, async t => {
  const fake = fakeContext(process.cwd()), closed = [];
  const mock = t.mock.method(childProcess, "spawn", (_bin, args, opts) => {
    assert.deepEqual(args, ["serve"]);
    const child = spawn(process.execPath, [fixture, "leader-notice", ...args], opts);
    closed.push(new Promise(resolve => child.once("close", resolve)));
    return child;
  });
  syncBuiltinESMExports();
  let cleanup;
  try {
    cleanup = await (await loadPlugin()).setup(fake.ctx);
    const prompts = await fake.drive({
      kind: "turn", session: "child", eventID: "event-leader", seq: 1, created: 1700000000000,
    });
    assert.deepEqual(prompts, [{
      kind: "synthetic",
      sessionID: "leader",
      text: "Run T-1 waits for the owner. Call adlc_next with action status and run T-1.",
      resume: true,
    }]);
  } finally {
    fake.stop();
    await cleanup?.();
    mock.mock.restore();
    syncBuiltinESMExports();
    await Promise.all(closed);
  }
});
