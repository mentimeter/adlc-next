# Owner confirmation and question surfaces

This supersedes the chat-only question guidance in [0372](0372-recommended-and-away.md).
A planner question may use an available ask tool, a form or chat. After asking in chat, the agent ends its turn.
While away answers are on, it prefers chat or a page that lets the turn end. It submits the owner's words unchanged.

`confirm` asks for a stop, setting change, team-review skip or archive. It does not act when requested. The current
prompt has a nonce and is used at most once. A question form cannot prove a click, so it never confirms an action,
even when its answer exactly matches an option. The person must press the exact button on the current core page,
or use a terminal. A page note never confirms an action. Away answers must be off.

A child request needs a strict ancestor's answer. For a run-bound action the answerer must be the holder or its
ancestor. An unreadable run state has no reliable holder, so chat archive refuses; the owner must move that run
folder manually. Chat archive requires readable state and a verified holder or ancestor. It moves the state folder
under the common Git directory, never a readable open run, and never replaces an existing archive. It does not remove
the change folder or change the branch.

Plan approval can use the current core page. The core rechecks the exact page and covered digest under the run lock;
notes go to the judge. Eval refuses confirmations and answer-seeking pages.

Code Mode keeps the existing planning restriction. The adapter does not report `innerToolHooks` without proof that
all inner calls run their before-hooks. A manual live check is a follow-up. Commit-with-hooks confirmation is not
available: the current guard has no single-use allowance tied to the full command and hook execution. Use the
existing hook-free or terminal path instead.
