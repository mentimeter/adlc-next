# Glossary

Each term has one meaning in these docs.

Owners see some of these words in questions, approval prompts and pull requests. Those words are shared: owners and
maintainers use them to talk about a run. They are **spec**, **plan approval**, **run**, **owner**, **phase**,
**done when**, **out of scope**, **signal**, **trust root**, **review round**, **reviewer**, **PR gate**,
**follow-up** and **mutation testing**. Other words name internal parts. Text for the owner uses plain words for them.

| Term | Meaning |
|---|---|
| **ADLC** | The Agentic Development Lifecycle: a software process designed around the ways AI agents fail. See [agenticlifecycle.ai](https://www.agenticlifecycle.ai/). In these docs, ADLC is also the system that the `adlc-next` command runs. It owns the workflow, the rules and every check. |
| **Agent skill** | A `SKILL.md` file with a short procedure that an agent loads when its description fits the task. Claude Code and OpenCode both read `.claude/skills/<name>/SKILL.md`. `adlc-next learn propose` proposes one for mutants that keep surviving in a folder. See [the contract](contract.md#propose-learnings-adlc-next-learn-propose). |
| **Agreed decision** | A choice that the owner and the agent agreed before a run, in the chat or in a ticket that the chat read. The agent lists it in the start context as `D1 <question> Owner: <answer>`, and `start` records it as an answer with the source `context`. See [the contract](contract.md#agreed-decisions). |
| **Autofix level** | The `review.autofix` setting: `high`, `medium` (default) or `low`. It names the lowest severity of review finding that the verifier checks and the fixer fixes. Findings below it become follow-ups. A run keeps the level that it started with. See [the contract](contract.md#review-rounds). |
| **Automatic test selection** | The default `test.selection` value `"auto"`: `build` runs the related tests that ADLC picks itself when they can save time, and otherwise runs the configured commands. See [the contract](contract.md#automatic-test-selection). |
| **Adapter** | A small plugin that connects one harness to ADLC. It forwards events and holds no logic. |
| **Advisory** | A maintainer notice about installed versions of ADLC: a version that has a known problem (`bad`), or the minimum supported version (`minimum`). ADLC reads advisories in its hourly update check and names them at `start` and in doctor. GitHub's notice about a vulnerability is a **security advisory**, always in full. See [the contract](contract.md#advisories). |
| **Affected-style runner** | A command form that runs only the packages or tests that a change affects, such as a Turbo task, an Nx task, `vitest --changed` or a pnpm filter with a Git ref. With `test.selection` `"auto"`, `build` uses the configured commands when one is configured. See [the contract](contract.md#automatic-test-selection). |
| **Main agent** | The AI session that the owner talks to. It relays questions and dispatches subagents. It writes code only on the `minimal` path. |
| **Builder** | An AI subagent that writes tests and code. |
| **Branch mirror** | The names `refs/heads/adlc/…` on origin that hold a run's evidence when origin refuses `refs/adlc/*`. See [the contract](contract.md#the-branch-mirror). |
| **Carried risk** | A deterministic fact of a feedback round that adds its reviewers or signals to the round, such as a changed test file or a path that a review fix changed. See [the contract](contract.md#round-scope). |
| **Certificate** | The chain of statements for one run. The pull request gate verifies it. |
| **Family** | The vendor group of a model. It is the text before the first `/` of the model id, such as `acme` in `acme/medium`. A model under a [virtual family](configuration.md#model-families) prefix is its own family. |
| **Feedback round** | A person's reopen of a finished run to address picked pull request feedback or the run's own review findings, from their own words in the chat, ADLC's confirmation page, a remote decision or a terminal. The fix goes through build, the run's checks and review of the new diff, and a new certificate updates the same pull request. It is the way to amend a certified change, and it adopts commits made after the certificate. See [the contract](contract.md#pull-request-a-feedback-round). |
| **Defect** | A review finding of `medium`, `high` or `critical` severity: it names a problem that blocks a correct change. The follow-ups summary counts defects apart from [suggestions](#suggestion). See [the contract](contract.md#review-finding-severity). |
| **Suggestion** | A review finding of `low` severity: the change is correct without its fix. The follow-ups summary counts suggestions apart from [defects](#defect). See [the contract](contract.md#review-finding-severity). |
| **Finding fingerprint** | A short id for one kind of finding, built from structured fields only: the evidence kind, the reviewer or mutation rule, the folder, and the built-in advice rule next to the finding, if any. It holds no finding text. `adlc-next learn report` counts them across merged runs, and `adlc-next learn propose` turns recurring ones into lint rules, review rules, agent notes and agent skills. See [the contract](contract.md#finding-fingerprints). |
| **Follow-up** | A review finding that the run does not fix, because it is below the [autofix level](#autofix-level). The pull request lists it for the owner. |
| **Fixer** | An AI subagent that fixes the review findings that the verifier confirmed. |
| **Tests of test-first** | The test files that the last passing `test-first` or `base-proof` commit added or changed. Later steps may change them; the gate comment then names each one. |
| **Gate** | The pull request gate, also called the **PR gate**. It runs in CI and verifies the certificate of a pull request. |
| **Human gate** | A run decision that a person may need to make, such as a plan approval. The `humanGates` setting says which ones need a person. See [the contract](contract.md#repository-humangates). It is not the pull request gate. |
| **Child run** | A run that a lead chat starts in a child session. The child session stays the run's holder. ADLC sends the child's owner waits to the lead chat, and the lead calls `status` with the child run id to show the owner's prompt. See [the contract](contract.md#leader-answers). |
| **Leader chat** | An agent chat that starts and leads child runs. ADLC wakes it when a child waits for the owner; the lead calls `status` with the child run id and shows the same question form or approval prompt. A leader chat can also answer when the owner allows leader answers. See [the contract](contract.md#leader-answers). |
| **Leader answer** | An answer that a leader chat gives in place of the owner for a child run that it leads. It needs the repository's `humanGates.leaderAnswers` and the owner's click on the opt-in page, or their answer to its prompt in Claude Code. It decides planner questions, plan approval, handovers, not-run questions and stops. Its plan approval is never a person's, it never grants or reopens, and the pull request lists each answer under "Decided without you". See [the contract](contract.md#leader-answers). |
| **Model approver** | The packet-only `approver` role. After the rules, it approves or escalates a human gate decision that a person's run grant opens. Any doubt means a person decides. See [the contract](contract.md#the-model-approver). |
| **Remote decision** | A person's signed approval, stop, archive or reopen of one run, answer to one open handover question, or install of one release core on the run's machine, made in a clone on another machine. An owner key in `humanGates.grantKeys` signs it, and the run's core acts on it once. See [the contract](contract.md#remote-decisions). |
| **Run record** | The file `.adlc/changes/<run>/run-record.json`. ADLC commits it at the finish of a run. It holds the run's decisions, the review findings that the run does not fix, folded run files and the run stats, so a clone without the run folder can read them. See [the contract](contract.md#the-run-record). |
| **Retroactive mode** | How ADLC treats a branch with unchecked commits: commits that someone made outside a run and that no run checked. It is a kind of run, not a setting: the `retroactive` signal adds its steps, as any signal does. See [the contract](contract.md#retroactive-mode). |
| **Retroactive run** | A run in retroactive mode. The planner writes an as-built spec from the unchecked commits, plans the repair tests that the repository requires, and the run proves and reviews them as for new work. |
| **Quality repair** | A test or a proof file of an enforced practice that a retroactive run adds so that the commits meet the repository's checks. It checks the commits as built. It never changes behavior. See [the contract](contract.md#the-spec-of-a-retroactive-run). |
| **Enforced practice** | An active practice whose signal the run has and that has a `plan` section, or a `measure` section with `mode: enforce` (the default). A `report`-mode practice, a `review`-only practice and a practice with neither is not enforced. The run adds no repair for it. See [the contract](contract.md#practice-sections). |
| **Delegated run signer** | One key that the owner accepts for one run on an agent's machine, for a limited time. ADLC makes the key for the run. The owner's remote plan approval, or the owner's remote `delegate` decision for an express or policy run, names it. The gate then lets it certify that run's statements. It never stands for a person. See [the contract](contract.md#delegated-run-signers). |
| **Done when** | The spec section that lists the outcomes the change must reach. Each outcome has a check that the run can run. An outcome that the request did not ask for ends with `(added by the planning agent)`. |
| **Owner countersignature** | The owner's remote decision that signs the closing statement of one run, after the run closes. It is an opt-in setting of the trusted base, `humanGates.ownerCountersign`. With it, the gate certifies only the exact chain that the owner countersigned, and only remote decisions count as a person's statements. See [the contract](contract.md#owner-countersignature). |
| **Run grant** | A person's signed permission for runs to settle the human gates that it names without them. A grant key outside the repository signs it. See [the contract](contract.md#run-grants). |
| **Harness** | The agent app that runs AI sessions, for example OpenCode. |
| **Triage subagent** | A subagent that answers one routing question for ADLC, such as which reviews a change needs, or whether the owner must decide. It reads one packet, picks from fixed answers, and changes no files. The old name is `judge`. |
| **Known host** | A link host whose pages the planner reads without an owner question, also when the link is in outside text: a host on ADLC's list, or one in `links.allowedHosts`. See [the contract](contract.md#links-in-outside-text). |
| **Language pack** | Data that teaches ADLC one language: grammars, test and lint commands, mutation rules. |
| **Learn job** | A weekly CI workflow in the repository, outside any run. It runs `adlc-next learn report`, `learn propose --open-pr` and `learn propose --retire --open-pr`, and keeps a learn statement of what each proposal read. A second job signs each statement with a GitHub artifact attestation. `adlc-next init --learn-ci` writes it. See [the contract](contract.md#the-learn-job-in-ci). |
| **Level ceiling** | A repository rule that keeps a path at most `light`, unless a gated signal fires. It never applies to a trust root. See [the contract](contract.md#level-ceilings). |
| **Level floor** | A repository rule that gives a path at least a run level, such as `deep` for database migrations. It only raises a level. See [the contract](contract.md#level-floors). |
| **Level limit** | A size limit that sets a run level: the `light` line limit or a `wide-change` limit. A repository can set it within a fixed bound. See [the contract](contract.md#level-limits). |
| **Lint core** | The lint rules that always run: secrets, disable comments, ignores without a reason and workflow files. No pack choice turns them off. See [the contract](contract.md#lint-core). |
| **Living spec** | A file under `.adlc/specs/` that describes a capability. It is documentation, so it is not a trust root and not a floor path. See [the contract](contract.md#living-specs). |
| **Managed worktree** | A linked git worktree that adlc-next made for a request: new work, or a branch with its uncommitted changes. adlc-next reuses an idle one. See [the contract](contract.md#new-work-in-a-worktree). |
| **Killing file identity** | The record `killingFileIdentity` of a killed mutant: the path that its killing file reaches after every symbolic link, the digest of its content and, on Unix, its device and inode. A kill carries over to a new mutation key only when the record is still the same. See [the contract](contract.md#mutation-carry-over). |
| **Kept build folder** | A private folder per checkout in the system temporary folder that holds the mutation switched copy and build and the base-proof export, build and caches. See [the contract](contract.md#base-proof) and [the switched build](contract.md#mutation-switched-build). |
| **Mutation mode** | Whether a run's mutation step runs mutants: `off` or `on`. The default is `off`. See [the contract](contract.md#mutation-off). |
| **Mutation preview** | A record of what the mutation step would run: the files, the mutants and the test command. It comes from static work only. See [the contract](contract.md#mutation-preview). |
| **Mutation testing** | A check that makes small deliberate bugs in changed code. A good test fails for each one. |
| **Next action** | The instruction that ADLC returns with a refusal. It says what to do next. |
| **Organisation cap** | The loosest level limits that any repository of the organisation may use, and whether level ceilings apply. The organisation policy sets it. See [the contract](contract.md#organisation-cap). |
| **Out of scope** | The spec section that lists what the plan does not do, so that nobody assumes it. |
| **Owner** | The person who asks for a change. The owner answers questions, approves plans and merges. |
| **Pack** | A folder of data that teaches ADLC a language or a set of rules. It holds no program code. |
| **Plan approval** | The owner's signed yes to the part of the spec above the `---` line. The build starts only after it. |
| **Phase** | A display label for a step in session titles, such as `P3 Test` for `test-first`. It uses the numbers of the ADLC phases and changes no step or check. See [the contract](contract.md#phases-in-titles). |
| **Planner** | An AI subagent that writes the ticket and the spec. |
| **Policy** | The organisation's settings. A policy can set a value and lock it. |
| **Proxy answer** | An answer that a relayed proxy, such as an advisor session, gives to a planner question in place of the owner. Only a dogfood repository that allows it takes one, and it never counts as a person's answer. See [the contract](contract.md#proxy-answers). |
| **Refusal** | ADLC's answer when a check fails. It always comes with a next action. |
| **Related-test plan** | The test commands that `build` runs when `test.selection` is `"related"`, or when `"auto"` resolves to it. Each command has a reason and lists the tests that it covers. ADLC makes the plan itself when only tests or only Rust files changed. Otherwise an agent writes it for the checked tree. See [the contract](contract.md#related-test-selection). |
| **Fix review** | One reviewer that reads only the diff of a fix against its confirmed findings. It runs when the fix diff is not minimal. Its tier is `cheap` for a `light` fix with no carried risk and no `full` reason, else `mid`, unless `models.roles` sets it. See [the contract](contract.md#review-the-fix-review). |
| **Review round** | One pass of the reviewers over the change, then the fixes for what they found. A run can have more than one. |
| **Reviewer** | An AI role that looks for problems in a diff, with one focus, such as security or tests. |
| **Round scope** | The change and carried risks of one feedback round, from its baseline to HEAD. It sizes the round's work while the pull request keeps its level. See [the contract](contract.md#round-scope). |
| **Risk key** | What names one risk of a review finding: its path, its line and a short risk kind, such as `overflow`, that the reviewer gives. The final summary lists findings with the same risk key as one item. See [the contract](contract.md#review-duplicate-findings). |
| **Rule pack** | Data that adds review rules, for example for accessibility. |
| **Run** | One change, from request to pull request. A run has one ticket and one spec. |
| **Signal** | A fact about a change that adds steps to its run. Signals only add work. |
| **Second opinion** | One more review of the change, by a model from another family. |
| **Spec** | `spec.md`: the plan of a run, in plain prose. The owner approves the part above the `---` line. |
| **Statement** | A small record that one step ran on one change, with its result. It is signed with the owner's git key. |
| **Step** | One unit of work that ADLC gives to the agent. ADLC checks it before the next step. |
| **Switched build** | One build of a private copy of the source that holds every mutant of a change, each behind a switch. A mutant is then one test run with its switch set, without a rebuild. See [the contract](contract.md#mutation-switched-build). |
| **Ticket** | `ticket.json`: the machine data of a run, such as the request, signals, steps and answers. |
| **Tool-owned folder** | A folder that holds an untracked `.gitignore` that ignores the whole folder, with no file that git tracks, such as `.husky/_/` or `.venv/`. It never counts as a run's change. See [the contract](contract.md#folders-that-tools-own). |
| **Tree** | The files of a checkout that a check runs on: tracked and untracked files that Git lists, without ignored files, with their bytes and modes. See [the contract](contract.md#static-checks-on-the-same-tree) and [the tree label](contract.md#timing-in-the-log). |
| **Trust root** | A file that controls the process, such as CI workflows, agent instructions or `.adlc/config.json`. A change to one needs approval. |
| **Update merge** | A clean merge of origin's default branch into a run branch, such as the one that the host's **Update branch** button writes. The run's own history stays linear: only ADLC adds such an update, after the certificate. See [the contract](contract.md#update-merges). |
| **Verifier** | An AI subagent that checks each review finding at or above the [autofix level](#autofix-level) against the code, to filter out invented ones. |
