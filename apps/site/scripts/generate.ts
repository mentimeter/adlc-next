// Writes the generated pages of the site from the repository, before `astro build` runs.
// Every page under src/content/docs comes from here, except the home page. The pages are not kept in git.
//
// - docs/*.md and docs/decisions/*.md become guide and decision pages.
// - Each lint rule in crates/adlc-lint/rules/*.json and packs/*/lint.json becomes one page.
// - Each JSON schema in crates/*/schema/*.schema.json becomes one page.
// - Each post in apps/site/posts/<date>-<name>.md becomes one page, and the posts index lists them all.
//
// A new lint rule, document, schema or post gets its page with no change to the site.
import { existsSync, mkdirSync, readFileSync, readdirSync, rmSync, statSync, writeFileSync } from "node:fs";
import { dirname, join, posix, relative } from "node:path";

export const REPOSITORY = "https://github.com/mentimeter/adlc-next";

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

export function documentPage(
  repoPath: string,
  markdown: string,
  isDirectory: (repoPath: string) => boolean,
  extra: Record<string, unknown> = {},
): string {
  const name = posix.basename(repoPath, ".md");
  const { title, body } = splitTitle(markdown, name);
  const decision = title.match(/^Decision:\s*(.+)$/);
  return (
    frontMatter({
      title: decision ? decision[1].charAt(0).toUpperCase() + decision[1].slice(1) : title,
      editUrl: githubUrl(repoPath, false).replace("/blob/", "/edit/"),
      ...extra,
    }) +
    "\n" +
    rewriteLinks(body.trimStart(), repoPath, isDirectory)
  );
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
    const pages = buildPages(root);
    writePages(out, pages);
    console.log(`Wrote ${pages.length} pages to ${relative(process.cwd(), out) || "."}.`);
  } catch (error) {
    console.error(error instanceof Error ? error.message : "Could not generate the site pages. Run node scripts/generate.ts in apps/site.");
    process.exitCode = 1;
  }
}
