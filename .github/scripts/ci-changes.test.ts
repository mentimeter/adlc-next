import assert from "node:assert/strict";
import { execFileSync } from "node:child_process";
import { mkdirSync, mkdtempSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import test from "node:test";
import { changedFiles, plan, rustNamesIn, type RustNames } from "./ci-changes.ts";

const none: RustNames = () => false;
const pr = (files: string[], names: RustNames = none) => plan("pull_request", files, names);

test("a docs-only pull request skips the Rust jobs", () => {
  assert.deepEqual(pr(["docs/how-it-works.md", "docs/decisions/worktrees.md"]), { rust: false, site: true });
});

test("a site-only pull request skips the Rust jobs", () => {
  assert.deepEqual(pr(["apps/site/src/pages/index.astro"]), { rust: false, site: true });
});

test("a Rust pull request skips the site build", () => {
  assert.deepEqual(pr(["crates/adlc-core/src/lib.rs", "Cargo.lock"]), { rust: true, site: false });
});

test("a change to lint rule data, a schema or the workspace builds the site", () => {
  for (const file of [
    "crates/adlc-lint/rules/common.json", "packs/rust/lint.json", "crates/adlc-packs/schema/adlc.pack-1.schema.json",
    "package.json", "pnpm-workspace.yaml", "pnpm-lock.yaml", "crates/adlc-signals/src/steps.rs",
  ]) {
    assert.equal(pr([file]).site, true, file);
  }
  for (const file of ["packs/rust/pack.json", "crates/adlc-lint/src/lib.rs", "crates/adlc-lint/README.md", "crates/adlc-signals/src/lib.rs"]) {
    assert.equal(pr([file]).site, false, file);
  }
});

test("a docs file that a Rust file names runs the Rust jobs", () => {
  const names = (path: string) => path === "docs/contract.md";
  assert.deepEqual(pr(["docs/contract.md"], names), { rust: true, site: true });
  assert.deepEqual(pr(["docs/glossary.md"], names), { rust: false, site: true });
});

test("any path outside the Rust-free paths runs the Rust jobs", () => {
  for (const file of [
    "packs/rust/pack.json", "conformance/vectors/lint/rust.jsonl", "adapters/opencode/index.ts", "scripts/check.sh",
    ".github/ISSUE_TEMPLATE/tester-report.md", ".adlc/config.json", "docs/image.png", "crates/adlc-core/README.md",
    "LICENSE", "rust-toolchain.toml",
  ]) {
    assert.equal(pr(["docs/glossary.md", file]).rust, true, file);
  }
});

test("a change to how CI decides runs every job", () => {
  for (const file of [".github/workflows/ci.yml", ".github/scripts/ci-changes.ts"]) {
    assert.deepEqual(pr(["docs/glossary.md", file]), { rust: true, site: true }, file);
  }
});

test("an empty diff runs every job", () => {
  assert.deepEqual(pr([]), { rust: true, site: true });
});

test("every event other than a pull request runs every job", () => {
  for (const event of ["push", "merge_group", "workflow_dispatch", ""]) {
    assert.deepEqual(plan(event, ["docs/glossary.md"], none), { rust: true, site: true }, event);
  }
});

test("Rust names come from every Rust file under crates", () => {
  const root = mkdtempSync(join(tmpdir(), "ci-changes-"));
  try {
    mkdirSync(join(root, "crates/a/tests/deep"), { recursive: true });
    writeFileSync(join(root, "crates/a/tests/deep/read.rs"), 'include_str!("../../../../docs/contract.md");\n');
    writeFileSync(join(root, "crates/a/notes.md"), "docs/glossary.md\n");
    const names = rustNamesIn(root);
    assert.equal(names("docs/contract.md"), true);
    assert.equal(names("docs/glossary.md"), false);
  } finally {
    rmSync(root, { recursive: true, force: true });
  }
});

test("the diff lists both sides of a rename and only changes since the merge base", () => {
  const root = mkdtempSync(join(tmpdir(), "ci-changes-"));
  const git = (...args: string[]) => execFileSync("git", ["-C", root, ...args], {
    encoding: "utf8",
    env: { ...process.env, GIT_CONFIG_GLOBAL: "/dev/null", GIT_CONFIG_NOSYSTEM: "1" },
  }).trim();
  try {
    git("init", "--quiet", "--initial-branch=main");
    git("config", "user.email", "ci@example.invalid");
    git("config", "user.name", "CI");
    mkdirSync(join(root, "docs"));
    writeFileSync(join(root, "docs/old.md"), "Synthetic text that stays the same.\n".repeat(20));
    git("add", ".");
    git("commit", "--quiet", "-m", "base");
    git("switch", "--quiet", "-c", "topic");
    git("mv", "docs/old.md", "docs/new.md");
    git("commit", "--quiet", "-m", "rename");
    const head = git("rev-parse", "HEAD");
    git("switch", "--quiet", "main");
    writeFileSync(join(root, "main-only.txt"), "later on main\n");
    git("add", ".");
    git("commit", "--quiet", "-m", "main moves on");
    const base = git("rev-parse", "HEAD");
    assert.deepEqual(changedFiles(base, head, root).sort(), ["docs/new.md", "docs/old.md"]);
  } finally {
    rmSync(root, { recursive: true, force: true });
  }
});
