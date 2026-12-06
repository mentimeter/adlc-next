import assert from "node:assert/strict";
import { spawnSync } from "node:child_process";
import { fileURLToPath } from "node:url";
import test from "node:test";
import * as intake from "./pr-intake.ts";

const repository = "example/project";
const labels = ["accepted", "needs-triage", "needs-accepted-issue"];
const base = `https://api.github.com/repos/${repository}/labels`;
const token = ["synthetic", "test", "value"].join("-");
type LabelOptions = {
  repository: string;
  token: string;
  fetch: typeof fetch;
};

async function ensureLabels(options: LabelOptions) {
  assert.ok("ensureLabels" in intake, "export ensureLabels from pr-intake.ts");
  assert.equal(typeof intake.ensureLabels, "function");
  await (intake.ensureLabels as (options: LabelOptions) => Promise<void>)(options);
}

function fixture(getStatus: number | Record<string, number>, createStatus = 201) {
  const requests: {
    url: string;
    method: string;
    body: Record<string, unknown>;
  }[] = [];
  const fetcher: typeof fetch = async (resource, init) => {
    const url = String(resource);
    const method = init?.method ?? "GET";
    const body = init?.body ? JSON.parse(String(init.body)) : {};
    const headers = new Headers(init?.headers);
    assert.equal(headers.get("authorization"), `Bearer ${token}`);
    assert.equal(headers.get("accept"), "application/vnd.github+json");
    assert.equal(headers.get("content-type"), "application/json");
    assert.equal(headers.get("x-github-api-version"), "2022-11-28");
    requests.push({ url, method, body });
    let status: number;
    if (method === "GET") {
      const name = labels.find((label) => url === `${base}/${label}`);
      assert.ok(name, `Unexpected label read: ${url}`);
      status = typeof getStatus === "number" ? getStatus : getStatus[name];
    } else {
      assert.equal(method, "POST", "existing labels must never be modified");
      assert.equal(url, base);
      assert.ok(labels.includes(String(body.name)), "never create the bug label");
      assert.equal(typeof body.description, "string");
      const description = String(body.description);
      assert.ok(description.trim().length > 0);
      assert.ok(description.length < 100);
      status = createStatus;
    }
    return new Response(JSON.stringify({ message: "untrusted-response-body" }), {
      status,
      headers: { "content-type": "application/json" },
    });
  };
  const run = () => ensureLabels({ repository, token, fetch: fetcher });
  return { run, requests };
}

test("missing labels are created with descriptions after their 404 reads", async () => {
  const api = fixture(404);
  await api.run();
  assert.equal(api.requests.length, labels.length * 2);
  for (const name of labels) {
    const readIndex = api.requests.findIndex(
      (request) => request.method === "GET" && request.url === `${base}/${name}`,
    );
    const writes = api.requests.filter(
      (request) => request.method === "POST" && request.body.name === name,
    );
    assert.equal(writes.length, 1);
    assert.ok(readIndex >= 0 && readIndex < api.requests.indexOf(writes[0]));
  }
});

test("existing labels are left untouched and bug is never requested", async () => {
  const api = fixture(200);
  await api.run();
  assert.deepEqual(
    api.requests.map(({ method, url }) => `${method} ${url}`).sort(),
    labels.map((name) => `GET ${base}/${name}`).sort(),
  );
});

test("only missing labels are created in a partially initialized repository", async () => {
  for (const missing of labels) {
    const api = fixture(
      Object.fromEntries(
        labels.map((name) => [name, name === missing ? 404 : 200]),
      ),
    );
    await api.run();
    assert.equal(api.requests.length, labels.length + 1);
    assert.deepEqual(
      api.requests
        .filter(({ method }) => method === "POST")
        .map(({ body }) => body.name),
      [missing],
    );
  }
});

test("a 422 create race is success and does not skip the other label", async () => {
  const api = fixture(404, 422);
  await assert.doesNotReject(api.run);
  assert.equal(api.requests.length, labels.length * 2);
  assert.deepEqual(
    api.requests
      .filter(({ method }) => method === "POST")
      .map(({ body }) => body.name)
      .sort(),
    [...labels].sort(),
  );
});

for (const [stage, status] of [
  ["read", 403],
  ["read", 422],
  ["read", 500],
  ["create", 403],
  ["create", 404],
  ["create", 500],
] as const) {
  test(`label ${stage} error ${status} still throws without echoing response bodies`, async () => {
    const api = fixture(stage === "read" ? status : 404, status);
    await assert.rejects(api.run, (error: unknown) => {
      assert.ok(error instanceof Error);
      assert.match(error.message, new RegExp(String(status)));
      assert.doesNotMatch(error.message, /untrusted-response-body/);
      assert.ok(!error.message.includes(token));
      return true;
    });
  });
}

function entry(overrides: Record<string, string> = {}) {
  // A preload supplies the event and fetch in memory; no fixture files or network.
  const preload = `
    import fs from "node:fs";
    import { syncBuiltinESMExports } from "node:module";
    const originalRead = fs.readFileSync;
    fs.readFileSync = function(path, ...args) {
      if (path === "/synthetic-intake-event.json") {
        return JSON.stringify({ action: "opened", number: 42 });
      }
      return originalRead.call(this, path, ...args);
    };
    syncBuiltinESMExports();
    const requests = [];
    globalThis.fetch = async (resource, init) => {
      const url = String(resource);
      const method = init?.method ?? "GET";
      const body = init?.body ? JSON.parse(String(init.body)) : {};
      requests.push({ url, method, body });
      if (url === "https://api.github.com/graphql") {
        return Response.json({ data: { repository: { pullRequest: {
          number: 42, isDraft: true, state: "OPEN"
        } } } });
      }
      if (method === "GET" && ${JSON.stringify(labels.map((name) => `${base}/${name}`))}.includes(url)) {
        return Response.json({}, { status: 404 });
      }
      if (method === "POST" && url === ${JSON.stringify(base)}) {
        return Response.json({}, { status: 201 });
      }
      throw new Error("Unexpected request: " + method + " " + url);
    };
    process.on("exit", () => console.log("REQUESTS:" + JSON.stringify(requests)));
  `;
  const result = spawnSync(process.execPath, [
    "--import", `data:text/javascript,${encodeURIComponent(preload)}`,
    fileURLToPath(new URL("./pr-intake.ts", import.meta.url)),
  ], {
    encoding: "utf8",
    timeout: 10_000,
    env: {
      ...process.env,
      GITHUB_EVENT_PATH: "/synthetic-intake-event.json",
      GITHUB_EVENT_NAME: "pull_request_target",
      GITHUB_REPOSITORY: repository,
      GITHUB_TOKEN: token,
      PR_INTAKE_ALLOWLIST: "maintainer",
      ...overrides,
    },
  });
  assert.ifError(result.error);
  const record = result.stdout.match(/^REQUESTS:(.*)$/m);
  assert.ok(record, `Entry point did not report requests: ${result.stderr}`);
  const requests = JSON.parse(record[1]) as {
    url: string;
    method: string;
    body: Record<string, unknown>;
  }[];
  return { result, requests };
}

test("entry creates labels once before reading or changing any pull request", () => {
  const { result, requests } = entry();
  assert.equal(result.status, 0, result.stderr);
  // One read and one create per label, then the first pull request read.
  const labelRequests = labels.length * 2;
  assert.equal(requests.length, labelRequests + 1);
  assert.equal(requests[labelRequests].url, "https://api.github.com/graphql");
  for (const name of labels) {
    const readIndex = requests.findIndex(
      (request) => request.method === "GET" && request.url === `${base}/${name}`,
    );
    const writeIndex = requests.findIndex(
      (request) =>
        request.method === "POST" &&
        request.url === base && request.body.name === name,
    );
    assert.ok(readIndex >= 0 && writeIndex > readIndex && writeIndex < labelRequests);
  }
});

test("entry with an empty allowlist makes no API calls", () => {
  for (const allowlist of ["", " , "]) {
    const { result, requests } = entry({ PR_INTAKE_ALLOWLIST: allowlist });
    assert.equal(result.status, 0, result.stderr);
    assert.deepEqual(requests, []);
  }
});

test("entry with invalid repository or missing token makes no API calls", () => {
  for (const overrides of [
    { GITHUB_REPOSITORY: "" },
    { GITHUB_REPOSITORY: "invalid" },
    { GITHUB_REPOSITORY: "example/project/extra" },
    { GITHUB_TOKEN: "" },
  ] as Record<string, string>[]) {
    const { result, requests } = entry(overrides);
    assert.notEqual(result.status, 0);
    assert.deepEqual(requests, []);
  }
});
