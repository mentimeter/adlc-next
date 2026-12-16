import assert from "node:assert/strict";
import childProcess from "node:child_process";
import { copyFile, mkdir, mkdtemp, rm } from "node:fs/promises";
import { syncBuiltinESMExports } from "node:module";
import { tmpdir } from "node:os";
import { join } from "node:path";
import test from "node:test";
import { fileURLToPath, pathToFileURL } from "node:url";
import { fakeContext } from "./fake-context.mjs";

const fixture = fileURLToPath(new URL("./fake-core.mjs", import.meta.url));
const spawn = childProcess.spawn;

test("keeps serve nonces out of agent-visible results and forwards the last 64 on stdin across sessions", async t => {
  const dir = await mkdtemp(join(tmpdir(), "adlc-nonce-forward-"));
  t.after(() => rm(dir, { recursive: true, force: true }));
  const entry = join(dir, "index.mjs");
  await copyFile(new URL("../index.ts", import.meta.url), entry);
  await copyFile(new URL("../undo.mjs", import.meta.url), join(dir, "undo.mjs"));
  await copyFile(new URL("../lifecycle.mjs", import.meta.url), join(dir, "lifecycle.mjs"));
  const closed = [], calls = [];
  const mock = t.mock.method(childProcess, "spawn", (bin, args, opts) => {
    calls.push({ args, env: opts.env });
    const child = spawn(process.execPath, [fixture, "forward-test", ...args], opts);
    closed.push(new Promise(resolve => child.once("close", resolve)));
    return child;
  });
  syncBuiltinESMExports();
  const fake = fakeContext(dir);
  let cleanup;
  try {
    cleanup = await (await import(pathToFileURL(entry).href)).default.setup(fake.ctx);
    const expected = [];
    for (let i = 0; i < 65; i++) {
      const reply = await fake.drive({ session: "child", args: { action: i % 2 ? "confirm" : "next" } });
      assert.equal(Object.hasOwn(reply.result, "forward"), false, JSON.stringify(reply.result));
      expected.push(`forward-${reply.result.id}`);
    }
    const result = await fake.drive({ session: "parent", tool: "question", args: { questions: [{ header: "Plan approval" }] }, result: { content: [], output: { answers: [["Approve"]] } } });
    assert.deepEqual(JSON.parse(result.result.content[0].text), expected.slice(-64));
    const approval = calls.find(call => call.args[0] === "approve");
    assert.deepEqual(approval.args, ["approve", "--chat"]);
    assert.equal(approval.env, undefined);
  } finally {
    fake.stop();
    await cleanup?.();
    await Promise.all(closed);
    mock.mock.restore();
    syncBuiltinESMExports();
  }
});

test("forwards only the nonces issued before the prompt opened", async t => {
  const dir = await mkdtemp(join(tmpdir(), "adlc-nonce-snapshot-"));
  t.after(() => rm(dir, { recursive: true, force: true }));
  const entry = join(dir, "index.mjs");
  await copyFile(new URL("../index.ts", import.meta.url), entry);
  await copyFile(new URL("../undo.mjs", import.meta.url), join(dir, "undo.mjs"));
  await copyFile(new URL("../lifecycle.mjs", import.meta.url), join(dir, "lifecycle.mjs"));
  const closed = [];
  const mock = t.mock.method(childProcess, "spawn", (bin, args, opts) => {
    const child = spawn(process.execPath, [fixture, "forward-test", ...args], opts);
    closed.push(new Promise(resolve => child.once("close", resolve)));
    return child;
  });
  syncBuiltinESMExports();
  const fake = fakeContext(dir);
  let cleanup;
  try {
    cleanup = await (await import(pathToFileURL(entry).href)).default.setup(fake.ctx);
    const first = await fake.drive({ args: { action: "next" } });
    // A reply that arrives while the prompt is open is newer than the prompt: its nonce stays out.
    const result = await fake.drive({
      kind: "while-open",
      open: { tool: "question", args: { questions: [{ header: "Plan approval" }] }, result: { content: [], output: { answers: [["Approve"]] } } },
      during: { args: { action: "next" } },
    });
    assert.deepEqual(JSON.parse(result.result.content[0].text), [`forward-${first.result.id}`]);
  } finally {
    fake.stop();
    await cleanup?.();
    await Promise.all(closed);
    mock.mock.restore();
    syncBuiltinESMExports();
  }
});

test("keeps the forward nonce of a start reply that arrives after the time limit", async t => {
  const dir = await mkdtemp(join(tmpdir(), "adlc-nonce-late-start-"));
  t.after(() => rm(dir, { recursive: true, force: true }));
  const entry = join(dir, "index.mjs");
  await copyFile(new URL("../index.ts", import.meta.url), entry);
  await copyFile(new URL("../undo.mjs", import.meta.url), join(dir, "undo.mjs"));
  await copyFile(new URL("../lifecycle.mjs", import.meta.url), join(dir, "lifecycle.mjs"));
  const closed = [];
  const mock = t.mock.method(childProcess, "spawn", (bin, args, opts) => {
    const child = spawn(process.execPath, [fixture, "late-start-forward", ...args], opts);
    closed.push(new Promise(resolve => child.once("close", resolve)));
    return child;
  });
  // The 10 s reply limit becomes 50 ms, so the start reply (250 ms) is late.
  const realSetTimeout = globalThis.setTimeout;
  t.mock.method(globalThis, "setTimeout", (fn, ms, ...args) => realSetTimeout(fn, ms === 10000 ? 50 : ms, ...args));
  syncBuiltinESMExports();
  const fake = fakeContext(dir);
  let cleanup;
  try {
    cleanup = await (await import(pathToFileURL(entry).href)).default.setup(fake.ctx);
    await fake.drive({ session: "s-1", args: { action: "start", request: "Add a note" } }).catch(() => {});
    await new Promise(resolve => realSetTimeout(resolve, 600));
    const result = await fake.drive({ session: "s-1", tool: "question", args: { questions: [{ header: "Plan approval" }] }, result: { content: [], output: { answers: [["Approve"]] } } });
    const nonces = JSON.parse(result.result.content[0].text);
    assert.equal(nonces.length, 1, JSON.stringify(nonces));
    assert.match(nonces[0], /^forward-\d+$/);
  } finally {
    fake.stop();
    await cleanup?.();
    await Promise.all(closed);
    mock.mock.restore();
    syncBuiltinESMExports();
  }
});

test("forwards the nonce of a prompt that an earlier plugin copy opened", async t => {
  const dir = await mkdtemp(join(tmpdir(), "adlc-nonce-reload-"));
  t.after(() => rm(dir, { recursive: true, force: true }));
  const closed = [];
  const mock = t.mock.method(childProcess, "spawn", (bin, args, opts) => {
    const child = spawn(process.execPath, [fixture, "forward-test", ...args], opts);
    closed.push(new Promise(resolve => child.once("close", resolve)));
    return child;
  });
  syncBuiltinESMExports();
  // Each copy is a separate module instance of the plugin on one location, as after a config reload.
  const load = async name => {
    const copy = join(dir, name);
    await mkdir(copy);
    await copyFile(new URL("../index.ts", import.meta.url), join(copy, "index.mjs"));
    await copyFile(new URL("../undo.mjs", import.meta.url), join(copy, "undo.mjs"));
    await copyFile(new URL("../lifecycle.mjs", import.meta.url), join(copy, "lifecycle.mjs"));
    const fake = fakeContext(dir), hooks = {};
    const hook = fake.ctx.tool.hook;
    fake.ctx.tool.hook = (name, callback) => { hooks[name] = callback; return hook(name, callback); };
    const cleanup = await (await import(pathToFileURL(join(copy, "index.mjs")).href)).default.setup(fake.ctx);
    return { fake, hooks, cleanup };
  };
  let first, second;
  try {
    first = await load("one");
    const reply = await first.fake.drive({ args: { action: "next" } });
    const prompt = { id: "prompt-1", tool: "question", sessionID: "s-1", input: { questions: [{ header: "Plan approval" }] } };
    await first.hooks["execute.before"](prompt);
    await first.cleanup();
    second = await load("two");
    const result = { content: [], output: { answers: [["Approve"]] } };
    await second.hooks["execute.after"]({ ...prompt, status: "completed", result });
    assert.deepEqual(JSON.parse(result.content[0].text), [`forward-${reply.result.id}`]);
  } finally {
    first?.fake.stop();
    second?.fake.stop();
    await second?.cleanup();
    await Promise.all(closed);
    mock.mock.restore();
    syncBuiltinESMExports();
  }
});
