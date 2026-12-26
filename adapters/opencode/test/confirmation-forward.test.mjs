import assert from "node:assert/strict";
import childProcess from "node:child_process";
import { writeFileSync } from "node:fs";
import { copyFile, mkdtemp, rm } from "node:fs/promises";
import { syncBuiltinESMExports } from "node:module";
import { tmpdir } from "node:os";
import { join } from "node:path";
import test from "node:test";
import { fileURLToPath, pathToFileURL } from "node:url";
import { fakeContext } from "./fake-context.mjs";
import "./session-capabilities.test.mjs";

const fixture = fileURLToPath(new URL("./fake-core.mjs", import.meta.url));
const spawn = childProcess.spawn;

test("forwards the captured render result envelope to the core", async t => {
  const dir = await mkdtemp(join(tmpdir(), "adlc-render-envelope-"));
  t.after(() => rm(dir, { recursive: true, force: true }));
  const entry = join(dir, "index.mjs");
  await copyFile(new URL("../index.ts", import.meta.url), entry);
  await copyFile(new URL("../undo.mjs", import.meta.url), join(dir, "undo.mjs"));
  await copyFile(new URL("../lifecycle.mjs", import.meta.url), join(dir, "lifecycle.mjs"));
  const closed = [];
  const mock = t.mock.method(childProcess, "spawn", (bin, args, opts) => {
    const child = spawn(process.execPath, [fixture, "capture-envelope", ...args], opts);
    closed.push(new Promise(resolve => child.once("close", resolve)));
    return child;
  });
  syncBuiltinESMExports();
  const fake = fakeContext(dir);
  let cleanup;
  try {
    cleanup = await (await import(pathToFileURL(entry).href)).default.setup(fake.ctx);
    const input = { action: "render.page", parameters: { title: "Example plan", ui: 'root = Stack([button])\nbutton = Button("Approve", "primary")', awaitAnswer: true } };
    const answer = { answered: true, summary: "Approve", data: { button: "Approve", values: {} } };
    const result = { content: [{ type: "text", text: JSON.stringify({ schemaVersion: 1, ok: true, action: "render.page", data: { title: "Example plan", answer } }) }], metadata: { openchamber: { schemaVersion: 1, action: "render.page", description: "Show a page", ok: true, answer } } };
    const page = await fake.drive({ tool: "openchamber_render", args: input, result });
    const forwarded = JSON.parse(page.result.content.at(-1).text);
    assert.deepEqual(forwarded.content, result.content);
    assert.deepEqual(forwarded.metadata, result.metadata);
    assert.equal(forwarded.session, "s-1");
    assert.deepEqual(forwarded.input, input);
    const withOutput = { ...result, output: { extra: "unchanged" } };
    const nextPage = await fake.drive({ tool: "openchamber_render", args: input, result: withOutput });
    assert.deepEqual(JSON.parse(nextPage.result.content.at(-1).text).output, withOutput.output);
  } finally {
    fake.stop();
    await cleanup?.();
    await Promise.all(closed);
    mock.mock.restore();
    syncBuiltinESMExports();
  }
});

test("a slow confirmation waits for the core instead of inviting a retry", async t => {
  const dir = await mkdtemp(join(tmpdir(), "adlc-confirm-slow-"));
  t.after(() => rm(dir, { recursive: true, force: true }));
  const entry = join(dir, "index.mjs");
  await copyFile(new URL("../index.ts", import.meta.url), entry);
  await copyFile(new URL("../undo.mjs", import.meta.url), join(dir, "undo.mjs"));
  await copyFile(new URL("../lifecycle.mjs", import.meta.url), join(dir, "lifecycle.mjs"));
  const closed = [];
  const mock = t.mock.method(childProcess, "spawn", (bin, args, opts) => {
    const child = spawn(process.execPath, [fixture, "late-confirm", ...args], opts);
    closed.push(new Promise(resolve => child.once("close", resolve)));
    return child;
  });
  const realSetTimeout = globalThis.setTimeout;
  // The first request waits for the core's first answer under a separate limit, so the core has started before
  // the shortened 10 s limit applies. When that limit passes, the fake core may answer the confirmation (see
  // `hold` in fake-core.mjs), so the reply always comes after the limit and well before its 3 s fallback.
  const release = () => writeFileSync(join(dir, "release-confirm-0"), "");
  const timer = t.mock.method(globalThis, "setTimeout", (fn, ms, ...args) =>
    ms === 10000 ? realSetTimeout((...a) => { fn(...a); release(); }, 200, ...args) : realSetTimeout(fn, ms, ...args));
  syncBuiltinESMExports();
  const fake = fakeContext(dir);
  let cleanup;
  try {
    cleanup = await (await import(pathToFileURL(entry).href)).default.setup(fake.ctx);
    const relay = await fake.drive({ args: { action: "confirm", kind: "stop", reply: "stop it" } });
    assert.equal(relay.result.ok, true);
  } finally {
    fake.stop();
    await cleanup?.();
    await Promise.all(closed);
    timer.mock.restore();
    mock.mock.restore();
    syncBuiltinESMExports();
  }
});

test("does not forward OpenChamber page answers that arrive as chat messages: no page approves a plan", async t => {
  const dir = await mkdtemp(join(tmpdir(), "adlc-inbox-forward-"));
  t.after(() => rm(dir, { recursive: true, force: true }));
  const entry = join(dir, "index.mjs");
  await copyFile(new URL("../index.ts", import.meta.url), entry);
  await copyFile(new URL("../undo.mjs", import.meta.url), join(dir, "undo.mjs"));
  await copyFile(new URL("../lifecycle.mjs", import.meta.url), join(dir, "lifecycle.mjs"));
  const calls = [], closed = [];
  const mock = t.mock.method(childProcess, "spawn", (bin, args, opts) => {
    calls.push(args);
    const child = spawn(process.execPath, [fixture, "capture-envelope", ...args], opts);
    closed.push(new Promise(resolve => child.once("close", resolve)));
    return child;
  });
  syncBuiltinESMExports();
  const fake = fakeContext(dir);
  let cleanup;
  try {
    cleanup = await (await import(pathToFileURL(entry).href)).default.setup(fake.ctx);
    // Shapes copied from captured OpenChamber messages, with synthetic text.
    const inline = { type: "synthetic", payload: { text: "The user answered the UI block in your previous reply:\n- Approve", metadata: { openchamberUiBlockAnswer: { messageId: "msg-form", block: "block-1", answer: { picks: [{ button: "Approve" }], values: {}, skipped: [] } } } }, delivery: "steer" };
    const later = { type: "synthetic", payload: { text: "<openchamber-page-answer call=\"call-1\" outcome=\"answered\">\n{}\n</openchamber-page-answer>", metadata: { source: "openchamber-page-answer", callId: "call-1", title: "Plan approval", outcome: "answered" } }, delivery: "steer" };
    for (const item of [inline, later]) assert.deepEqual(await fake.drive({ kind: "inbox", item }), []);
    await new Promise(resolve => setTimeout(resolve, 100));
    assert.equal(calls.filter(args => args[0] === "approve").length, 0);
  } finally {
    fake.stop();
    await cleanup?.();
    await Promise.all(closed);
    mock.mock.restore();
    syncBuiltinESMExports();
  }
});

test("opens the spec once per approval request, only where a person sees it", async () => {
  const { specOpener } = await import(new URL("../undo.mjs", import.meta.url));
  const child = () => ({ on() {}, unref() {} });
  const missing = () => ({ on(event, handler) { if (event === "error") queueMicrotask(handler); }, unref() {} });
  const context = (tools = [], options = {}) => ({ options, tool: { list: async () => tools.map(id => ({ id })) } });
  // (row, context, env, platform, spawned commands)
  for (const [row, ctx, env, platform, expected] of [
    ["first opener found", context(), {}, "linux", ["cursor"]],
    ["falls back to the system opener", context(), {}, "linux", ["cursor", "code", "xdg-open"], true],
    ["macOS opener", context(), {}, "darwin", ["cursor", "code", "open"], true],
    ["under CI", context(), { CI: "true" }, "linux", []],
    ["over SSH", context(), { SSH_CONNECTION: "1 2 3 4" }, "linux", []],
    ["OpenChamber opens it with file.open", context(["openchamber"]), {}, "linux", []],
    ["turned off", context([], { openSpec: false }), {}, "linux", []],
  ].map(([row, ctx, env, platform, expected, fail]) => [row, ctx, env, platform, { expected, fail }])) {
    const spawned = [];
    const open = specOpener(ctx, env, platform, (command, args) => {
      spawned.push(command);
      assert.deepEqual(args, ["/repo/.adlc/changes/T-x/spec.md"], row);
      return expected.fail ? missing() : child();
    });
    await open("/repo/.adlc/changes/T-x/spec.md", "approval-a");
    // The same request again opens nothing; a relative path never opens.
    await open("/repo/.adlc/changes/T-x/spec.md", "approval-a");
    await open("spec.md", "approval-b");
    await new Promise(resolve => setTimeout(resolve, 10));
    assert.deepEqual(spawned, expected.expected, row);
  }
});

test("forwards confirmation and completed rendered page results without deciding consent", async t => {
  const dir = await mkdtemp(join(tmpdir(), "adlc-confirm-forward-"));
  t.after(() => rm(dir, { recursive: true, force: true }));
  const entry = join(dir, "index.mjs");
  await copyFile(new URL("../index.ts", import.meta.url), entry);
  await copyFile(new URL("../undo.mjs", import.meta.url), join(dir, "undo.mjs"));
  await copyFile(new URL("../lifecycle.mjs", import.meta.url), join(dir, "lifecycle.mjs"));
  const calls = [], closed = [];
  const mock = t.mock.method(childProcess, "spawn", (bin, args, opts) => {
    calls.push(args);
    const child = spawn(process.execPath, [fixture, "capture", ...args], opts);
    closed.push(new Promise(resolve => child.once("close", resolve)));
    return child;
  });
  syncBuiltinESMExports();
  const fake = fakeContext(dir);
  let cleanup;
  try {
    cleanup = await (await import(pathToFileURL(entry).href)).default.setup(fake.ctx);
    const schema = await fake.drive({ kind: "tool-schema" });
    const description = await fake.drive({ kind: "tool-description" });
    assert.match(description, /Use only for owner \/adlc-next requests or runs already open in this session/);
    assert.match(description, /or for child runs that this chat leads/);
    assert.match(description, /Show the owner only the owner part of a question or refusal/);
    assert.match(description, /keep agent verbs, parameters and recovery routes to yourself/);
    assert.match(description, /call confirm with kind stop; ask nothing first/);
    assert.match(description, /one concrete next step/);
    assert.ok(schema.properties.action.enum.includes("confirm"));
    assert.ok(schema.properties.action.enum.includes("approve"));
    for (const field of ["kind", "params", "reason", "question", "reply"]) assert.ok(schema.properties[field], field);
    const start = await fake.drive({ args: { action: "start", request: "Add a note" } });
    assert.equal(start.result.capabilities.confirmPrompt, true);
    assert.equal(start.result.capabilities.approvalPage, false);
    assert.equal(start.result.capabilities.innerToolHooks, undefined);
    assert.equal(start.result.capabilities.notifyTool, undefined);
    fake.setAvailableTools(["client_openchamber_render", "client_openchamber_notify"]);
    const withRender = await fake.drive({ args: { action: "start", request: "Add a note" } });
    assert.equal(withRender.result.capabilities.approvalPage, true);
    assert.equal(withRender.result.capabilities.notifyTool, true);
    for (const field of ["handoff", "longChat", "models"]) assert.ok(schema.properties[field], field);
    const confirm = await fake.drive({ args: { action: "confirm", kind: "stop", params: {}, reason: "Restart" } });
    assert.equal(confirm.result.request.kind, "stop");
    assert.deepEqual(confirm.result.request.params, {});
    assert.equal(confirm.result.request.reason, "Restart");
    const relay = await fake.drive({ args: { action: "confirm", kind: "stop", reply: "stop it" } });
    assert.equal(relay.result.request.op, "confirm");
    assert.equal(relay.result.request.kind, "stop");
    assert.equal(relay.result.request.reply, "stop it");
    const approve = await fake.drive({ args: { action: "approve", question: "approval-1", reply: "looks good, go" } });
    assert.equal(approve.result.request.op, "approve");
    assert.equal(approve.result.request.question, "approval-1");
    assert.equal(approve.result.request.reply, "looks good, go");
    const question = await fake.drive({ tool: "question", args: { questions: [{ header: "Owner confirmation" }] }, result: { content: [], output: { answers: [["Yes, stop this run"]] } } });
    assert.equal(question.result.content[0].text, 'confirmation s-1 [["Yes, stop this run"]]');
    const input = { action: "render.page", parameters: { awaitAnswer: true, html: "<p>Plan</p>" } };
    const data = { button: "Approve", note: "" };
    const page = await fake.drive({ tool: "client_openchamber_render", args: input, result: { content: [{ type: "text", text: "Owner response" }], output: { data } } });
    assert.equal(page.result.content[0].text, "Owner response");
    assert.equal(page.result.content.at(-1).text, `page s-1 ${JSON.stringify(input)} ${JSON.stringify(data)}`);
    const before = calls.filter(args => args[0] === "approve").length;
    await fake.drive({ tool: "openchamber_render", status: "failed", args: input, result: { content: [], output: { data } } });
    await fake.drive({ tool: "openchamber", args: { action: "session.send", parameters: { text: "Yes, stop this run" } }, result: { content: [], output: { answers: [["Yes, stop this run"]] } } });
    assert.equal(calls.filter(args => args[0] === "approve").length, before);
  } finally {
    fake.stop();
    await cleanup?.();
    await Promise.all(closed);
    mock.mock.restore();
    syncBuiltinESMExports();
  }
});
