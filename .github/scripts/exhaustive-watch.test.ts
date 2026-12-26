import assert from "node:assert/strict";
import { spawnSync } from "node:child_process";
import { fileURLToPath } from "node:url";
import test from "node:test";
import { decide, runWatch } from "./exhaustive-watch.ts";

const repository = "example/project";
const root = `https://github.com/${repository}`;
const base = `https://api.github.com/repos/${repository}`;
const sha = "a".repeat(40);
const token = ["synthetic", "test", "value"].join("-");
const bot = { login: "github-actions[bot]" };
const marker = (id = 10, attempt = 1) => `<!-- exhaustive-watch:v1 run=${id}:${attempt} -->`;
type Input = Parameters<typeof decide>[0];
function checks(levels = "success", glob = "success") {
  return [
    { name: "levels-exhaustive", outcome: levels },
    { name: "glob-exhaustive", outcome: glob },
  ];
}
function issue(overrides: Partial<NonNullable<Input["issue"]>> = {}) {
  return { number: 30, body: marker(9), labels: [{ name: "main-red" }], user: bot, ...overrides };
}
function input(overrides: Partial<Input> = {}): Input {
  return {
    repository,
    ref: "refs/heads/main",
    runId: 10,
    runAttempt: 1,
    headSha: sha,
    result: "failure",
    checks: checks("failure", "success"),
    issue: null,
    comments: [],
    ...overrides,
  };
}
function created(overrides: Partial<Input> = {}) {
  const actions = decide(input(overrides)).actions;
  assert.equal(actions.length, 1);
  const action = actions[0];
  assert.equal(action.type, "createIssue");
  if (action.type !== "createIssue") throw new Error("Expected an issue.");
  return action;
}

test("a failure opens one marked main-red issue with the failed check and links", () => {
  const action = created();
  assert.deepEqual(action.labels, ["main-red"]);
  assert.equal(action.title, "main: levels-exhaustive failed at aaaaaaa");
  assert.ok(action.body.includes(marker()));
  assert.ok(action.body.includes("- levels-exhaustive: failure"));
  assert.ok(!action.body.includes("glob-exhaustive:"));
  assert.ok(action.body.includes(`[Run](${root}/actions/runs/10)`));
  assert.ok(action.body.includes(`[aaaaaaa](${root}/commit/${sha})`));
  assert.ok(action.body.includes("CONTRIBUTING.md#a-red-main"));
});

test("a failure with no named failing check still opens a clear issue", () => {
  const action = created({ checks: checks("success", "success") });
  assert.equal(action.title, "main: nightly exhaustive checks failed at aaaaaaa");
  assert.ok(action.body.includes("nightly exhaustive checks failed"));
});

test("an existing marked issue is updated and commented, keeping unrelated labels", () => {
  const actions = decide(input({
    checks: checks("failure", "failure"),
    issue: issue({ labels: [{ name: "main-red" }, { name: "triaged" }] }),
  })).actions;
  assert.deepEqual(actions.map((action) => action.type), ["updateIssue", "createComment"]);
  const update = actions[0];
  assert.ok(update.type === "updateIssue");
  assert.deepEqual(update.labels, ["triaged", "main-red"]);
  assert.equal(update.title, "main: levels-exhaustive, glob-exhaustive failed at aaaaaaa");
  const comment = actions[1];
  assert.ok(comment.type === "createComment");
  assert.ok(comment.body.includes(marker()));
  assert.ok(comment.body.includes("- glob-exhaustive: failure"));
});

test("the same run and attempt is reported at most once", () => {
  assert.deepEqual(decide(input({ issue: issue({ body: marker() }) })).actions, []);
  assert.deepEqual(decide(input({
    issue: issue(),
    comments: [{ body: marker(), user: bot }],
  })).actions, []);
  assert.equal(
    decide(input({ issue: issue(), comments: [{ body: marker(), user: { login: "visitor" } }] })).actions.length,
    2,
  );
  assert.ok(decide(input({ issue: issue(), runAttempt: 2 })).actions
    .some((action) => action.type === "createComment" && action.body.includes(marker(10, 2))));
});

test("a green run comments on and closes the marked issue, and is quiet without one", () => {
  assert.deepEqual(decide(input({ result: "success", checks: checks() })).actions, []);
  const actions = decide(input({ result: "success", checks: checks(), issue: issue() })).actions;
  assert.deepEqual(actions.map((action) => action.type), ["createComment", "close"]);
  const comment = actions[0];
  assert.ok(comment.type === "createComment");
  assert.ok(comment.body.includes(marker()));
  assert.ok(comment.body.includes("green again"));
});

test("non-main refs, cancelled runs and unmarked issues are left alone", () => {
  assert.deepEqual(decide(input({ ref: "refs/heads/topic" })).actions, []);
  for (const result of ["cancelled", "skipped", "timed_out", "neutral", ""]) {
    assert.deepEqual(decide(input({ result })).actions, []);
  }
  const candidate = issue({ body: "unrelated" });
  assert.equal(created({ issue: candidate }).type, "createIssue");
  for (const other of [issue({ user: { login: "visitor" } }), issue({ pull_request: {} })]) {
    assert.equal(created({ issue: other }).type, "createIssue");
  }
});

test("names and outcomes are sanitised and the title is bounded", () => {
  const action = created({
    checks: [{ name: "bad\n<script>@name", outcome: "fail\ner" }],
  });
  assert.equal(action.title, "main: bad??script??name failed at aaaaaaa");
  assert.ok(action.body.includes("- bad??script??name: fail?er"));
  assert.doesNotMatch(action.body, /<script>|@name/);
  assert.ok(created({ checks: [{ name: "x".repeat(300), outcome: "failure" }] }).title.length <= 200);
});

test("malformed identifiers, SHA and repository are rejected before building URLs", () => {
  for (const overrides of [
    { runId: 0 }, { runId: 1.5 }, { runAttempt: -1 }, { runAttempt: 1.5 }, { headSha: "not-a-sha" },
  ]) {
    assert.throws(() => decide(input(overrides)), /retry|check/i);
  }
  for (const bad of ["invalid", "example/project/extra"]) {
    assert.throws(() => decide(input({ repository: bad })), /GITHUB_REPOSITORY/);
  }
});

function fixture(options: { labelStatus?: number; createStatus?: number; errorStatus?: number } = {}) {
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
    if (options.errorStatus) {
      return Response.json({ message: "untrusted-api-body" }, { status: options.errorStatus });
    }
    if (method !== "GET") writes.push({ method, path, body });
    if (method === "GET" && path === "/labels/main-red") {
      return Response.json({}, { status: options.labelStatus ?? 200 });
    }
    if (method === "POST" && path === "/labels") {
      return Response.json({}, { status: options.createStatus ?? 201 });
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
      else if (openIssue) {
        openIssue = {
          ...openIssue,
          labels: (body.labels as string[] | undefined)?.map((name) => ({ name })) ?? openIssue.labels,
        };
      }
      return Response.json({});
    }
    throw new Error(`Unexpected request: ${method} ${path}`);
  };
  const run = (overrides: Partial<Input> = {}) => runWatch({
    repository,
    token,
    ref: "refs/heads/main",
    runId: 10,
    runAttempt: 1,
    headSha: sha,
    result: "failure",
    checks: checks("failure", "success"),
    fetch: fetcher,
    ...overrides,
  });
  return { run, writes, requests };
}

test("fake API cycle opens, deduplicates, comments on a rerun, then closes one issue", async () => {
  const api = fixture();
  await api.run();
  assert.deepEqual(api.writes.map(({ method, path }) => `${method} ${path}`), ["POST /issues"]);
  await api.run();
  assert.equal(api.writes.length, 1);
  await api.run({ runAttempt: 2 });
  assert.deepEqual(api.writes.slice(1).map(({ method, path }) => `${method} ${path}`),
    ["PATCH /issues/30", "POST /issues/30/comments"]);
  await api.run({ runAttempt: 2 });
  assert.equal(api.writes.length, 3);
  await api.run({ runId: 11, result: "success", checks: checks() });
  assert.deepEqual(api.writes.slice(3).map(({ method, path }) => `${method} ${path}`),
    ["POST /issues/30/comments", "PATCH /issues/30"]);
  assert.deepEqual(api.writes.at(-1)?.body, { state: "closed" });
  await api.run({ runId: 11, result: "success", checks: checks() });
  assert.equal(api.writes.length, 5);
});

test("create the missing main-red label and tolerate a 422 race", async () => {
  const expected = {
    name: "main-red",
    color: "b60205",
    description: "CI on main is red on a required platform. Fix or revert before merging.",
  };
  for (const createStatus of [201, 422]) {
    const api = fixture({ labelStatus: 404, createStatus });
    await api.run();
    assert.deepEqual(api.writes.filter(({ path }) => path === "/labels").map(({ body }) => body), [expected]);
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
  let requested = false;
  const fetch: typeof globalThis.fetch = async () => {
    requested = true;
    throw new Error("invalid options must not reach the API");
  };
  for (const overrides of [{ repository: "invalid" }, { repository: "example/project/extra" }, { token: "" }]) {
    await assert.rejects(runWatch({
      repository,
      token,
      ref: "refs/heads/main",
      runId: 10,
      runAttempt: 1,
      headSha: sha,
      result: "failure",
      checks: [],
      fetch,
      ...overrides,
    }), /GITHUB_REPOSITORY|GITHUB_TOKEN/);
  }
  assert.equal(requested, false);
});

test("direct entry reads env; importing never starts the watch", () => {
  const script = fileURLToPath(new URL("./exhaustive-watch.ts", import.meta.url));
  const imported = spawnSync(process.execPath, [
    "--input-type=module",
    "-e",
    `await import(${JSON.stringify(script)});`,
  ], { encoding: "utf8", timeout: 10_000, env: { PATH: process.env.PATH } });
  assert.ifError(imported.error);
  assert.equal(imported.status, 0, imported.stderr);
  const preload = `
    globalThis.fetch = async () => Response.json({ message: "untrusted-api-body" }, { status: 403 });
  `;
  const result = spawnSync(process.execPath, ["--import", `data:text/javascript,${encodeURIComponent(preload)}`, script], {
    encoding: "utf8",
    timeout: 10_000,
    env: {
      ...process.env,
      GITHUB_REPOSITORY: repository,
      GITHUB_TOKEN: token,
      GITHUB_REF: "refs/heads/main",
      GITHUB_SHA: sha,
      GITHUB_RUN_ID: "10",
      GITHUB_RUN_ATTEMPT: "1",
      RESULT: "failure",
      LEVELS_OUTCOME: "failure",
      GLOB_OUTCOME: "success",
    },
  });
  assert.ifError(result.error);
  assert.equal(result.status, 1);
  assert.match(result.stderr, /403/);
  assert.doesNotMatch(result.stderr, /untrusted-api-body/);
  assert.ok(!result.stderr.includes(token));
});
