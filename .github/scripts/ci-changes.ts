// Decides which CI jobs a pull request needs, from the paths it changes.
// Only a pull request can skip work. Every other event runs every job.
// The result jobs in ci.yml always run and report, so a skipped job never leaves a required check missing.
import { execFileSync } from "node:child_process";
import { appendFileSync, readFileSync, readdirSync } from "node:fs";
import { join } from "node:path";

export type Plan = { rust: boolean; site: boolean };

const ALL: Plan = { rust: true, site: true };

// A change to these files changes how CI decides, so it runs every job.
const SELF = [".github/workflows/ci.yml", ".github/scripts/ci-changes.ts"];

// Paths that no Rust build or test reads. A pull request that changes only these skips the Rust jobs.
// A path stays Rust work when a Rust file names it, as `rustNames` checks.
const RUST_FREE = [/^apps\//, /^docs\/.+\.md$/, /^[^/]+\.md$/];

// Paths that the site build reads: its own files, the workspace, the documents, the lint rule data, the schemas and
// the core's step rules. apps/site/scripts/generate.ts lists the same sources.
const SITE = [
  /^apps\//,
  /^docs\//,
  /^package\.json$/,
  /^pnpm-workspace\.yaml$/,
  /^pnpm-lock\.yaml$/,
  /^crates\/adlc-lint\/rules\//,
  /^crates\/[^/]+\/schema\//,
  /^packs\/[^/]+\/lint\.json$/,
  /^crates\/adlc-signals\/src\/steps\.rs$/,
];

// True when a Rust file under crates/ names the path, for example in include_str! or a join.
export type RustNames = (path: string) => boolean;

export function plan(event: string, files: string[], rustNames: RustNames): Plan {
  if (event !== "pull_request") return ALL;
  // An empty diff gives no evidence, so run every job.
  if (files.length === 0) return ALL;
  if (files.some((file) => SELF.includes(file))) return ALL;
  const rust = files.some((file) => !RUST_FREE.some((pattern) => pattern.test(file)) || rustNames(file));
  const site = files.some((file) => SITE.some((pattern) => pattern.test(file)));
  return { rust, site };
}

function rustFiles(dir: string): string[] {
  return readdirSync(dir, { withFileTypes: true }).flatMap((entry) => {
    const path = join(dir, entry.name);
    if (entry.isDirectory()) return rustFiles(path);
    return entry.isFile() && entry.name.endsWith(".rs") ? [path] : [];
  });
}

export function rustNamesIn(root: string): RustNames {
  const text = rustFiles(join(root, "crates")).map((file) => readFileSync(file, "utf8")).join("\n");
  return (path) => text.includes(path);
}

export function changedFiles(base: string, head: string, cwd: string = process.cwd()): string[] {
  // Three dots: the changes since the merge base, as the pull request shows them.
  // --no-renames lists both sides of a rename, so a moved file counts where it was and where it is.
  const output = execFileSync("git", ["diff", "--name-only", "--no-renames", "-z", `${base}...${head}`], {
    cwd,
    encoding: "utf8",
    maxBuffer: 64 * 1024 * 1024,
  });
  return output.split("\0").filter(Boolean);
}

if (import.meta.main) {
  try {
    const event = process.env.EVENT_NAME ?? "";
    let result = ALL;
    if (event === "pull_request") {
      const base = process.env.BASE_SHA ?? "";
      const head = process.env.HEAD_SHA ?? "";
      if (!/^[0-9a-f]{40}$/.test(base) || !/^[0-9a-f]{40}$/.test(head)) {
        throw new Error("Set BASE_SHA and HEAD_SHA to the pull request's base and head commits.");
      }
      const files = changedFiles(base, head);
      console.log(`${files.length} changed paths:\n${files.join("\n")}`);
      result = plan(event, files, rustNamesIn(process.cwd()));
    }
    console.log(`rust=${result.rust}\nsite=${result.site}`);
    const output = process.env.GITHUB_OUTPUT;
    if (output) appendFileSync(output, `rust=${result.rust}\nsite=${result.site}\n`);
  } catch (error) {
    console.error(error instanceof Error ? error.message : "Could not decide which CI jobs to run.");
    process.exitCode = 1;
  }
}
