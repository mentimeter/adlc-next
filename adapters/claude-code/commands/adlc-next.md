---
description: Take a code change from request to reviewed pull request with adlc-next
argument-hint: [request]
---

Use adlc-next for this request. Call the adlc_next tool with your session id, as the session context says. Without
the tool, run its verbs in the shell instead.

- If the request below is empty, use action `next` (`adlc-next next`) to resume the run of this branch.
  - If the reply says to call start with no request, use action `start` without a request. In the shell, run
    `adlc-next start` with no argument.
  - If the reply says to call start with a request, ask the owner what to change. Then use their words as the request.
- If the request below is `--handoff <id>`, use action `start` with `handoff` set to that id and no request. In the
  shell, run `adlc-next start --handoff <id>`.
- Otherwise use action `start` with the request below, word for word. In the shell, pass it to `adlc-next start` as
  one single-quoted argument.
- If the chat before this command agreed a plan or decisions, always pass `context`, even when the request is only
  `go`: your own summary of the agreed outcome, each decision with the owner's own answer, constraints, links and
  open questions. Under a `Decisions:` line, write each agreed choice as `- D1 <question> Owner: <answer>`. Do the
  same for the choices of a ticket that the chat read. In the shell, write it to a file and pass
  `--context-file <path>`. Never change the request to hold it. Never ask the owner to repeat what the chat already
  agreed.
- With the tool, pass the owner's exact words only in `reply` of action `answer`. Never put your own summary or
  paraphrase in `reply`.
- In the shell, pass the owner's exact words only to `adlc-next answer <qid> --reply '<words>'`, as one
  single-quoted argument. Never put your own summary or paraphrase in `--reply`. Write each `'` in their words as
  `'\''`. Keep their line breaks inside the quotes.

Then follow each packet. Where a packet or reply says to call adlc_next with action X, use action X, or run
`adlc-next X`.
Relay owner questions and refusals to the owner word for word. Plan approval needs the owner: where the run base
allows a relayed chat approval, they approve in their own words in the chat, and you relay them with action approve.
The packet names the other routes. `adlc-next approve` in their own terminal is the last route.
When you end a turn that waits on the owner, end it with one concrete next step that they can answer in a word, such
as "Should I update the pull request description?".

Request:

$ARGUMENTS
