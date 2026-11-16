# Stop an open run

## Context

An open run guards its holders, ancestors and their subagents. A person needs a way to end that run without
waiting for a handover or editing state files.

## Decision

Offer a terminal-only stop with explicit confirmation. Keep the state change in
[`stop.rs`](../../crates/adlc-core/src/stop.rs), callable by run id with a caller-supplied confirmation.
The command and reply are in [contract §7.1](../contract.md#71-for-people).

## Why

Stopping is not finishing. Keep progress and history, clear pending questions and release this run's guard by
marking it stopped. The existing guard still checks other open runs. Reload under the engine's lock after the
person confirms so stopping cannot overwrite a concurrent operation's state. Do not hold a lock while they read.
If another operation holds the lock after confirmation, report the wait on stderr and block until it releases the
lock. A running step can take minutes. Refuse if that operation finished or stopped the run before stop acquired it.

Keep stop out of agent verbs and serve operations. Reuse the shell guard's wrapper checks, but reserve only the
verb position so an agent can still relay a person's handover answer.

## Limits

This changes only local run state in the clone's shared git folder. It deletes no run folders or certificates and
touches no remote refs. A stopped run cannot earn a certificate; a new run begins at the first step.
The guard is best effort, not a sandbox: a process that fakes a terminal can end a run early, but cannot certify it.
The guard does not yet read wrappers such as `setsid`, `doas`, `unbuffer`, `watch`, `find -exec`, `parallel` or
`expect`, or shell function and alias bodies. A follow-up will cover them.
Chat commands and a dashboard are separate work.
