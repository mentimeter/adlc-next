// Writes the generated pages of the site from the repository, before `astro build` runs.
// Every page under src/content/docs comes from here, except the home page. The pages are not kept in git.
//
// When released:
// - docs/*.md and docs/decisions/*.md become guide and decision pages.
// - Each lint rule in crates/adlc-lint/rules/*.json and packs/*/lint.json becomes one page.
// - Each JSON schema in crates/*/schema/*.schema.json becomes one page.
// - Each post in apps/site/posts/<date>-<name>.md becomes one page, and the posts index lists them all.
//
// A new lint rule, document, schema or post gets its page with no change to the site.
import { existsSync, mkdirSync, readFileSync, readdirSync, rmSync, statSync, writeFileSync } from "node:fs";
import { dirname, join, posix, relative } from "node:path";
import { renderMermaidSync } from "beautiful-mermaid";
import { RELEASED } from "../src/release.ts";

export const REPOSITORY = "https://github.com/mentimeter/adlc-next";
export const SITE = "https://adlc.mentimeter.app";

// The sidebar order of the guides in docs/. A guide not listed here comes after them.
const GUIDE_ORDER = [
  "getting-started",
  "how-it-works",
  "configuration",
  "troubleshooting",
  "signing-keys",
  "glossary",
];

export type Page = { path: string; text: string };

export type Rule = {
  id: string;
  severity: string;
  message: string;
  fix: string;
  [field: string]: unknown;
};

export type RuleSource = { name: string; file: string; rules: Rule[] };

// ---------- Markdown helpers ----------

// A fence longer than every run of backticks in the text, so the text cannot close it.
export function fence(text: string, language = ""): string {
  const longest = Math.max(0, ...[...text.matchAll(/`+/g)].map((match) => match[0].length));
  const marks = "`".repeat(Math.max(3, longest + 1));
  return `${marks}${language}\n${text.replace(/\n$/, "")}\n${marks}`;
}

// Inline code that holds any text, including backticks.
export function code(text: string): string {
  const longest = Math.max(0, ...[...text.matchAll(/`+/g)].map((match) => match[0].length));
  const marks = "`".repeat(longest + 1);
  const pad = text.startsWith("`") || text.endsWith("`") ? " " : "";
  return `${marks}${pad}${text}${pad}${marks}`;
}

// Plain text in Markdown: no HTML, no emphasis, no links.
export function plain(text: string): string {
  return text.replace(/[\\`*_[\]<>{}|#]/g, (char) => `\\${char}`);
}

// JSON is valid YAML, so a JSON string is a safe front matter value.
export function frontMatter(fields: Record<string, unknown>): string {
  const lines = Object.entries(fields)
    .filter(([, value]) => value !== undefined)
    .map(([key, value]) => `${key}: ${JSON.stringify(value)}`);
  return `---\n${lines.join("\n")}\n---\n`;
}

// ---------- Links ----------

// Maps a repository path to its site path, or returns undefined when the site has no page for it.
export function sitePath(repoPath: string): string | undefined {
  let match = repoPath.match(/^docs\/decisions\/([^/]+)\.md$/);
  if (match) return `/decisions/${match[1]}/`;
  if (repoPath === "docs/contract.md") return "/contract/";
  match = repoPath.match(/^docs\/([^/]+)\.md$/);
  if (match) return `/guides/${match[1]}/`;
  match = repoPath.match(/^crates\/[^/]+\/schema\/([^/]+)\.schema\.json$/);
  if (match) return `/schemas/${schemaSlug(match[1])}/`;
  match = repoPath.match(POST_FILE);
  if (match) return `/posts/${match[2]}/`;
  if (/^crates\/adlc-lint\/rules\/[^/]+\.json$/.test(repoPath) || /^packs\/[^/]+\/lint\.json$/.test(repoPath)) {
    return "/rules/";
  }
  return undefined;
}

// Astro drops dots from page paths, so a schema name uses dashes in its path.
export function schemaSlug(name: string): string {
  return name.replace(/\./g, "-");
}

export function githubUrl(repoPath: string, isDirectory: boolean): string {
  const path = repoPath.split("/").map(encodeURIComponent).join("/");
  return `${REPOSITORY}/${isDirectory ? "tree" : "blob"}/main/${path}`;
}

// Rewrites one link target from a Markdown file at `from` (a repository path).
// Links to pages on the site stay on the site. Other repository links go to GitHub.
export function rewriteTarget(target: string, from: string, isDirectory: (repoPath: string) => boolean): string {
  if (target === "" || target.startsWith("#") || /^[a-z][a-z0-9+.-]*:/i.test(target) || target.startsWith("/")) {
    return target;
  }
  const hashAt = target.indexOf("#");
  const path = hashAt === -1 ? target : target.slice(0, hashAt);
  const hash = hashAt === -1 ? "" : target.slice(hashAt);
  const repoPath = posix.normalize(posix.join(posix.dirname(from), decodeURI(path))).replace(/\/$/, "");
  if (repoPath.startsWith("..")) return target;
  const page = sitePath(repoPath);
  if (page) return page + hash;
  return githubUrl(repoPath, isDirectory(repoPath)) + hash;
}

// Rewrites inline links and link definitions outside fenced code blocks and inline code.
export function rewriteLinks(markdown: string, from: string, isDirectory: (repoPath: string) => boolean): string {
  let fenceMarks: string | undefined;
  return markdown
    .split("\n")
    .map((line) => {
      const opener = line.match(/^\s*(`{3,}|~{3,})/);
      if (opener) {
        if (fenceMarks === undefined) fenceMarks = opener[1];
        else if (opener[1][0] === fenceMarks[0] && opener[1].length >= fenceMarks.length) fenceMarks = undefined;
        return line;
      }
      if (fenceMarks !== undefined) return line;
      const definition = line.match(/^(\s{0,3}\[[^\]]+\]:\s+)(\S+)(.*)$/);
      if (definition) return definition[1] + rewriteTarget(definition[2], from, isDirectory) + definition[3];
      // Split on inline code spans so a link-shaped text in code stays as it is.
      return line
        .split(/(`+[^`]*`+)/)
        .map((part, index) =>
          index % 2 === 1
            ? part
            : part.replace(/\]\(([^()\s]*(?:\([^()\s]*\)[^()\s]*)*)((?:\s+"[^"]*")?)\)/g, (_all, target, title) =>
                `](${rewriteTarget(target, from, isDirectory)}${title})`,
              ),
        )
        .join("");
    })
    .join("\n");
}

// ---------- Documents ----------

// Takes the first-level heading as the page title and removes it, because Starlight shows the title itself.
export function splitTitle(markdown: string, fallback: string): { title: string; body: string } {
  const match = markdown.match(/^\s*#\s+(.+?)\s*#*\s*\n/);
  if (!match) return { title: fallback, body: markdown };
  return { title: match[1], body: markdown.slice(match[0].length) };
}

// The first paragraph of a page as plain text, cut at a word to fit a search result: its meta description.
export function summary(markdown: string, limit = 160): string | undefined {
  const paragraph = markdown
    .split(/\n\s*\n/)
    .map((block) => block.trim())
    .find((block) => block !== "" && !/^(#|```|~~~|\||<|>|-\s|\*\s|\d+\.\s|---)/.test(block));
  if (!paragraph) return undefined;
  const text = paragraph
    .replace(/!?\[([^\]]*)\]\([^)]*\)/g, "$1")
    .replace(/[`*_]/g, "")
    .replace(/\s+/g, " ")
    .trim();
  if (text.length <= limit) return text;
  const cut = text.slice(0, limit - 1);
  return `${cut.slice(0, cut.lastIndexOf(" "))}…`;
}

export function documentPage(
  repoPath: string,
  markdown: string,
  isDirectory: (repoPath: string) => boolean,
  extra: Record<string, unknown> = {},
  render: (source: string) => string = drawDiagram,
): string {
  const name = posix.basename(repoPath, ".md");
  const { title, body } = splitTitle(markdown, name);
  const decision = title.match(/^Decision:\s*(.+)$/);
  return (
    frontMatter({
      title: decision ? decision[1].charAt(0).toUpperCase() + decision[1].slice(1) : title,
      description: summary(body),
      editUrl: githubUrl(repoPath, false).replace("/blob/", "/edit/"),
      ...extra,
    }) +
    "\n" +
    renderDiagrams(rewriteLinks(body.trimStart(), repoPath, isDirectory), render)
  );
}

// Draws one Mermaid diagram as SVG with no browser. The colors are CSS variables that theme.css sets.
export function drawDiagram(source: string): string {
  return renderMermaidSync(source, {
    bg: "var(--adlc-diagram-bg)",
    fg: "var(--adlc-diagram-fg)",
    line: "var(--adlc-diagram-line)",
    accent: "var(--adlc-diagram-accent)",
    muted: "var(--adlc-diagram-muted)",
    surface: "var(--adlc-diagram-surface)",
    border: "var(--adlc-diagram-border)",
    font: "MentiText, Inter Variable, system-ui, sans-serif",
    padding: 12,
    transparent: true,
  });
}

// ---------- Lint rules ----------

const MATCHERS: Array<[string, string, string]> = [
  ["query", "Tree-sitter query", "scheme"],
  ["pattern", "Regular expression", "regex"],
  ["nesting", "Nesting limit", "json"],
  ["block", "Block pattern", "regex"],
];

export function ruleSlug(source: string, id: string): string {
  return `${source}/${id}`;
}

function list(values: unknown): string {
  return (values as string[]).map(code).join(", ");
}

export function rulePage(source: RuleSource, rule: Rule): string {
  const sourceUrl = githubUrl(source.file, false);
  const lines: string[] = [];
  lines.push(
    frontMatter({ title: rule.id, description: rule.message }),
  );
  lines.push(`| Severity | Source | Rule id |`, `|---|---|---|`);
  lines.push(`| ${rule.severity} | [${plain(source.file)}](${sourceUrl}) | ${code(rule.id)} |`, "");
  lines.push("## What it finds", "", plain(rule.message), "");
  lines.push("## How to fix it", "", plain(rule.fix), "");

  const where: string[] = [];
  if (Array.isArray(rule.files)) where.push(`- Files: ${list(rule.files)}`);
  if (Array.isArray(rule.grammars)) where.push(`- Grammars: ${list(rule.grammars)}`);
  if (Array.isArray(rule.exclude)) where.push(`- Skips: ${list(rule.exclude)}`);
  if (typeof rule.tests === "string") {
    const tests: Record<string, string> = { include: "test files and other files", skip: "only files that are not tests", only: "only test files" };
    where.push(`- Tests: ${tests[rule.tests] ?? code(rule.tests)}`);
  }
  if (Array.isArray(rule.scope)) where.push(`- Scope: ${list(rule.scope)}`);
  if (rule.fileName === true) where.push("- Matches the file path, not the file text.");
  if (rule.multiline === true) where.push("- The pattern can match across lines.");
  if (rule.listed === true) where.push("- Listed: the review packet shows its findings on changed lines.");
  lines.push("## Where it looks", "");
  lines.push(...(where.length > 0 ? where : ["- Every file that the source covers."]), "");

  lines.push("## How it matches", "");
  for (const [field, label, language] of MATCHERS) {
    const value = rule[field];
    if (value === undefined) continue;
    lines.push(`### ${label}`, "");
    const values = Array.isArray(value) ? value : [value];
    for (const item of values) {
      lines.push(fence(typeof item === "string" ? item : JSON.stringify(item, null, 2), language), "");
    }
  }
  for (const [field, label] of [
    ["requires", "Needs these matches too"],
    ["unless", "Not when these match"],
    ["value", "Checks on the matched value"],
  ]) {
    if (rule[field] !== undefined) lines.push(`### ${label}`, "", fence(JSON.stringify(rule[field], null, 2), "json"), "");
  }
  for (const [field, label] of [
    ["unlessLine", "Not when the line matches"],
    ["unlessFile", "Not when the file matches"],
  ]) {
    if (typeof rule[field] === "string") lines.push(`### ${label}`, "", fence(rule[field] as string, "regex"), "");
  }

  lines.push(
    "## Rule data",
    "",
    `The full rule as ${code(source.file)} holds it. The [lint rule schema](/schemas/adlc-lint-1/) describes every field.`,
    "",
    fence(JSON.stringify(rule, null, 2), "json"),
    "",
  );
  return lines.join("\n");
}

export function rulesIndex(sources: RuleSource[]): string {
  const lines = [
    frontMatter({
      title: "Lint rules",
      description: "Every data-only lint rule that adlc-next ships, from its rule data.",
      sidebar: { order: 0, label: "All rules" },
    }),
    "Each rule is data: a matcher, a message and a fix. This list and each rule page come from the rule files in the repository.",
    "",
  ];
  for (const source of sources) {
    lines.push(`## ${source.name}`, "", `From [${plain(source.file)}](${githubUrl(source.file, false)}).`, "");
    lines.push("| Rule | Severity | What it finds |", "|---|---|---|");
    for (const rule of source.rules) {
      lines.push(`| [${plain(rule.id)}](/rules/${ruleSlug(source.name, rule.id)}/) | ${rule.severity} | ${plain(rule.message).replace(/\n/g, " ")} |`);
    }
    lines.push("");
  }
  return lines.join("\n");
}

export function ruleSourceName(file: string): string {
  const common = file.match(/^crates\/adlc-lint\/rules\/([^/]+)\.json$/);
  if (common) return common[1];
  const pack = file.match(/^packs\/([^/]+)\/lint\.json$/);
  if (pack) return pack[1];
  throw new Error(`${file} is not a lint rule file. Add its path to ruleSourceName in apps/site/scripts/generate.ts.`);
}

export function readRuleSources(root: string): RuleSource[] {
  const files = [
    ...listDir(root, "crates/adlc-lint/rules").filter((name) => name.endsWith(".json")).map((name) => `crates/adlc-lint/rules/${name}`),
    ...listDir(root, "packs")
      .map((name) => `packs/${name}/lint.json`)
      .filter((file) => existsSync(join(root, file))),
  ];
  const sources = files.map((file) => {
    const data = JSON.parse(readFileSync(join(root, file), "utf8")) as { schema?: string; rules?: Rule[] };
    if (data.schema !== "adlc.lint/1" || !Array.isArray(data.rules)) {
      throw new Error(`${file} is not an adlc.lint/1 document. Fix the file, or remove it from the rule paths.`);
    }
    return { name: ruleSourceName(file), file, rules: data.rules };
  });
  const names = new Set<string>();
  for (const source of sources) {
    if (names.has(source.name)) {
      throw new Error(`Two lint rule files have the name ${source.name}. Rename one so each rule page has its own path.`);
    }
    names.add(source.name);
    const ids = new Set<string>();
    for (const rule of source.rules) {
      if (!/^[a-z0-9-]+$/.test(rule.id) || ids.has(rule.id)) {
        throw new Error(`${source.file}: rule id ${JSON.stringify(rule.id)} is not a unique lowercase slug. Fix the rule id.`);
      }
      ids.add(rule.id);
    }
  }
  return sources;
}

// ---------- Schemas ----------

export function schemaPage(file: string, text: string): string {
  const schema = JSON.parse(text) as { title?: string; description?: string; $id?: string };
  const name = posix.basename(file, ".schema.json");
  const lines = [
    frontMatter({ title: schema.title ?? name, description: schema.description }),
    "| Schema | File |",
    "|---|---|",
    `| ${code(schema.$id ?? name)} | [${plain(file)}](${githubUrl(file, false)}) |`,
    "",
  ];
  if (schema.description) lines.push(plain(schema.description), "");
  lines.push("## The schema", "", fence(text, "json"), "");
  return lines.join("\n");
}

// ---------- Posts ----------

export const POSTS_DIR = "apps/site/posts";

// A post file name is its date and its page name: apps/site/posts/2026-12-06-some-name.md.
const POST_FILE = /^apps\/site\/posts\/(\d{4}-\d{2}-\d{2})-([a-z0-9]+(?:-[a-z0-9]+)*)\.md$/;

export type Post = { file: string; date: string; slug: string; title: string; body: string };

const MONTHS = ["January", "February", "March", "April", "May", "June", "July", "August", "September", "October", "November", "December"];

// A date such as 2026-12-06 in words: 6 December 2026.
export function dateInWords(date: string): string {
  const [year, month, day] = date.split("-").map(Number);
  return `${day} ${MONTHS[month - 1]} ${year}`;
}

// Reads one post. The file name gives the date and the page name. The first-level heading gives the title.
export function readPost(file: string, markdown: string): Post {
  const match = file.match(POST_FILE);
  const real = match !== null && !Number.isNaN(Date.parse(`${match[1]}T00:00:00Z`)) &&
    new Date(`${match[1]}T00:00:00Z`).toISOString().slice(0, 10) === match[1];
  if (!match || !real) {
    throw new Error(`${file} is not a post file name. Name it ${POSTS_DIR}/YYYY-MM-DD-name.md, with a real date and a lowercase name.`);
  }
  if (/^\s*---\s*\n/.test(markdown)) {
    throw new Error(`${file} has front matter. Remove it: the file name gives the date and the first # heading gives the title.`);
  }
  const { title, body } = splitTitle(markdown, "");
  if (title === "") throw new Error(`${file} has no title. Start the post with a first-level heading: # Title.`);
  return { file, date: match[1], slug: match[2], title, body };
}

// Reads every post, newest first. Two posts with the same name would share a page, so that fails.
export function readPosts(root: string): Post[] {
  const posts = listDir(root, POSTS_DIR)
    .filter((name) => name.endsWith(".md"))
    .map((name) => {
      const file = `${POSTS_DIR}/${name}`;
      return readPost(file, readFileSync(join(root, file), "utf8"));
    })
    .sort((a, b) => b.date.localeCompare(a.date) || a.slug.localeCompare(b.slug));
  const slugs = new Set<string>();
  for (const post of posts) {
    if (slugs.has(post.slug)) {
      throw new Error(`Two posts have the name ${post.slug}. Rename one so each post has its own page.`);
    }
    slugs.add(post.slug);
  }
  return posts;
}

export function postPage(post: Post, order: number, isDirectory: (repoPath: string) => boolean): string {
  return (
    frontMatter({
      title: post.title,
      description: summary(post.body),
      editUrl: githubUrl(post.file, false).replace("/blob/", "/edit/"),
      sidebar: { order },
    }) +
    "\n" +
    `Posted on ${dateInWords(post.date)}.\n\n` +
    rewriteLinks(post.body.trimStart(), post.file, isDirectory)
  );
}

export function postsIndex(posts: Post[]): string {
  const lines = [
    frontMatter({
      title: "Posts",
      description: "News and notes about adlc-next, newest first.",
      sidebar: { order: 0, label: "All posts" },
    }),
    `Each post is a Markdown file in [${plain(POSTS_DIR)}](${githubUrl(POSTS_DIR, true)}). The newest post comes first.`,
    "",
  ];
  if (posts.length === 0) lines.push("There are no posts yet.", "");
  for (const post of posts) lines.push(`- ${dateInWords(post.date)}: [${plain(post.title)}](/posts/${post.slug}/)`);
  lines.push("");
  return lines.join("\n");
}

// ---------- The factory diagram ----------

// The core's step rules, read from the Rust source at build time, so the diagram on the home page cannot drift.
export const STEPS_FILE = "crates/adlc-signals/src/steps.rs";

export type StepRules = { order: string[]; built: string[]; tail: string[]; afterMinimal: string[]; addedBy: Record<string, string[]> };

function rustList(source: string, name: string): string[] {
  const match = source.match(new RegExp(`pub const ${name}: &\\[&str\\] = &\\[([^\\]]*)\\];`));
  if (!match) throw new Error(`${STEPS_FILE} has no ${name} list. Update readStepRules in apps/site/scripts/generate.ts.`);
  return [...match[1].matchAll(/"([a-z-]+)"/g)].map((item) => item[1]);
}

// SignalId::BehaviorChange becomes behavior-change, the id that tickets and docs use.
const signalName = (variant: string) => variant.replace(/[A-Z]/g, (char, at) => (at === 0 ? "" : "-") + char.toLowerCase());

export function readStepRules(source: string): StepRules {
  const body = source.match(/pub fn added_by\(id: SignalId\)[^{]*\{\s*match id \{([\s\S]*?)\n    \}\n\}/);
  if (!body) throw new Error(`${STEPS_FILE} has no added_by match. Update readStepRules in apps/site/scripts/generate.ts.`);
  const addedBy: Record<string, string[]> = {};
  for (const arm of body[1].matchAll(/SignalId::(\w+) => &\[([^\]]*)\]/g)) {
    addedBy[signalName(arm[1])] = [...arm[2].matchAll(/"([a-z-]+)"/g)].map((item) => item[1]);
  }
  if (Object.keys(addedBy).length === 0) {
    throw new Error(`${STEPS_FILE}: added_by names no signal. Update readStepRules in apps/site/scripts/generate.ts.`);
  }
  return {
    order: rustList(source, "ORDER"),
    built: rustList(source, "BUILT"),
    tail: rustList(source, "TAIL"),
    afterMinimal: rustList(source, "AFTER_MINIMAL"),
    addedBy,
  };
}

// The steps that a run with these signals gets, as the core's derive() in steps.rs orders them.
export function stepsFor(rules: StepRules, signals: string[]): string[] {
  const wanted = new Set<string>();
  for (const signal of signals) {
    const steps = rules.addedBy[signal];
    if (!steps) throw new Error(`${signal} is not a signal in ${STEPS_FILE}. Fix the example in apps/site/scripts/generate.ts.`);
    for (const step of steps) wanted.add(step);
  }
  if (signals.includes("existing-work")) wanted.delete("test-first");
  // Like the core, the site shows only the steps that this version builds.
  const built = (step: string) => rules.built.includes(step);
  // A run that wants only checks of the committed change, such as a dependency bump, keeps the minimal path.
  if ([...wanted].every((step) => rules.afterMinimal.includes(step))) {
    const after = rules.afterMinimal.filter((step) => wanted.has(step));
    return ["minimal", ...["static-checks", ...after].filter(built), ...rules.tail];
  }
  for (const step of ["plan", "build", "static-checks"]) wanted.add(step);
  return [...rules.order.filter((step) => wanted.has(step) && built(step)), ...rules.tail];
}

// The example changes on the home page, each with the signals that the core would find.
export const FACTORY_EXAMPLES = [
  { id: "typo", label: "✏️ Fix a typo", signals: [], why: "No risk found. The agent just makes it, and the core still checks it." },
  { id: "dependency", label: "📦 Bump a dependency", signals: ["dependency-change"], why: "Only versions move. The agent just makes it, and the core looks up known advisories." },
  { id: "feature", label: "✨ Add a product feature", signals: ["behavior-change"], why: "Behavior changes. Tests fail first, planted bugs test the tests, reviewers attack." },
  { id: "ci", label: "⚙️ Change CI", signals: ["trust-root-change"], why: "It changes the factory. You approve the plan, and a second model reviews." },
  { id: "payments", label: "💳 Replace payments API", signals: ["behavior-change", "sensitive-code"], why: "Payments code marked sensitive. You approve the plan, and a second model reviews." },
  // Not a kind of change: the fullest path, with an example model on each step.
  { id: "models", label: "🧠 A model per step", signals: ["behavior-change", "sensitive-code"], models: true, why: "Each step can run on its own model. These are examples: you choose them once, in the config." },
];

export function factoryData(rules: StepRules) {
  return { examples: FACTORY_EXAMPLES.map((example) => ({ ...example, steps: stepsFor(rules, example.signals) })) };
}

// ---------- Diagrams ----------

// Replaces each ```mermaid block outside other code with an inline SVG, drawn at build time.
// The SVG takes its colors from CSS variables, so it follows the light and dark theme.
export function renderDiagrams(markdown: string, render: (source: string) => string): string {
  return markdown.replace(/^```mermaid\n([\s\S]*?)\n```$/gm, (_all, source: string) => {
    const svg = render(source)
      .replace(/@import url\([^)]*\);/g, "")
      .replace(/\n\s*/g, " ");
    return `<figure class="adlc-diagram">${svg}</figure>`;
  });
}

// ---------- For agents ----------

export function llmsText(pages: Page[], site: string): string {
  const titleOf = (page: Page) => page.text.match(/^title: (".*")$/m)?.[1];
  const link = (path: string) => {
    const page = pages.find((entry) => entry.path === path);
    const title = page && titleOf(page) ? JSON.parse(titleOf(page)!) : path;
    return `- [${title}](${site}/${path.replace(/\.md$/, "/").replace(/index\/$/, "")})`;
  };
  const rank = (path: string) => {
    const at = GUIDE_ORDER.indexOf(path.replace(/^guides\/|\.md$/g, ""));
    return at === -1 ? GUIDE_ORDER.length : at;
  };
  const guides = pages
    .filter((page) => page.path.startsWith("guides/"))
    .sort((a, b) => rank(a.path) - rank(b.path) || a.path.localeCompare(b.path))
    .map((page) => link(page.path));
  return [
    "# ADLC",
    "",
    "> ADLC takes a code change from request to reviewed pull request. AI agents write the plan, the tests and the code.",
    "> A separate program, the core, checks each step itself and signs what passed into git. A CI check verifies the",
    "> signed record before merge. A change gets only the steps that its risk needs. The public release is in early 2027.",
    "",
    "The command is `adlc-next`. The docs use that name.",
    "",
    "Read the full text of every guide and the contract in one file: " + `${site}/llms-full.txt`,
    "",
    "## Guides",
    "",
    ...guides,
    "",
    "## Reference",
    "",
    link("contract.md"),
    link("rules/index.md"),
    "",
  ].join("\n");
}

export function llmsFullText(root: string): string {
  const files = [...GUIDE_ORDER.map((name) => `docs/${name}.md`), "docs/contract.md"].filter((file) => existsSync(join(root, file)));
  return files.map((file) => `<!-- ${file} -->\n\n${readFileSync(join(root, file), "utf8").trim()}\n`).join("\n");
}

// ---------- The whole site ----------

function listDir(root: string, dir: string): string[] {
  const full = join(root, dir);
  return existsSync(full) ? readdirSync(full).sort() : [];
}

export function buildPages(root: string): Page[] {
  const isDirectory = (repoPath: string) => {
    try {
      return statSync(join(root, repoPath)).isDirectory();
    } catch {
      return false;
    }
  };
  const pages: Page[] = [];

  for (const name of listDir(root, "docs").filter((file) => file.endsWith(".md"))) {
    const slug = name.replace(/\.md$/, "");
    const order = GUIDE_ORDER.indexOf(slug);
    const extra = slug === "contract" ? {} : { sidebar: { order: order === -1 ? GUIDE_ORDER.length : order } };
    const dir = slug === "contract" ? "" : "guides/";
    pages.push({ path: `${dir}${slug}.md`, text: documentPage(`docs/${name}`, readFileSync(join(root, "docs", name), "utf8"), isDirectory, extra) });
  }
  for (const name of listDir(root, "docs/decisions").filter((file) => file.endsWith(".md"))) {
    const repoPath = `docs/decisions/${name}`;
    pages.push({ path: `decisions/${name}`, text: documentPage(repoPath, readFileSync(join(root, repoPath), "utf8"), isDirectory) });
  }

  const posts = readPosts(root);
  pages.push({ path: "posts/index.md", text: postsIndex(posts) });
  posts.forEach((post, index) => {
    pages.push({ path: `posts/${post.slug}.md`, text: postPage(post, index + 1, isDirectory) });
  });

  const sources = readRuleSources(root);
  pages.push({ path: "rules/index.md", text: rulesIndex(sources) });
  for (const source of sources) {
    for (const rule of source.rules) {
      pages.push({ path: `rules/${ruleSlug(source.name, rule.id)}.md`, text: rulePage(source, rule) });
    }
  }

  for (const crate of listDir(root, "crates")) {
    for (const name of listDir(root, `crates/${crate}/schema`).filter((file) => file.endsWith(".schema.json"))) {
      const file = `crates/${crate}/schema/${name}`;
      pages.push({ path: `schemas/${schemaSlug(name.replace(/\.schema\.json$/, ""))}.md`, text: schemaPage(file, readFileSync(join(root, file), "utf8")) });
    }
  }
  return pages;
}

// Removes the pages of the last run, so a deleted rule or document loses its page.
export function writePages(out: string, pages: Page[]): void {
  for (const entry of listDir(out, ".")) {
    if (entry !== "index.mdx") rmSync(join(out, entry), { recursive: true, force: true });
  }
  for (const page of pages) {
    const target = join(out, page.path);
    mkdirSync(dirname(target), { recursive: true });
    writeFileSync(target, page.text);
  }
}

if (import.meta.main) {
  try {
    const site = join(import.meta.dirname, "..");
    const root = join(site, "..", "..");
    const out = join(site, "src", "content", "docs");
    const pages = RELEASED ? buildPages(root) : [];
    writePages(out, pages);
    const data = join(site, "src", "data");
    mkdirSync(data, { recursive: true });
    const rules = readStepRules(readFileSync(join(root, STEPS_FILE), "utf8"));
    writeFileSync(join(data, "factory.json"), JSON.stringify(factoryData(rules), null, 2) + "\n");
    const llms = join(site, "public", "llms.txt");
    const llmsFull = join(site, "public", "llms-full.txt");
    if (RELEASED) {
      writeFileSync(llms, llmsText(pages, SITE));
      writeFileSync(llmsFull, llmsFullText(root));
    } else {
      rmSync(llms, { force: true });
      rmSync(llmsFull, { force: true });
    }
    console.log(`Wrote ${pages.length} pages to ${relative(process.cwd(), out) || "."} and the factory data${RELEASED ? " and llms files" : ""}.`);
  } catch (error) {
    console.error(error instanceof Error ? error.message : "Could not generate the site pages. Run node scripts/generate.ts in apps/site.");
    process.exitCode = 1;
  }
}
