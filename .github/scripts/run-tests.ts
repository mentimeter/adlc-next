// Runs every *.test.ts file in this folder with node:test, so a new test file runs with no config change.
// adlc-next runs test commands without a shell, so the command cannot use a glob, and
// `node --test <folder>` loads the folder as a module instead of searching it.
import { readdirSync } from "node:fs";
import { join } from "node:path";
import { run } from "node:test";
import { spec } from "node:test/reporters";

const folder = import.meta.dirname;
const files = readdirSync(folder)
  .filter((name) => name.endsWith(".test.ts"))
  .sort()
  .map((name) => join(folder, name));

if (files.length === 0) {
  console.log("No *.test.ts files in .github/scripts.");
} else {
  run({ files })
    .on("test:fail", () => {
      process.exitCode = 1;
    })
    .compose(spec)
    .pipe(process.stdout);
}
