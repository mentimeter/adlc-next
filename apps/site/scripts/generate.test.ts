import assert from "node:assert/strict";
import { mkdirSync, mkdtempSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import test from "node:test";
import { brokenLinks, inside, type Site } from "./check-links.ts";
import { buildPages, code, fence, readRuleSources, rewriteLinks, sitePath, splitTitle } from "./generate.ts";

const noDirs = () => false;

// A synthetic repository with the paths that the generator reads.
function fixture(): string {
  const root = mkdtempSync(join(tmpdir(), "site-generate-"));
  const write = (path: string, text: string) => {
    mkdirSync(join(root, path, ".."), { recursive: true });
    writeFileSync(join(root, path), text);
  };
  write("docs/contract.md", "# The contract\n\nSee [the guide](getting-started.md#step-1) and [code](../crates/a/src/lib.rs).\n");
  write("docs/getting-started.md", "# Try it\n\n## Step 1\n");
  write("docs/decisions/sample.md", "# Decision: sample choice\n\nRead [the contract](../contract.md).\n");
  write("crates/adlc-lint/rules/common.json", JSON.stringify({
    schema: "adlc.lint/1",
    rules: [{ id: "sample-rule", severity: "error", message: "A sample finding.", fix: "Fix the sample.", pattern: "a`b" }],
  }));
  write("packs/demo/lint.json", JSON.stringify({
    schema: "adlc.lint/1",
    rules: [{ id: "sample-rule", severity: "advice", message: "Same id, other pack.", fix: "Fix it.", query: "(x) @finding" }],
  }));
  write("crates/a/schema/adlc.sample-1.schema.json", JSON.stringify({ title: "Sample", $id: "adlc.sample/1" }));
  return root;
}

test("a new lint rule gets its own page with no change to the site", () => {
  const root = fixture();
  try {
    const paths = buildPages(root).map((page) => page.path).sort();
    assert.deepEqual(paths, [
      "contract.md",
      "decisions/sample.md",
      "guides/getting-started.md",
      "rules/common/sample-rule.md",
      "rules/demo/sample-rule.md",
      "rules/index.md",
      "schemas/adlc-sample-1.md",
    ]);
    const file = join(root, "packs/demo/lint.json");
    const data = JSON.parse(readFileSync(file, "utf8"));
    data.rules.push({ id: "another-rule", severity: "error", message: "Another.", fix: "Fix.", query: "(y) @finding" });
    writeFileSync(file, JSON.stringify(data));
    const pages = buildPages(root);
    const page = pages.find((entry) => entry.path === "rules/demo/another-rule.md");
    assert.ok(page);
    assert.match(page.text, /^title: "another-rule"$/m);
    assert.match(pages.find((entry) => entry.path === "rules/index.md")!.text, /\(\/rules\/demo\/another-rule\/\)/);
  } finally {
    rmSync(root, { recursive: true, force: true });
  }
});

test("a rule page shows the message, the fix and the matcher", () => {
  const root = fixture();
  try {
    const page = buildPages(root).find((entry) => entry.path === "rules/common/sample-rule.md")!.text;
    assert.match(page, /## What it finds\n\nA sample finding\./);
    assert.match(page, /## How to fix it\n\nFix the sample\./);
    assert.match(page, /```regex\na`b\n```/);
    assert.match(page, /blob\/main\/crates\/adlc-lint\/rules\/common\.json/);
  } finally {
    rmSync(root, { recursive: true, force: true });
  }
});

test("a rule file that is not adlc.lint/1, or a repeated rule id, fails with the next action", () => {
  const root = fixture();
  try {
    writeFileSync(join(root, "packs/demo/lint.json"), JSON.stringify({
      schema: "adlc.lint/1",
      rules: [
        { id: "twice", severity: "error", message: "m", fix: "f", query: "q" },
        { id: "twice", severity: "error", message: "m", fix: "f", query: "q" },
      ],
    }));
    assert.throws(() => readRuleSources(root), /not a unique lowercase slug\. Fix the rule id\./);
    writeFileSync(join(root, "packs/demo/lint.json"), JSON.stringify({ schema: "other/1", rules: [] }));
    assert.throws(() => readRuleSources(root), /is not an adlc\.lint\/1 document/);
  } finally {
    rmSync(root, { recursive: true, force: true });
  }
});

test("documents keep site links on the site and send other repository links to GitHub", () => {
  const root = fixture();
  try {
    const pages = buildPages(root);
    const contract = pages.find((entry) => entry.path === "contract.md")!.text;
    assert.match(contract, /^title: "The contract"$/m);
    assert.doesNotMatch(contract, /^# The contract/m);
    assert.match(contract, /\]\(\/guides\/getting-started\/#step-1\)/);
    assert.match(contract, /\]\(https:\/\/github\.com\/mentimeter\/adlc-next\/blob\/main\/crates\/a\/src\/lib\.rs\)/);
    const decision = pages.find((entry) => entry.path === "decisions/sample.md")!.text;
    assert.match(decision, /^title: "Sample choice"$/m);
    assert.match(decision, /\]\(\/contract\/\)/);
  } finally {
    rmSync(root, { recursive: true, force: true });
  }
});

test("link rewriting leaves code, anchors and absolute links alone", () => {
  const text = [
    "[a](#local) [b](https://example.com/x) `[c](d.md)`",
    "```",
    "[e](f.md)",
    "```",
    "[g](glossary.md)",
    "[ref]: ../crates/x",
  ].join("\n");
  const out = rewriteLinks(text, "docs/contract.md", (path) => path === "crates/x");
  assert.equal(out, [
    "[a](#local) [b](https://example.com/x) `[c](d.md)`",
    "```",
    "[e](f.md)",
    "```",
    "[g](/guides/glossary/)",
    "[ref]: https://github.com/mentimeter/adlc-next/tree/main/crates/x",
  ].join("\n"));
  assert.equal(rewriteLinks("[x](a.md)", "docs/a.md", noDirs), "[x](/guides/a/)");
});

test("site paths", () => {
  assert.equal(sitePath("docs/contract.md"), "/contract/");
  assert.equal(sitePath("docs/glossary.md"), "/guides/glossary/");
  assert.equal(sitePath("docs/decisions/worktrees.md"), "/decisions/worktrees/");
  assert.equal(sitePath("crates/adlc-packs/schema/adlc.pack-1.schema.json"), "/schemas/adlc-pack-1/");
  assert.equal(sitePath("packs/rust/lint.json"), "/rules/");
  assert.equal(sitePath("packs/rust/pack.json"), undefined);
});

test("fences and inline code hold any backticks", () => {
  assert.equal(fence("a ``` b"), "````\na ``` b\n````");
  assert.equal(code("a`b"), "``a`b``");
  assert.equal(code("`a"), "`` `a ``");
  assert.deepEqual(splitTitle("# Title\n\nBody\n", "x"), { title: "Title", body: "Body\n" });
});

test("the link check finds missing pages and anchors", () => {
  const site: Site = new Map([
    ["/index.html", { ids: new Set(["top"]), links: ["#top", "#gone", "/a/", "/a/#here", "/a/#missing", "/b/", "/style.css", "https://example.com/"] }],
    ["/a/index.html", { ids: new Set(["here"]), links: [] }],
  ]);
  assert.deepEqual(brokenLinks(site, (path) => path === "/style.css"), [
    "/index.html: #gone",
    "/index.html: /a/#missing",
    "/index.html: /b/",
  ]);
});

test("the link check never reads outside the build output", () => {
  assert.equal(inside("/site/dist", "/a/index.html"), "/site/dist/a/index.html");
  assert.equal(inside("/site/dist", "/../../etc/passwd"), undefined);
  assert.equal(inside("/site/dist", "a/../../dist2/x"), undefined);
});
