# 0363: Model fallback and handover

Status: proposed (#363, #361).

## Decision

Packet-only roles resolved from a strength use the configured models in order. Skip models the catalogue reports as
missing or non-language. Keep the reviewer and second-opinion family rules. After a call, try at most one more
candidate for HTTP 400, 404, 408, 429 or 5xx, transport errors and bad replies. Record the switch and its scrubbed
reason in the run log; spend records name each called model.

Authentication failures, missing keys, spend failures, harness roles and non-judge timeouts hand over without a
second call. A model pin never falls back. If the spend record cannot be saved, do not make another paid call.

The judge keeps its separate preferred attempt: a configured endpoint, or Jev when the gateway lists it. On a failed
or unusable preferred reply, the resolved cheap judge gets one call through the gateway. If discovery reports that
model missing or non-language, use the next available model of that strength. A preferred timeout may also fall back
within the existing wall limit. Chat approval gets only one call. A configured judge strength changes the
resolved fallback; a pin bypasses the preferred attempt.

A judge endpoint uses `ADLC_JUDGE_URL`, `ADLC_JUDGE_API_KEY` and optional `ADLC_JUDGE_MODEL`. It is not checked against
a catalogue. The endpoint can be a router or the model's own API. Both keys are scrubbed from output and evidence.

## Deferred

Harness-dispatch fallback, non-judge timeout fallback, more than one post-call fallback, cross-strength fallback,
learning from harness refusals, per-role fallback settings, endpoint catalogue discovery and fallback in statement
notes need separate decisions.
