# Website and workspace

The owner's decisions for the project website and for how the repository holds more than Rust.

## Workspace

- **The repository stays one monorepo.** Rust stays a Cargo workspace under `crates/`. JavaScript packages join a pnpm
  workspace when the second one arrives, which is the Claude Code adapter: `adapters/*`, `apps/site` and
  `release/npm/*`.
- **No Turborepo yet.** The slow work is `cargo`, which Turborepo does not cache well, and `pnpm -r` is enough for a
  few JavaScript packages. Revisit Turborepo when there are about six JavaScript packages that depend on each other,
  or when JavaScript CI takes more than a few minutes. Adding it then needs only a `turbo.json`.
- **CI runs only what a change touches.** A site change does not run the Rust suite, and a Rust change does not build
  the site. Every required check stays an aggregate job that always runs and reports, as the Windows job does.

## Website

- **Content:** documentation generated from the repository (a page for each lint rule from its data, the contract, the
  decisions, the pack schemas and the install guide), and posts written in Markdown in the repository. Generated pages
  cannot drift from the code.
- **Stack:** Next.js with a static export, using Mentimeter's design system. The design system needs three providers
  at the root, which a Next.js root layout holds once.
- **Visibility:** the site goes public together with the repository, after the same audit. Until then it deploys to a
  `vercel.app` preview behind Vercel authentication, with no custom domain.
- **Kept apart from releases:** the site deploys on every change to `main`, and the binary ships only by tag with the
  owner's approval. The release workflow never installs the site's dependencies.

## Known problem

The design system is a private package. Building the site needs a registry token, and outside contributors will not
have one. This must be solved before the repository goes public: for example a public build of the design system, or a
site build that contributors can run without it.
