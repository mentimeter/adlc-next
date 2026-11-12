import { readFile } from "node:fs/promises";
import { createInterface } from "node:readline";
import { fakeContext } from "./fake-context.mjs";
// A data URL runs plain JavaScript in index.ts on Node without a TS loader.
const source = await readFile(new URL("../index.ts", import.meta.url), "utf8");
const plugin = (await import(`data:text/javascript;base64,${Buffer.from(source).toString("base64")}`)).default;
const fake = fakeContext(process.cwd());
const cleanup = await plugin.setup(fake.ctx);
try {
  for await (const line of createInterface({ input: process.stdin })) {
    const action = JSON.parse(line);
    try { console.log(JSON.stringify({ id: action.id, value: await fake.drive(action) })); }
    catch (error) { console.log(JSON.stringify({ id: action.id, value: { decision: "deny", message: error.message } })); }
  }
} finally { await cleanup?.(); }
