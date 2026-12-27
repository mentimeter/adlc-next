// @ts-check
import { defineConfig, passthroughImageService } from "astro/config";
import starlight from "@astrojs/starlight";
import { readdirSync, readFileSync, writeFileSync } from "node:fs";
import { join } from "node:path";
import { fileURLToPath } from "node:url";
import { RELEASED } from "./src/release.ts";

const SITE = "https://adlc.mentimeter.app";
// Search engines stay out until the launch. Set this to true to let them index the site: the build then drops the
// noindex tag and writes a robots.txt that allows every page and names the sitemap.
const SEARCH_ENGINES = false;

const ROBOTS = SEARCH_ENGINES
  ? `User-agent: *\nAllow: /\n\nSitemap: ${SITE}/sitemap-index.xml\n`
  : `User-agent: *\n${RELEASED ? "Allow: /llms.txt\nAllow: /llms-full.txt\n" : ""}Disallow: /\n`;
const DESCRIPTION = "Code is cheap. Trust is not. ADLC checks every step your agents take, and signs what it can prove.";

// After the build, every link that leaves the site gets rel="noopener noreferrer", and every box that can scroll
// sideways (a table, a diagram, a code block) gets a tab stop, so a keyboard can scroll it.
export function safeLinks(html) {
  return html
    .replace(/<(table|pre)\b(?![^>]*\stabindex=)/g, '<$1 tabindex="0"')
    .replace(/<figure class="adlc-diagram">/g, '<figure class="adlc-diagram" tabindex="0" aria-label="Diagram">')
    // The search shortcut is already in aria-keyshortcuts; hide its visible keys from the button's name.
    .replace(/<kbd class="sl-hidden md:sl-flex"/g, '<kbd aria-hidden="true" class="sl-hidden md:sl-flex"')
    .replace(/<a\b[^>]*>/g, (tag) => {
    const href = tag.match(/\shref="([^"]*)"/)?.[1] ?? "";
    if (!/^https?:\/\//.test(href) || URL.parse(href)?.origin === SITE) return tag;
    const rel = tag.match(/\srel="([^"]*)"/);
    if (!rel) return tag.replace(/^<a\b/, '<a rel="noopener noreferrer"');
    const words = new Set([...rel[1].split(/\s+/).filter(Boolean), "noopener", "noreferrer"]);
    return tag.replace(rel[0], ` rel="${[...words].join(" ")}"`);
  });
}

const externalLinks = {
  name: "external-links",
  hooks: {
    "astro:build:done": ({ dir }) => {
      const walk = (folder) => {
        for (const entry of readdirSync(folder, { withFileTypes: true })) {
          const path = join(folder, entry.name);
          if (entry.isDirectory()) walk(path);
          else if (entry.name.endsWith(".html")) writeFileSync(path, safeLinks(readFileSync(path, "utf8")));
        }
      };
      walk(fileURLToPath(dir));
      writeFileSync(join(fileURLToPath(dir), "robots.txt"), ROBOTS);
    },
  },
};

// A static site. When released, scripts/generate.ts writes every page except the home page before the build.
export default defineConfig({
  site: SITE,
  output: "static",
  // The site has no images to optimize, so the build needs no native image library.
  image: { service: passthroughImageService() },
  telemetry: false,
  integrations: [
    externalLinks,
    starlight({
      title: "ADLC",
      description: DESCRIPTION,
      logo: { light: "./src/assets/logo-light.svg", dark: "./src/assets/logo-dark.svg", alt: "" },
      favicon: "/favicon.svg",
      pagefind: RELEASED,
      disable404Route: !RELEASED,
      // No GitHub link until the release.
      head: [
        ...(SEARCH_ENGINES ? [] : [{ tag: "meta", attrs: { name: "robots", content: "noindex, nofollow" } }]),
        { tag: "meta", attrs: { property: "og:type", content: "website" } },
        { tag: "meta", attrs: { property: "og:image", content: `${SITE}/og.png` } },
        { tag: "meta", attrs: { property: "og:image:width", content: "1200" } },
        { tag: "meta", attrs: { property: "og:image:height", content: "630" } },
        { tag: "meta", attrs: { property: "og:image:alt", content: "Code is cheap. Trust is not. ADLC, public release early 2027." } },
        { tag: "meta", attrs: { name: "twitter:image", content: `${SITE}/og.png` } },
        { tag: "meta", attrs: { name: "theme-color", content: "#ffffff", media: "(prefers-color-scheme: light)" } },
        { tag: "meta", attrs: { name: "theme-color", content: "#181310", media: "(prefers-color-scheme: dark)" } },
        { tag: "link", attrs: { rel: "preconnect", href: "https://static.mentimeter.com", crossorigin: "" } },
        ...(RELEASED ? [{ tag: "link", attrs: { rel: "alternate", type: "text/plain", href: "/llms.txt", title: "ADLC for agents" } }] : []),
      ],
      components: {
        Hero: "./src/components/Hero.astro",
        SocialIcons: "./src/components/SocialIcons.astro",
        Footer: "./src/components/Footer.astro",
        Search: "./src/components/Search.astro",
        ThemeSelect: "./src/components/ThemeSelect.astro",
      },
      customCss: [
        "@fontsource-variable/inter",
        "@fontsource-variable/jetbrains-mono",
        "./src/styles/tokens.css",
        "./src/styles/theme.css",
      ],
      sidebar: RELEASED ? [
        { label: "Guides", items: [{ autogenerate: { directory: "guides" } }] },
        { label: "Contract", link: "/contract/" },
        {
          label: "Reference",
          items: [
            { label: "Lint rules", collapsed: true, items: [{ autogenerate: { directory: "rules", collapsed: true } }] },
            { label: "Schemas", collapsed: true, items: [{ autogenerate: { directory: "schemas" } }] },
            { label: "Decisions", collapsed: true, items: [{ autogenerate: { directory: "decisions" } }] },
          ],
        },
      ] : [],
    }),
  ],
});
