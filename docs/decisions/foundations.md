# Foundations

The decisions the design started from, with the reason for each. The formats and commands that follow from them are
in [the contract](../contract.md). A later record in this folder replaces a line here when they disagree.

## Why a new tool

- **A rewrite, not more patches.** The tool started as a set of patches on [ADLC](https://github.com/voodootikigod/adlc)
  (see [NOTICE](../../NOTICE.md)). The patches had grown larger than the parts they changed, and the owner's own
  decisions could not be first-class there.
- **A Rust core, thin TypeScript adapters.** The core holds all logic. An adapter for a harness only forwards events
  (contract §8). Agents write the code, so code size is not a cost. A single static binary is the cost that counts:
  one build per platform, no runtime to install.
- **Open source from the first commit.** Every file and commit is written as if public ([AGENTS.md](../../AGENTS.md)).

## What a run does

- **Signals switch on steps. There are no tiers or modes.** A change gets exactly the steps its signals need, and a
  change with no signal gets the `minimal` path (contract §5, §6). Signals come from risk and from the amount of
  work, and they only add work ([amount signals](0584-amount-signals.md)).
- **A person approves the plan** for sensitive code, hard-to-undo changes, trust-root changes and unclear requests.
  The agent never approves its own plan ([signing by identity](0011-signing-by-identity.md)).
- **Fix forward after review.** Review finds problems; fixes are reviewed once; then the run moves on. Rounds are a
  repository setting.
- **The review-fix loop runs locally.** CI only verifies the certificate. Pull requests stay quiet: one status comment,
  and inline threads only where a person must decide (contract §10).

## Evidence

- **The ticket and the spec live in the commit,** one folder per change (contract §2–§4).
- **Signed statements and raw evidence live in git refs,** one ref per ticket, one statement per checked step, in the
  in-toto format (contract §9). A normal clone downloads none of it.
- **No copy of a diff is stored.** A statement names the commits it covers.
- **Memory is a pluggable provider.** None ships in the first version, and none needs a new vendor account.

## Signing

- **Identity, not a list of keys.** A statement commit is signed with the person's normal git signing key. The gate asks
  the git host whether the signature is verified, and checks the verified email against the domain the policy names.
  No keys are stored anywhere (contract §9.3).
- **Rejected: public transparency logs.** They record the signer's email for every statement, which would show who
  worked on a private repository and when.
- **Leavers:** the email domain is the only check. Removing the address from the person's host account is part of
  offboarding.
- **Unknown signers count as evidence only.** A change from an outside contributor is not certified until a maintainer
  runs the review and signs.

## Models and handoffs

- **Hybrid calls.** The core calls packet-in, verdict-out roles (reviewers, judge, advisor) directly. The harness runs
  anything that reads or changes the repository (contract §7).
- **Providers:** Vercel AI Gateway first, then OpenRouter and Opper.
- **Roles map to strengths** (`cheap`, `mid`, `frontier`), with optional effort levels. The policy can name a model for
  any role. The spend limit is off by default.
- **The main agent runs at mid strength and never writes code.** A subagent always plans and builds.
- **One advisor role,** called by the core at three fixed points: before a plan approval, when a build keeps failing,
  and as a stand-in when the owner is away and a setting allows it.
- **No role reviews work from its own model family** when another family is configured.

## Settings

- **Three levels:** organisation policy, repository config, personal settings. A lower level cannot change what a
  higher level locks (contract §12).
- **The repository config names the policy file.** The gate reads that setting from the protected base branch, never
  from the change under review.
- **JSON** for config, tickets and packs, checked against published schemas.

## Packs

- **A generic tree-sitter mutator.** Grammars load as WebAssembly files, so they run sandboxed and the same on every
  platform. Rules are data and cannot run code (contract §11).
- **A pack maps file patterns to grammars,** because one language can need more than one.

## Safety

- **Path rules are a guardrail, not a sandbox.** They stop mistakes and the common one-command escapes. Confining a
  determined agent needs an OS sandbox, a later design point (contract §8).
- **When the binary is missing,** the adapter lets reads through and blocks writes.

## Harnesses and platforms

- **First version:** OpenCode and OpenChamber, Claude Code, Cursor, Codex CLI and Copilot, with full Windows support.
- **First checkpoint:** OpenCode only, macOS and Linux.

## How the work is done

- **Milestones:**
  - M0, "it runs itself": the tool drives its own changes. Its first checkpoint, M0.1, ends with one of the tool's
    own changes taken from request to a merged, verified pull request with no person nudging the agent.
  - M1: early adopters, through the `/adlc-next` command.
  - M2: the first version.
- **Names:** the command is `/adlc-next` and the binary `adlc-next` until the switch, so they do not clash with the
  existing tool.
- **The owner merges.** Agents merge only when the owner has turned that on.
- **Work is tracked in issues,** one pull-request-sized issue each, with a plan and done-when checks.
