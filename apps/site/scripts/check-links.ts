// Checks the built site in dist/: every link to a page of the site must name a page that exists,
// and every #anchor must name an id on that page. A generated page cannot break a link without a failed build.
import { existsSync, readFileSync, readdirSync } from "node:fs";
import { join, relative, resolve, sep } from "node:path";

export type Site = Map<string, { ids: Set<string>; links: string[] }>;

// &amp; comes last, so an escaped entity such as &amp;lt; stays the text &lt;.
export const decode = (text: string) =>
  text.replace(/&quot;/g, '"').replace(/&#39;/g, "'").replace(/&lt;/g, "<").replace(/&gt;/g, ">").replace(/&amp;/g, "&");

// The path inside dist/, or undefined when the path leaves it. Pages and links never read outside the build output.
export function inside(dist: string, path: string): string | undefined {
  const root = resolve(dist);
  const full = resolve(root, "." + sep + path);
  return full === root || full.startsWith(root + sep) ? full : undefined;
}

export function readSite(dist: string): Site {
  const site: Site = new Map();
  const walk = (dir: string) => {
    for (const entry of readdirSync(dir, { withFileTypes: true })) {
      const path = inside(dist, relative(dist, join(dir, entry.name)));
      // Only real folders and files under dist/; a symbolic link is never followed.
      if (path === undefined) continue;
      if (entry.isDirectory()) walk(path);
      else if (entry.isFile() && entry.name.endsWith(".html")) {
        const html = readFileSync(path, "utf8");
        site.set("/" + relative(dist, path).split("\\").join("/"), {
          ids: new Set([...html.matchAll(/\sid="([^"]+)"/g)].map((match) => decode(match[1]))),
          links: [...html.matchAll(/\shref="([^"]+)"/g)].map((match) => decode(match[1])),
        });
      }
    }
  };
  walk(dist);
  return site;
}

// Returns one line for each broken link: the page, then the link.
export function brokenLinks(site: Site, assetExists: (path: string) => boolean): string[] {
  const broken: string[] = [];
  for (const [page, { ids, links }] of site) {
    for (const link of links) {
      if (link.startsWith("#")) {
        const id = decodeURIComponent(link.slice(1));
        if (id !== "" && id !== "_top" && !ids.has(id)) broken.push(`${page}: ${link}`);
        continue;
      }
      if (!link.startsWith("/") || link.startsWith("//")) continue;
      const [path, anchor] = link.split("#", 2);
      const file = path.endsWith("/") ? `${path}index.html` : path;
      const target = site.get(decodeURIComponent(file));
      if (!target) {
        if (!assetExists(decodeURIComponent(path))) broken.push(`${page}: ${link}`);
        continue;
      }
      if (anchor && !target.ids.has(decodeURIComponent(anchor))) broken.push(`${page}: ${link}`);
    }
  }
  return broken.sort();
}

if (import.meta.main) {
  const dist = join(import.meta.dirname, "..", "dist");
  if (!existsSync(dist)) {
    console.error("No dist/ folder. Run pnpm build in apps/site first.");
    process.exitCode = 1;
  } else {
    const site = readSite(dist);
    const broken = brokenLinks(site, (path) => {
      const file = inside(dist, path);
      return file !== undefined && existsSync(file);
    });
    if (broken.length > 0) {
      console.error(`${broken.length} broken links. Fix the link in the source document or in scripts/generate.ts:\n${broken.join("\n")}`);
      process.exitCode = 1;
    } else {
      console.log(`Checked the links of ${site.size} pages.`);
    }
  }
}
