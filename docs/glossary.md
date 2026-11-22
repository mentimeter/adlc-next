# Glossary

Each term has one meaning in these docs.

| Term | Meaning |
|---|---|
| **ADLC** | The Agentic Development Lifecycle: a software process designed around the ways AI agents fail. See [agenticlifecycle.ai](https://www.agenticlifecycle.ai/). |
| **Adapter** | A small plugin that connects one harness to the core. It forwards events and holds no logic. |
| **Advisor** | An AI role that gives a second view at fixed points, for example before a plan approval. |
| **Agent** | The main AI session in the harness. It talks to the owner and the core. It never writes code. |
| **Builder** | An AI subagent that writes tests and code. |
| **Certificate** | The chain of statements for one run. The pull request gate verifies it. |
| **Core** | The `adlc-next` binary. It owns the workflow, the rules and every check. |
| **Frozen tests** | The tests that `test-first` accepted. After that, no step may change them. |
| **Gate** | The pull request gate. It runs in CI and verifies the certificate of a pull request. |
| **Harness** | The agent app that runs AI sessions, for example OpenCode. |
| **Judge** | An AI role that decides signals that rules cannot decide. |
| **Language pack** | Data that teaches the core one language: grammars, test and lint commands, mutation rules. |
| **Mutation testing** | A check that makes small deliberate bugs in changed code. A good test fails for each one. |
| **Next action** | The instruction that the core returns with a refusal. It says what to do next. |
| **Owner** | The person who asks for a change. The owner answers questions, approves plans and merges. |
| **Pack** | A folder of data that teaches the core a language or a set of rules. Packs cannot run code. |
| **Planner** | An AI subagent that writes the ticket and the spec. |
| **Policy** | The organisation's settings. A policy can set a value and lock it. |
| **Refusal** | The core's answer when a check fails. It always comes with a next action. |
| **Reviewer** | An AI role that looks for problems in a diff, with one focus, such as security or tests. |
| **Rule pack** | Data that adds review rules, for example for accessibility. |
| **Run** | One change, from request to pull request. A run has one ticket and one spec. |
| **Signal** | A fact about a change that adds steps to its run. Signals only add work. |
| **Spec** | `spec.md`: the plan of a run, in plain prose. The owner approves the part above the `---` line. |
| **Statement** | A small signed record that one step ran on one change, with its result. |
| **Step** | One unit of work that the core gives to the agent. The core checks it before the next step. |
| **Ticket** | `ticket.json`: the machine data of a run, such as the request, signals, steps and answers. |
| **Trust root** | A file that controls the process, such as CI workflows, agent instructions or `.adlc/config.json`. A change to one needs approval. |
| **Verifier** | An AI role that checks each review finding, to filter out invented ones. |
