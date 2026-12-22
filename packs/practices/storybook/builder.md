# Storybook practice

## Stories

Each new or changed component in a `components` folder needs a story next to it.
A story is a file in the same folder. Its name is the name of the component without its extension, then `.stories.`, then any text. For example, `Button.stories.tsx` is the story of `Button.tsx`.

The story must build. When the repository has story tests, they must pass.
The core runs `node .adlc-packs/storybook/stories.mjs` at the static checks. It reads `settings.json` in this folder for the build command, the test command and the globs.
Do not change `.adlc-packs/storybook/`. A change there needs a plan approval.
