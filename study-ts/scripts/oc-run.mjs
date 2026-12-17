// Runs the OpenCode adapter's node:test files in the current repository, like .github/scripts/run-tests.ts.
// Skips the two integration files that the Rust suite drives with a real core (ADLC_NEXT_BIN).
import { readdirSync } from "node:fs";
import { join } from "node:path";
import { run } from "node:test";
import { spec } from "node:test/reporters";
const skip = new Set(["turn-identity.test.mjs", "undo-integration.test.mjs"]);
const folder = join(process.cwd(), "adapters/opencode/test");
const files = readdirSync(folder).filter((n) => n.endsWith(".test.mjs") && !skip.has(n)).sort().map((n) => join(folder, n));
run({ files }).on("test:fail", () => { process.exitCode = 1; }).compose(spec).pipe(process.stdout);
