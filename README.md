# adlc-next

`adlc-next` takes a code change from a request to a reviewed pull request.
AI agents write the plan, the tests and the code.
A separate program, the **core**, decides each step and runs every check itself.
You approve the plan when it matters, and you decide whether to merge.

> **Status: beta pre-release.** It works with [OpenCode](https://opencode.ai) and
> [Claude Code](https://code.claude.com), on macOS (Apple silicon) and Linux.
> It supports Rust and TypeScript repositories, and first versions of Ruby, Python and Go support. The
> [Ruby pack](packs/ruby/README.md#what-the-pack-does-not-do-yet), the
> [Python pack](packs/python/README.md#what-the-pack-does-not-do-yet) and the
> [Go pack](packs/go/README.md#what-the-pack-does-not-do-yet) list what they do not do yet.
> Start with a small repository and review every result.

## Quick start

You need:

- macOS on Apple silicon, or Linux (x64 or arm64).
- git, curl and the [GitHub CLI](https://cli.github.com) (`gh`), signed in.
- [OpenCode](https://opencode.ai), or OpenChamber connected to an OpenCode server.

To install or update a published release, paste this line into the agent's chat:

```text
Install adlc-next: run curl -fsSL https://raw.githubusercontent.com/mentimeter/adlc-next/main/install.sh | sh and tell me each "adlc-next:" line it prints.
```

- The [install script](install.sh) downloads the newest release of `adlc-next`, checks it against the release's
  `SHA256SUMS`, installs it and runs doctor. It needs no Rust.
- It replaces the `adlc-next` that `PATH` finds. Without one, it installs into `~/.local/bin`, and prints the
  `export` line when that folder is not on `PATH`.
- After the first install, restart OpenCode once. The script's last lines tell you how.
- To update, paste the same line again, or type `/adlc-next-update` in the chat. Running OpenCode sessions switch to
  the new core at their next request. A session that started with an older plugin needs one OpenCode restart; the
  script says so.
- At the end, the script offers `adlc-next setup`, which connects ADLC to OpenCode or Claude Code. In a terminal,
  setup asks which harnesses to set up. In an agent's chat, the script asks nothing: the agent asks you instead.
- A stop at any point leaves the installed binary whole.

> **Trust.** The script comes from `main` and installs the newest published release, pre-releases included.

Then continue with [try a first change](docs/getting-started.md), from step 2.

### Build from source (development)

To build a branch, a tag or a commit from source, put `ADLC_REF=<ref>` before `sh`:
`curl -fsSL https://raw.githubusercontent.com/mentimeter/adlc-next/main/install.sh | ADLC_REF=<commit> sh`.
A build needs Rust 1.95 or newer from [rustup](https://rustup.rs) and takes 3 to 5 minutes.

With `ADLC_REF`, the script builds whatever that ref holds when you run it. To build a commit that you checked, set
`ADLC_REF` to that commit.

## Why it exists

Software processes were built to catch human mistakes: people forget, get tired and skip steps.
AI agents make different mistakes. This list is adapted from [ADLC](https://www.agenticlifecycle.ai/), by Chris
Williams:

- They declare a task done before it is done.
- They agree with whatever the prompt suggests.
- They invent APIs, files and results.
- They change a test so that it passes, instead of fixing the code.
- They lose track of the goal in a long session.

The **Agentic Development Lifecycle** (ADLC) is a process designed around these failures.
Each phase ends at a gate that a machine can check, and a person approves at the points that need judgment.
`adlc-next` applies that idea.
Read about the original ADLC at [agenticlifecycle.ai](https://www.agenticlifecycle.ai/) and in its
[source repository](https://github.com/voodootikigod/adlc).

### What is different here

Most agent workflows are written as instructions for the agent, in prose.
Prose costs tokens on every run, and the agent follows it a little differently each time.

In `adlc-next`, the workflow is code:

- **ADLC holds all the logic.** It is one Rust binary. The agent asks it what to do next.
- **ADLC runs the checks.** The agent cannot report "tests pass". ADLC runs the tests and reads the result.
- **Tests fail first.** ADLC proves that the new tests fail before the code changes. A later test change shows on the pull request.
- **Every checked step leaves signed evidence** in the repository's git refs.
- **A CI check verifies that evidence** before the pull request can merge.

## How a run works

You type `/adlc-next <request>` in OpenCode or Claude Code. ADLC then leads the agent through these steps:

```mermaid
flowchart LR
    A["P1 Plan"] --> B["P3 Test"]
    B --> C["P4 Build"]
    C --> D["P5 Review"]
```

Session titles, the dashboard and the packets name the same four phases:

| Phase | Steps | What happens |
|---|---|---|
| P1 Plan | plan, questions, plan-approval, premortem | The agent writes a short spec: why, what "done" means, and what is out of scope. For risky or unclear changes, you read the plan and sign it with your git key. |
| P3 Test | test-first, base-proof | The agent writes tests that fail. ADLC runs them and proves that they fail. |
| P4 Build | minimal, build, static-checks, removal-check, advisory-check, mutation | The agent changes the code until the tests and every check pass. ADLC runs static checks and mutation tests. |
| P5 Review | review, second-opinion, pull-request | AI reviewers look for problems. ADLC signs a record of every step, and the agent opens the pull request. A person reviews and merges it. |

Not every change needs every step. Facts about the change, called **signals**, add steps.
For example, a change to sensitive code adds a security review and your approval.
A change with no signals takes the shortest path.

## Use it from a shell

You can drive a run from a shell with the `adlc-next` command. The agent part is then yours: you or your own agent
does the work that each step asks for.

| Verb | What it does |
|---|---|
| `adlc-next start <request…>` | Begins a run on the current branch. With no request, it checks the branch's existing commits. |
| `adlc-next next` | Shows the open step again. |
| `adlc-next done` | Reports the open step finished. ADLC checks it. |
| `adlc-next answer <qid> [--reply WORDS] <text…>` | Submits the owner's answer to a question. `--reply` takes the owner's exact words only. |
| `adlc-next approve` | Approves the plan in a person's terminal. In a chat, the person approves in their own words or in the prompt instead. |
| `adlc-next status` | Shows where the run is and who is waiting. |
| `adlc-next runs` | Lists every open run in this repository, as JSON. |

Plan approval needs a person. In a chat, the person approves in the prompt or in their own words, which the agent
relays. `adlc-next approve` refuses when its input or output is not a terminal, so a script or an agent cannot run it.
Without an adapter, a person runs it in a terminal.

ADLC asks a judge subagent whether a request is clear. The subagent needs an adapter that reports `judgeDispatch`,
such as the OpenCode plugin or the `adlc_next` MCP tool in Claude Code. Without it, ADLC adds the `unclear-request`
signal, which adds a questions step and plan approval. A request with an explicit Done-when list skips this:

```text
Add a --quiet flag to the build command.

## Done when
- [ ] `build --quiet` prints nothing when the build passes.
```

The other signals stay. [The contract](docs/contract.md) holds the exact rule.

## Get started

- [Try a first change](docs/getting-started.md): install, set up a repository and run one small change, in
  OpenCode or in Claude Code.
- [The Claude Code adapter](adapters/claude-code/README.md): the hooks, the `/adlc-next` command and cloud sessions.
- [How it works](docs/how-it-works.md): the parts of the system and how they fit together.
- [Configuration](docs/configuration.md): repository and personal settings.
- [Troubleshooting](docs/troubleshooting.md): what to do when a run stops.
- [Signing keys](docs/signing-keys.md): a signing key that needs your touch for each approval.
- [Glossary](docs/glossary.md): every term, defined once.
- [The contract](docs/contract.md): the full specification, for contributors.

## What is in this repository

| Folder | What it holds |
|---|---|
| [`crates/`](crates) | The Rust core and its libraries: signals, steps, checks, evidence, review, the gate. |
| [`adapters/opencode/`](adapters/opencode) | The OpenCode plugin. It forwards events to ADLC and holds no logic. |
| [`adapters/claude-code/`](adapters/claude-code) | The Claude Code hooks and `/adlc-next` command. They forward to ADLC and hold no logic. |
| [`packs/`](packs) | Language packs for Rust, TypeScript, Ruby, Python and Go, and review rule packs. |
| [`conformance/`](conformance) | The conformance tests: rule vectors and test repositories. |
| [`release/`](release) | Release and distribution tooling. |

## Contributing

Issues are open to everyone. Only collaborators can open pull requests. Read [CONTRIBUTING.md](CONTRIBUTING.md) to
report a bug or propose an idea.

## Credits and licence

`adlc-next` is inspired by, and in parts derived from, [ADLC](https://github.com/voodootikigod/adlc) by Chris Williams,
described at [agenticlifecycle.ai](https://www.agenticlifecycle.ai/). See [NOTICE.md](NOTICE.md). `adlc-next` is released under the [MIT License](LICENSE).
