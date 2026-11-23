import { readFile } from "node:fs/promises";

// Run the JavaScript-only entry on Node without requiring a TypeScript loader.
export async function loadPlugin() {
  const source = await readFile(new URL("../index.ts", import.meta.url), "utf8");
  const helper = await readFile(new URL("../undo.mjs", import.meta.url), "utf8");
  const url = `data:text/javascript;base64,${Buffer.from(helper).toString("base64")}`;
  const entry = source.replace('"./undo.mjs"', JSON.stringify(url));
  return (await import(`data:text/javascript;base64,${Buffer.from(entry).toString("base64")}`)).default;
}
