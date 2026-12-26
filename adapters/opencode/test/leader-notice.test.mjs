import assert from "node:assert/strict";
import childProcess from "node:child_process";
import { syncBuiltinESMExports } from "node:module";
import { fileURLToPath } from "node:url";
import test from "node:test";
import { fakeContext } from "./fake-context.mjs";
import { loadPlugin } from "./load-plugin.mjs";

const fixture = fileURLToPath(new URL("./fake-core.mjs", import.meta.url));
const spawn = childProcess.spawn;
const WAKE = "Run T-1 waits for the owner. Call adlc_next with action status and run T-1 to show the owner's prompt.";

async function withLeaderNotice(t, options, run) {
  const fake = fakeContext(process.cwd(), options), closed = [], requests = [];
  if (options?.promptFails) fake.ctx.session.prompt = async () => { throw new Error("queued prompt failed"); };
  const mock = t.mock.method(childProcess, "spawn", (_bin, args, opts) => {
    assert.deepEqual(args, ["serve"]);
    const child = spawn(process.execPath, [fixture, "leader-notice", ...args], opts);
    const write = child.stdin.write.bind(child.stdin);
    child.stdin.write = (chunk, ...rest) => {
      for (const line of String(chunk).split("\n").filter(Boolean)) {
        try { requests.push(JSON.parse(line)); } catch { /* Not a request line. */ }
      }
      return write(chunk, ...rest);
    };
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
    await run({ prompts, requests, fake });
  } finally {
    fake.stop();
    await cleanup?.();
    mock.mock.restore();
    syncBuiltinESMExports();
    await Promise.all(closed);
  }
}

function assertReport(requests, delivered) {
  const report = requests.find(request => request.op === "leader-notice");
  assert.ok(report, `no leader-notice report in ${JSON.stringify(requests)}`);
  assert.equal(report.session, "child");
  assert.equal(typeof report.wait, "string");
  assert.ok(report.wait.length > 0, `the wait key is empty: ${JSON.stringify(report)}`);
  assert.equal(report.delivered, delivered);
  assert.equal(report.harness, "opencode");
}

test("posts a waiting child's leader notice to the leader chat and reports delivery", { timeout: 30000 }, async t => {
  await withLeaderNotice(t, {}, async ({ prompts, requests }) => {
    assert.deepEqual(prompts, [{
      kind: "synthetic",
      sessionID: "leader",
      text: WAKE,
      resume: true,
    }]);
    assertReport(requests, true);
  });
});

test("reports a delivered wake when the synthetic message fails and the queued prompt works", { timeout: 30000 }, async t => {
  await withLeaderNotice(t, { syntheticFails: true }, async ({ prompts, requests }) => {
    assert.deepEqual(prompts, [{
      kind: "prompt",
      sessionID: "leader",
      text: WAKE,
      delivery: "queue",
    }]);
    assertReport(requests, true);
  });
});

test("reports a failed wake when both delivery routes fail", { timeout: 30000 }, async t => {
  await withLeaderNotice(t, { syntheticFails: true, promptFails: true }, async ({ prompts, requests }) => {
    assert.deepEqual(prompts, []);
    assertReport(requests, false);
  });
});
