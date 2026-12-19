import assert from "node:assert/strict";
import childProcess from "node:child_process";
import { copyFile, mkdtemp, rm } from "node:fs/promises";
import { syncBuiltinESMExports } from "node:module";
import { tmpdir } from "node:os";
import { join } from "node:path";
import test from "node:test";
import { fileURLToPath, pathToFileURL } from "node:url";
import { fakeContext } from "./fake-context.mjs";

const fixture = fileURLToPath(new URL("./fake-core.mjs", import.meta.url));
const spawn = childProcess.spawn;

test("forwards provider base without credentials, query or fragment", async t => {
  const dir = await mkdtemp(join(tmpdir(), "adlc-model-base-"));
  t.after(() => rm(dir, { recursive: true, force: true }));
  const entry = join(dir, "index.mjs");
  await copyFile(new URL("../index.ts", import.meta.url), entry);
  await copyFile(new URL("../undo.mjs", import.meta.url), join(dir, "undo.mjs"));
  await copyFile(new URL("../lifecycle.mjs", import.meta.url), join(dir, "lifecycle.mjs"));
  const requests = [], closed = [];
  const mock = t.mock.method(childProcess, "spawn", (_bin, args, opts) => {
    const child = spawn(process.execPath, [fixture, "capture", ...args], opts);
    const write = child.stdin.write.bind(child.stdin);
    child.stdin.write = (chunk, ...rest) => { requests.push(JSON.parse(chunk)); return write(chunk, ...rest); };
    closed.push(new Promise(resolve => child.once("close", resolve)));
    return child;
  });
  syncBuiltinESMExports();
  const fake = fakeContext(dir, { sessionModel: { providerID: "bridge" }, config: { modelProvider: "other" } });
  let cleanup;
  try {
    cleanup = await (await import(pathToFileURL(entry).href)).default.setup(fake.ctx);
    const expected = { modelProvider: "bridge", modelNaming: "provider-prefix", agents: ["general"], defaultAgent: "general" };
    await fake.drive({ args: { action: "start", request: "Synthetic change" } });
    assert.deepEqual(requests.at(-1).harness, expected);
    const seen = [];
    const userinfo = ["user", "pass"].join(":");
    fake.ctx.provider = { get: async input => { seen.push(input); return { settings: { baseURL: `https://${userinfo}@example.test/v1?query=1#fragment` } }; } };
    await fake.drive({ args: { action: "next" } });
    assert.deepEqual(seen, [{ providerID: "bridge" }]);
    assert.deepEqual(requests.at(-1).harness, { ...expected, modelBaseURL: "https://example.test/v1" });
    for (const value of [undefined, 42, "not a URL"]) {
      fake.ctx.provider.get = async () => ({ settings: { baseURL: value } });
      await fake.drive({ args: { action: "next" } });
      assert.deepEqual(requests.at(-1).harness, expected);
    }
    // The provider's family/name model ids go in the report; other keys stay out.
    for (const [models, listed] of [
      [{ "acme/big": {}, "small": {}, "globex/x y": {} }, ["acme/big"]],
      [{ "small": {} }, undefined],
      [undefined, undefined],
    ]) {
      fake.ctx.provider.get = async () => ({ models });
      await fake.drive({ args: { action: "next" } });
      assert.deepEqual(requests.at(-1).harness, listed ? { ...expected, models: listed } : expected);
    }
    fake.ctx.provider.get = async () => { throw new Error("unavailable"); };
    await fake.drive({ args: { action: "next" } });
    assert.deepEqual(requests.at(-1).harness, expected);
    fake.ctx.provider.get = () => new Promise(() => {});
    let timer;
    const timedOut = Symbol("provider lookup blocked the call");
    const reply = await Promise.race([
      fake.drive({ args: { action: "next" } }),
      new Promise(resolve => { timer = setTimeout(() => resolve(timedOut), 3500); }),
    ]);
    clearTimeout(timer);
    assert.notEqual(reply, timedOut, "provider lookup blocked the call");
    assert.deepEqual(requests.at(-1).harness, expected);
  } finally {
    fake.stop();
    await cleanup?.();
    await Promise.all(closed);
    mock.mock.restore();
    syncBuiltinESMExports();
  }
});
