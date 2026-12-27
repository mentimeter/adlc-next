import assert from "node:assert/strict";
import { spawnSync } from "node:child_process";
import { fileURLToPath } from "node:url";
import test from "node:test";
import type { Alert } from "./codeql-alerts.ts";
import { decide, gate } from "./codeql-gate.ts";

const repository = "example/project";
const token = ["synthetic", "test", "value"].join("-");

function alert(number = 810, overrides: Partial<Alert> = {}): Alert {
  return {
    number,
    state: "open",
    rule: { id: "rust/cleartext-logging", severity: "warning", security_severity_level: "high" },
    most_recent_instance: { location: { path: "crates/app/src/lib.rs", start_line: 42 } },
    ...overrides,
  };
}

test("release gate: no open alert passes, and each open alert fails with its link", () => {
  const pass = decide([], repository);
  assert.equal(pass.kind, "pass");
  const fail = decide([
    alert(810),
    alert(809, {
      rule: { id: "js/bad-tag-filter", severity: "warning", security_severity_level: "medium" },
      most_recent_instance: { location: { path: ".github/scripts/a.ts", start_line: 9 } },
    }),
  ], repository);
  assert.equal(fail.kind, "fail");
  assert.ok(fail.message.includes("rust/cleartext-logging at crates/app/src/lib.rs:42"));
  assert.ok(fail.message.includes(`https://github.com/${repository}/security/code-scanning/810`));
  assert.ok(fail.message.includes("js/bad-tag-filter at .github/scripts/a.ts:9"));
  assert.ok(fail.message.includes(`https://github.com/${repository}/security/code-scanning/809`));
  assert.match(fail.message, /Fix or dismiss/);
});

test("release gate: fixed and dismissed alerts do not block", () => {
  for (const state of ["fixed", "dismissed"]) {
    assert.equal(decide([alert(810, { state })], repository).kind, "pass", state);
  }
});

test("release gate: decides only tags and manual runs, and passes a pull request without a request", async () => {
  const release = (event: string, ref: string) => ({ repository, event, ref, token });
  const noFetch = (async () => { assert.fail("this event must not read alerts"); }) as typeof fetch;
  assert.equal((await gate({ ...release("pull_request", "refs/pull/1/merge"), fetch: noFetch })).kind, "pass");
  assert.equal((await gate({ ...release("push", "refs/heads/main"), fetch: noFetch })).kind, "pass");
  const seen: string[] = [];
  const fetchAlerts = (alerts: Alert[]) => (async (url: string, init?: RequestInit) => {
    seen.push(url);
    assert.equal(new Headers(init?.headers).get("authorization"), `Bearer ${token}`);
    return Response.json(alerts);
  }) as typeof fetch;
  assert.equal((await gate({ ...release("push", "refs/tags/v1.2.3"), fetch: fetchAlerts([]) })).kind, "pass");
  assert.equal((await gate({ ...release("workflow_dispatch", "refs/heads/main"), fetch: fetchAlerts([alert()]) })).kind, "fail");
  assert.ok(seen.every((url) => url ===
    `https://api.github.com/repos/${repository}/code-scanning/alerts?state=open&ref=refs/heads/main&tool_name=CodeQL&per_page=100`));
});

test("release gate: refuses bad input and a failed API call", async () => {
  const ok = (async () => Response.json([])) as typeof fetch;
  await assert.rejects(gate({ repository: "bad", event: "workflow_dispatch", ref: "refs/heads/main", token, fetch: ok }), /GITHUB_REPOSITORY/);
  await assert.rejects(gate({ repository, event: "workflow_dispatch", ref: "refs/heads/main", token: "", fetch: ok }), /GITHUB_TOKEN/);
  await assert.rejects(gate({
    repository, event: "workflow_dispatch", ref: "refs/heads/main", token,
    fetch: (async () => Response.json({ message: "untrusted-api-body" }, { status: 403 })) as typeof fetch,
  }), (error: unknown) => {
    assert.ok(error instanceof Error);
    assert.ok(error.message.includes("403"));
    assert.match(error.message, /retry/i);
    assert.ok(!error.message.includes(token));
    assert.doesNotMatch(error.message, /untrusted-api-body/);
    return true;
  });
  await assert.rejects(gate({
    repository, event: "workflow_dispatch", ref: "refs/heads/main", token,
    fetch: (async () => Response.json({ not: "a list" })) as typeof fetch,
  }), /no list of CodeQL alerts/);
  await assert.rejects(gate({
    repository, event: "workflow_dispatch", ref: "refs/heads/main", token,
    fetch: (async () => Response.json([alert(1.5)])) as typeof fetch,
  }), /invalid alert number/);
});

const script = fileURLToPath(new URL("./codeql-gate.ts", import.meta.url));
const runScript = (env: Record<string, string | undefined>) => {
  const clean = Object.fromEntries(Object.entries(process.env).filter(([name]) => !name.startsWith("GITHUB_")));
  return spawnSync(process.execPath, [script], { encoding: "utf8", env: { ...clean, ...env } });
};

const scriptRows: [string, Record<string, string>, number, RegExp][] = [
  ["a pull request passes", { GITHUB_EVENT_NAME: "pull_request", GITHUB_REF: "refs/pull/1/merge" }, 0, /Not a release run/],
  ["a push to main passes", { GITHUB_EVENT_NAME: "push", GITHUB_REF: "refs/heads/main" }, 0, /Not a release,/],
  ["missing runner variables stop the release", {}, 1, /GITHUB_EVENT_NAME and GITHUB_REF are not set/],
  ["bad input stops the release",
    { GITHUB_EVENT_NAME: "workflow_dispatch", GITHUB_REF: "refs/heads/main", GITHUB_REPOSITORY: "bad", GITHUB_TOKEN: "t" },
    1, /GITHUB_REPOSITORY/],
  ["a missing token stops the release",
    { GITHUB_EVENT_NAME: "workflow_dispatch", GITHUB_REF: "refs/heads/main", GITHUB_REPOSITORY: repository },
    1, /GITHUB_TOKEN/],
];

for (const [name, env, status, output] of scriptRows) {
  test(`release gate script: ${name}`, () => {
    const result = runScript(env);
    assert.equal(result.status, status, `${result.stdout}${result.stderr}`);
    assert.match(result.stdout + result.stderr, output);
  });
}
