# ADLC for OpenChamber

ADLC runs inside OpenChamber: a live board of your runs, questions from the card, personal and repository settings,
a Work Status line and a rail panel, without keeping a separate dashboard server open.

It shares its behaviour kit with its sibling extension, Control Tower (`kit/`, copied at `kit-v1.0.1`): the same
states, icons, card, columns, phone layout, form renderer, status line and settings ids. The kit holds no knowledge of
ADLC.

## Install

- From the `openchamber-extension` branch of adlc-next:
  `https://github.com/mentimeter/adlc-next.git#openchamber-extension` in Settings → Extensions → Add.
- Requires OpenChamber 2.12.0 or newer, and `adlc-next` installed on the OpenChamber machine (PATH, `~/.cargo/bin`,
  `/opt/homebrew/bin`, `/usr/local/bin`, `~/.local/bin`, or the **adlc-next binary** setting).

## Where to find things

- **The full board, list and settings** are on the **ADLC page** (sidebar → Pages → ADLC).
- **The rail panel** shows every run section and the same card controls.
- **Cards** carry one button: the **⋯** card menu. It holds **Stop**, **Resume**, **Replay**, **Why**, **Rename**, **Export JSON**, **Copy session ID**, **Archive** and **Delete**.
- **Clicking a card** on the ADLC page opens the chat in OpenChamber's side panel, so the page stays in view. Older hosts open the chat in the main area instead.
- **Claude Code runs** are left out of this first version: they have no OpenChamber chat, and their sessions cannot
  be opened here.

## What it does

- **All chats** is the default board: every OpenChamber chat, with the ADLC runs among them.
  Switch to **ADLC** for ADLC runs only.
- **Board** (default), **List**, and phone columns with tabs.
  Columns: **Needs you**, **Failed** (with **Stalled** cards), **Working**, **Done**, **Stopped**, **Abandoned**
  when it has runs.
- **Run cards** show the title, the repository and run time, the reason in words (such as **Writing code**),
  and a bottom row with a four-segment phase rail (Plan, Test, Build, Review) and the phase and step time.
  The rail is amber for **Needs you**, red for **Failed**, grey for **Stalled** and green for **Done**; a hover
  tooltip gives the meaning. A **Needs you** card has an amber border, a line icon and an amber time. A run
  with a pull request shows its chip on a second row. Each repository's folder icon takes its own colour
  from a rotating palette of twelve.
- **Chat cards** show the title, the repository and a bottom row with a chat icon, the state label and the
  time (such as **Permission · 3m**). A working chat names the current tool and its target. Every card is
  at least as tall as a run card with a title, a meta line and a bottom row.
- **Search** matches a card's title, repository and reason as you type. From a word of three characters it also searches
  what was said in the chats, the way OpenChamber's own chat search does, through OpenChamber's message index. A
  chat or run that matches only in its transcript shows the matching passage on its card. Transcript matches include
  idle chats older than a week, but not archived chats. A match in a subagent counts for the chat that started it.
  The search box shows a spinner while the message search runs, and the board keeps its last results.
- **Clicking a card** opens the chat that needs you (else the run's main chat). If the chat is gone or cannot open, a
  readable message shows.
- **Replay** (card menu): the run's timeline, oldest first — start, each step visit with its duration,
  the plan approval, the pull request and the end — from ADLC's `/api/replay`. **Export JSON** saves the
  replay as a JSON file in Downloads, or in the home folder when there is no Downloads folder, and shows
  the path with a copy button.
- **Why** (card menu): why the run is at its open step, its recorded signals with their reasons, the
  signals and approvals added after approval, and its feedback rounds, from ADLC's `/api/why`. When the run's spec
  file exists in its worktree and origin is GitHub, a `spec.md` chip beside Open step opens its GitHub page.
- **PR activity** (run details): the pull request's state, conflict and pending checks, and its feedback grouped as
  checks (with a failing check's excerpt), reviews, bots, run findings and outside comments, from ADLC's
  `/api/feedback`. Run findings have checkboxes, and **Fix picked** opens the run's chat with
  `Address these review findings: R1, R3.` in the chat box.
- **Show change** (run details, desktop): opens OpenChamber's diff view for the run's branch head from `headSha`.
- **Tool cards and actions**: each `adlc_next` call in a chat shows as a card with the phase, the dispatch title, the
  step and what the run waits for, and **Open run** opens the run's chat.
- **JSON file** (chat menu): saves `opencode session export <chat>` as a JSON file in Downloads, or in the home folder
  when there is no Downloads folder, and shows the path with a copy button.
- **Card menu**: the card's **⋯** button, a right-click, a long press on a phone, or the menu key or Shift+F10
  on a focused card opens a menu. On a run card it shows **Stop** and **Resume** when the run allows them, then
  **Replay** and **Why**, then **Rename**, **Export JSON**, **Copy session ID**, **Archive** and **Delete**. A chat
  card shows the last five items. **Stop** and **Resume** ask before they act. **Rename** asks for a new chat
  title in OpenChamber and **Export JSON** saves the JSON file above. **Archive** and **Delete** archive or
  delete the chat. A run without a chat leaves the board. The menu uses the chat card's own chat, or the run's
  own chat on a run card.
- **Branch note**: while a run is open, its folder tells agents in other chats that the run owns the folder
  (`setInstructions`); the note is removed when the run finishes or stops. ADLC asks agents to link the spec and
  pull request to the run's chat.
- **Waits**: the service offers two waits for agents (`contributes.waits`). `adlc/pr-feedback` wakes a chat with a
  short summary when the run's pull request gets a failing check, a merge conflict, a review or comment. It ends
  15 minutes after the last commit, or when the pull request is merged or closed. A new commit starts a new
  15-minute window. Pending checks do not extend the wait. `adlc/child-run` wakes a leader chat when the child run
  needs the owner, finishes or fails. ADLC asks agents to start them after the pull request opens and in a leader
  chat's `status` reply.
- **Archive and Delete** in a card's menu archive or delete its chat like OpenChamber's sidebar. This covers Done,
  Stopped, Failed and Abandoned runs. Archive archives the run's chat in OpenChamber (OpenCode `PATCH /api/session/<id>`
  with `archived: true`); Delete, or Shift with the column bulk button, deletes the chat (`DELETE /api/session/<id>`). A run
  without a chat only leaves the board. The card is then hidden from the ADLC views while the run does not work again.
  Unarchiving the chat in OpenChamber's Archive page does not restore the card yet.
- **Every chat of a run**: ADLC's `sessions` list (the open chat and the held, ancestor and child chats) lets Work
  Status find the run from any of them.
- **Work Status**: the host draws the ADLC run of the open chat from the service's `/status` rows: state, progress
  bar, step, who it waits on, an open question, a pull-request chip, and **Stop** (with a confirm) or **Resume**.
- **Alerts**: a failure or stall of a run notifies once per state change (`tag run:<id>`), only when **This
  OpenChamber sends alerts** is on (on by default; turn it off on a second OpenChamber). OpenChamber already alerts on
  questions in the chat, so ADLC never repeats those. Claude Code runs are left out. With Control Tower installed
  too, add the quiet rule `/.adlc/changes/` to Control Tower's alerts so run chats get failure alerts from ADLC only.
- **Personal settings** (You): collapsed cards by phase with the setting's summary and value, Default / Changed /
  Locked labels, every option with its description, text values with Save, reset to default, search and "Changed
  only".
- **Repository settings**: values from origin's default branch (as ADLC shows them), drafts per setting (options,
  numbers, text and JSON), a "N changes · Discard · Review and request…" bar, ADLC's preview (changes, problems,
  trust-root warning, request text), then **Start request**: ADLC starts the request its usual way (`new` action,
  fresh main checkout) and the chat it returns opens.
- **Answers from a Needs you card** go through the chat's own form. The service keeps `question-asked` forms from
  `sessionEvents`, shows them on the card and in the Work Status rows, and sends the answer through
  `host.sessions.answerForm`. No answer is sent for you; page questions and missing forms open the chat.

## How it works

- `kit/` — the shared kit copied from Control Tower at `kit-v1.0.1` (`kit/VERSION`, `kit/SOURCE`). Run
  `bun run scripts/sync-kit.ts <control-tower checkout> kit-v1.x.y` to move it to a new tag; ADLC's own states
  (Stalled, Stopped, Done, Abandoned) live in `src/shared/model.ts`, on top of the kit.
- `service/main.ts` — the local service (Node, bundled): starts `adlc-next dashboard --serve` in your home folder
  (finding the binary, passing `XDG_STATE_HOME` and `ADLC_NEXT_REPOS` when set), reads its `{url, token}` line, polls
  the snapshot every 3 seconds, sends alerts, draws `/status`, and proxies only what the frames need:
  snapshot, stop/resume/delete (allowlisted), settings, repository view and preview, a repository request
  (preview first, then `new`), replay and replay export, why, transcript search, the wait routes (`/waits/start`,
  `/waits/check`, `/waits/stop`), the chat archive, delete and rename routes (`/chat/archive`, `/chat/delete`,
  `/chat/rename`), and the Done-card chat routes (`/done/archive`, `/done/delete`). These routes call OpenCode's
  loopback v2 session API with the password from its registration file; the password never reaches the frames and is
  never logged. It tells ADLC to collect slowly (`/api/idle`) while no ADLC view has asked for anything for a minute.
  It never logs a token, and the ADLC token never reaches the frames.
- `src/shared/` — the frames (page, panel): `model.ts` maps runs to kit cards and columns (pure and unit-tested),
  `app.ts` renders and handles events.

### Keyboard

`j`/`k` or arrow keys move between cards, `Enter` does what a click does, `/` searches, `1`–`6` jump to a column, `Esc` closes.

## Permissions

| Permission | Why |
|---|---|
| `sessions` | Open (and later compose in) chats. |
| `instructions` | The branch note: a short text that agents in another chat read while a run owns their folder. |
| `notify` | The failure and stall alerts you can turn off in the settings. |
| `service` (`adlc-next` and `opencode` in `exec`) | The local service, always running for alerts and the status rows. It starts `adlc-next dashboard --serve`, and `opencode session export` for JSON file. |
| `transcript` (`sessionEvents` with content) | Read a question or approval form ADLC asks, so the card reason and Work Status show it. |
| `wake` (`waits`) | Let an agent wait on its pull request's feedback or on a child run; OpenChamber asks for it when you enable the extension. |

Transcript search uses OpenChamber's message index, which the desktop app serves on loopback at the port in
`desktopLocalPort` of `~/.config/openchamber/settings.json`. That index is not part of the extension SDK, so a new
OpenChamber release can change it. When it does not answer, search matches card text only and the board says so.

## Settings

- **adlc-next binary**, **ADLC state folder (XDG_STATE_HOME)**, **ADLC repository list (ADLC_NEXT_REPOS)** — only when
  ADLC does not find them by itself.
- **Default view on desktop**, **Clicking a card**, **This OpenChamber sends
  alerts**, **Alert on failed or stalled runs**.

## Development

```bash
bun install
bun run typecheck
bun run build
bun test
bun x openchamber-guest-check .
```

CI: `.github/workflows/openchamber-extension.yml` checks the folder when its files change (Rust-free in
`ci-changes.ts`). Release: `.github/workflows/openchamber-extension-release.yml` publishes the built files to the
orphan `openchamber-extension` branch on each `v*` tag (same version) or by hand for a patch/minor publish,
refusing when `adlc.minVersion` went up.

## Not in this version

Snoozing, stats in the panel, @ mentions of runs and Windows marks are left out. The kit's snooze rules stay in
`kit/` for a later version, but the ADLC sections hide the control.

## License

MIT. Icons: Remixicon, see `kit/icons/NOTICE.md` and the license text in the Control Tower repository.
