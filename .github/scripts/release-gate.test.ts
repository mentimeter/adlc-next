import assert from "node:assert/strict";
import { execFileSync } from "node:child_process";
import test from "node:test";
import { decide, gate } from "./release-gate.ts";

const repo = "owner/repo";
const sha = "a".repeat(40);
const run = (event: string, status: string, conclusion: string | null, extra: Partial<{ head_sha: string; full_name: string; id: number }> = {}) => ({
  id: extra.id ?? 1,
  head_sha: extra.head_sha ?? sha,
  event,
  status,
  conclusion,
  html_url: `https://github.com/${repo}/actions/runs/${extra.id ?? 1}`,
  head_repository: { full_name: extra.full_name ?? repo },
});

const rows: [string, ReturnType<typeof run>[], "pass" | "wait" | "fail", RegExp][] = [
  ["a passed push run releases", [run("push", "completed", "success")], "pass", /passed/],
  ["a passed manual run releases", [run("workflow_dispatch", "completed", "success")], "pass", /passed/],
  ["a passed merge queue run releases", [run("merge_group", "completed", "success")], "pass", /passed/],
  ["one passed run is enough beside a failed one", [run("push", "completed", "failure", { id: 2 }), run("workflow_dispatch", "completed", "success")], "pass", /passed/],
  ["a pull request run tests only a selection", [run("pull_request", "completed", "success")], "fail", /No full CI run/],
  ["a run of another commit does not count", [run("push", "completed", "success", { head_sha: "b".repeat(40) })], "fail", /No full CI run/],
  ["a run from a fork does not count", [run("push", "completed", "success", { full_name: "fork/repo" })], "fail", /No full CI run/],
  ["a failed run stops the release", [run("push", "completed", "failure")], "fail", /did not pass .*failure/],
  ["a cancelled run stops the release", [run("push", "completed", "cancelled")], "fail", /did not pass .*cancelled/],
  ["a running run makes the gate wait", [run("push", "in_progress", null)], "wait", /still running/],
  ["no run at all stops the release", [], "fail", /workflow_dispatch/],
];

for (const [name, runs, kind, message] of rows) {
  test(`release gate: ${name}`, () => {
    const verdict = decide(runs, sha, repo);
    assert.equal(verdict.kind, kind);
    assert.match(verdict.message, message);
  });
}

test("the gate waits for a running run, then reads its result", async () => {
  const answers = [[run("push", "in_progress", null)], [run("push", "completed", "success")]];
  const urls: string[] = [];
  let slept = 0;
  const verdict = await gate({
    repository: repo, sha, token: "token",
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
    repository: repo, sha, token: "token", waitMinutes: 0,
    fetch: (async () => new Response(JSON.stringify({ workflow_runs: [run("push", "queued", null)] }))) as typeof fetch,
    sleep: async () => {},
  });
  assert.equal(verdict.kind, "fail");
  assert.match(verdict.message, /did not finish in time/);
});

test("the gate refuses bad input and a failed API call", async () => {
  const ok = (async () => new Response("{}")) as typeof fetch;
  await assert.rejects(gate({ repository: "bad", sha, token: "t", fetch: ok }), /GITHUB_REPOSITORY/);
  await assert.rejects(gate({ repository: repo, sha: "short", token: "t", fetch: ok }), /GITHUB_SHA/);
  await assert.rejects(gate({ repository: repo, sha, token: "", fetch: ok }), /GITHUB_TOKEN/);
  await assert.rejects(gate({ repository: repo, sha, token: "t", fetch: (async () => new Response("", { status: 403 })) as typeof fetch }), /403/);
  await assert.rejects(gate({ repository: repo, sha, token: "t", fetch: ok }), /no list of CI runs/);
});

test("a run that is not a release tag passes without asking GitHub", () => {
  const script = new URL("./release-gate.ts", import.meta.url).pathname;
  for (const [event, ref] of [["pull_request", "refs/pull/1/merge"], ["workflow_dispatch", "refs/heads/main"], ["push", "refs/heads/main"]]) {
    const out = execFileSync(process.execPath, [script], { encoding: "utf8", env: { ...process.env, EVENT_NAME: event, REF: ref, GITHUB_TOKEN: "" } });
    assert.match(out, /Not a release tag/, `${event} ${ref}`);
  }
});
