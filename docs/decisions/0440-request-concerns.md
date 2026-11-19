# The planner's model finds concerns in a request

The planner checks each request against the code, docs and tests it touches. It asks a question for each concern:
the request contradicts them or itself, breaks behavior other code depends on, is unsafe, or is much larger than it
sounds. Each question names the file and behavior in plain words and offers 2 or 3 alternatives, with one
recommendation and a one-line reason.

The planner's own model does this check, inside the planner session. Jev is not used here.

## The measurement

[`requests.json`](../../crates/adlc-core/tests/fixtures/request-concerns/requests.json) holds 40 synthetic requests,
each with one to three short files: 24 with a concern (6 of each kind) and 16 without.
[`measure-request-concerns.mjs`](../../scripts/measure-request-concerns.mjs) asks the same four yes/no questions in three ways:
Jev alone through the decision API, the planner's model alone through a typed reply, and Jev with the gateway's
decision fallback to the planner's model when a probability falls inside a band.

| Run | Arm | Recall | False alarms | Right kind | Median time | Cost, 40 requests | Fell back | Missed | False alarm |
|---|---|---:|---:|---:|---:|---:|---:|---|---|
| 1 | Jev | 22/24 | 1/16 | 20/22 | 0.24 s | $0.0009 | — | c35, c37 | c13 |
| 1 | Planner's model | 24/24 | 0/16 | 24/24 | 3.1 s | $0.227 | — | — | — |
| 1 | Jev, fallback band 0.2–0.8 | 24/24 | 0/16 | 23/24 | 2.2 s | $0.226 | 37/40 | — | — |
| 2 | Jev | 22/24 | 0/16 | 20/22 | 0.24 s | $0.0009 | — | c35, c37 | — |
| 2 | Planner's model | 24/24 | 0/16 | 24/24 | 3.3 s | $0.230 | — | — | — |
| 2 | Jev, fallback band 0.4–0.6 | 23/24 | 0/16 | 22/23 | 1.9 s | $0.130 | 21/40 | c35 | — |

Recall counts a flag of any kind on a request with a concern. Right kind counts the flagged concerns where the
labelled kind was the top answer (Jev) or was flagged (planner's model). The ids are case ids in the set. The
script writes per-request results to a temporary file; they are not committed. Run it again to check these numbers.

Jev missed the same two concerns in both runs, with top probabilities between 0.35 and 0.47. Its probabilities moved
by up to 0.13 between runs.

The planner's-model arm is one typed call with the four questions written out. It stands in for the check inside
the planner session, which also reads the repository and follows the full brief, so it shows the model can find
these concerns, not that every planner run will.

## The margin

Jev, with its fallback, had to match the planner's model on recall, raise at most one false alarm in 16, and at
least halve the median time and the cost, with at most a quarter of requests falling back. No setting met it. The wide
band caught every concern only by sending almost every request to the regular model. The narrow band still missed
one concern. A band picked after the fact on these same results would not hold, because Jev's probabilities move by
more than half its width between runs.

## Why the planner's model

Inside the planner session, the check is a few sentences in the brief and no extra call. The planner already reads
the files the request touches. A Jev first pass would need the core to send those files before the planner has
found them, so it would add a call and a new path to save time that the planner's check does not spend.

Measure again if a decision model reaches the planner's recall on this set without a tuned band.
