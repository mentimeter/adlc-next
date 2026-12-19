import assert from "node:assert/strict";
import { spawnSync } from "node:child_process";
import test from "node:test";
import { isFullRun, plan } from "./ci-changes.ts";
import { decide, gate } from "./release-gate.ts";

const repo = "owner/repo";
const sha = "a".repeat(40);
const tag = "v1.2.3";
const run = (event: string, status: string, conclusion: string | null, extra: Partial<{ head_sha: string; full_name: string; id: number }> = {}) => ({
  id: extra.id ?? 1,
  head_sha: extra.head_sha ?? sha,
  event,
  status,
  conclusion,
  html_url: `https://github.com/${repo}/actions/runs/${extra.id ?? 1}`,
  head_repository: { full_name: extra.full_name ?? repo },
});

// A manual run on the tag is the only run that tests exactly the tagged commit, so every stop that the operator can
// fix by running CI again names it.
const onTag = /gh workflow run ci\.yml --ref v1\.2\.3\), then rerun the release/;

const rows: [string, ReturnType<typeof run>[], "pass" | "wait" | "fail", RegExp[]][] = [
  ["a passed push run releases", [run("push", "completed", "success")], "pass", [/passed/]],
  ["a passed manual run releases", [run("workflow_dispatch", "completed", "success")], "pass", [/passed/]],
  ["a passed merge queue run releases", [run("merge_group", "completed", "success")], "pass", [/passed/]],
  ["one passed run is enough beside a failed one", [run("push", "completed", "failure", { id: 2 }), run("workflow_dispatch", "completed", "success")], "pass", [/passed/]],
  ["a pull request run tests only a selection", [run("pull_request", "completed", "success")], "fail", [/No full CI run/, onTag]],
  ["a run of another commit does not count", [run("push", "completed", "success", { head_sha: "b".repeat(40) })], "fail", [/No full CI run/, onTag]],
  ["a run from a fork does not count", [run("push", "completed", "success", { full_name: "fork/repo" })], "fail", [/No full CI run/, onTag]],
  ["a failed run stops the release and points at main", [run("push", "completed", "failure")], "fail", [/did not pass .*failure/, /Fix main/, /--ref v1\.2\.3/]],
  ["a cancelled run stops the release and points at the tag", [run("push", "completed", "cancelled")], "fail", [/was cancelled/, onTag]],
  ["a running run makes the gate wait", [run("push", "in_progress", null)], "wait", [/still running/]],
  ["no run at all stops the release and points at the tag", [], "fail", [/No full CI run/, onTag]],
];

for (const [name, runs, kind, messages] of rows) {
  test(`release gate: ${name}`, () => {
    const verdict = decide(runs, sha, repo, tag);
    assert.equal(verdict.kind, kind);
    for (const message of messages) assert.match(verdict.message, message);
    if (kind === "fail") assert.doesNotMatch(verdict.message, /on main by hand/);
  });
}

test("the gate counts exactly the runs that ci-changes.ts runs in full", () => {
  for (const event of ["push", "merge_group", "workflow_dispatch", "pull_request"]) {
    // Two crates, so a change to one of them is a selection on a pull request, not every test.
    const crate = (name: string) => ({ name, deps: [], library: "", tests: new Map(), modules: new Map() });
    const workspace = new Map([["a", crate("a")], ["b", crate("b")]]);
    const full = plan(event, ["crates/a/src/lib.rs"], workspace).filter === null;
    assert.equal(isFullRun(event), full, event);
    const verdict = decide([run(event, "completed", "success")], sha, repo, tag);
    assert.equal(verdict.kind === "pass", full, event);
  }
});

test("the gate waits for a running run, then reads its result", async () => {
  const answers = [[run("push", "in_progress", null)], [run("push", "completed", "success")]];
  const urls: string[] = [];
  let slept = 0;
  const verdict = await gate({
    repository: repo, sha, tag, token: "token",
    fetch: (async (url: string) => {
      urls.push(url);
      return new Response(JSON.stringify({ workflow_runs: answers.shift() }));
    }) as typeof fetch,
    sleep: async () => { slept++; },
  });
  assert.equal(verdict.kind, "pass");
  assert.equal(slept, 1);
  assert.equal(urls[0], `https://api.github.com/repos/${repo}/actions/workflows/ci.yml/runs?head_sha=${sha}&per_page=100`);
});

test("the gate stops when a run does not finish in time", async () => {
  const verdict = await gate({
    repository: repo, sha, tag, token: "token", waitMinutes: 0,
    fetch: (async () => new Response(JSON.stringify({ workflow_runs: [run("push", "queued", null)] }))) as typeof fetch,
    sleep: async () => {},
  });
  assert.equal(verdict.kind, "fail");
  assert.match(verdict.message, /did not finish in time/);
});

test("the gate refuses bad input and a failed API call", async () => {
  const ok = (async () => new Response("{}")) as typeof fetch;
  await assert.rejects(gate({ repository: "bad", sha, tag, token: "t", fetch: ok }), /GITHUB_REPOSITORY/);
  await assert.rejects(gate({ repository: repo, sha: "short", tag, token: "t", fetch: ok }), /GITHUB_SHA/);
  await assert.rejects(gate({ repository: repo, sha, tag: "main", token: "t", fetch: ok }), /GITHUB_REF_NAME/);
  await assert.rejects(gate({ repository: repo, sha, tag, token: "", fetch: ok }), /GITHUB_TOKEN/);
  await assert.rejects(gate({ repository: repo, sha, tag, token: "t", fetch: (async () => new Response("", { status: 403 })) as typeof fetch }), /403/);
  await assert.rejects(gate({ repository: repo, sha, tag, token: "t", fetch: ok }), /no list of CI runs/);
});

// The script reads the runner's own variables. None of these cases reaches the network: a non-tag event passes before
// it, and a tag with bad input or missing variables stops before it.
const script = new URL("./release-gate.ts", import.meta.url).pathname;
const runScript = (env: Record<string, string | undefined>) => {
  const clean = Object.fromEntries(Object.entries(process.env).filter(([name]) => !name.startsWith("GITHUB_")));
  return spawnSync(process.execPath, [script], { encoding: "utf8", env: { ...clean, ...env } });
};

const scriptRows: [string, Record<string, string>, number, RegExp][] = [
  ["a pull request passes", { GITHUB_EVENT_NAME: "pull_request", GITHUB_REF: "refs/pull/1/merge" }, 0, /Not a release tag/],
  ["a manual run passes", { GITHUB_EVENT_NAME: "workflow_dispatch", GITHUB_REF: "refs/heads/main" }, 0, /Not a release tag/],
  ["a push to main passes", { GITHUB_EVENT_NAME: "push", GITHUB_REF: "refs/heads/main" }, 0, /Not a release tag/],
  ["a tag with bad input stops the release",
    { GITHUB_EVENT_NAME: "push", GITHUB_REF: "refs/tags/v0.0.0", GITHUB_REF_NAME: "v0.0.0", GITHUB_REPOSITORY: "bad", GITHUB_SHA: sha, GITHUB_TOKEN: "t" },
    1, /GITHUB_REPOSITORY/],
  ["missing runner variables stop the release", {}, 1, /GITHUB_EVENT_NAME and GITHUB_REF are not set/],
  ["a missing ref stops the release", { GITHUB_EVENT_NAME: "push" }, 1, /GITHUB_EVENT_NAME and GITHUB_REF are not set/],
];

for (const [name, env, status, output] of scriptRows) {
  test(`release gate script: ${name}`, () => {
    const result = runScript(env);
    assert.equal(result.status, status, `${result.stdout}${result.stderr}`);
    assert.match(result.stdout + result.stderr, output);
  });
}
