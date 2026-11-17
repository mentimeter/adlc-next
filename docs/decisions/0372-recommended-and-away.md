# Recommended answers and the away setting

Every planner question has one recommended answer and one non-empty line explaining it.
The core refuses missing, multiple or unmatched recommendations and repeated options.
Free-text questions still suggest an answer. Core-owned questions have no recommendation.

`owner.away` is a personal `section.field` setting, with values `off`, `5m`, `10m`, `30m` and `1h`.
It is off by default. The file stores `{"owner":{"away":"10m"}}`, not an `after` object.
This uses the existing settings writer. Only a person in a terminal may enable it. An agent may only turn it off,
with the printed command, without an open run, and never from a child session.

State keeps the first asked time by question id. The deadline is that time plus the personal wait,
even when the person enables away later. It also retains the original question and its options.
The core has no timer. `next`, `done`, `answer`, `status` and `turn-ended` take due planner answers.
An owner's answer for the due question wins in the same request. Only the `questions` step qualifies.
Intent questions, approval, handovers, missing-step decisions and stop never qualify.

Only matching planner questions from validated `questions.json` qualify, even if a core-owned question has a recommendation.
The question packet tells the agent to show the questions in chat and end its turn without a blocking question tool.
The adapter forwards `wakeAfterMs` by calling `turn-ended` again with `wake: true`. It decides no policy.
Away nudges name the answers and ask the agent to call `next`; they do not consume the step's nudge budget.
A scheduled wake never sends an ordinary step nudge. Irrelevant questions load no settings, and settings errors
do not block the owner's own answer or change normal end-of-turn silence and nudges.
Without end-of-turn support the policy runs only when another run request arrives.

The normal owner-answer path records both sources. State holds `by: owner | away` and the answer time;
the ticket records the source too. The log has `away-answer` with time, question, answer and setting.
Status and dashboard JSON expose `awayAnswers`. The table adds a footer line for each affected run.
Terminal and chat approval show an “Answered while you were away” block.
The chat approval check requires that block in the shown text.

A late owner answer may replace an away answer until a person approves the plan.
It must match the original options. Failed replacements restore the state, ticket, seal and approval files.
It resets the decision's spec link and baseline and logs `away-answer-replaced`.
During questions, the planner links the new answer again. At approval, the core opens the normal
change path with the owner's exact text, so the next approval request shows the difference.
After approval a replacement is refused, including before the next `done`.

The planned advisor stand-in uses this same setting; the advisor call is not built here.
