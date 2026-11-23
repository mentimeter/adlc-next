import assert from "node:assert/strict";
import childProcess from "node:child_process";
import { EventEmitter } from "node:events";
import { readFile } from "node:fs/promises";
import { syncBuiltinESMExports } from "node:module";
import { join } from "node:path";
import { createInterface } from "node:readline";
import { PassThrough, Writable } from "node:stream";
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
        else {
          if (seen.has(r.turnId)) reply.duplicate = true;
          else seen.add(r.turnId);
          Object.assign(reply, { wakeAfterMs: 5000, wakeId: r.turnId, wakeGeneration: 0 });
        }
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
    const original = timer;
    assert.deepEqual(await fake.drive(event), []);
    assert.equal(replies[1].duplicate, true);
    assert.equal(original.cancelled, true, "the old timer must stop while the core checks the event");
    assert.notEqual(timer, original);
    assert.equal(timer.cancelled, false, "the duplicate must restore the shared wake");
    const delivered = new Promise(resolve => {
      const synthetic = fake.ctx.session.synthetic;
      fake.ctx.session.synthetic = async input => { await synthetic(input); resolve(input); };
    });
    timer.fire();
    assert.deepEqual(await delivered, { sessionID: "s-1", text: "Scheduled wake", resume: true });
    assert.deepEqual(requests.map(({ session, turnId, wake }) => ({ session, turnId, wake })), [
      { session: "s-1", turnId: "event-a", wake: false },
      { session: "s-1", turnId: "event-a", wake: false },
      { session: "s-1", turnId: "event-a", wake: true },
    ]);
    assert.equal(requests[2].wakeGeneration, 0);
  } finally {
    await close();
  }
});

test("a duplicate reporter survives failover and pauses its wake during a new turn", { timeout: 30000 }, async t => {
  const fakes = Array.from({ length: 2 }, () => fakeContext(process.cwd()));
  const children = [], timers = [], cleanups = [];
  const nativeSetTimeout = globalThis.setTimeout, nativeClearTimeout = globalThis.clearTimeout;
  const timeoutMock = t.mock.method(globalThis, "setTimeout", (fn, ms, ...args) => {
    if (ms !== 5000) return nativeSetTimeout(fn, ms, ...args);
    const timer = { cancelled: false, fired: false, fire() {
      if (!this.cancelled && !this.fired) { this.fired = true; fn(...args); }
    } };
    timers.push(timer);
    return timer;
  });
  const clearMock = t.mock.method(globalThis, "clearTimeout", handle => {
    if (timers.includes(handle)) handle.cancelled = true;
    else nativeClearTimeout(handle);
  });
  const spawnMock = t.mock.method(childProcess, "spawn", (_bin, args) => {
    assert.deepEqual(args, ["serve"]);
    const child = new EventEmitter(), requests = [], waiting = [];
    child.stdout = new PassThrough();
    child.stdin = new Writable({ write(chunk, _encoding, done) {
      const request = JSON.parse(chunk.toString());
      requests.push(request);
      waiting.shift()?.(request);
      done();
    } });
    child.kill = () => { child.emit("exit", 0); child.stdout.end(); child.stdin.end(); };
    children.push({ child, requests, nextRequest: () => new Promise(resolve => waiting.push(resolve)),
      reply: reply => child.stdout.write(`${JSON.stringify(reply)}\n`) });
    process.nextTick(() => child.emit("spawn"));
    return child;
  });
  syncBuiltinESMExports();
  const close = () => {
    for (const fake of fakes) fake.stop();
    for (const cleanup of cleanups) cleanup?.();
    spawnMock.mock.restore();
    clearMock.mock.restore();
    timeoutMock.mock.restore();
    syncBuiltinESMExports();
  };
  t.after(close);
  const source = await readFile(new URL("../index.ts", import.meta.url), "utf8");
  const plugin = (await import(`data:text/javascript;base64,${Buffer.from(source).toString("base64")}`)).default;
  for (const fake of fakes) cleanups.push(await plugin.setup(fake.ctx));
  const event = { kind: "turn", session: "s-1", eventID: "event-a" };
  for (const [index, fake] of fakes.entries()) {
    const core = children[index], request = core.nextRequest(), handled = fake.drive(event);
    const turn = await request;
    assert.equal(turn.turnId, "event-a");
    core.reply({ id: turn.id, ok: true, nudge: null, duplicate: index === 1,
      wakeAfterMs: 5000, wakeId: "event-a", wakeGeneration: 7 });
    assert.deepEqual(await handled, []);
  }
  assert.equal(timers.length, 2, "both replies must schedule a wake");
  cleanups[0]();
  assert.equal(timers[0].cancelled, true);
  assert.equal(timers[1].cancelled, false, "stopping the first plugin must not cancel the duplicate's wake");
  const core = children[1], fake = fakes[1];
  const delivered = new Promise(resolve => {
    const synthetic = fake.ctx.session.synthetic;
    fake.ctx.session.synthetic = async input => { await synthetic(input); resolve(input); };
  });
  const firstWake = core.nextRequest();
  timers[1].fire();
  const wake = await firstWake;
  assert.deepEqual({ session: wake.session, turnId: wake.turnId, wake: wake.wake, wakeGeneration: wake.wakeGeneration },
    { session: "s-1", turnId: "event-a", wake: true, wakeGeneration: 7 });
  core.reply({ id: wake.id, ok: true, nudge: "Scheduled wake", wakeAfterMs: 5000, wakeId: "event-a", wakeGeneration: 8 });
  assert.deepEqual(await delivered, { sessionID: "s-1", text: "Scheduled wake", resume: true });
  assert.deepEqual(await fake.drive({ kind: "prompts" }), [
    { kind: "synthetic", sessionID: "s-1", text: "Scheduled wake", resume: true },
  ]);
  assert.equal(children[0].requests.length, 1, "the stopped plugin must not report the wake");
  assert.equal(timers.length, 3);
  const previous = timers[2], nextTurn = core.nextRequest();
  const handled = fake.drive({ kind: "turn", session: "s-1", eventID: "event-b" });
  const turn = await nextTurn;
  assert.deepEqual({ turnId: turn.turnId, wake: turn.wake }, { turnId: "event-b", wake: false });
  assert.equal(previous.cancelled, true, "the previous wake must be cancelled before the new reply");
  previous.fire();
  await Promise.resolve();
  assert.equal(core.requests.length, 3, "the old wake must not fire while the new reply is blocked");
  core.reply({ id: turn.id, ok: true, nudge: null, wakeAfterMs: 5000, wakeId: "event-b", wakeGeneration: 0 });
  assert.deepEqual(await handled, []);
  assert.equal(timers.length, 4);
  const replacement = core.nextRequest();
  timers[3].fire();
  const newWake = await replacement;
  assert.deepEqual({ session: newWake.session, turnId: newWake.turnId, wake: newWake.wake, wakeGeneration: newWake.wakeGeneration },
    { session: "s-1", turnId: "event-b", wake: true, wakeGeneration: 0 });
  core.reply({ id: newWake.id, ok: true, nudge: null });
});

test("a refused scheduled wake retries the same identity and generation", { timeout: 30000 }, async t => {
  const fake = fakeContext(process.cwd()), timers = [], requests = [], waiting = [];
  const nativeSetTimeout = globalThis.setTimeout, nativeClearTimeout = globalThis.clearTimeout;
  let retryScheduled, child, cleanup;
  const retry = new Promise(resolve => { retryScheduled = resolve; });
  const timeoutMock = t.mock.method(globalThis, "setTimeout", (fn, ms, ...args) => {
    if (ms !== 5000) return nativeSetTimeout(fn, ms, ...args);
    const timer = { cancelled: false, fired: false, fire() {
      if (!this.cancelled && !this.fired) { this.fired = true; fn(...args); }
    } };
    timers.push(timer);
    if (timers.length === 2) retryScheduled(timer);
    return timer;
  });
  const clearMock = t.mock.method(globalThis, "clearTimeout", handle => {
    if (timers.includes(handle)) handle.cancelled = true;
    else nativeClearTimeout(handle);
  });
  const spawnMock = t.mock.method(childProcess, "spawn", (_bin, args) => {
    assert.deepEqual(args, ["serve"]);
    child = new EventEmitter();
    child.stdout = new PassThrough();
    child.stdin = new Writable({ write(chunk, _encoding, done) {
      const request = JSON.parse(chunk.toString());
      requests.push(request);
      waiting.shift()?.(request);
      done();
    } });
    child.kill = () => { child.emit("exit", 0); child.stdout.end(); child.stdin.end(); };
    process.nextTick(() => child.emit("spawn"));
    return child;
  });
  syncBuiltinESMExports();
  t.after(() => {
    fake.stop();
    cleanup?.();
    spawnMock.mock.restore();
    clearMock.mock.restore();
    timeoutMock.mock.restore();
    syncBuiltinESMExports();
  });
  const nextRequest = () => new Promise(resolve => waiting.push(resolve));
  const reply = value => child.stdout.write(`${JSON.stringify(value)}\n`);
  const source = await readFile(new URL("../index.ts", import.meta.url), "utf8");
  const plugin = (await import(`data:text/javascript;base64,${Buffer.from(source).toString("base64")}`)).default;
  cleanup = await plugin.setup(fake.ctx);
  const turnRequest = nextRequest();
  const handled = fake.drive({ kind: "turn", session: "s-1", eventID: "event-a" });
  const turn = await turnRequest;
  assert.deepEqual({ op: turn.op, session: turn.session, turnId: turn.turnId, wake: turn.wake },
    { op: "turn-ended", session: "s-1", turnId: "event-a", wake: false });
  reply({ id: turn.id, ok: true, nudge: null, wakeAfterMs: 5000, wakeId: "event-a", wakeGeneration: 0 });
  assert.deepEqual(await handled, []);
  assert.equal(timers.length, 1);

  const firstRequest = nextRequest();
  timers[0].fire();
  const first = await firstRequest;
  const wakeIdentity = ({ op, session, turnId, wake, wakeGeneration }) => ({ op, session, turnId, wake, wakeGeneration });
  assert.deepEqual(wakeIdentity(first),
    { op: "turn-ended", session: "s-1", turnId: "event-a", wake: true, wakeGeneration: 0 });
  reply({ id: first.id, ok: false, refusal: { code: "state-io" },
    wakeAfterMs: 5000, wakeId: "event-a", wakeGeneration: 0 });
  const retryTimer = await retry;
  assert.deepEqual(await fake.drive({ kind: "prompts" }), [], "the refusal must not deliver a nudge");
  assert.equal(requests.length, 2, "the retry must wait for its timer");

  const delivered = new Promise(resolve => {
    const synthetic = fake.ctx.session.synthetic;
    fake.ctx.session.synthetic = async input => { await synthetic(input); resolve(input); };
  });
  const retryRequest = nextRequest();
  retryTimer.fire();
  const second = await retryRequest;
  assert.deepEqual(wakeIdentity(second), wakeIdentity(first));
  reply({ id: second.id, ok: true, nudge: "Scheduled wake" });
  assert.deepEqual(await delivered, { sessionID: "s-1", text: "Scheduled wake", resume: true });
  assert.deepEqual(await fake.drive({ kind: "prompts" }), [
    { kind: "synthetic", sessionID: "s-1", text: "Scheduled wake", resume: true },
  ]);
  assert.equal(requests.length, 3);
  assert.equal(timers.length, 2, "a successful reply without a wake must not schedule another timer");
});
