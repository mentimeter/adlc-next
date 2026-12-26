import assert from "node:assert/strict";
import childProcess from "node:child_process";
import { loadPlugin } from "./load-plugin.mjs";
import { syncBuiltinESMExports } from "node:module";
import test from "node:test";
import { fileURLToPath } from "node:url";
import { fakeContext } from "./fake-context.mjs";

test("the adapter puts the core's subagent title in description and leaves other calls alone", { timeout: 5000 }, async t => {
  const fixture = fileURLToPath(new URL("./fake-core.mjs", import.meta.url)), spawn = childProcess.spawn;
  let closed;
  const mock = t.mock.method(childProcess, "spawn", (_bin, _args, opts) => {
    const child = spawn(process.execPath, [fixture, "subagent-title"], opts);
    closed = new Promise(resolve => child.once("close", resolve));
    return child;
  });
  syncBuiltinESMExports();
  const plugin = await loadPlugin();
  const fake = fakeContext(process.cwd());
  const hooks = {};
  const register = fake.ctx.tool.hook;
  fake.ctx.tool.hook = async (name, callback) => {
    (hooks[name] ??= []).push(callback);
    return register(name, callback);
  };
  const cleanup = await plugin.setup(fake.ctx);
  try {
    const rows = [
      ["subagent title", "subagent", { agent: "general", description: "The agent's own name", prompt: "Title this" }, "P1 Plan · Write plan"],
      ["task title", "task", { description: "Run triage judge request", prompt: "Title this" }, "P1 Plan · Write plan"],
      ["no core title", "subagent", { agent: "general", description: "Keep my name", prompt: "Keep this" }, "Keep my name"],
      ["other tool", "read", { filePath: "notes.md", description: "Read notes" }, "Read notes"],
    ];
    for (const [index, [name, tool, input, expected]] of rows.entries()) {
      const event = { tool, sessionID: "s-1", messageID: "m-1", id: `call-${index + 1}`, input: structuredClone(input) };
      for (const hook of hooks["execute.before"] ?? []) await hook(event);
      assert.equal(event.input.description, expected, name);
    }
  } finally {
    await cleanup();
    await closed;
    mock.mock.restore();
    syncBuiltinESMExports();
  }
});
