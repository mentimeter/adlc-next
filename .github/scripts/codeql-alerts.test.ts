import assert from "node:assert/strict";
import { spawnSync } from "node:child_process";
import { fileURLToPath } from "node:url";
import test from "node:test";
import { decide, runSync, type Alert } from "./codeql-alerts.ts";

const repository = "example/project";
const root = `https://github.com/${repository}`;
const base = `https://api.github.com/repos/${repository}`;
const token = ["synthetic", "test", "value"].join("-");
const bot = { login: "github-actions[bot]" };
const mark = (number: number) => `<!-- codeql-alert:v1 ${number} -->`;
type Input = Parameters<typeof decide>[0];
type Issue = Input["issues"][number];

function alert(number = 810, overrides: Partial<Alert> = {}): Alert {
  return {
    number,
    state: "open",
    rule: { id: "rust/cleartext-logging", severity: "warning", security_severity_level: "high" },
    most_recent_instance: { location: { path: "crates/app/src/lib.rs", start_line: 42 } },
    ...overrides,
  };
}
function issue(overrides: Partial<Issue> = {}): Issue {
  return { number: 30, body: mark(810), user: bot, ...overrides };
}
function input(overrides: Partial<Input> = {}): Input {
  return { repository, alerts: [alert()], issues: [], ...overrides };
}

test("an open alert without an issue creates one issue with the rule, file, severity and link", () => {
  const actions = decide(input()).actions;
  assert.equal(actions.length, 1);
  const action = actions[0];
  assert.equal(action.type, "createIssue");
  if (action.type !== "createIssue") throw new Error("Expected an issue.");
  assert.equal(action.title, "CodeQL: rust/cleartext-logging in crates/app/src/lib.rs");
  assert.deepEqual(action.labels, ["codeql"]);
  assert.ok(action.body.includes(mark(810)));
  assert.ok(action.body.includes("Severity: high"));
  assert.ok(action.body.includes("`crates/app/src/lib.rs:42`"));
  assert.ok(action.body.includes(`${root}/security/code-scanning/810`));
});

test("a re-run creates no duplicate issue and closes the issue of a fixed or dismissed alert", () => {
  assert.deepEqual(decide(input({ issues: [issue()] })).actions, []);
  for (const closed of [[], [alert(810, { state: "dismissed" })], [alert(810, { state: "fixed" })]]) {
    const actions = decide(input({ alerts: closed, issues: [issue()] })).actions;
    assert.deepEqual(actions, [{ type: "closeIssue", number: 30 }], JSON.stringify(closed));
  }
  // A fixed alert is not in the open list at all.
  assert.deepEqual(decide(input({ alerts: [], issues: [issue()] })).actions, [{ type: "closeIssue", number: 30 }]);
});

test("only marked issues written by the bot track alerts", () => {
  const candidates: Issue[] = [
    issue({ body: "unrelated" }),
    issue({ body: mark(810), user: { login: "visitor" } }),
    issue({ body: mark(810), pull_request: {} }),
    issue({ body: mark(999), number: 31 }),
  ];
  assert.deepEqual(decide(input({ alerts: [], issues: candidates })).actions, [{ type: "closeIssue", number: 31 }]);
  const create = decide(input({ issues: candidates })).actions;
  assert.deepEqual(create.map((action) => action.type), ["closeIssue", "createIssue"]);
});

test("falls back when severity or location is missing, and bounds the title", () => {
  const long = "x".repeat(300);
  const action = decide(input({
    alerts: [alert(7, {
      rule: { id: "js/rule", severity: "note" },
      most_recent_instance: { location: { path: long } },
    })],
  })).actions[0];
  assert.equal(action.type, "createIssue");
  if (action.type !== "createIssue") throw new Error("Expected an issue.");
  assert.ok(action.title.length <= 200);
  assert.ok(action.body.includes("Severity: note"));
  assert.ok(action.body.includes("unknown file") === false);
});

test("rejects a malformed repository or alert number", () => {
  assert.throws(() => decide(input({ repository: "bad" })), /GITHUB_REPOSITORY/);
  assert.throws(() => decide(input({ alerts: [alert(1.5)] })), /invalid identifier/);
  assert.throws(() => decide(input({ issues: [issue({ number: 0 })] })), /invalid identifier/);
  assert.throws(() => decide(input({ alerts: [alert(1, { rule: { id: "" } })] })), /no rule/);
});

function fixture(options: { labelStatus?: number; createStatus?: number; errorStatus?: number } = {}) {
  let alerts: Alert[] = [alert(810), alert(809, {
    rule: { id: "js/bad-tag-filter", severity: "warning", security_severity_level: "medium" },
    most_recent_instance: { location: { path: ".github/scripts/a.ts", start_line: 9 } },
  })];
  let openIssues: Issue[] = [
    issue({ number: 30, body: mark(700) }),
    issue({ number: 31, body: "not an alert sync issue" }),
    issue({ number: 32, body: mark(810), pull_request: {} }),
  ];
  let nextIssue = 40;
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
    if (method === "GET" && path === "/labels/codeql") {
      return Response.json({}, { status: options.labelStatus ?? 200 });
    }
    if (method === "POST" && path === "/labels") return Response.json({}, { status: options.createStatus ?? 201 });
    if (method === "GET" && path.startsWith("/code-scanning/alerts?")) {
      assert.ok(path.includes("state=open"));
      assert.ok(path.includes("ref=refs/heads/main"));
      assert.ok(path.includes("tool_name=CodeQL"));
      return Response.json(alerts);
    }
    if (method === "GET" && path.startsWith("/issues?")) {
      assert.ok(path.includes("state=open"));
      assert.ok(path.includes("creator=github-actions[bot]"));
      return Response.json(openIssues);
    }
    if (method === "POST" && path === "/issues") {
      const created: Issue = {
        number: nextIssue++, body: String(body.body), user: bot,
      };
      openIssues.push(created);
      return Response.json(created, { status: 201 });
    }
    const close = path.match(/^\/issues\/(\d+)$/);
    if (method === "PATCH" && close) {
      assert.deepEqual(body, { state: "closed" });
      openIssues = openIssues.filter((item) => item.number !== Number(close[1]));
      return Response.json({});
    }
    throw new Error(`Unexpected request: ${method} ${path}`);
  };
  return {
    run: () => runSync({ repository, token, fetch: fetcher }), writes, requests,
    setAlerts: (value: Alert[]) => { alerts = value; },
  };
}

test("runSync creates the label when missing and tolerates a 422 race", async () => {
  const expected = [{ name: "codeql", color: "d93f0b", description: "Open CodeQL code scanning alert on main." }];
  for (const createStatus of [201, 422]) {
    const api = fixture({ labelStatus: 404, createStatus });
    await api.run();
    assert.deepEqual(api.writes.filter(({ path }) => path === "/labels").map(({ body }) => body), expected);
  }
  const api = fixture();
  await api.run();
  assert.ok(api.writes.every(({ path }) => path !== "/labels"));
});

test("fake API cycle opens one issue per new alert, closes the fixed one, and does not duplicate", async () => {
  const api = fixture();
  await api.run();
  assert.deepEqual(api.writes.map(({ method, path }) => `${method} ${path}`), [
    "PATCH /issues/30",
    "POST /issues",
    "POST /issues",
  ]);
  const created = api.writes.filter(({ path }) => path === "/issues").map(({ body }) => body);
  assert.ok(created.some((body) => String(body.title).includes("rust/cleartext-logging")));
  assert.ok(created.some((body) => String(body.title).includes("js/bad-tag-filter")));
  await api.run();
  assert.equal(api.writes.length, 3, "a second run creates and closes nothing");
  // Fix one alert: its issue closes, and the other stays open.
  api.setAlerts([alert(810)]);
  await api.run();
  assert.deepEqual(api.writes.slice(3).map(({ method, path }) => `${method} ${path}`), ["PATCH /issues/41"]);
});

test("API failures name the next action and never echo error bodies or credentials", async () => {
  for (const errorStatus of [403, 500]) {
    await assert.rejects(fixture({ errorStatus }).run, (error: unknown) => {
      assert.ok(error instanceof Error);
      assert.ok(error.message.includes(String(errorStatus)));
      assert.match(error.message, /retry/i);
      assert.ok(!error.message.includes(token));
      assert.doesNotMatch(error.message, /untrusted-api-body/);
      return true;
    });
  }
});

test("invalid repository or absent token makes no API requests", async () => {
  for (const overrides of [{ repository: "invalid" }, { repository: "example/project/extra" }, { token: "" }]) {
    await assert.rejects(runSync({ repository, token, ...overrides, fetch: async () => {
      assert.fail("invalid options must not reach the API");
    } }), /GITHUB_REPOSITORY|GITHUB_TOKEN/);
  }
});

test("direct entry reads repository and token from env; importing never starts the sync", () => {
  const script = fileURLToPath(new URL("./codeql-alerts.ts", import.meta.url));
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
