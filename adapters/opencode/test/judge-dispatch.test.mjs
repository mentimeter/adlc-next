import assert from "node:assert/strict";
import childProcess from "node:child_process";
import { loadPlugin } from "./load-plugin.mjs";
import { syncBuiltinESMExports } from "node:module";
import test from "node:test";
import { fileURLToPath } from "node:url";
import { fakeContext } from "./fake-context.mjs";

// The option is on by default; only `false` turns it off.
for (const [option, enabled] of [[undefined, true], [false, false], [true, true], [{ triageDispatch: false }, false], [{ triageDispatch: true, judgeDispatch: false }, true]]) test(`reports judgeDispatch ${enabled} for the plugin option ${JSON.stringify(option)} and forwards judge replies`, { timeout: 5000 }, async t => {
  const fixture = fileURLToPath(new URL("./fake-core.mjs", import.meta.url)), spawn = childProcess.spawn, requests = [];
  let closed;
  const mock = t.mock.method(childProcess, "spawn", (_bin, _args, opts) => {
    const child = spawn(process.execPath, [fixture, "allow"], opts), write = child.stdin.write;
    child.stdin.write = function(chunk, ...args) { requests.push(JSON.parse(chunk)); return write.call(this, chunk, ...args); };
    closed = new Promise(resolve => child.once("close", resolve)); return child;
  });
  syncBuiltinESMExports();
  const plugin = await loadPlugin();
  const config = option === undefined ? {} : (typeof option === "object" ? option : { judgeDispatch: option });
  const fake = fakeContext(process.cwd(), option === undefined ? {} : { config });
  const cleanup = await plugin.setup(fake.ctx);
  try {
    const schema = await fake.drive({ kind: "tool-schema" });
    assert.equal(schema.properties.judgeReplies.type, "object");
    assert.equal(schema.properties.triageReplies.type, "object");
    const replies = { "0123456789abcdef": "{\"verdicts\":[]}" };
    assert.deepEqual(schema.properties.artifacts.enum, ["off", "complex", "most", "every"]);
    assert.deepEqual(schema.properties.diagram.enum, ["off", "complex", "most", "every"]);
    await fake.drive({ args: { action: "start", request: "Add a note", judgeReplies: replies, artifacts: "every", diagram: "most" } });
    const start = requests.find(r => r.op === "start");
    assert.equal(start.capabilities.judgeDispatch, enabled);
    assert.deepEqual(start.judgeReplies, replies);
    // The run's artifacts level reaches the core unchanged.
    assert.equal(start.artifacts, "every");
    assert.equal(start.diagram, "most");
    assert.equal(schema.properties.reason.type, "string");
    await fake.drive({ args: { action: "done", reason: "An input is unavailable." } });
    assert.equal(requests.find(r => r.op === "done").reason, "An input is unavailable.");
  } finally { await cleanup(); await closed; mock.mock.restore(); syncBuiltinESMExports(); }
});
