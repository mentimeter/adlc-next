import assert from "node:assert/strict";
import { spawnSync } from "node:child_process";
import { fileURLToPath } from "node:url";
import test from "node:test";
import { decide, runWatch } from "./main-watch.ts";

const repository = "example/project";
const root = `https://github.com/${repository}`;
const base = `https://api.github.com/repos/${repository}`;
const sha = "a".repeat(40);
const token = ["synthetic", "test", "value"].join("-");
const bot = { login: "github-actions[bot]" };
const marker = (id = 10, attempt = 1) => `<!-- main-watch:v1 run=${id}:${attempt} -->`;
const ciPath = ".github/workflows/ci.yml";
const codeqlPath = ".github/workflows/codeql.yml";
type Input = Parameters<typeof decide>[0];
function run(overrides: Partial<Input["runs"][number]> = {}) {
  return {
    id: 10, run_attempt: 1, head_sha: sha, head_branch: "main", event: "push",
    status: "completed", conclusion: "failure", head_repository: { full_name: repository },
    path: ciPath, ...overrides,
  };
}
function job(name = "rust (ubuntu-latest)", conclusion = "failure", id = 20) {
  return { id, name, conclusion, html_url: "https://untrusted.invalid/job" };
}
function issue(overrides: Partial<NonNullable<Input["issue"]>> = {}) {
  return { number: 30, body: marker(9), labels: [{ name: "main-red" }], user: bot, ...overrides };
}
function input(overrides: Partial<Input> = {}): Input {
  return { repository, runs: [run()], jobs: [job()], issue: null, comments: [], ...overrides };
}
function created(overrides: Partial<Input> = {}) {
  const actions = decide(input(overrides)).actions;
  assert.equal(actions.length, 1);
  const action = actions[0];
  assert.equal(action.type, "createIssue");
  if (action.type !== "createIssue") throw new Error("Expected an issue.");
  return action;
}

test("green main is left alone, or comments and closes the marked issue", () => {
  const runs = [run({ conclusion: "success" })];
  assert.deepEqual(decide(input({ runs })).actions, []);
  const actions = decide(input({ runs, issue: issue() })).actions;
  assert.deepEqual(actions.map((action) => action.type), ["createComment", "close"]);
  assert.ok(actions[0].type === "createComment");
  assert.ok(actions[0].body.includes(marker()));
  assert.ok(actions[0].body.includes(`[aaaaaaa](${root}/commit/${sha})`));
});

for (const name of ["rust (ubuntu-latest)", "rust (ubuntu-latest, checks)", "rust (ubuntu-latest, tests 2/4)", "rust (macos-latest)", "secret-scan", "scripts", "unknown job"]) {
  test(`${name} blocks main`, () => {
    const action = created({ jobs: [job(name)] });
    assert.deepEqual(action.labels, ["main-red"]);
    assert.equal(action.title, `main: ${name} failed at aaaaaaa`);
    assert.ok(action.body.includes(`[${name}](${root}/actions/runs/10/job/20)`));
    assert.ok(action.body.includes(`${root}/actions/runs/10`));
    assert.ok(action.body.includes(`[aaaaaaa](${root}/commit/${sha})`));
    assert.ok(action.body.includes("CONTRIBUTING.md#a-red-main"));
    assert.ok(action.body.includes(marker()));
    assert.ok(!action.body.includes("untrusted.invalid"));
  });
}

test("only Windows failures are a signal; a mixed failure blocks", () => {
  for (const name of ["rust (windows-latest)", "rust (windows-latest, tests 1/8)"]) {
    assert.deepEqual(created({ jobs: [job(name), job("scripts", "success", 21)] }).labels, ["main-windows"]);
  }
  assert.deepEqual(created({ jobs: [job("rust (windows-latest)"), job("scripts", "failure", 21)] }).labels, ["main-red"]);
  assert.deepEqual(created({ jobs: [job("rust (windows-latest-impostor)")] }).labels, ["main-red"]);
});

test("all failed-job conclusions count, but successful and skipped jobs do not", () => {
  for (const conclusion of ["failure", "timed_out", "cancelled", "startup_failure"]) {
    assert.equal(created({ jobs: [job("scripts", conclusion)] }).title, "main: scripts failed at aaaaaaa");
  }
  assert.equal(created({ jobs: [job("scripts", "success"), job("other", "skipped", 21)] }).title,
    "main: CI failed at aaaaaaa");
});

test("zero jobs counts as a broken workflow", () => {
  const action = created({ jobs: [] });
  assert.deepEqual(action.labels, ["main-red"]);
  assert.equal(action.title, "main: workflow file invalid or no jobs ran at aaaaaaa");
});

test("skip inconclusive runs and fall back to the previous decisive run", () => {
  for (const conclusion of ["cancelled", "skipped", "neutral", "stale", "action_required"]) {
    const ignored = run({ id: 11, conclusion });
    assert.deepEqual(decide(input({ runs: [ignored] })).actions, []);
    assert.ok(created({ runs: [ignored, run()] }).body.includes(marker()));
  }
});

test("a cancelled or skipped re-run of a red run never falls back to an older green run", () => {
  for (const conclusion of ["cancelled", "skipped", "neutral", "stale", "action_required"]) {
    const runs = [run({ run_attempt: 2, conclusion }), run({ id: 9, conclusion: "success" })];
    assert.deepEqual(decide(input({ runs, issue: issue({ body: marker() }) })).actions, []);
    assert.deepEqual(decide(input({ runs })).actions, []);
  }
});

test("a newer decisive run still decides after a cancelled re-run", () => {
  const runs = [run({ id: 11, conclusion: "success" }), run({ run_attempt: 2, conclusion: "cancelled" })];
  const actions = decide(input({ runs, jobs: [job("rust (ubuntu-latest)", "success")], issue: issue({ body: marker() }) })).actions;
  assert.deepEqual(actions.map((action) => action.type), ["createComment", "close"]);
});

test("a green run that did not run a recorded failed job leaves the issue open", () => {
  const runs = [run({ id: 11, conclusion: "success" })];
  const linux = [job("rust (ubuntu-latest)", "success"), job("scripts", "success", 21)];
  const windows = [job("rust (windows-latest, tests 7/12)"), job("rust (windows-latest)", "failure", 22)];
  const open = issue({ body: marker(), labels: [{ name: "main-windows" }] });
  assert.deepEqual(decide(input({ runs, jobs: linux, recorded: windows, issue: open })).actions, []);
  const skipped = [...linux, job("rust (windows-latest, tests 7/12)", "skipped", 23), job("rust (windows-latest)", "skipped", 24)];
  assert.deepEqual(decide(input({ runs, jobs: skipped, recorded: windows, issue: open })).actions, []);
  const partly = [...linux, job("rust (windows-latest)", "success", 24)];
  assert.deepEqual(decide(input({ runs, jobs: partly, recorded: windows, issue: open })).actions, []);
  const full = [...partly, job("rust (windows-latest, tests 7/12)", "success", 23)];
  assert.deepEqual(decide(input({ runs, jobs: full, recorded: windows, issue: open })).actions.map((action) => action.type),
    ["createComment", "close"]);
  assert.deepEqual(decide(input({ runs, jobs: linux, recorded: [job("scripts"), job("rust (ubuntu-latest)", "success", 21)], issue: open }))
    .actions.map((action) => action.type), ["createComment", "close"]);
});

test("ignore fork, pull request, other branch and missing head repository runs", () => {
  for (const overrides of [
    { head_repository: { full_name: "example/fork" } }, { event: "pull_request" },
    { head_branch: "topic" }, { head_repository: null },
  ]) {
    assert.deepEqual(decide(input({ runs: [run(overrides)] })).actions, []);
    assert.ok(created({ runs: [run({ ...overrides, id: 11 }), run()] }).body.includes(marker()));
  }
  assert.deepEqual(created({ runs: [run({ event: "workflow_dispatch" })] }).labels, ["main-red"]);
});

test("a re-run of a red run in progress does not close the issue", () => {
  for (const status of ["queued", "in_progress"]) {
    const runs = [
      run({ run_attempt: 2, status, conclusion: null }),
      run({ id: 9, conclusion: "success" }),
    ];
    assert.deepEqual(decide(input({ runs, issue: issue({ body: marker() }) })).actions, []);
  }
});

test("a re-run of a green run in progress does not reopen an older red run", () => {
  for (const status of ["queued", "in_progress"]) {
    const runs = [run({ run_attempt: 2, status, conclusion: null }), run({ id: 9 })];
    assert.deepEqual(decide(input({ runs })).actions, []);
  }
});

test("an in-progress first attempt is skipped for the previous completed run", () => {
  const pending = run({ id: 11, status: "in_progress", conclusion: null });
  assert.ok(created({ runs: [pending, run()] }).body.includes(marker()));
  assert.deepEqual(decide(input({ runs: [pending, run({ conclusion: "success" })] })).actions, []);
});

test("a null conclusion never decides", () => {
  const inconclusive = run({ id: 11, conclusion: null });
  assert.deepEqual(decide(input({ runs: [inconclusive] })).actions, []);
  assert.ok(created({ runs: [inconclusive, run()] }).body.includes(marker()));
  assert.deepEqual(decide(input({ runs: [inconclusive, run({ conclusion: "success" })] })).actions, []);
});

test("an in-progress re-run from a fork or pull request does not prevent a decision", () => {
  for (const overrides of [{ head_repository: { full_name: "example/fork" } }, { event: "pull_request" }]) {
    const pending = run({ id: 11, run_attempt: 2, status: "in_progress", conclusion: null, ...overrides });
    assert.ok(created({ runs: [pending, run()] }).body.includes(marker()));
  }
});

test("deduplicate the run and attempt in the issue or bot comments, but handle reruns", () => {
  assert.deepEqual(decide(input({ issue: issue({ body: marker() }) })).actions, []);
  assert.deepEqual(decide(input({ issue: issue(), comments: [{ body: marker(), user: bot }] })).actions, []);
  const actions = decide(input({ issue: issue({ body: marker() }), runs: [run({ run_attempt: 2 })] })).actions;
  assert.ok(actions.some((action) => action.type === "createComment" && action.body.includes(marker(10, 2))));
  assert.ok(decide(input({ issue: issue(), comments: [{ body: marker(), user: { login: "visitor" } }] })).actions.length);
});

test("red and Windows states swap labels and update titles without losing unrelated labels", () => {
  for (const [before, after, jobs] of [
    ["main-red", "main-windows", [job("rust (windows-latest)")]],
    ["main-windows", "main-red", [job()]],
  ] as const) {
    const actions = decide(input({ issue: issue({ labels: [{ name: before }, { name: "triaged" }] }), jobs: [...jobs] })).actions;
    assert.deepEqual(actions.map((action) => action.type), ["updateIssue", "createComment"]);
    assert.ok(actions[0].type === "updateIssue");
    assert.deepEqual(actions[0].labels, ["triaged", after]);
    assert.equal(actions[0].title, `main: ${jobs[0].name} failed at aaaaaaa`);
  }
});

test("a label alone, a marked pull request or another author's issue never identifies the watch", () => {
  for (const candidate of [issue({ body: "unrelated" }), issue({ pull_request: {} }), issue({ user: { login: "visitor" } })]) {
    assert.equal(created({ issue: candidate }).type, "createIssue");
    assert.deepEqual(decide(input({ runs: [run({ conclusion: "success" })], issue: candidate })).actions, []);
  }
});

test("sanitise job names, join them and bound the title without copying run text", () => {
  const action = created({ jobs: [job("bad\n<script>@name"), job("second", "failure", 21)] });
  assert.equal(action.title, "main: bad??script??name, second failed at aaaaaaa");
  assert.ok(action.body.includes(`[bad??script??name](${root}/actions/runs/10/job/20)`));
  assert.doesNotMatch(action.body, /<script>|@name/);
  assert.ok(created({ jobs: [job("x".repeat(300))] }).title.length <= 200);
});

test("reject malformed SHA and non-integer identifiers before building URLs", () => {
  for (const overrides of [{ head_sha: "not-a-sha" }, { id: 1.5 }, { run_attempt: 1.5 }, { id: -1 }]) {
    assert.throws(() => decide(input({ runs: [run(overrides)] })), /retry|check/i);
  }
  assert.throws(() => decide(input({ jobs: [job("scripts", "failure", 1.5)] })), /retry|check/i);
});

test("watch CodeQL runs beside CI runs without masking one workflow with the other", () => {
  const ciGreen = run({ id: 50, conclusion: "success" });
  const codeqlRed = run({ id: 49, path: codeqlPath, conclusion: "failure" });
  const action = created({ runs: [ciGreen, codeqlRed], jobs: [job("analyze (rust)")] });
  assert.equal(action.title, "main: analyze (rust) failed at aaaaaaa");
  assert.deepEqual(action.labels, ["main-red"]);
  // A newer green CI run does not close the issue while the latest CodeQL run failed.
  const open = issue({ body: marker(49), labels: [{ name: "main-red" }] });
  assert.deepEqual(decide(input({ runs: [run({ id: 51, conclusion: "success" }), codeqlRed], issue: open })).actions, []);
  // A green CodeQL run closes the issue only after it passes the recorded failed job.
  const codeqlGreen = run({ id: 52, path: codeqlPath, conclusion: "success" });
  const closed = decide(input({
    runs: [run({ id: 51, conclusion: "success" }), codeqlGreen],
    jobs: [job("analyze (rust)", "success")],
    recorded: [job("analyze (rust)")],
    issue: open,
  })).actions;
  assert.deepEqual(closed.map((item) => item.type), ["createComment", "close"]);
  // Weekly scheduled CodeQL scans also decide main.
  assert.match(created({ runs: [run({ id: 60, event: "schedule", path: codeqlPath })] }).title, /failed at aaaaaaa/);
});

function fixture(options: {
  labelStatus?: number; createStatus?: number; errorStatus?: number; runJobs?: Record<string, Input["jobs"]>;
} = {}) {
  let runsByWorkflow: Record<string, Input["runs"]> = { "ci.yml": [run()], "codeql.yml": [] };
  const seen = new Set(Object.values(runsByWorkflow).flat().map((run) => `${run.id}:${run.run_attempt}`));
  let jobs = [job()];
  let openIssue: Input["issue"] = null;
  const comments: Input["comments"] = [];
  const requests: string[] = [];
  const writes: { method: string; path: string; body: Record<string, unknown> }[] = [];
  const fetcher: typeof fetch = async (resource, init) => {
    const path = String(resource).replace(base, "");
    requests.push(path);
    assert.ok(String(resource).startsWith(base));
    const method = init?.method ?? "GET";
    const body = init?.body ? JSON.parse(String(init.body)) as Record<string, unknown> : {};
    const headers = new Headers(init?.headers);
    assert.equal(headers.get("authorization"), `Bearer ${token}`);
    assert.equal(headers.get("accept"), "application/vnd.github+json");
    assert.equal(headers.get("content-type"), "application/json");
    assert.equal(headers.get("x-github-api-version"), "2022-11-28");
    if (options.errorStatus) return Response.json({ message: "untrusted-api-body" }, { status: options.errorStatus });
    if (method !== "GET") writes.push({ method, path, body });
    if (method === "GET" && /^\/labels\/main-(red|windows)$/.test(path)) {
      return Response.json({}, { status: options.labelStatus ?? 200 });
    }
    if (method === "POST" && path === "/labels") return Response.json({}, { status: options.createStatus ?? 201 });
    const workflow = path.match(/^\/actions\/workflows\/(ci|codeql)\.yml\/runs\?/);
    if (method === "GET" && workflow) {
      const url = new URL(String(resource));
      assert.equal(url.searchParams.get("branch"), "main");
      assert.equal(url.searchParams.get("per_page"), "30");
      assert.equal(url.searchParams.get("status"), null);
      const status = url.searchParams.get("status");
      const event = url.searchParams.get("event");
      // GitHub returns at most per_page runs, newest first.
      const listed = (runsByWorkflow[`${workflow[1]}.yml`] ?? [])
        .filter((run) => (!status || run.status === status) && (!event || run.event === event))
        .slice(0, 30);
      return Response.json({ workflow_runs: listed });
    }
    const attempt = path.match(/^\/actions\/runs\/(\d+)\/attempts\/(\d+)\/jobs\?per_page=100$/);
    const key = attempt ? `${attempt[1]}:${attempt[2]}` : "";
    if (method === "GET" && attempt && (seen.has(key) || options.runJobs?.[key])) {
      return Response.json({ jobs: options.runJobs?.[key] ?? jobs });
    }
    if (method === "GET" && path === "/issues?state=open&creator=github-actions[bot]&per_page=100") {
      return Response.json([issue({ body: "unmarked" }), issue({ number: 31, pull_request: {} }), ...(openIssue ? [openIssue] : [])]);
    }
    if (method === "GET" && path === "/issues/30/comments?per_page=100") return Response.json(comments);
    if (method === "POST" && path === "/issues") {
      assert.equal(openIssue, null, "only one watch issue stays open");
      openIssue = issue({ body: String(body.body), labels: (body.labels as string[]).map((name) => ({ name })) });
      return Response.json(openIssue, { status: 201 });
    }
    if (method === "POST" && path === "/issues/30/comments") {
      comments.push({ body: String(body.body), user: bot });
      return Response.json({}, { status: 201 });
    }
    if (method === "PATCH" && path === "/issues/30") {
      if (body.state === "closed") openIssue = null;
      return Response.json({});
    }
    throw new Error(`Unexpected request: ${method} ${path}`);
  };
  return {
    run: () => runWatch({ repository, token, fetch: fetcher }), writes, requests,
    setRuns: (value: Input["runs"]) => {
      runsByWorkflow["ci.yml"] = value;
      for (const run of value) seen.add(`${run.id}:${run.run_attempt}`);
    },
    setCodeqlRuns: (value: Input["runs"]) => {
      runsByWorkflow["codeql.yml"] = value;
      for (const run of value) seen.add(`${run.id}:${run.run_attempt}`);
    },
    setJobs: (value: typeof jobs) => { jobs = value; },
  };
}

test("runWatch lists runs without a status parameter so in-progress re-runs remain visible", async () => {
  const api = fixture();
  await api.run();
  const paths = api.requests.filter((path) => path.startsWith("/actions/workflows/"));
  assert.deepEqual(paths, [
    "/actions/workflows/ci.yml/runs?branch=main&event=push&per_page=30",
    "/actions/workflows/ci.yml/runs?branch=main&event=workflow_dispatch&per_page=30",
    "/actions/workflows/codeql.yml/runs?branch=main&event=push&per_page=30",
    "/actions/workflows/codeql.yml/runs?branch=main&event=workflow_dispatch&per_page=30",
    "/actions/workflows/codeql.yml/runs?branch=main&event=schedule&per_page=30",
  ]);
});

test("runWatch finds the main push run behind a page of fork pull request runs on a branch named main", async () => {
  const api = fixture();
  const fork = { full_name: "fork-owner/project" };
  api.setRuns([
    ...Array.from({ length: 40 }, (_, index) =>
      run({ id: 100 + index, event: "pull_request", head_repository: fork, conclusion: "success" })),
    run({ id: 50, conclusion: "failure" }),
  ]);
  await api.run();
  assert.ok(
    api.writes.some((write) => write.method === "POST" && write.path === "/issues"),
    "the failed push run on main opens the watch issue",
  );
});

test("runWatch takes the newest of the push and manual runs", async () => {
  const api = fixture();
  api.setRuns([run({ id: 60, event: "workflow_dispatch", conclusion: "failure" }), run({ id: 50, conclusion: "success" })]);
  await api.run();
  assert.ok(api.writes.some((write) => write.method === "POST" && write.path === "/issues"));
});

for (const conclusion of ["failure", "success"]) {
  test(`runWatch leaves the ${conclusion === "failure" ? "open" : "closed"} watch issue alone during a re-run`, async () => {
    const api = fixture();
    if (conclusion === "success") {
      api.setRuns([run({ id: 9 })]);
      await api.run();
      api.setRuns([run({ conclusion })]);
    }
    await api.run();
    const before = [...api.writes];
    api.setRuns([
      run({ run_attempt: 2, status: "in_progress", conclusion: null }),
      run({ id: 9, conclusion: conclusion === "failure" ? "success" : "failure" }),
    ]);
    await api.run();
    assert.deepEqual(api.writes, before);
  });
}

test("runWatch opens an issue for a failed CodeQL scan on main and closes it when the scan passes", async () => {
  const api = fixture({ runJobs: { "70:1": [job("analyze (rust)", "failure", 20)] } });
  api.setRuns([run({ id: 50, conclusion: "success" })]);
  await api.run();
  assert.equal(api.writes.length, 0);
  api.setCodeqlRuns([run({ id: 70, path: codeqlPath, conclusion: "failure" })]);
  api.setJobs([job("analyze (rust)", "failure", 20)]);
  await api.run();
  assert.deepEqual(api.writes.map(({ method, path }) => `${method} ${path}`), ["POST /issues"]);
  assert.equal(api.writes[0].body.title, "main: analyze (rust) failed at aaaaaaa");
  // A newer green CI run does not close the CodeQL failure.
  api.setRuns([run({ id: 71, conclusion: "success" })]);
  api.setJobs([job("rust (ubuntu-latest)", "success", 21)]);
  await api.run();
  assert.equal(api.writes.length, 1);
  // The green CodeQL run passes the recorded failed job and closes the issue.
  api.setCodeqlRuns([run({ id: 72, path: codeqlPath, conclusion: "success" })]);
  api.setJobs([job("analyze (rust)", "success", 22), job("rust (ubuntu-latest)", "success", 21)]);
  await api.run();
  assert.deepEqual(api.writes.slice(1).map(({ method, path }) => `${method} ${path}`), [
    "POST /issues/30/comments",
    "PATCH /issues/30",
  ]);
});

test("fake API cycle opens, deduplicates, comments on a rerun, then closes one issue", async () => {
  const api = fixture();
  await api.run();
  assert.deepEqual(api.writes.map(({ method, path }) => `${method} ${path}`), ["POST /issues"]);
  await api.run();
  assert.equal(api.writes.length, 1);
  api.setRuns([run({ run_attempt: 2 })]);
  await api.run();
  assert.deepEqual(api.writes.slice(1).map(({ method, path }) => `${method} ${path}`), ["PATCH /issues/30", "POST /issues/30/comments"]);
  await api.run();
  assert.equal(api.writes.length, 3);
  api.setRuns([run({ id: 11, conclusion: "success" })]);
  api.setJobs([]);
  await api.run();
  assert.deepEqual(api.writes.slice(3).map(({ method, path }) => `${method} ${path}`), ["POST /issues/30/comments", "PATCH /issues/30"]);
  assert.deepEqual(api.writes.at(-1)?.body, { state: "closed" });
  await api.run();
  assert.equal(api.writes.length, 5);
});

test("runWatch reads the jobs of the run the issue last recorded before closing it", async () => {
  const windows = [job("rust (windows-latest)")];
  const api = fixture({ runJobs: { "10:1": windows } });
  api.setJobs(windows);
  await api.run();
  assert.deepEqual(api.writes.map(({ method, path }) => `${method} ${path}`), ["POST /issues"]);
  api.setRuns([run({ id: 11, conclusion: "success" })]);
  api.setJobs([job("rust (ubuntu-latest)", "success")]);
  await api.run();
  assert.ok(api.requests.includes("/actions/runs/10/attempts/1/jobs?per_page=100"));
  assert.ok(api.requests.includes("/actions/runs/11/attempts/1/jobs?per_page=100"));
  assert.equal(api.writes.length, 1, "a Linux-only green run leaves the Windows issue open");
  api.setRuns([run({ id: 12, conclusion: "success" })]);
  api.setJobs([job("rust (ubuntu-latest)", "success"), job("rust (windows-latest)", "success", 21)]);
  await api.run();
  assert.deepEqual(api.writes.slice(1).map(({ method, path }) => `${method} ${path}`), ["POST /issues/30/comments", "PATCH /issues/30"]);
});

test("create missing labels with exact colours and descriptions, tolerating a 422 race", async () => {
  const expected = [
    { name: "main-red", color: "b60205", description: "CI on main is red on a required platform. Fix or revert before merging." },
    { name: "main-windows", color: "fbca04", description: "CI on main fails only on Windows. A signal, not a block." },
  ];
  for (const createStatus of [201, 422]) {
    const api = fixture({ labelStatus: 404, createStatus });
    await api.run();
    assert.deepEqual(api.writes.filter(({ path }) => path === "/labels").map(({ body }) => body), expected);
  }
  const api = fixture();
  await api.run();
  assert.ok(api.writes.every(({ path }) => path !== "/labels"));
});

test("API failures name the next action and never echo error bodies or credentials", async () => {
  for (const errorStatus of [403, 500]) {
    await assert.rejects(fixture({ errorStatus }).run, (error: unknown) => {
      assert.ok(error instanceof Error);
      assert.ok(error.message.includes(String(errorStatus)));
      assert.match(error.message, /retry|rerun/i);
      assert.ok(!error.message.includes(token));
      assert.doesNotMatch(error.message, /untrusted-api-body/);
      return true;
    });
  }
});

test("invalid repository or absent token makes no API requests", async () => {
  for (const overrides of [{ repository: "invalid" }, { repository: "example/project/extra" }, { token: "" }]) {
    await assert.rejects(runWatch({ repository, token, ...overrides, fetch: async () => {
      assert.fail("invalid options must not reach the API");
    } }), /GITHUB_REPOSITORY|GITHUB_TOKEN/);
  }
});

test("direct entry reads repository and token from env; importing never starts the watch", () => {
  const script = fileURLToPath(new URL("./main-watch.ts", import.meta.url));
  const preload = `
    globalThis.fetch = async () => Response.json({ message: "untrusted-api-body" }, { status: 403 });
  `;
  const result = spawnSync(process.execPath, ["--import", `data:text/javascript,${encodeURIComponent(preload)}`, script], {
    encoding: "utf8", timeout: 10_000,
    env: { ...process.env, GITHUB_REPOSITORY: repository, GITHUB_TOKEN: token },
  });
  assert.ifError(result.error);
  assert.equal(result.status, 1);
  assert.match(result.stderr, /403/);
  assert.doesNotMatch(result.stderr, /untrusted-api-body/);
  assert.ok(!result.stderr.includes(token));
});
