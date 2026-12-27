import assert from "node:assert/strict";
import { mkdirSync, mkdtempSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import test from "node:test";
import { safeLinks } from "../astro.config.mjs";
import { brokenLinks, decode, inside, type Site } from "./check-links.ts";
import {
  buildPages, code, dateInWords, factoryData, fence, llmsText, readPost, readPosts, readRuleSources, readStepRules, renderDiagrams,
  rewriteLinks, sitePath, splitTitle, STEPS_FILE, stepsFor, summary,
} from "./generate.ts";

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
      "posts/index.md",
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

test("a new post file gets its own page with no change to the site", () => {
  const root = fixture();
  try {
    const before = buildPages(root);
    assert.match(before.find((entry) => entry.path === "posts/index.md")!.text, /There are no posts yet\./);
    mkdirSync(join(root, "apps/site/posts"), { recursive: true });
    writeFileSync(join(root, "apps/site/posts/2026-01-02-first-post.md"), "# A first post\n\nRead [the contract](../../../docs/contract.md).\n");
    writeFileSync(join(root, "apps/site/posts/2026-03-04-second-post.md"), "# A second post\n\nSee [code](../../../crates/a/src/lib.rs).\n");
    const pages = buildPages(root);
    const paths = pages.map((page) => page.path);
    assert.ok(paths.includes("posts/first-post.md"));
    assert.ok(paths.includes("posts/second-post.md"));
    const first = pages.find((entry) => entry.path === "posts/first-post.md")!.text;
    assert.match(first, /^title: "A first post"$/m);
    assert.doesNotMatch(first, /^# A first post/m);
    assert.match(first, /Posted on 2 January 2026\./);
    assert.match(first, /\]\(\/contract\/\)/);
    assert.match(first, /edit\/main\/apps\/site\/posts\/2026-01-02-first-post\.md/);
    const second = pages.find((entry) => entry.path === "posts/second-post.md")!.text;
    assert.match(second, /\]\(https:\/\/github\.com\/mentimeter\/adlc-next\/blob\/main\/crates\/a\/src\/lib\.rs\)/);
    // The newest post comes first, in the index and in the sidebar.
    const index = pages.find((entry) => entry.path === "posts/index.md")!.text;
    assert.ok(index.indexOf("(/posts/second-post/)") < index.indexOf("(/posts/first-post/)"));
    assert.match(second, /^sidebar: \{"order":1\}$/m);
    assert.match(first, /^sidebar: \{"order":2\}$/m);
  } finally {
    rmSync(root, { recursive: true, force: true });
  }
});

test("a post with a bad name, front matter, no title or a repeated name fails with the next action", () => {
  assert.throws(() => readPost("apps/site/posts/first-post.md", "# T\n"), /Name it apps\/site\/posts\/YYYY-MM-DD-name\.md/);
  assert.throws(() => readPost("apps/site/posts/2026-02-30-x.md", "# T\n"), /with a real date/);
  assert.throws(() => readPost("apps/site/posts/2026-01-02-Big.md", "# T\n"), /a lowercase name/);
  assert.throws(() => readPost("apps/site/posts/2026-01-02-x.md", "---\ntitle: T\n---\n# T\n"), /has front matter\. Remove it/);
  assert.throws(() => readPost("apps/site/posts/2026-01-02-x.md", "No heading.\n"), /has no title\./);
  const root = mkdtempSync(join(tmpdir(), "site-posts-"));
  try {
    mkdirSync(join(root, "apps/site/posts"), { recursive: true });
    writeFileSync(join(root, "apps/site/posts/2026-01-02-same.md"), "# One\n");
    writeFileSync(join(root, "apps/site/posts/2026-05-06-same.md"), "# Two\n");
    assert.throws(() => readPosts(root), /Two posts have the name same\. Rename one/);
  } finally {
    rmSync(root, { recursive: true, force: true });
  }
  assert.equal(dateInWords("2026-12-06"), "6 December 2026");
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
  assert.equal(sitePath("apps/site/posts/2026-12-06-the-website.md"), "/posts/the-website/");
  assert.equal(sitePath("apps/site/posts/README.md"), undefined);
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

test("the link check decodes each entity once", () => {
  assert.equal(decode("/a/?x=1&amp;y=2"), "/a/?x=1&y=2");
  assert.equal(decode("&amp;lt;b&amp;gt;"), "&lt;b&gt;");
});

test("only links to the site itself keep their rel", () => {
  const cases: Array<[string, string]> = [
    ['<a href="https://adlc.mentimeter.app/guides/">', '<a href="https://adlc.mentimeter.app/guides/">'],
    ['<a href="https://adlc.mentimeter.app.example.com/">', '<a rel="noopener noreferrer" href="https://adlc.mentimeter.app.example.com/">'],
    ['<a href="https://example.com/" rel="me">', '<a href="https://example.com/" rel="me noopener noreferrer">'],
    ['<a href="/guides/">', '<a href="/guides/">'],
  ];
  for (const [tag, want] of cases) assert.equal(safeLinks(tag), want, tag);
});

// The repository that this test file lives in.
const REPO = join(import.meta.dirname, "..", "..", "..");

test("each example change on the home page takes the steps that ADLC's rules give it", () => {
  const rules = readStepRules(readFileSync(join(REPO, STEPS_FILE), "utf8"));
  const steps = Object.fromEntries(factoryData(rules).examples.map((example) => [example.id, example.steps]));
  const cases: Array<[string, string[], string[]]> = [
    // [example, steps it takes, steps it skips]
    ["typo", ["minimal", "pull-request"], ["plan", "test-first", "plan-approval", "review"]],
    ["dependency", ["minimal", "advisory-check", "pull-request"], ["plan", "build", "test-first", "plan-approval", "review"]],
    ["feature", ["plan", "test-first", "build", "mutation", "review", "pull-request"], ["plan-approval", "second-opinion"]],
    ["payments", ["plan", "plan-approval", "test-first", "review", "second-opinion"], ["minimal"]],
    ["ci", ["plan", "plan-approval", "build", "second-opinion"], ["test-first", "mutation"]],
  ];
  for (const [example, takes, skips] of cases) {
    for (const step of takes) assert.ok(steps[example].includes(step), `${example} takes ${step}`);
    for (const step of skips) assert.ok(!steps[example].includes(step), `${example} skips ${step}`);
  }
  assert.ok(steps.feature.indexOf("test-first") < steps.feature.indexOf("build"), "tests come before the build");
});

test("the step rules fail with the next action when ADLC's source changes shape", () => {
  assert.throws(() => readStepRules("pub const ORDER: &[&str] = &[\"plan\"];"), /has no added_by match\. Update readStepRules/);
  const rules = { order: ["plan", "build"], built: ["plan", "build"], tail: ["pull-request"], afterMinimal: [], addedBy: {} };
  assert.throws(() => stepsFor(rules, ["no-such-signal"]), /is not a signal in .*Fix the example/);
  // A step that this version does not build stays off the diagram, as ADLC leaves it out of a run.
  const partial = { order: ["plan", "mutation", "build"], built: ["plan", "build"], tail: ["pull-request"], afterMinimal: [], addedBy: { change: ["mutation"] } };
  assert.deepEqual(stepsFor(partial, ["change"]), ["plan", "build", "pull-request"]);
});

test("a Mermaid block becomes an inline diagram, and other code stays code", () => {
  const markdown = "Text\n\n```mermaid\nflowchart LR\n  a --> b\n```\n\n```sh\necho mermaid\n```\n";
  const out = renderDiagrams(markdown, (source) => `<svg data-source="${source.split("\n")[0]}"><style>@import url('https://x');</style></svg>`);
  assert.match(out, /<figure class="adlc-diagram"><svg data-source="flowchart LR">/);
  assert.doesNotMatch(out, /@import/);
  assert.match(out, /```sh\necho mermaid\n```/);
});

test("llms.txt links every guide, in the sidebar order, and the contract", () => {
  const pages = [
    { path: "guides/glossary.md", text: '---\ntitle: "Glossary"\n---\n' },
    { path: "guides/getting-started.md", text: '---\ntitle: "Try a first change"\n---\n' },
    { path: "contract.md", text: '---\ntitle: "The contract"\n---\n' },
    { path: "rules/index.md", text: '---\ntitle: "Lint rules"\n---\n' },
  ];
  const text = llmsText(pages, "https://example.test");
  assert.ok(text.indexOf("[Try a first change](https://example.test/guides/getting-started/)") < text.indexOf("[Glossary]"));
  assert.match(text, /\[The contract\]\(https:\/\/example\.test\/contract\/\)/);
  assert.match(text, /\[Lint rules\]\(https:\/\/example\.test\/rules\/\)/);
});

test("a page's first paragraph becomes its search description, as plain text that fits a result", () => {
  const cases: Array<[string, string | undefined]> = [
    // [Markdown body, description]
    ["## Heading\n\n[ADLC](x.md) runs `every` check.\n\nMore.", "ADLC runs every check."],
    ["```sh\nls\n```\n\n| a | b |\n\nFirst prose.", "First prose."],
    ["- a list only\n", undefined],
    [`${"word ".repeat(60)}end.`, `${"word ".repeat(31).trim()}…`],
  ];
  for (const [body, want] of cases) assert.equal(summary(body), want, body.slice(0, 30));
});
