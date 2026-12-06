// Checks that the workflows keep fork code away from secrets and write tokens.
// The repository is public, so anyone can open a pull request from a fork.
import assert from "node:assert/strict";
import { readdirSync, readFileSync } from "node:fs";
import test from "node:test";

const folder = new URL("../workflows/", import.meta.url);
const workflows = readdirSync(folder)
  .filter((name) => /\.ya?ml$/.test(name))
  .sort()
  .map((name) => ({ name, text: readFileSync(new URL(name, folder), "utf8") }));
const actionsFolder = new URL("../actions/", import.meta.url);
const actions = readdirSync(actionsFolder, { withFileTypes: true })
  .filter((entry) => entry.isDirectory())
  .map((entry) => ({
    name: `actions/${entry.name}/action.yml`,
    text: readFileSync(new URL(`${entry.name}/action.yml`, actionsFolder), "utf8"),
  }));
const rustSetup = readFileSync(new URL("rust-setup/action.yml", actionsFolder), "utf8");

// Events that run a workflow from the base branch with secrets and a token that can write,
// while a person outside the repository can start them.
const privileged = [
  "pull_request_target", "issue_comment", "issues", "workflow_run",
  "discussion", "discussion_comment", "watch", "fork",
];
// Any use of a secret: secrets.NAME, secrets['NAME'], toJSON(secrets) or secrets: inherit.
const secretUse = /\bsecrets\s*(?:\.|\[|\))|\bsecrets\s*:\s*inherit\b/;
const sameRepo = "github.event.pull_request.head.repo.full_name == github.repository";

const indentOf = (line: string) => line.search(/\S/);

// The indent of the key on a line. In "- run: x" the key sits two columns after the dash.
const keyIndentOf = (line: string) => {
  const dash = line.match(/^(\s*)- /);
  return dash ? dash[1].length + 2 : indentOf(line);
};

// The line at start and every later line that is blank or indented deeper. With asKey,
// the block is the value of the key on that line, so it ends at the next key of the same item.
function block(lines: string[], start: number, asKey = false): string[] {
  const indent = asKey ? keyIndentOf(lines[start]) : indentOf(lines[start]);
  let end = start + 1;
  while (end < lines.length && (lines[end].trim() === "" || indentOf(lines[end]) > indent)) end++;
  return lines.slice(start, end);
}

// The children of the key at the given indent, as [name, block] pairs.
function children(lines: string[], indent: number): [string, string[]][] {
  const out: [string, string[]][] = [];
  for (let index = 0; index < lines.length; index++) {
    const match = lines[index].match(/^(\s*)([\w-]+):/);
    if (match && match[1].length === indent) out.push([match[2], block(lines, index)]);
  }
  return out;
}

function topLevel(text: string, key: string): string[] | undefined {
  return children(text.split("\n"), 0).find(([name]) => name === key)?.[1];
}

// The events of on:, in the mapping, the list and the single-event forms.
function triggers(text: string): string[] {
  const on = topLevel(text, "on");
  assert.ok(on, "a workflow needs a plain on: key at the top level");
  const inline = on[0].replace(/^on:/, "").replace(/#.*$/, "").trim();
  if (inline) {
    return inline.replace(/^[[{]|[\]}]$/g, "").split(",")
      .map((item) => item.split(":")[0].trim().replace(/^["']|["']$/g, "")).filter(Boolean);
  }
  const items = on.slice(1).filter((line) => line.trim() && !line.trim().startsWith("#"));
  if (items.length && /^\s*- /.test(items[0])) {
    return items.map((line) => line.replace(/^\s*- /, "").trim().replace(/^["']|["']$/g, ""));
  }
  return children(on.slice(1), 2).map(([name]) => name);
}

const isPrivileged = (text: string) => triggers(text).some((event) => privileged.includes(event));

type Job = { name: string; lines: string[]; text: string };

function jobs(text: string): Job[] {
  const list = topLevel(text, "jobs");
  assert.ok(list, "a workflow needs a jobs: key");
  return children(list.slice(1), 2).map(([name, lines]) => ({ name, lines, text: lines.join("\n") }));
}

function field(job: Job, key: string): string[] | undefined {
  return children(job.lines.slice(1), 4).find(([name]) => name === key)?.[1];
}

// The job condition as one line, from a plain or a folded if:.
function condition(job: Job): string {
  const lines = field(job, "if");
  if (!lines) return "";
  return lines.map((line) => line.trim()).join(" ").replace(/^if:\s*(>-?)?\s*/, "").trim();
}

function steps(job: Job): string[][] {
  const lines = field(job, "steps") ?? [];
  const out: string[][] = [];
  for (let index = 1; index < lines.length; index++) {
    if (/^\s*- /.test(lines[index])) out.push(block(lines, index));
  }
  return out;
}

function value(step: string[], key: string): string | undefined {
  for (const line of step) {
    const match = line.match(new RegExp(`^\\s*(?:- )?${key}:\\s*(.*)$`));
    if (match) return match[1].trim();
  }
  return undefined;
}

const isCheckout = (step: string[]) => (value(step, "uses") ?? "").startsWith("actions/checkout@");
const checksOutHead = (step: string[]) => isCheckout(step) && /\bhead\b/.test(value(step, "ref") ?? "");

// Every run: script in a text, with the file and line where it starts. A key after
// run: in the same step, such as env:, is not part of the script.
function runScripts(name: string, text: string): { where: string; lines: string[] }[] {
  const lines = text.split("\n");
  const out: { where: string; lines: string[] }[] = [];
  lines.forEach((line, index) => {
    if (/^\s*(?:- )?run:/.test(line)) out.push({ where: `${name}:${index + 1}`, lines: block(lines, index, true) });
  });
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

test("every workflow sets permissions at the top level", () => {
  for (const { name, text } of workflows) {
    const permissions = topLevel(text, "permissions");
    assert.ok(permissions, `${name} must set permissions: at the top level`);
    assert.doesNotMatch(permissions.join("\n"), /write/, `${name} must not grant a write scope at the top level`);
    assert.doesNotMatch(text, /write-all|read-all/, `${name} must list each scope it needs`);
  }
});

test("a workflow whose jobs write grants nothing at the top level", () => {
  for (const { name, text } of workflows) {
    const writes = jobs(text).some((job) => /:\s*write\b/.test((field(job, "permissions") ?? []).join("\n")));
    if (!writes && !isPrivileged(text)) continue;
    assert.equal(topLevel(text, "permissions")?.[0].trim(), "permissions: {}", name);
    for (const job of jobs(text)) {
      assert.ok(field(job, "permissions"), `${name} job ${job.name} must set its own permissions`);
    }
  }
});

test("no workflow uses a self-hosted runner", () => {
  for (const { name, text } of workflows) {
    assert.doesNotMatch(text, /self-hosted/, `${name} must run only on GitHub-hosted runners`);
  }
});

test("run scripts read event data only through env", () => {
  for (const { name, text } of workflows) {
    for (const script of runScripts(name, text)) {
      for (const expression of script.lines.join("\n").match(/\$\{\{[^}]*\}\}/g) ?? []) {
        assert.match(
          expression,
          /^\$\{\{\s*(?:matrix|strategy)\.[\w.-]+\s*\}\}$/,
          `${script.where}: pass ${expression} to the script through env, not into the script text`,
        );
      }
    }
  }
});

test("checkout never keeps the token in the git config", () => {
  for (const { name, text } of workflows) {
    for (const job of jobs(text)) {
      for (const step of steps(job).filter(isCheckout)) {
        assert.equal(value(step, "persist-credentials"), "false", `${name} job ${job.name}`);
      }
    }
  }
});

test("privileged workflows never run code from a fork", () => {
  for (const { name, text } of workflows) {
    if (!isPrivileged(text)) continue;
    const guarded: string[] = [];
    for (const job of jobs(text)) {
      const where = `${name} job ${job.name}`;
      const all = steps(job);
      const headAt = all.findIndex(checksOutHead);
      const usesSecrets = secretUse.test(job.text);
      if (headAt === -1 && !usesSecrets) continue;

      const expression = condition(job);
      assert.ok(expression.includes(sameRepo), `${where} must run only for pull requests from this repository`);
      assert.equal(evaluate(expression, pullRequestEvent("owner/project")), true, `${where} must run for this repository`);
      assert.equal(evaluate(expression, pullRequestEvent("fork-owner/project")), false, `${where} must skip a fork`);
      assert.equal(evaluate(expression, pullRequestEvent(null)), false, `${where} must skip a fork that is gone`);
      if (usesSecrets) {
        assert.ok(field(job, "environment"), `${where} must keep its secrets in an environment`);
        guarded.push(job.text);
      }
      if (headAt === -1) continue;

      // The head is data: it goes in its own folder, and nothing after it comes from the checkout.
      const headPath = value(all[headAt], "path");
      assert.ok(headPath, `${where} must check out the head into its own folder`);
      for (const step of all.slice(headAt + 1)) {
        assert.ok(!(value(step, "uses") ?? "").startsWith("./"), `${where} must not use a local action after the head checkout`);
        const script = step.join("\n");
        assert.ok(!script.includes(`${headPath}/`), `${where} must not run a file from ${headPath}/`);
        if (value(step, "working-directory") === headPath) {
          assert.doesNotMatch(
            runScripts(where, script).map((run) => run.lines.join("\n")).join("\n"),
            /(?:^|[\s;&|(])(?:cargo|npm|npx|pnpm|yarn|node|make|bash|sh|python3?|\.\/)(?=[\s/]|$)/m,
            `${where} must run only the base build in ${headPath}`,
          );
        }
      }
    }
    // A secret outside a guarded job, such as in a top-level env:, reaches every job.
    let rest = text;
    for (const job of guarded) rest = rest.replace(job, "");
    assert.doesNotMatch(rest, secretUse, `${name} may use a secret only in a job that skips forks`);
  }
});

test("PR intake reads only the base branch scripts", () => {
  const intake = workflows.find(({ name }) => name === "pr-intake.yml");
  assert.ok(intake);
  for (const job of jobs(intake.text)) {
    assert.doesNotMatch(job.text, secretUse, `pr-intake job ${job.name} needs no secret`);
    for (const step of steps(job).filter(isCheckout)) {
      assert.equal(value(step, "ref"), undefined, "pr-intake must check out the base branch, never a pull request ref");
      assert.equal(value(step, "sparse-checkout"), ".github/scripts");
    }
  }
});

test("only main writes the Rust cache", () => {
  const saveIf = rustSetup.split("\n").find((line) => /^\s*save-if:/.test(line)) ?? "";
  assert.match(saveIf, /github\.ref == 'refs\/heads\/main'/);
  assert.match(saveIf, /github\.event_name != 'pull_request_target'/);
});

test("every action is pinned to a full commit SHA", () => {
  for (const { name, text } of [...workflows, ...actions]) {
    for (const [index, line] of text.split("\n").entries()) {
      const match = line.match(/^\s*(?:- )?uses:\s*["']?([^\s"'#]+)/);
      if (!match || match[1].startsWith("./")) continue;
      assert.match(match[1], /^[\w.-]+\/[\w./-]+@[0-9a-f]{40}$/, `${name}:${index + 1}: pin ${match[1]} to a full commit SHA`);
    }
  }
});

test("the test helpers read the forms a workflow can take", () => {
  // A step whose env: follows run: keeps env out of the script.
  const step = ["jobs:", "  a:", "    steps:", "      - run: echo hi", "        env:", "          T: ${{ github.event.pull_request.title }}"].join("\n");
  assert.deepEqual(runScripts("x", step).map((run) => run.lines), [["      - run: echo hi"]]);
  // A script that names an expression is still caught.
  const inline = ["jobs:", "  a:", "    steps:", "      - run: |", "          echo ${{ github.event.pull_request.title }}", "        env:", "          A: b"].join("\n");
  assert.match(runScripts("x", inline)[0].lines.join("\n"), /github\.event/);
  assert.doesNotMatch(runScripts("x", inline)[0].lines.join("\n"), /A: b/);
  // on: as one event, a list or a mapping.
  assert.ok(isPrivileged("on: pull_request_target\njobs:\n"));
  assert.ok(isPrivileged("on: [push, issue_comment]\njobs:\n"));
  assert.ok(isPrivileged("on:\n  - push\n  - workflow_run\njobs:\n"));
  assert.ok(isPrivileged("on:\n  fork:\njobs:\n"));
  assert.ok(!isPrivileged("on: [push, pull_request]\njobs:\n"));
  // A key GitHub reads as on: but this reader cannot is refused, not passed.
  assert.throws(() => triggers("'on': pull_request_target\njobs:\n"));
  // Every form of a secret counts.
  for (const use of ["secrets.KEY", "secrets['KEY']", "toJSON(secrets)", "secrets: inherit"]) {
    assert.match(use, secretUse, use);
  }
});
