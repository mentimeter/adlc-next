import assert from "node:assert/strict";
import childProcess from "node:child_process";
import { readFile } from "node:fs/promises";
import { syncBuiltinESMExports } from "node:module";
import { join } from "node:path";
import { createInterface } from "node:readline";
import test from "node:test";
import { fakeContext } from "./fake-context.mjs";

const spawn = childProcess.spawn;

test("separate plugins deliver one nudge per shared turn event", { timeout: 30000 }, async t => {
  const repo = process.cwd(), bin = process.env.ADLC_NEXT_BIN;
  assert.ok(bin, "ADLC_NEXT_BIN must name the core binary");
  const children = [];
  const mock = t.mock.method(childProcess, "spawn", (program, args, opts) => {
    assert.equal(program, bin);
    assert.deepEqual(args, ["serve"]);
    const child = spawn(program, args, opts), requests = [];
    const write = child.stdin.write;
    child.stdin.write = function(chunk, ...rest) {
      requests.push(JSON.parse(chunk.toString()));
      return write.call(this, chunk, ...rest);
    };
    children.push({ child, requests, closed: new Promise(resolve => child.once("close", resolve)) });
    return child;
  });
  syncBuiltinESMExports();
  const fakes = Array.from({ length: 3 }, () => fakeContext(repo)), cleanups = [];
  let closing;
  const close = () => closing ??= (async () => {
    for (const fake of fakes) fake.stop();
    for (const cleanup of cleanups) await cleanup?.();
    await Promise.all(children.map(({ closed }) => closed));
    mock.mock.restore();
    syncBuiltinESMExports();
  })();
  t.after(close);
  try {
    const source = await readFile(new URL("../index.ts", import.meta.url), "utf8");
    const plugin = (await import(`data:text/javascript;base64,${Buffer.from(source).toString("base64")}`)).default;
    for (const fake of fakes) cleanups.push(await plugin.setup(fake.ctx));
    // A round trip through each child is a readiness barrier, not just a spawn event.
    const ready = await Promise.all(fakes.map(fake => fake.drive({ args: { action: "status" } })));
    assert.ok(ready.every(reply => reply.decision === "allow"), JSON.stringify(ready));
    assert.equal(children.length, fakes.length);
    assert.equal(new Set(children.map(({ child }) => child.pid)).size, fakes.length);
    const started = await fakes[0].drive({ args: { action: "start", request: "Synthetic change" } });
    assert.equal(started.result.ok, true, JSON.stringify(started));
    assert.equal(started.result.step, "plan");
    const statePath = join(repo, ".git", "adlc-next", "runs", started.result.run, "state.json");
    const broadcast = async (eventID, seq) => {
      const action = { kind: "turn", session: "s-1", eventID, seq, created: 1700000000000 + seq };
      // drive resolves only after the adapter handles the event and requests the next one.
      return (await Promise.all(fakes.map(fake => fake.drive(action)))).flat();
    };
    const count = async () => JSON.parse(await readFile(statePath, "utf8")).nudges.plan;
    const assertNudge = prompts => {
      assert.equal(prompts.length, 1, JSON.stringify(prompts));
      assert.equal(prompts[0].kind, "synthetic");
      assert.equal(prompts[0].sessionID, "s-1");
      assert.equal(prompts[0].resume, true);
      assert.match(prompts[0].text, /`plan`/);
    };
    assertNudge(await broadcast("event-a", 1));
    assert.equal(await count(), 1);
    assertNudge(await broadcast("event-b", 2));
    assert.equal(await count(), 2);
    assert.deepEqual(await broadcast("event-a", 1), []);
    assert.equal(await count(), 2);
    for (const { requests } of children) {
      const turns = requests.filter(request => request.op === "turn-ended");
      assert.deepEqual(turns.map(({ session, turnId, wake }) => ({ session, turnId, wake })), [
        { session: "s-1", turnId: "event-a", wake: false },
        { session: "s-1", turnId: "event-b", wake: false },
        { session: "s-1", turnId: "event-a", wake: false },
      ]);
    }
  } finally {
    await close();
  }
});

test("a duplicate event does not cancel the scheduled wake", { timeout: 30000 }, async t => {
  const fake = fakeContext(process.cwd()), requests = [], replies = [];
  const nativeSetTimeout = globalThis.setTimeout, nativeClearTimeout = globalThis.clearTimeout;
  let timer, child, closed, cleanup, closing;
  const timeoutMock = t.mock.method(globalThis, "setTimeout", (fn, ms, ...args) => {
    if (ms !== 5000) return nativeSetTimeout(fn, ms, ...args);
    timer = { fire: () => fn(...args), cancelled: false };
    return timer;
  });
  const clearMock = t.mock.method(globalThis, "clearTimeout", handle => {
    if (handle === timer && timer) timer.cancelled = true;
    else nativeClearTimeout(handle);
  });
  const spawnMock = t.mock.method(childProcess, "spawn", (_bin, args, opts) => {
    assert.deepEqual(args, ["serve"]);
    const script = `
      import { createInterface } from "node:readline";
      const seen = new Set();
      for await (const line of createInterface({ input: process.stdin })) {
        const r = JSON.parse(line), reply = { id: r.id, ok: true, nudge: null };
        if (r.wake) reply.nudge = "Scheduled wake";
        else if (seen.has(r.turnId)) reply.duplicate = true;
        else { seen.add(r.turnId); reply.wakeAfterMs = 5000; }
        console.log(JSON.stringify(reply));
      }
    `;
    child = spawn(process.execPath, ["--input-type=module", "-e", script], opts);
    closed = new Promise(resolve => child.once("close", resolve));
    const write = child.stdin.write;
    child.stdin.write = function(chunk, ...rest) {
      requests.push(JSON.parse(chunk.toString()));
      return write.call(this, chunk, ...rest);
    };
    createInterface({ input: child.stdout }).on("line", line => replies.push(JSON.parse(line)));
    return child;
  });
  syncBuiltinESMExports();
  const close = () => closing ??= (async () => {
    fake.stop();
    await cleanup?.();
    await closed;
    spawnMock.mock.restore();
    clearMock.mock.restore();
    timeoutMock.mock.restore();
    syncBuiltinESMExports();
  })();
  t.after(close);
  try {
    const source = await readFile(new URL("../index.ts", import.meta.url), "utf8");
    const plugin = (await import(`data:text/javascript;base64,${Buffer.from(source).toString("base64")}`)).default;
    cleanup = await plugin.setup(fake.ctx);
    const event = { kind: "turn", session: "s-1", eventID: "event-a", seq: 1, created: 1700000000001 };
    assert.deepEqual(await fake.drive(event), []);
    assert.ok(timer, "the first reply must schedule a wake");
    assert.deepEqual(await fake.drive(event), []);
    assert.equal(replies[1].duplicate, true);
    assert.equal(timer.cancelled, false, "the duplicate must not cancel the existing wake");
    const delivered = new Promise(resolve => {
      const synthetic = fake.ctx.session.synthetic;
      fake.ctx.session.synthetic = async input => { await synthetic(input); resolve(input); };
    });
    timer.fire();
    assert.deepEqual(await delivered, { sessionID: "s-1", text: "Scheduled wake", resume: true });
    assert.deepEqual(requests.map(({ session, turnId, wake }) => ({ session, turnId, wake })), [
      { session: "s-1", turnId: "event-a", wake: false },
      { session: "s-1", turnId: "event-a", wake: false },
      { session: "s-1", turnId: undefined, wake: true },
    ]);
  } finally {
    await close();
  }
});
