// Checks that the workflows keep fork code away from secrets and write tokens.
// The repository is public, so anyone can open a pull request from a fork.
//
// Each workflow and composite action is read with a YAML parser, so anchors, aliases, flow maps
// and quoted keys are read as GitHub reads them. A form that this test cannot read is refused,
// not passed: an unsafe workflow must not hide in YAML that the checks below do not understand.
import assert from "node:assert/strict";
import { readdirSync, readFileSync } from "node:fs";
import test from "node:test";
import { isPair, isScalar, parseAllDocuments, stringify, visit } from "yaml";

type Tree = Record<string, unknown>;
type Step = { where: string; tree: Tree };
type Job = { name: string; where: string; tree: Tree; steps: Step[] };
type Workflow = { name: string; text: string; tree: Tree; events: string[]; jobs: Job[] };
type Action = { name: string; text: string; tree: Tree; steps: Step[] };

// Events that run a workflow from the base branch with secrets and a token that can write,
// while a person outside the repository can start them.
const privileged = [
  "pull_request_target", "issue_comment", "issues", "workflow_run",
  "discussion", "discussion_comment", "watch", "fork",
];
// Any use of a secret: secrets.NAME, secrets['NAME'], toJSON(secrets) or secrets: inherit.
const secretUse = /\bsecrets\s*(?:\.|\[|\))|\bsecrets\s*:\s*inherit\b/;
const sameRepo = "github.event.pull_request.head.repo.full_name == github.repository";

// The only job and step conditions a privileged workflow may use. A new condition needs the owner's
// review of this list, because a condition decides which events, and so which forks, reach a job.
const privilegedConditions = [
  // pr-intake.yml: reads the pull request or issue only as event data.
  "github.event_name == 'pull_request_target' || (github.event_name == 'issues' &&\n" +
    " (github.event.label.name == 'bug' || github.event.label.name == 'accepted')) ||\n" +
    "(github.event_name == 'issue_comment' && github.event.issue.pull_request &&\n" +
    " startsWith(github.event.comment.body, '/recheck-intake'))",
  // main-watch.yml: only CI runs of this repository on main.
  "github.event_name != 'workflow_run' || ((github.event.workflow_run.event == 'push' ||" +
    " github.event.workflow_run.event == 'workflow_dispatch') &&\n" +
    " github.event.workflow_run.head_repository.full_name == github.repository)",
  // A job that needs a secret: only pull requests from this repository.
  `${sameRepo} && github.actor != 'dependabot[bot]'`,
];
// The only checkout refs a privileged workflow may use. No ref is the base branch.
const privilegedRefs = [
  "${{ github.event.pull_request.base.sha }}",
];
// The only checkout inputs a privileged workflow may use. repository: could check out a fork.
const privilegedCheckoutInputs = ["ref", "path", "persist-credentials", "fetch-depth", "sparse-checkout"];
// A script in a privileged workflow may not fetch or check out pull request code. The privileged
// workflows need no git and only `gh api`, so any other git or gh use is refused, as is any text
// that names a pull request ref or a source archive.
const fetchesPullCode = [
  /\bgit\b/,
  /\bgh\b(?! api\b)/,
  /\brefs\/pull\b/,
  /\bpull\/[^\s/]+\//,
  /\b(?:tarball|zipball)\b/,
];
// A privileged script may not apply a diff to the files. git apply is refused by the git rule above,
// and patch by this rule. A command word is also compared without case, because a macOS file system
// finds PATCH as patch.
const appliesDiff = /\bpatch\b/;
// The only lines of a privileged script that may name gh or curl, as the test reads a line: line
// continuations joined, the ends trimmed and runs of blanks made one space. Any other form, such as
// a pull request downloaded as a .diff file or with a diff media type, is refused. A new form needs
// the owner's review of this list.
const allowedNetworkLines = [
  // actions/rust-setup: downloads the pinned cargo-nextest release. The next lines check its sha256.
  `curl --fail --silent --show-error --location --proto '=https' --tlsv1.2 ` +
    `--retry 5 --retry-delay 5 --retry-all-errors --output "$archive" ` +
    `"https://github.com/nextest-rs/nextest/releases/download/cargo-nextest-\${NEXTEST_VERSION}/\${archive}"`,
];
// gate.yml installs the newest published release, checks its archive and attestation, and verifies
// the head as git objects. These exact lines are allowed only in gate.yml. A new form needs the
// owner's review of this list.
const gateNetworkLines = [
  // gate.yml: picks the newest published release that has the Linux archive across all pages.
  `ADLC_NEXT_VERSION=$(gh api --paginate --slurp repos/mentimeter/adlc-next/releases | jq -r 'add | [.[] | select(.draft == false and any(.assets[]; .name | endswith("-x86_64-unknown-linux-musl.tar.gz")))][0].tag_name // empty' | sed 's/^v//')`,
  // gate.yml: downloads the release archive and its checksum file.
  `gh release download "v$ADLC_NEXT_VERSION" --repo mentimeter/adlc-next --pattern "$asset" --pattern SHA256SUMS`,
  // gate.yml: counts the attestations for one subject digest; a 404 means none.
  `if count=$(gh api "repos/mentimeter/adlc-next/attestations/$subject" --jq '.attestations | length' 2>"$err"); then`,
  // gate.yml: lists the release asset digests to tell an old release from a changed archive.
  `release_digests=$(gh api "repos/mentimeter/adlc-next/releases/tags/v$ADLC_NEXT_VERSION" --jq '.assets[].digest | select(. != null)')`,
  // gate.yml: verifies the archive attestation came from the release workflow at this tag.
  `gh attestation verify "$asset" --repo mentimeter/adlc-next --signer-workflow mentimeter/adlc-next/.github/workflows/release.yml --source-ref "refs/tags/v$ADLC_NEXT_VERSION" --deny-self-hosted-runners`,
];
// gate.yml fetches the head commit as git objects and checks that git holds the recorded head. It
// never checks out or runs a file from the head.
const gatePullFetchLines = [
  // gate.yml: fetches the pull request head into refs/remotes/pull/N/head without storing the token.
  `git -c "http.extraheader=$auth" fetch --no-tags origin "+refs/pull/$PR/head:refs/remotes/pull/$PR/head"`,
  // gate.yml: fails when a later push moved the pull request past the recorded head.
  `git cat-file -e "$HEAD_SHA^{commit}"`,
];
const namesNetworkTool = /\b(?:gh|curl)\b/;
// A command word that the shell builds at run time can name any program, so it is refused.
// This exact word is the only one a privileged script may start with an expansion, in gate.yml only.
const gateCommandExpansions = [
  // gate.yml: runs the adlc-next release binary that the install step put in RUNNER_TEMP.
  "$RUNNER_TEMP/adlc-bin/adlc-next",
];
// These words may hold a glob or brace character: the test command and a brace group.
const allowedCommandSymbols = ["[", "[[", "{", "}"];
// Where a shell starts a command: the start of a line, after a separator, in $( or `, or after a word
// that runs the next word. A word in that place that is a variable assignment, such as X=1, is skipped
// and the word after it is read as a command word too.
const commandWord =
  /(?<=(?:^|[;&|(`!]|\$\(|\b(?:then|do|else|elif|if|while|until|exec|command|env|xargs|sudo|nohup|time|builtin)\b)[ ]*(?:[A-Za-z_]\w*=\S*[ ]+)*)([^\s;&|()]+)/gm;
// A JavaScript script that starts a process or loads code can run git under any name.
const startsProcess =
  /\b(?:exec|execSync|execFile|execFileSync|spawn|spawnSync|fork|child_process|getExecOutput|eval|Function|require)\b|\bimport\s*\(/;

// A script as the shell reads its words: line continuations joined, quotes and escapes removed,
// and runs of blanks made one space. So "g'i't" and "git \<newline> fetch" read as "git fetch".
const shellWords = (script: string) =>
  script.replace(/\\\r?\n/g, "").replace(/["'\\]/g, "").replace(/[ \t]+/g, " ");
// The only expression a script may hold. Event data goes in through env.
const scriptExpression = /\$\{\{\s*(?:matrix|strategy)\.[\w.-]+\s*\}\}/y;

// The keys this test knows. A key outside these sets, such as Run: or a misspelled key, is refused,
// because the checks below would not see what it holds.
const keys = {
  workflow: ["name", "run-name", "on", "permissions", "env", "defaults", "concurrency", "jobs"],
  job: [
    "name", "permissions", "needs", "if", "runs-on", "environment", "concurrency", "outputs", "env",
    "defaults", "steps", "timeout-minutes", "strategy", "continue-on-error", "container", "services",
    "uses", "with", "secrets",
  ],
  step: ["id", "if", "name", "uses", "run", "shell", "with", "env", "continue-on-error", "timeout-minutes", "working-directory"],
  action: ["name", "author", "description", "inputs", "outputs", "runs", "branding"],
  composite: ["using", "steps"],
};

const isTree = (node: unknown): node is Tree =>
  typeof node === "object" && node !== null && !Array.isArray(node);
const isScalarValue = (node: unknown) => ["string", "number", "boolean"].includes(typeof node);
const asText = (node: unknown) => stringify(node, { lineWidth: 0 });

function tree(node: unknown, where: string): Tree {
  assert.ok(isTree(node), `${where} must be a mapping`);
  return node;
}

function onlyKeys(node: Tree, known: string[], where: string) {
  for (const key of Object.keys(node)) {
    assert.ok(known.includes(key), `${where} has the key ${JSON.stringify(key)}, which the workflow security test cannot read`);
  }
}

function typed(node: Tree, key: string, types: string[], where: string) {
  if (!(key in node)) return;
  const value = node[key];
  const type = Array.isArray(value) ? "list" : value === null ? "null" : isTree(value) ? "mapping" : typeof value;
  assert.ok(types.includes(type), `${where} ${key}: must be a ${types.join(" or ")}, not a ${type}`);
}

function scalarMap(node: Tree, key: string, where: string) {
  if (!(key in node)) return;
  for (const [name, value] of Object.entries(tree(node[key], `${where} ${key}:`))) {
    assert.ok(isScalarValue(value), `${where} ${key}.${name} must be a plain value`);
  }
}

// Parses one file. Refuses what this test cannot read the same way as GitHub: a parse error,
// more than one document, a duplicate key, a merge key (<<), a tag, or a key that is not text.
function parse(name: string, text: string): Tree {
  const documents = parseAllDocuments(text, { uniqueKeys: true, strict: true, merge: false });
  assert.ok(Array.isArray(documents) && documents.length === 1, `${name} must hold exactly one YAML document`);
  const [document] = documents;
  const problems = [...document.errors, ...document.warnings].map((problem) => problem.message);
  assert.deepEqual(problems, [], `${name} must be YAML that parses with no error or warning`);
  visit(document, {
    Node(_, node) {
      assert.equal(node.tag, undefined, `${name} must not use the YAML tag ${node.tag}`);
    },
    Pair(_, pair) {
      assert.ok(isPair(pair) && isScalar(pair.key) && typeof pair.key.value === "string", `${name} must use only text keys`);
      assert.notEqual(pair.key.value, "<<", `${name} must not use a YAML merge key (<<)`);
    },
  });
  return tree(document.toJS({ maxAliasCount: 1000 }), name);
}

function readSteps(list: unknown, where: string): Step[] {
  if (list === undefined) return [];
  assert.ok(Array.isArray(list), `${where} steps: must be a list`);
  return list.map((node, index) => {
    const at = `${where} step ${index + 1}`;
    const step = tree(node, at);
    onlyKeys(step, keys.step, at);
    for (const key of ["id", "name", "uses", "run", "shell", "working-directory"]) typed(step, key, ["string"], at);
    typed(step, "if", ["string", "boolean"], at);
    scalarMap(step, "with", at);
    scalarMap(step, "env", at);
    return { where: at, tree: step };
  });
}

// The events of on:, in the single-event, the list and the mapping forms.
function triggers(name: string, node: Tree): string[] {
  const on = node.on;
  if (typeof on === "string") return [on];
  if (Array.isArray(on)) {
    assert.ok(on.every((event) => typeof event === "string"), `${name} on: must list event names`);
    return on as string[];
  }
  assert.ok(isTree(on), `${name} needs an on: key with an event, a list or a mapping`);
  return Object.keys(on);
}

function loadWorkflow(name: string, text: string): Workflow {
  const workflow = parse(name, text);
  onlyKeys(workflow, keys.workflow, name);
  typed(workflow, "permissions", ["mapping", "string"], name);
  const jobs = Object.entries(tree(workflow.jobs, `${name} jobs:`)).map(([job, node]) => {
    const where = `${name} job ${job}`;
    const body = tree(node, where);
    onlyKeys(body, keys.job, where);
    typed(body, "if", ["string", "boolean"], where);
    typed(body, "permissions", ["mapping", "string"], where);
    typed(body, "uses", ["string"], where);
    typed(body, "defaults", ["mapping"], where);
    if (isTree(body.permissions)) scalarMap(body, "permissions", where);
    scalarMap(body, "with", where);
    return { name: job, where, tree: body, steps: readSteps(body.steps, where) };
  });
  return { name, text, tree: workflow, events: triggers(name, workflow), jobs };
}

function loadAction(name: string, text: string): Action {
  const action = parse(name, text);
  onlyKeys(action, keys.action, name);
  const runs = tree(action.runs, `${name} runs:`);
  assert.equal(runs.using, "composite", `${name} must be a composite action: the test reads no other kind`);
  onlyKeys(runs, keys.composite, `${name} runs:`);
  return { name, text, tree: action, steps: readSteps(runs.steps, name) };
}

const folder = new URL("../workflows/", import.meta.url);
const workflows = readdirSync(folder)
  .filter((name) => /\.ya?ml$/.test(name))
  .sort()
  .map((name) => loadWorkflow(name, readFileSync(new URL(name, folder), "utf8")));
const actionsFolder = new URL("../actions/", import.meta.url);
const actions = readdirSync(actionsFolder, { withFileTypes: true })
  .filter((entry) => entry.isDirectory())
  .map((entry) => {
    const name = `actions/${entry.name}/action.yml`;
    return loadAction(name, readFileSync(new URL(`${entry.name}/action.yml`, actionsFolder), "utf8"));
  });

const isPrivileged = (workflow: Workflow) => workflow.events.some((event) => privileged.includes(event));
const allSteps = (workflow: Workflow) => workflow.jobs.flatMap((job) => job.steps);
const uses = (step: Step) => (typeof step.tree.uses === "string" ? step.tree.uses : "");
const input = (step: Step, key: string): string | undefined => {
  const value = isTree(step.tree.with) ? step.tree.with[key] : undefined;
  return value === undefined ? undefined : String(value);
};
// GitHub reads owner and repository names in uses: without regard to case.
const isCheckout = (step: Step) => /^actions\/checkout@/i.test(uses(step));
const checksOutHead = (step: Step) => isCheckout(step) && /\bhead\b/.test(input(step, "ref") ?? "");
// A folder as a plain relative path: "./head/" and "head" are the same folder.
const folderOf = (path: string) => path.replace(/^(?:\.\/)+/, "").replace(/\/+$/, "");

// Every script in a list of steps: run: and the script: input of an action such as
// actions/github-script. Other keys of the step, such as env:, are not part of the script.
function scripts(steps: Step[]): { where: string; text: string; shell: boolean }[] {
  const out: { where: string; text: string; shell: boolean }[] = [];
  for (const step of steps) {
    if (typeof step.tree.run === "string") out.push({ where: `${step.where} run:`, text: step.tree.run, shell: true });
    const script = input(step, "script");
    if (script !== undefined) out.push({ where: `${step.where} script:`, text: script, shell: false });
  }
  return out;
}

// Evaluates a job condition with the operators the guarded jobs use. A missing
// value is null, as in GitHub, so a fork whose repository is gone compares as not equal.
function evaluate(expression: string, context: Record<string, unknown>): unknown {
  const lookup = (path: string) =>
    path.split(".").reduce<unknown>((at, key) => (at == null ? null : (at as Record<string, unknown>)[key]), context);
  const js = expression
    .replace(/\bgithub(?:\.[\w-]+)+/g, (path) => `lookup(${JSON.stringify(path)})`)
    .replace(/==/g, "===").replace(/!===/g, "!==");
  return new Function("lookup", `return (${js});`)(lookup);
}

function pullRequestEvent(headRepo: string | null): Record<string, unknown> {
  return {
    github: {
      repository: "owner/project",
      actor: "someone",
      event_name: "pull_request_target",
      event: { pull_request: { head: { repo: headRepo === null ? null : { full_name: headRepo } } } },
    },
  };
}

// The rules. Each takes one parsed file and fails on the first unsafe form.

function checkTopPermissions(workflow: Workflow) {
  const { name, text, tree: top } = workflow;
  assert.ok("permissions" in top, `${name} must set permissions: at the top level`);
  assert.ok(isTree(top.permissions), `${name} must list each scope it needs at the top level`);
  assert.doesNotMatch(asText(top.permissions), /write/, `${name} must not grant a write scope at the top level`);
  assert.doesNotMatch(text, /write-all|read-all/, `${name} must list each scope it needs`);
}

function checkWritersGrantNothing(workflow: Workflow) {
  const { name, tree: top, jobs } = workflow;
  const writes = jobs.some((job) => /write/.test(asText(job.tree.permissions ?? {})));
  if (!writes && !isPrivileged(workflow)) return;
  assert.ok(isTree(top.permissions) && Object.keys(top.permissions).length === 0, `${name} must set permissions: {} at the top level`);
  for (const job of jobs) assert.ok("permissions" in job.tree, `${job.where} must set its own permissions`);
}

function checkNoSelfHosted(workflow: Workflow) {
  // The attestation check flag denies self-hosted runners, so it is not a self-hosted runner use.
  const withoutDenyFlag = (text: string) => text.replaceAll("--deny-self-hosted-runners", "");
  assert.doesNotMatch(withoutDenyFlag(workflow.text), /self-hosted/, `${workflow.name} must run only on GitHub-hosted runners`);
  assert.doesNotMatch(withoutDenyFlag(asText(workflow.tree)), /self-hosted/, `${workflow.name} must run only on GitHub-hosted runners`);
}

// Every ${{ in a script must start an allowed expression. An expression that this test cannot
// read to its end, such as one with a } in a string, is refused too.
function checkScriptExpressions(steps: Step[]) {
  for (const script of scripts(steps)) {
    for (let at = script.text.indexOf("${{"); at !== -1; at = script.text.indexOf("${{", at + 3)) {
      scriptExpression.lastIndex = at;
      const expression = script.text.slice(at, script.text.indexOf("}}", at) + 2 || undefined);
      assert.ok(
        scriptExpression.test(script.text),
        `${script.where} pass ${expression} to the script through env, not into the script text`,
      );
    }
  }
}

function checkCheckoutCredentials(steps: Step[]) {
  for (const step of steps.filter(isCheckout)) {
    assert.equal(input(step, "persist-credentials"), "false", `${step.where} must set persist-credentials: false`);
  }
}

function checkPinned(steps: Step[], jobs: Job[] = []) {
  const all = [...steps.map((step) => ({ where: step.where, ref: uses(step) })),
    ...jobs.map((job) => ({ where: job.where, ref: typeof job.tree.uses === "string" ? job.tree.uses : "" }))];
  for (const { where, ref } of all) {
    if (!ref || ref.startsWith("./")) continue;
    assert.match(ref, /^[\w.-]+\/[\w./-]+@[0-9a-f]{40}$/, `${where}: pin ${ref} to a full commit SHA`);
  }
}

// Privileged jobs use only listed conditions and checkout refs, and no script fetches pull request code.
function checkPrivilegedAllowlists(workflow: Workflow) {
  if (!isPrivileged(workflow)) return;
  const gate = workflow.name === "gate.yml";
  for (const job of workflow.jobs) {
    assert.ok(
      privilegedConditions.includes(job.tree.if as string),
      `${job.where} must use an if: condition from the privileged list in workflow-security.test.ts, not ${JSON.stringify(job.tree.if)}`,
    );
    for (const step of job.steps) {
      if ("if" in step.tree) {
        assert.ok(
          privilegedConditions.includes(step.tree.if as string),
          `${step.where} must use an if: condition from the privileged list in workflow-security.test.ts, not ${JSON.stringify(step.tree.if)}`,
        );
      }
      if (!isCheckout(step)) continue;
      for (const key of Object.keys(isTree(step.tree.with) ? step.tree.with : {})) {
        assert.ok(privilegedCheckoutInputs.includes(key), `${step.where} must not set the checkout input ${key}: in a privileged workflow`);
      }
      const ref = input(step, "ref");
      assert.ok(ref === undefined || privilegedRefs.includes(ref), `${step.where} must check out a ref from the privileged list, not ${ref}`);
    }
    checkNoPullFetch(job.steps, gate);
  }
}

function checkNoPullFetch(steps: Step[], gate = false) {
  const networkLines = [...allowedNetworkLines, ...(gate ? gateNetworkLines : [])];
  const pullFetchLines = gate ? gatePullFetchLines : [];
  const commandExpansions = gate ? gateCommandExpansions : [];
  const allowedLines = new Set([...networkLines, ...pullFetchLines]);
  for (const script of scripts(steps)) {
    const message = `${script.where} must not fetch or check out pull request code in a privileged workflow`;
    // Drop only exact lines from the privileged allow lists. Every other line is checked as before.
    const remaining = script.text
      .replace(/\\\r?\n/g, "")
      .split(/\r?\n/)
      .map((line) => line.trim().replace(/[ \t]+/g, " "))
      .filter((line) => !allowedLines.has(line))
      .join("\n");
    const words = shellWords(remaining);
    for (const pattern of [...fetchesPullCode, appliesDiff]) {
      assert.doesNotMatch(remaining, pattern, message);
      assert.doesNotMatch(words, pattern, message);
    }
    checkNetworkLines(script.text, message, networkLines);
    if (!script.shell) {
      assert.doesNotMatch(remaining, startsProcess, `${message}: it may not start a process or load code`);
      continue;
    }
    for (const match of words.matchAll(commandWord)) {
      const word = match[1];
      // A case default, *), is a pattern and not a command.
      const caseDefault = word === "*" && words[match.index + 1] === ")";
      if (commandExpansions.includes(word) || allowedCommandSymbols.includes(word) || caseDefault) continue;
      if (/^[A-Za-z_]\w*=/.test(word)) continue;
      assert.ok(!/^[$`]/.test(word), `${message}: the command word ${word} is built at run time`);
      assert.ok(!/[{}?*[\]]/.test(word), `${message}: the command word ${word} is a glob or a brace expansion`);
      assert.notEqual(word, "eval", `${message}: eval runs text as a command`);
      assert.doesNotMatch(word, /(?:^|\/)patch$/i, `${message}: patch applies a diff`);
    }
  }
}

// Each line that names gh or curl, as written or with its quotes and escapes removed, must be a
// line from the privileged list. So a form that this test cannot read is refused, not passed.
function checkNetworkLines(text: string, message: string, networkLines = allowedNetworkLines) {
  for (const line of text.replace(/\\\r?\n/g, "").split(/\r?\n/)) {
    const form = line.trim().replace(/[ \t]+/g, " ");
    if (!namesNetworkTool.test(form) && !namesNetworkTool.test(shellWords(form))) continue;
    assert.ok(
      networkLines.includes(form),
      `${message}: ${JSON.stringify(form)} must be a gh or curl line from the privileged list in workflow-security.test.ts`,
    );
  }
}

function checkNoForkCode(workflow: Workflow) {
  if (!isPrivileged(workflow)) return;
  const guarded = new Set<string>();
  const defaults = (node: unknown) => {
    const run = isTree(node) && isTree(node.run) ? node.run["working-directory"] : undefined;
    return typeof run === "string" ? run : undefined;
  };
  for (const job of workflow.jobs) {
    const where = job.where;
    const all = job.steps;
    const headAt = all.findIndex(checksOutHead);
    const usesSecrets = secretUse.test(asText(job.tree));
    if (headAt === -1 && !usesSecrets) continue;

    assert.equal(typeof job.tree.if, "string", `${where} must run only for pull requests from this repository`);
    const expression = job.tree.if as string;
    assert.ok(expression.includes(sameRepo), `${where} must run only for pull requests from this repository`);
    assert.equal(evaluate(expression, pullRequestEvent("owner/project")), true, `${where} must run for this repository`);
    assert.equal(evaluate(expression, pullRequestEvent("fork-owner/project")), false, `${where} must skip a fork`);
    assert.equal(evaluate(expression, pullRequestEvent(null)), false, `${where} must skip a fork that is gone`);
    if (usesSecrets) {
      assert.ok(job.tree.environment, `${where} must keep its secrets in an environment`);
      guarded.add(job.name);
    }
    if (headAt === -1) continue;

    // The head is data: it goes in its own folder, and nothing after it comes from the checkout.
    const headPath = input(all[headAt], "path");
    assert.ok(headPath && folderOf(headPath), `${where} must check out the head into its own folder`);
    const head = folderOf(headPath);
    for (const step of all.slice(headAt + 1)) {
      assert.ok(!uses(step).startsWith("./"), `${where} must not use a local action after the head checkout`);
      assert.ok(!asText(step.tree).includes(`${head}/`), `${where} must not run a file from ${head}/`);
      const directory = (step.tree["working-directory"] as string | undefined) ??
        defaults(job.tree.defaults) ?? defaults(workflow.tree.defaults);
      if (directory === undefined) continue;
      const inHead = folderOf(directory) === head || folderOf(directory).startsWith(`${head}/`);
      if (inHead && typeof step.tree.run === "string") {
        assert.doesNotMatch(
          step.tree.run,
          /(?:^|[\s;&|(])(?:cargo|npm|npx|pnpm|yarn|node|make|bash|sh|python3?|\.\/)(?=[\s/]|$)/m,
          `${where} must run only the base build in ${head}`,
        );
      }
    }
  }
  // A secret outside a guarded job, such as in a top-level env:, reaches every job.
  const jobs = Object.fromEntries(Object.entries(workflow.tree.jobs as Tree).filter(([name]) => !guarded.has(name)));
  assert.doesNotMatch(asText({ ...workflow.tree, jobs }), secretUse, `${workflow.name} may use a secret only in a job that skips forks`);
}

test("every workflow and composite action parses into a form this test reads", () => {
  assert.ok(workflows.length > 0 && actions.length > 0);
});

test("every workflow sets permissions at the top level", () => {
  for (const workflow of workflows) checkTopPermissions(workflow);
});

test("a workflow whose jobs write grants nothing at the top level", () => {
  for (const workflow of workflows) checkWritersGrantNothing(workflow);
});

test("no workflow uses a self-hosted runner", () => {
  for (const workflow of workflows) checkNoSelfHosted(workflow);
});

test("run scripts read event data only through env", () => {
  for (const workflow of workflows) checkScriptExpressions(allSteps(workflow));
  for (const action of actions) checkScriptExpressions(action.steps);
});

test("checkout never keeps the token in the git config", () => {
  for (const workflow of workflows) checkCheckoutCredentials(allSteps(workflow));
  for (const action of actions) checkCheckoutCredentials(action.steps);
});

test("privileged workflows never run code from a fork", () => {
  for (const workflow of workflows) checkNoForkCode(workflow);
});

test("privileged jobs use only listed conditions and refs, and fetch no pull request code", () => {
  for (const workflow of workflows) checkPrivilegedAllowlists(workflow);
  // A privileged job can use any local composite action, so none of them may fetch pull request code.
  for (const action of actions) checkNoPullFetch(action.steps);
});

test("PR intake reads only the base branch scripts", () => {
  const intake = workflows.find(({ name }) => name === "pr-intake.yml");
  assert.ok(intake);
  for (const job of intake.jobs) {
    assert.doesNotMatch(asText(job.tree), secretUse, `pr-intake job ${job.name} needs no secret`);
    for (const step of job.steps.filter(isCheckout)) {
      assert.equal(input(step, "ref"), undefined, "pr-intake must check out the base branch, never a pull request ref");
      assert.equal(input(step, "sparse-checkout"), ".github/scripts");
    }
  }
});

test("only main writes the Rust cache", () => {
  const rustSetup = actions.find(({ name }) => name === "actions/rust-setup/action.yml");
  assert.ok(rustSetup);
  const saveIf = rustSetup.steps.map((step) => input(step, "save-if")).filter((value) => value !== undefined);
  assert.equal(saveIf.length, 1);
  assert.match(saveIf[0] ?? "", /github\.ref == 'refs\/heads\/main'/);
  assert.match(saveIf[0] ?? "", /github\.event_name != 'pull_request_target'/);
});

test("every action is pinned to a full commit SHA", () => {
  for (const workflow of workflows) checkPinned(allSteps(workflow), workflow.jobs);
  for (const action of actions) checkPinned(action.steps);
  // The line form too, so a uses: that the parsed form misses is still read.
  for (const { name, text } of [...workflows, ...actions]) {
    for (const [index, line] of text.split("\n").entries()) {
      const match = line.match(/^\s*(?:- )?uses:\s*["']?([^\s"'#]+)/);
      if (!match || match[1].startsWith("./")) continue;
      assert.match(match[1], /^[\w.-]+\/[\w./-]+@[0-9a-f]{40}$/, `${name}:${index + 1}: pin ${match[1]} to a full commit SHA`);
    }
  }
});

// Self-tests. Each rule is shown to catch the unsafe form (proof by break) and to pass the safe one.

const sha = "a".repeat(40);
const checkout = `actions/checkout@${sha}`;
const workflow = (text: string) => loadWorkflow("fixture.yml", text);
const privilegedHead = "on: pull_request_target\npermissions: {}\njobs:\n  a:\n    permissions: {}\n";
const safeIf = `    if: ${sameRepo} && github.actor != 'dependabot[bot]'\n`;

test("self-test: the reader resolves anchors, flow maps and quoted keys", () => {
  // A quoted on: key is read, so the workflow counts as privileged.
  assert.ok(isPrivileged(workflow("'on': pull_request_target\npermissions: {}\njobs: {}\n")));
  assert.ok(isPrivileged(workflow('"on": [push, issue_comment]\npermissions: {}\njobs: {}\n')));
  // on: as one event, a list or a mapping.
  assert.ok(isPrivileged(workflow("on: pull_request_target\njobs: {}\n")));
  assert.ok(isPrivileged(workflow("on:\n  - push\n  - workflow_run\njobs: {}\n")));
  assert.ok(isPrivileged(workflow("on:\n  fork:\njobs: {}\n")));
  assert.ok(!isPrivileged(workflow("on: [push, pull_request]\njobs: {}\n")));
  // An expression in a step that an alias copies into a job is caught there.
  const aliased = [
    "on: push", "permissions: {}", "jobs:",
    "  a:", "    steps:", "      - &bad", "        run: echo safe", "  b:", "    steps: [*bad]",
  ].join("\n");
  assert.equal(allSteps(workflow(aliased)).length, 2);
  const unsafe = aliased.replace("echo safe", "echo ${{ github.event.head_commit.message }}");
  assert.throws(() => checkScriptExpressions(allSteps(workflow(unsafe))), /through env/);
  // A flow map and a quoted run key are read as a script.
  assert.throws(
    () => checkScriptExpressions(allSteps(workflow('on: push\njobs:\n  a:\n    steps: [{"run": "echo ${{ github.event.issue.title }}"}]\n'))),
    /through env/,
  );
  // env: after run: is not part of the script.
  const env = workflow("on: push\njobs:\n  a:\n    steps:\n      - run: echo hi\n        env:\n          T: ${{ github.event.pull_request.title }}\n");
  assert.deepEqual(scripts(allSteps(env)).map((script) => script.text), ["echo hi"]);
  checkScriptExpressions(allSteps(env));
  // Every form of a secret counts.
  for (const use of ["secrets.KEY", "secrets['KEY']", "toJSON(secrets)", "secrets: inherit"]) assert.match(use, secretUse, use);
});

test("self-test: a form the reader cannot read is refused", () => {
  const refused = {
    "a parse error": "on: push\njobs: [\n",
    "two documents": "on: push\njobs: {}\n---\non: push\njobs: {}\n",
    "a duplicate key": "on: push\non: pull_request_target\njobs: {}\n",
    "a merge key": "on: push\njobs:\n  a:\n    <<: {if: 'true'}\n",
    "a tag": "on: !custom push\njobs: {}\n",
    "a standard tag": "on: !!str pull_request_target\njobs: {}\n",
    "a key that is not text": "on: push\njobs:\n  a:\n    steps:\n      - 1: x\n",
    "a key in another case": "on: push\njobs:\n  a:\n    steps:\n      - Run: echo ${{ github.event.issue.title }}\n",
    "an unknown top-level key": "on: push\nOn: pull_request_target\njobs: {}\n",
    "no on:": "jobs: {}\n",
    "on: as a number": "on: 1\njobs: {}\n",
    "steps as text": "on: push\njobs:\n  a:\n    steps: echo\n",
    "run as a list": "on: push\njobs:\n  a:\n    steps:\n      - run: [echo]\n",
    "with: as a list": "on: push\njobs:\n  a:\n    steps:\n      - uses: x\n        with: [a]\n",
    "a nested with: value": "on: push\njobs:\n  a:\n    steps:\n      - uses: x\n        with:\n          script: {a: b}\n",
    "a YAML 1.1 document": "%YAML 1.1\n---\non: push\njobs: {}\n",
  };
  for (const [form, text] of Object.entries(refused)) assert.throws(() => workflow(text), assert.AssertionError, form);
  assert.throws(() => loadAction("x", "name: x\nruns:\n  using: node24\n  main: index.js\n"), /composite/);
  // An expression with a } inside, which the old reading skipped, is refused.
  assert.throws(
    () => checkScriptExpressions(allSteps(workflow("on: push\njobs:\n  a:\n    steps:\n      - run: echo ${{ format('}', github.event.issue.title) }}\n"))),
    /through env/,
  );
});

test("self-test: a privileged job may use only a listed if: condition", () => {
  const steps = "    steps:\n      - run: echo hi\n";
  checkPrivilegedAllowlists(workflow(privilegedHead + safeIf + steps));
  // A condition off the list, even a wider form of a listed one, is refused.
  assert.throws(() => checkPrivilegedAllowlists(workflow(privilegedHead + `    if: ${sameRepo} || true\n` + steps)), /privileged list/);
  // A privileged job with no condition runs for every fork, so it is refused.
  assert.throws(() => checkPrivilegedAllowlists(workflow(privilegedHead + steps)), /privileged list/);
  // A step condition off the list is refused.
  assert.throws(
    () => checkPrivilegedAllowlists(workflow(privilegedHead + safeIf + "    steps:\n      - if: always()\n        run: echo hi\n")),
    /privileged list/,
  );
  // The same job in a workflow that is not privileged is not held to the list.
  checkPrivilegedAllowlists(workflow(privilegedHead.replace("pull_request_target", "pull_request") + steps));
});

test("self-test: a privileged job may check out only a listed ref", () => {
  const step = (inputs: string) =>
    workflow(`${privilegedHead}${safeIf}    steps:\n      - uses: ${checkout}\n        with:\n          persist-credentials: false\n${inputs}`);
  checkPrivilegedAllowlists(step("          ref: ${{ github.event.pull_request.base.sha }}\n"));
  checkPrivilegedAllowlists(step(""));
  for (const ref of ["${{ github.event.pull_request.head.ref }}", "refs/pull/1/merge", "${{ github.head_ref }}"]) {
    assert.throws(() => checkPrivilegedAllowlists(step(`          ref: ${ref}\n`)), /privileged list/, ref);
  }
  // repository: could point the checkout at a fork, so it is refused.
  assert.throws(
    () => checkPrivilegedAllowlists(step("          repository: ${{ github.event.pull_request.head.repo.full_name }}\n")),
    /checkout input repository/,
  );
  // A checkout spelled in another case is still a checkout.
  assert.throws(
    () => checkPrivilegedAllowlists(workflow(`${privilegedHead}${safeIf}    steps:\n      - uses: Actions/Checkout@${sha}\n        with:\n          ref: x\n`)),
    /privileged list/,
  );
  assert.throws(
    () => checkCheckoutCredentials(allSteps(workflow(`on: push\njobs:\n  a:\n    steps:\n      - uses: Actions/Checkout@${sha}\n`))),
    /persist-credentials/,
  );
});

test("self-test: a privileged script may not fetch or check out pull request code", () => {
  const run = (script: string) => workflow(`${privilegedHead}${safeIf}    steps:\n      - run: ${JSON.stringify(script)}\n`);
  const gateRun = (script: string) => loadWorkflow("gate.yml", `${privilegedHead}${safeIf}    steps:\n      - run: ${JSON.stringify(script)}\n`);
  checkPrivilegedAllowlists(run("echo hi"));
  for (const script of [
    "git fetch origin pull/1/head",
    "git -C repo fetch origin",
    "git checkout FETCH_HEAD",
    "gh pr checkout 1",
    "gh pr --repo x/y checkout 1",
    "curl https://example.invalid/refs/pull/1/merge",
    // A line continuation, a command through a variable, and quotes that split the command word.
    "git \\\n  fetch origin pull/1/head",
    "G=git\n$G fetch origin pull/1/head",
    "g'i't fetch origin pull/1/head",
    "git \\\ncheckout FETCH_HEAD",
    // The same forms with no git or ref text left for a plain match: only the command word is caught.
    'X=1 "$TOOL" fetch origin',
    "$(printf %s \"$TOOL\") fetch origin",
    "`printf %s \"$TOOL\"` fetch origin",
    "if true; then ${TOOL} fetch origin; fi",
    "{g,}it fetch origin",
    "/usr/bin/gi? fetch origin",
    "* fetch origin",
    'eval "$COMMAND"',
    // A pull request ref without refs/, and a source archive.
    "curl -L https://example.invalid/x/pull/1/head",
    "gh api repos/x/y/tarball/main > code.tgz",
    // A pull request downloaded as a diff over HTTP and applied with patch or git apply.
    "curl -L https://github.com/x/y/pull/1.diff -o p\npatch -p1 < p",
    "gh api repos/x/y/pulls/1 -H 'Accept: application/vnd.github.v3.diff' > p\npatch -p1 < p",
    "git apply p",
    // Each half alone: the download, and the apply.
    "curl -L https://github.com/x/y/pull/1.diff -o p",
    "gh api repos/x/y/pulls/1 -H 'Accept: application/vnd.github.v3.diff' > p",
    "patch -p1 < p",
    "/usr/bin/patch -p1 < p",
    "pa'tch' -p1 < p",
    "PATCH -p1 < p",
    // gh api or curl in a form that is not on the list, or a listed form with more on the line.
    "c'u'rl -sL https://github.com/x/y/pull/1.diff -o p",
    "cu\\\nrl -sL https://github.com/x/y/pull/1.diff -o p",
    "env curl -sL https://github.com/x/y/pull/1.diff -o p",
    'id="$(gh api "repos/$REPO/issues/$PR/comments" --jq \'.[0].id\')"',
    'gh api -X PATCH "repos/$REPO/issues/comments/$id" -f body="$body"',
    `${allowedNetworkLines[0]}; curl -o p https://x.invalid/p`,
  ]) {
    assert.throws(() => checkPrivilegedAllowlists(run(script)), /pull request code/, script);
  }
  // The forms the privileged workflows use pass: the listed lines.
  for (const line of allowedNetworkLines) checkPrivilegedAllowlists(run(`  ${line}\n`));
  // The gate's exact lines pass only in gate.yml, never in another privileged workflow.
  for (const line of [...gateNetworkLines, ...gatePullFetchLines]) {
    checkPrivilegedAllowlists(gateRun(`  ${line}\n`));
    assert.throws(() => checkPrivilegedAllowlists(run(`  ${line}\n`)), /pull request code/, line);
    assert.throws(
      () => checkPrivilegedAllowlists(gateRun(`  ${line} && git fetch origin pull/2/head\n`)),
      /pull request code/,
      line,
    );
  }
  checkPrivilegedAllowlists(gateRun('  "$RUNNER_TEMP/adlc-bin/adlc-next" --version\n'));
  assert.throws(
    () => checkPrivilegedAllowlists(run('  "$RUNNER_TEMP/adlc-bin/adlc-next" --version\n')),
    /built at run time/,
  );
  checkPrivilegedAllowlists(run(`if [ -n "$archive" ]; then\n  ${allowedNetworkLines[0]}\nfi`));
  checkPrivilegedAllowlists(
    run('curl --fail --silent --show-error --location --proto \'=https\' --tlsv1.2 \\\n' +
      '  --retry 5 --retry-delay 5 --retry-all-errors \\\n  --output "$archive" \\\n' +
      '  "https://github.com/nextest-rs/nextest/releases/download/cargo-nextest-${NEXTEST_VERSION}/${archive}"'),
  );
  checkPrivilegedAllowlists(run('case "$OS" in\n  Linux) t=x ;;\n  *)\n    exit 1 ;;\nesac'));
  // A github-script step may not start a process under any name.
  const process = workflow(
    `${privilegedHead}${safeIf}    steps:\n      - uses: actions/github-script@${sha}\n        with:\n          script: await exec.exec(process.env.TOOL, ['fetch'])\n`,
  );
  assert.throws(() => checkPrivilegedAllowlists(process), /start a process/);
  // A github-script step is read the same way.
  const github = workflow(
    `${privilegedHead}${safeIf}    steps:\n      - uses: actions/github-script@${sha}\n        with:\n          script: await exec.exec('git', ['fetch', 'origin'])\n`,
  );
  assert.throws(() => checkPrivilegedAllowlists(github), /pull request code/);
  // A composite action can run in a privileged job, so its scripts are read too.
  const action = loadAction("x", "name: x\nruns:\n  using: composite\n  steps:\n    - shell: bash\n      run: gh pr checkout 1\n");
  assert.throws(() => checkNoPullFetch(action.steps), /pull request code/);
  // A workflow that is not privileged may fetch.
  checkPrivilegedAllowlists(workflow("on: push\njobs:\n  a:\n    steps:\n      - run: git fetch origin\n"));
});

test("self-test: a script: input gets the same expression check as run:", () => {
  const github = (script: string) =>
    allSteps(workflow(`on: push\njobs:\n  a:\n    steps:\n      - uses: actions/github-script@${sha}\n        with:\n          script: ${JSON.stringify(script)}\n`));
  checkScriptExpressions(github("core.info(process.env.TITLE)"));
  checkScriptExpressions(github("core.info('${{ matrix.os }}')"));
  assert.throws(() => checkScriptExpressions(github("core.info('${{ github.event.issue.title }}')")), /through env/);
  assert.throws(() => checkScriptExpressions(github("core.info(`${{ toJSON(github.event) }}`)")), /through env/);
});

test("self-test: the fork rules read the parsed workflow", () => {
  const job = (body: string) => workflow(`${privilegedHead}${safeIf}    environment: e\n${body}`);
  const head = `      - uses: ${checkout}\n        with:\n          ref: \${{ github.event.pull_request.head.sha }}\n          path: ./head/\n          persist-credentials: false\n`;
  checkNoForkCode(job(`    steps:\n${head}      - working-directory: head\n        run: ls\n`));
  // A build in the head folder is caught when job defaults set the folder.
  assert.throws(
    () => checkNoForkCode(job(`    defaults:\n      run:\n        working-directory: head\n    steps:\n${head}      - run: npm test\n`)),
    /base build/,
  );
  // A file from the head folder is caught, though the path was written as ./head/.
  assert.throws(() => checkNoForkCode(job(`    steps:\n${head}      - run: bash head/x.sh\n`)), /run a file from head/);
  // A secret in a top-level anchor that an alias copies into an unguarded job is caught.
  const aliased = [
    "on: pull_request_target", "permissions: {}", "env: &keys", "  K: ${{ secrets.K }}", "jobs:",
    "  a:", "    permissions: {}", "    if: always()", "    env: *keys", "    steps: []",
  ].join("\n");
  assert.throws(() => checkNoForkCode(workflow(aliased)), /pull requests from this repository/);
});

test("the gate runs from the base branch, one run per pull request", () => {
  const gate = workflows.find(({ name }) => name === "gate.yml");
  assert.ok(gate, "missing workflow gate.yml");
  assert.ok(
    gate.events.includes("pull_request_target"),
    "gate.yml must run from the base branch on pull_request_target",
  );
  assert.ok(
    !gate.events.includes("pull_request"),
    "gate.yml must not run the pull request's copy of the workflow on pull_request",
  );
  const trigger = (gate.tree.on as Tree).pull_request_target;
  assert.ok(isTree(trigger), "gate.yml pull_request_target must be a mapping");
  assert.deepEqual(trigger.branches, ["main"]);
  assert.deepEqual(trigger.types, ["opened", "synchronize", "reopened"]);
  assert.deepEqual(gate.tree.concurrency, {
    group: "gate-${{ github.event.pull_request.number }}",
    "cancel-in-progress": true,
  });
  const job = gate.jobs.find((entry) => entry.tree.name === "adlc-gate");
  assert.ok(job, "gate.yml must keep the adlc-gate job");
  assert.equal(job.tree.if, `${sameRepo} && github.actor != 'dependabot[bot]'`);
  const verify = job.steps.find((step) => step.tree.name === "adlc-next verify");
  assert.ok(verify, "gate.yml must keep the adlc-next verify step");
  assert.match(String(verify.tree.run), /--mode warn/);
});

test("the gate installs a verified release and never builds or runs head code", () => {
  const gate = workflows.find(({ name }) => name === "gate.yml");
  assert.ok(gate, "missing workflow gate.yml");
  const job = gate.jobs.find((entry) => entry.tree.name === "adlc-gate");
  assert.ok(job, "gate.yml must keep the adlc-gate job");
  const install = job.steps.find((step) => step.tree.name === "Install adlc-next");
  assert.ok(install, "the gate must install a release with the template install step");
  const script = scripts([install])[0].text;
  // The gate uses the shipped template's install step, with the newest release chosen first.
  const templateText = readFileSync(new URL("../../crates/adlc/src/verify-ci-workflow.yml", import.meta.url), "utf8");
  const template = loadWorkflow("verify-ci-workflow.yml", templateText);
  const templateInstall = template.jobs[0].steps.find((step) => step.tree.name === "Install adlc-next");
  assert.ok(templateInstall, "the template must have the install step");
  const templateScript = scripts([templateInstall])[0].text;
  const lines = script.split("\n");
  assert.match(lines[0], /^set -euo pipefail$/);
  assert.match(lines[1], /^ADLC_NEXT_VERSION=.*gh api.*releases/);
  assert.match(lines[2], /^test -n "\$ADLC_NEXT_VERSION"/);
  assert.equal(
    lines.slice(3).join("\n"),
    templateScript.split("\n").slice(1).join("\n"),
    "gate.yml must use the template install step",
  );
  const parts = [
    "set -euo pipefail",
    "ADLC_NEXT_VERSION=",
    "gh release download",
    "sha256sum --check --strict",
    "count_attestations",
    "gh attestation verify",
    "tar -xzf",
  ];
  const positions = parts.map((part) => script.indexOf(part));
  assert.ok(positions.every((at) => at !== -1), `the install step is incomplete:\n${script}`);
  assert.deepEqual(
    [...positions].sort((left, right) => left - right),
    positions,
    `the install step runs its checks in the wrong order:\n${script}`,
  );
  for (const flag of [
    "--repo mentimeter/adlc-next",
    "--signer-workflow mentimeter/adlc-next/.github/workflows/release.yml",
    '--source-ref "refs/tags/v$ADLC_NEXT_VERSION"',
    "--deny-self-hosted-runners",
  ]) {
    assert.ok(script.includes(flag), `the install step must pass ${flag}:\n${script}`);
  }
  for (const step of job.steps) {
    assert.ok(!uses(step).includes("rust-setup"), `${step.where} must not use rust-setup`);
    if (typeof step.tree.run === "string") {
      assert.doesNotMatch(step.tree.run, /\bcargo\b/, `${step.where} must not compile adlc-next`);
    }
  }
  const checkouts = job.steps.filter(isCheckout);
  assert.equal(checkouts.length, 1, "the gate must check out only the base commit");
  assert.equal(input(checkouts[0], "ref"), "${{ github.event.pull_request.base.sha }}");
  assert.equal(input(checkouts[0], "persist-credentials"), "false");
  for (const step of job.steps) {
    assert.ok(!checksOutHead(step), `${step.where} must not check out the head`);
    const directory = step.tree["working-directory"];
    if (typeof directory === "string") {
      assert.ok(!/\bhead\b/.test(directory), `${step.where} must not work in the head folder`);
    }
    if (typeof step.tree.run === "string") {
      assert.ok(!/\bhead\//.test(step.tree.run), `${step.where} must not run a file from the head`);
    }
  }
  const fetch = job.steps.find((step) => step.tree.name === "Fetch the head commit");
  assert.ok(fetch, "the gate must fetch the head commit as git objects");
  const fetchScript = scripts([fetch])[0].text;
  assert.match(fetchScript, /\bgit\b[^\n]*\bfetch\b/);
  assert.ok(fetchScript.includes('git cat-file -e "$HEAD_SHA^{commit}"'));
  const verify = job.steps.find((step) => step.tree.name === "adlc-next verify");
  assert.ok(verify, "gate.yml must keep the adlc-next verify step");
  assert.equal(verify.tree["working-directory"], undefined, "verify must run in the base checkout");
  const env = isTree(verify.tree.env) ? verify.tree.env : {};
  assert.equal(env.BASE_SHA, "${{ github.event.pull_request.base.sha }}");
  assert.equal(env.HEAD_SHA, "${{ github.event.pull_request.head.sha }}");
});
