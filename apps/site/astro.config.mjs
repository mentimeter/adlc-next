// @ts-check
import { defineConfig, passthroughImageService } from "astro/config";
import starlight from "@astrojs/starlight";

// A static site. scripts/generate.ts writes every page except the home page before the build.
export default defineConfig({
  output: "static",
  // The site has no images to optimize, so the build needs no native image library.
  image: { service: passthroughImageService() },
  telemetry: false,
  integrations: [
    starlight({
      title: "adlc-next",
      description: "Takes a code change from request to reviewed pull request.",
      social: [{ icon: "github", label: "GitHub", href: "https://github.com/mentimeter/adlc-next" }],
      customCss: [
        "@fontsource-variable/inter",
        "@fontsource-variable/jetbrains-mono",
        "./src/styles/tokens.css",
        "./src/styles/theme.css",
      ],
      sidebar: [
        { label: "Guides", items: [{ autogenerate: { directory: "guides" } }] },
        { label: "Contract", link: "/contract/" },
        { label: "Lint rules", collapsed: true, items: [{ autogenerate: { directory: "rules", collapsed: true } }] },
        { label: "Schemas", collapsed: true, items: [{ autogenerate: { directory: "schemas" } }] },
        { label: "Decisions", collapsed: true, items: [{ autogenerate: { directory: "decisions" } }] },
        { label: "Posts", collapsed: true, items: [{ autogenerate: { directory: "posts" } }] },
      ],
    }),
  ],
});
