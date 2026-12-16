import { copyFileSync, mkdtempSync, rmSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { pathToFileURL } from "node:url";

// Run the JavaScript-only entry on Node without requiring a TypeScript loader. The loader reads undo.mjs beside
// itself, so its files go to a new folder, with index.ts as index.mjs. `folder` is set to that folder, so a test can
// change undo.mjs there.
export async function loadPlugin(folder = {}) {
  const dir = mkdtempSync(join(tmpdir(), "adlc-load-plugin-"));
  process.once("exit", () => rmSync(dir, { recursive: true, force: true }));
  copyFileSync(new URL("../index.ts", import.meta.url), join(dir, "index.mjs"));
  copyFileSync(new URL("../undo.mjs", import.meta.url), join(dir, "undo.mjs"));
  copyFileSync(new URL("../lifecycle.mjs", import.meta.url), join(dir, "lifecycle.mjs"));
  folder.path = dir;
  return (await import(pathToFileURL(join(dir, "index.mjs")).href)).default;
}
