# Decision: a website built from the repository, in one pnpm workspace

## Context

The rules, the contract and the schemas of `adlc-next` are readable only as raw files in the repository. A website
written by hand falls behind the code when a rule or a schema changes. The repository also has more than one
JavaScript package, and CI ran every job for every change, even a change to one document.

## Decision

- The website is a static site made with [Astro](https://astro.build) and the
  [Starlight](https://starlight.astro.build) docs theme. It lives in [`apps/site`](../../apps/site/README.md).
- Until release, the build publishes only the home page. The [site README](../../apps/site/README.md#where-the-pages-come-from)
  explains how to enable the other pages.
- For a full-site build, [generate.ts](../../apps/site/scripts/generate.ts) writes pages from the repository: one page
  per lint rule from its data, the contract, the guides in `docs/`, the decisions in `docs/decisions/`, the pack
  schemas and the Markdown posts in `apps/site/posts/`. Git keeps only the home page.
- In a full-site build, a new lint rule, document, schema or post gets its page with no change to the site.
  [check-links.ts](../../apps/site/scripts/check-links.ts) checks every internal link and anchor of the built site.
- The look is a slim subset of Mentimeter's design language, as design tokens in CSS variables over Starlight:
  colors, fonts, type scale, spacing, radius and motion. [tokens.css](../../apps/site/src/styles/tokens.css) holds
  them.
- The text fonts are Mentimeter's, from Mentimeter's font server. Inter and JetBrains Mono come from npm packages at
  build time. Font files are never kept in git.
- Mermaid diagrams in the documents become SVG at build time, with
  [beautiful-mermaid](https://www.npmjs.com/package/beautiful-mermaid). It needs no browser.
- The home page draws the steps of each example change from the core's step rules, so it cannot drift from the core.
- The build uses only the public npm registry. It needs no token.
- The site deploys to [adlc.mentimeter.app](https://adlc.mentimeter.app). Search engines stay out until the launch.
  The [site README](../../apps/site/README.md#set-up-the-vercel-project) lists the setup steps.
- JavaScript packages share one pnpm workspace with one lock file:
  [pnpm-workspace.yaml](../../pnpm-workspace.yaml). The root
  [package.json](../../package.json) names the pnpm version, and Corepack installs it.
- CI runs only the jobs that a pull request needs. [ci-changes.ts](../../.github/scripts/ci-changes.ts) decides from
  the changed paths. A site or docs change skips the Rust jobs, and a Rust change skips the site build.
- The required checks are aggregate jobs. They always run and report, also when the work under them skips.
- The release workflow never installs the dependencies of `apps/*`.
- The workspace has no task runner such as Turborepo. A task runner is worth its cost at about six dependent
  JavaScript packages.

## Consequences

- The site cannot drift from the code, because the code is its source.
- When the full site is enabled, a person who changes a document sees its page in the next preview, with no site edit.
- A docs-only change does not wait for the Rust suite.
- The site build needs build-time packages under four licences beyond the usual ones: MPL-2.0 (`lightningcss`, which
  Vite needs), CC0-1.0 (`mdn-data`), OFL-1.1 (the fonts) and EPL-2.0 (`elkjs`, which lays out the diagrams). None of
  them ships in the `adlc-next` binary.
- To change the look, a person changes the values in [tokens.css](../../apps/site/src/styles/tokens.css).

## What is blocked, and why

| Item | Why it waits | What unblocks it |
|---|---|---|
| The licence policy for the site build | The organisation's licence policy does not allow MPL-2.0, CC0-1.0, OFL-1.1 and EPL-2.0 yet. Only an organisation admin can change the policy; the repository cannot. | An organisation admin allows the four licences for build-time dependencies. |

See the [site README](../../apps/site/README.md) for how to build the site and where each page comes from.
