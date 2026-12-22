---
name: adlc-pr-artifact
description: Builds, checks and publishes a visual-first HTML page on the Artifacts tab of a GitHub pull request. Use when someone asks for an artifact, a diagram, a render, a visualization, a visual, a map, a tour or an explainer of a pull request or a code change, in any words, or to create, update or publish a pull request artifact. For any other such page, use its starter page and its Build the page rules as a base. Do not use to open a pull request, for images in a pull request description or for a prose report.
---

# Pull request artifact

When someone asks for an artifact on a pull request, they mean a visual-first HTML page on GitHub's pull request
**Artifacts** tab. It is not an image in the pull request description and not a prose report. A request to open a pull
request is not a request for an artifact.

The owner can use other words for the same request: a diagram, a render, a visualization, a visual, a map, a tour or an
explainer of a pull request or a code change. For such a page that does not go on a pull request, start from
[assets/starter.html](assets/starter.html) all the same, and follow [Build the page](#2-build-the-page) and
[Check the page](#3-check-the-page). Leave out the pull request links and the publish step.

This skill ships with adlc-next: <https://github.com/mentimeter/adlc-next>.

GitHub explains artifacts in its [reference](https://docs.github.com/en/pull-requests/reference/pull-request-artifacts)
and [publishing guide](https://docs.github.com/en/pull-requests/how-tos/review-pull-requests/adding-artifacts-to-a-pull-request).

## 1. Collect the evidence

- Get the pull request, the repository, the base and the full head commit SHA from GitHub. Use only evidence from
  that exact head SHA.
- List the artifacts with `gh pr-artifact list "$PR_URL" --commit all`. To update an artifact, find its name and its
  author first, and use the same name. Never replace an artifact of another person. When the target is not clear, ask.
- Read the diff, the changed files, the linked issues, the related tests and the check results. Get all pages of a
  list. Write down what you saw and what you do not know.
- Find the flow of the change, the behavior before and after, the code entry points, the changed packages, and new
  packages or dependencies.

## 2. Build the page

Copy [assets/starter.html](assets/starter.html) to a scratch file and change it to fit the change. Replace all sample
text. Remove a section that does not apply. Never invent data. Do not credit this skill or adlc-next on the page.

- **Kicker.** The small line above the title names only the artifact kind, for example `Code tour`. Do not add
  "Pull request artifact" or other words to it.
- **Links.** Link the pull request, the head commit and each issue or ticket (GitHub, Linear or other) to its remote
  URL. When you do not know the URL, show the reference as plain text. Never invent a URL. Give every link to
  another page `target="_blank" rel="noopener noreferrer"`. GitHub shows the artifact in a frame, and GitHub pages
  refuse to load in a frame, so a plain link does nothing.
- **Stats.** Keep file, addition and deletion counts small and subtle. Use thousands separators, as in `1,234`.
- **Flow first.** Start with an inline SVG flow diagram, with a text alternative and a legend.
- **Conditions.** Draw each condition as a diamond. Its yes branch exits early to an outcome, and its no branch
  continues on the main path. Do not write "condition? yes → outcome" in a box.
- **Before and after.** Use real screenshots when you have them, as data URLs. Label a conceptual drawing or a mockup
  as one.
- **Code tour.** Use cards that link each stop to exact lines at the head SHA. For deleted code, link the base SHA
  and say so.
- **Risks.** Add a table of the risks of the change, with three columns: the risk, its level and the mitigation.
  - Name what can go wrong for a user, a reviewer or the system after the merge. Do not list risks that the change
    does not touch.
  - The level is `High`, `Medium` or `Low`. Put the highest first.
  - The mitigation names what limits the risk: a check, a test, a fallback, a log or a step for the reader. When
    nothing limits it, say so.
- **Validation.** Show only results that you saw, such as commands that you ran and CI checks. Mark each item that you
  did not verify.
- **Packages.** Put the changed packages in a collapsible section. Flag new packages and dependencies. Add a small
  dependency graph only when the evidence supports it.
- **Self-contained.** Keep all HTML, CSS, SVG and script inline: no outside fonts, scripts, styles or images. Use
  `prefers-color-scheme` for light and dark, and `prefers-reduced-motion`. The evidence must not need JavaScript.
- **Narrow screens.** GitHub shows the page in a frame, and media queries apply to the width of the frame. Design
  for desktop first, and do not change the desktop view for mobile. At `max-width: 720px`, stack grids into one
  column. For a wide horizontal diagram, add a vertical SVG of the same diagram: diamonds, yes exits to the side, no
  continues down. Swap the two with the media query (`.hflow` and `.vflow`, `display: none` or `block`), as the
  starter does. Give each SVG its own `<defs>` and marker ids, because a marker inside a hidden SVG does not render.
  Sideways scrolling must not be the only answer for mobile.

### Diagram rules

These rules apply to every diagram on the page, with the rules above.

<!-- diagram-rules:start -->
Goal: the reader understands the diagram at normal text size, where it is shown. A diagram that the viewer must shrink or scroll to fit has failed.

- Choose the form that this harness renders best. Do not rely on a fact about the viewer that you have not checked.
- Know the failures. Each one makes a diagram unreadable:
  - A wide chain. The viewer shrinks it until the text is small. Let the diagram grow downward, or split it.
  - Long labels, or labels with code names or signatures. Use plain words that a reader who has not read the code understands.
  - A box used before its label. Name each part where it first appears.
  - Parts crowded side by side. Give each part room, or move some to a second diagram.
  - A repeat of the plan. The reader already has the plan. Show only what the words do not show well.
- Write each label in plain words. Put a code name in a link, where links work, and not in the label.
- Mark what is added, changed and removed. Use styling and a legend when the form supports them. When it does not, put a text tag such as `[new]`, `[changed]` or `[removed]` in the label.
- You decide how many diagrams and notes the change needs. Add a note only when it says something that the diagram does not.
- Before you post, read the diagram source again and look for each failure above. Fix what you find.
<!-- diagram-rules:end -->

## 3. Check the page

Open the file in a browser. Take screenshots in the light theme and the dark theme, at desktop width and at about
520px, and look at each one. Headless Chrome cannot make a window much narrower than 500px, so a narrower capture
is cropped. Check the links, the collapsible sections, the contrast, the diagram labels, overflow and the console.
When you cannot do a check, say so. Do not say that it passed.

## 4. Publish

Install the extension when it is missing: `gh extension install github/gh-pr-artifact`. Then publish one HTML file:

```sh
gh pr-artifact publish "$PR_URL" "$HTML_FILE" --name "$ARTIFACT_NAME" --commit "$HEAD_SHA"
```

- `$HEAD_SHA` is the full head SHA that you inspected. Publishing again with the same name updates your artifact.
- Just before you publish, get the pull request again. When it closed, or the base or the head moved, build the page
  again from the new commits.
- After you publish, list and view the artifact. Check its name, its URL and its commit. Get the pull request again.
  When the head moved, build, check and publish again with the same name.
- Link each artifact in the pull request description. Put one bullet per artifact right after the first paragraph of
  the Summary section, in exactly this form:

  ```markdown
  - 🗺️ [Visual code tour](<artifact url>).
  ```

  When you publish again, update that line. Never add a second one. Keep the rest of the description, and read it
  again after the edit.
- Report the artifact URL, the commit and the checks that you could not do.

Readers see the tab only when they turn on **Pull Request Artifacts** under **Feature preview** on GitHub.

## Troubleshooting

| Problem | What to do |
|---|---|
| `gh` or its login is missing | Stop and tell the person. Never ask for a token in the chat. |
| The extension is missing | Install it, or ask the person when the install needs approval. |
| 403, 404 or no access | Check the pull request, the account, the feature preview and write access. An empty list does not prove that no artifact exists. Report the error and the next step. |
| Timeout, or the result is not clear | Run `gh pr-artifact list "$PR_URL" --commit all` and view the matching artifact before you try again. |
| No browser, screenshots, checks or issue | Leave out claims that you cannot support. Say what you could not verify, and keep the local HTML file. Do not put an image or a prose report in place of the artifact. |
