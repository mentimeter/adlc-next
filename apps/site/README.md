# The website

A static site made with [Astro](https://astro.build) and the [Starlight](https://starlight.astro.build) docs theme.
The site is built from the repository, so it cannot drift from the code.
[Website and workspace](../../docs/decisions/website-and-workspace.md) records the decision and what still waits.

## Build it

You need Node 24 and pnpm. [Corepack](https://nodejs.org/api/corepack.html) installs the pnpm version that
`packageManager` in the root [package.json](../../package.json) names.

```sh
corepack enable pnpm
pnpm install --frozen-lockfile
pnpm --filter site build        # writes dist/
pnpm --filter site check-links  # checks every link in dist/
pnpm --filter site test         # tests the page generator and the build
```

- `pnpm --filter site dev` serves the site on your machine.
- The build uses only the public npm registry. It needs no token.

## Where the pages come from

[generate.ts](scripts/generate.ts) writes the pages into `src/content/docs/` before each full-site build. Git does not
keep them. Only the home page, [index.mdx](src/content/docs/index.mdx), is kept in git.

Until the release, the build publishes only the home page and its assets. It keeps the source documents but does not
generate their pages or the agent-readable files. Set `RELEASED` to `true` in [release.ts](src/release.ts) to publish
them and show their links.

| Source in the repository | Page on the site |
|---|---|
| [docs/contract.md](../../docs/contract.md) | `/contract/` |
| Each other `docs/*.md` file | `/guides/<name>/` |
| Each `docs/decisions/*.md` file | `/decisions/<name>/` |
| Each rule in [crates/adlc-lint/rules/](../../crates/adlc-lint/rules) and `packs/<pack>/lint.json` | `/rules/<file or pack>/<rule id>/` |
| Each `crates/*/schema/*.schema.json` file | `/schemas/<name>/` |
| Each `posts/` file, named `YYYY-MM-DD-<name>.md` | `/posts/<name>/` |
| The step rules in [steps.rs](../../crates/adlc-signals/src/steps.rs) | The factory diagram on the home page |
| Each guide and the contract | `/llms.txt` and `/llms-full.txt`, for agents |

- A new rule, document, schema or post gets its page with no change to the site.
- A ```` ```mermaid ```` block in a document becomes an SVG diagram at build time, with no browser. Its colors follow
  the light and dark theme.
- The home page shows, for each example change, the steps that the core's rules give it. When the rules change, the
  diagram changes in the next build.
- A post has no front matter. Its file name gives the date and its first heading gives the title. The newest post
  comes first.
- A link to a page that the site has stays on the site. A link to any other repository file goes to GitHub.
- [CI](../../.github/workflows/ci.yml) runs the `site` job when a pull request changes a path that the site reads.
  [ci-changes.ts](../../.github/scripts/ci-changes.ts) lists those paths.

## The look

- The site uses a slim subset of Mentimeter's design language, in a light and a dark theme.
- [tokens.css](src/styles/tokens.css) holds the design tokens as CSS variables: colors, fonts, type scale, spacing,
  radius and motion. [theme.css](src/styles/theme.css) maps them onto Starlight.
- The text fonts are Mentimeter's, loaded from Mentimeter's font server. Inter and JetBrains Mono come from npm
  packages as the fallback and the code font. Do not add font files to git.
- The home page is [index.mdx](src/content/docs/index.mdx) with the components in [src/components](src/components).
  Every animation plays once and respects the reader's reduced-motion setting.
- [og.png](public/og.png) is the preview image for links. It is a 1200 × 630 screenshot of
  [og.html](scripts/og.html).
- Search engines stay out until the launch: a `noindex` tag on each page and a `robots.txt` that disallows crawling.
  Once released, `robots.txt` allows the agent-readable files. To let search engines in, set `SEARCH_ENGINES` to `true`
  in [astro.config.mjs](astro.config.mjs).
- Each docs page gets its first paragraph as its search description. The home page has structured data for search
  engines, and the build writes a sitemap.

## Set up the Vercel project

A person with access to the Vercel team does these steps once. The site is public at
[adlc.mentimeter.app](https://adlc.mentimeter.app).

1. In Vercel, add a new project and import this GitHub repository.
2. Set **Root Directory** to `apps/site`. Keep **Include files outside the root directory in the Build Step** on. The
   build reads `docs/`, `crates/` and `packs/`.
3. Set **Framework Preset** to Astro. Keep the default build command (`pnpm run build`) and output folder (`dist`).
4. Set the **Node.js Version** to 24.x in the project settings.
5. Set the environment variable `ENABLE_EXPERIMENTAL_COREPACK` to `1`, so that Vercel uses the pnpm version in
   `packageManager`.
6. Set **Production Branch** to `main`. Each push to `main` then deploys.
7. Add the domain `adlc.mentimeter.app` to the project.
8. Under **Deployment Protection**, turn on **Vercel Authentication** for every deployment except the custom domain.
9. Do not add a registry token or any other secret. The build does not need one.
