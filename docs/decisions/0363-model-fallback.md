# 0363: Model fallback and handover

Status: proposed (#363, #361).

## Decision

Packet-only roles resolved from a strength use the configured models in order. Skip models the catalogue reports as
missing or non-language only when another candidate is listed; otherwise call the resolved model. Keep the existing
reviewer and second-opinion family rules. After a call, try at most one more candidate for HTTP 400, 404, 408, 429 or
5xx, transport errors and bad replies. Reviewers and second-opinion share one strength wall limit with the fallback;
the fallback-source judge uses its judge wall limit. Check for a full call limit before logging the fallback. Then record
the switch and its scrubbed, capped reason and call within the remaining deadline; spend records name each called model.

Authentication failures, missing keys, spend failures, harness roles and non-judge timeouts hand over without a
second call. A pinned resolution never falls back; eval-owner is pinned. If the spend record cannot be saved, do not make another paid call.

The judge keeps its separate preferred attempt: a configured endpoint, or Jev when the gateway lists it. On a failed
or unusable preferred reply, the resolved cheap judge gets one call through the gateway. If discovery reports that
model missing or non-language, use the next available model of that strength, or the resolved model if none is available.
A preferred timeout may also fall back
within the existing wall limit. Chat approval gets only one call. A configured judge strength changes the
resolved fallback; a pin bypasses the preferred attempt.

A judge endpoint uses `ADLC_JUDGE_URL`, `ADLC_JUDGE_API_KEY` and optional `ADLC_JUDGE_MODEL`. It is not checked against
a catalogue. The endpoint can be a router or the model's own API. Both keys are scrubbed from output and evidence.

## Amendment: harness dispatch (#530)

An unpinned harness dispatch with a mapped gateway model and gateway naming checks the gateway catalogue when a key is
available. A missing or non-language model switches to the first listed language candidate of the same strength, with
reviewer family ordering and effort preserved. Discovery has a two-second packet deadline and fails open. The dispatch
note and a deduplicated, scrubbed log event record the switch. Verifier and fixer models can change at dispatch time.

## Amendment: provider-prefix dispatch (#555)

A provider-prefix dispatch can check the catalogue when the adapter reports a `modelBaseURL` that matches the core's
gateway base. The adapter forwards the selected provider's base stripped to origin and path; the core compares valid
bases without holding a provider name. An absent, malformed or mismatched base makes no catalogue request. The selected
fallback keeps the provider prefix and effort. Doctor's harness-role lines stay unchanged.

## Amendment: base privacy (#559)

The core records only whether the reported provider-prefix base matched the gateway with a key available under the
settings when the report arrived. It does not store the base in run state or new logged requests. Log lines written
before this change are not rewritten. Old reports without this decision do not enable fallback until re-reported.

## Deferred

Non-judge timeout fallback, more than one post-call fallback, cross-strength fallback, learning from harness refusals,
per-role fallback settings, endpoint catalogue discovery and fallback in statement notes need separate decisions.
