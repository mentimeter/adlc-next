import assert from "node:assert/strict";
import { spawnSync } from "node:child_process";
import { existsSync, readFileSync, readdirSync } from "node:fs";
import { join } from "node:path";
import test from "node:test";
import { RELEASED } from "../src/release.ts";

const site = join(import.meta.dirname, "..");
const dist = join(site, "dist");

test("the build publishes the home page and only the content allowed by the release", () => {
  const build = spawnSync("pnpm", ["run", "build"], { cwd: site, encoding: "utf8" });
  assert.equal(build.status, 0, `${build.stdout}\n${build.stderr}`);

  const home = readFileSync(join(dist, "index.html"), "utf8");
  const assets = [...home.matchAll(/(?:href|src)="(\/_astro\/[^"?#]+|\/favicon\.svg)"/g)];
  assert.ok(assets.length > 0, "The home page must reference its assets");
  for (const [, asset] of assets) {
    assert.ok(existsSync(join(dist, asset)), `Missing home page asset: ${asset}`);
  }

  for (const [path, present] of [
    ["guides/getting-started/index.html", RELEASED],
    ["contract/index.html", RELEASED],
    ["rules/index.html", RELEASED],
    ["schemas/adlc-lint-1/index.html", RELEASED],
    ["posts/index.html", RELEASED],
    ["llms.txt", RELEASED],
    ["llms-full.txt", RELEASED],
    ["pagefind", RELEASED],
  ] as const) {
    assert.equal(existsSync(join(dist, path)), present, path);
  }

  if (!RELEASED) {
    assert.deepEqual(readdirSync(dist).sort(), [
      "_astro", "favicon.svg", "index.html", "og.png", "robots.txt", "sitemap-0.xml", "sitemap-index.xml",
    ]);
    const html = (dir: string): string[] => readdirSync(dir, { withFileTypes: true }).flatMap((entry) => {
      const path = join(dir, entry.name);
      return entry.isDirectory() ? html(path) : entry.name.endsWith(".html") ? [path] : [];
    });
    assert.deepEqual(html(dist), [join(dist, "index.html")]);
    assert.doesNotMatch(home, /href="\/llms\.txt"/);
    const sitemap = readFileSync(join(dist, "sitemap-0.xml"), "utf8");
    assert.deepEqual([...sitemap.matchAll(/<loc>([^<]+)<\/loc>/g)].map((match) => new URL(match[1]).pathname), ["/"]);
  }
});
