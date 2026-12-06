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
pnpm --filter site test         # tests the page generator
```

- `pnpm --filter site dev` serves the site on your machine.
- The build uses only the public npm registry. It needs no token.

## Where the pages come from

[generate.ts](scripts/generate.ts) writes the pages into `src/content/docs/` before each build. Git does not keep
them. Only the home page, [index.mdx](src/content/docs/index.mdx), is kept in git.

| Source in the repository | Page on the site |
|---|---|
| [docs/contract.md](../../docs/contract.md) | `/contract/` |
| Each other `docs/*.md` file | `/guides/<name>/` |
| Each `docs/decisions/*.md` file | `/decisions/<name>/` |
| Each rule in [crates/adlc-lint/rules/](../../crates/adlc-lint/rules) and `packs/<pack>/lint.json` | `/rules/<file or pack>/<rule id>/` |
| Each `crates/*/schema/*.schema.json` file | `/schemas/<name>/` |
| Each [posts/](posts) file, named `YYYY-MM-DD-<name>.md` | `/posts/<name>/` |

- A new rule, document, schema or post gets its page with no change to the site.
- A post has no front matter. Its file name gives the date and its first heading gives the title. The newest post
  comes first.
- A link to a page that the site has stays on the site. A link to any other repository file goes to GitHub.
- [CI](../../.github/workflows/ci.yml) runs the `site` job when a pull request changes a path that the site reads.
  [ci-changes.ts](../../.github/scripts/ci-changes.ts) lists those paths.

## The look

- [tokens.css](src/styles/tokens.css) holds the design tokens as CSS variables: colors, type scale, spacing and
  radius. [theme.css](src/styles/theme.css) maps them onto Starlight. No private design system is used or copied.
- The fonts are Inter and JetBrains Mono. Both have the SIL Open Font License. They come from npm packages at build
  time. Do not add font files to git.

## Set up the Vercel preview

A person with access to the Vercel team does these steps once. The preview stays private until the repository is
public. Do not add a custom domain yet.

1. In Vercel, add a new project and import this GitHub repository.
2. Set **Root Directory** to `apps/site`. Keep **Include files outside the root directory in the Build Step** on. The
   build reads `docs/`, `crates/` and `packs/`.
3. Set **Framework Preset** to Astro. Keep the default build command (`pnpm run build`) and output folder (`dist`).
4. Set the **Node.js Version** to 24.x in the project settings.
5. Set the environment variable `ENABLE_EXPERIMENTAL_COREPACK` to `1`, so that Vercel uses the pnpm version in
   `packageManager`.
6. Set **Production Branch** to `main`. Each push to `main` then deploys.
7. Under **Deployment Protection**, turn on **Vercel Authentication**. Choose the scope that covers every deployment,
   including the production `vercel.app` address. If your plan does not offer that scope, do not share the
   production address.
8. Do not add a registry token or any other secret. The build does not need one.

To check the setup, open the preview address and the production `vercel.app` address in a private browser window.
Both must ask you to sign in to Vercel.
