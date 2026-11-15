import assert from "node:assert/strict";
import { spawnSync } from "node:child_process";
import test from "node:test";
import { findGateComment, runIntake } from "./pr-intake.ts";

const repository = "example/project";
const marker = "<!-- pr-intake:needs-accepted-issue -->";
const branchMarker = "<!-- pr-intake:branch-gone -->";
const gateLabel = "needs-accepted-issue";
const page = <T>(nodes: T[], hasNextPage = false, endCursor?: string) => ({
  nodes,
  pageInfo: { hasNextPage, endCursor },
});
const trusted = (body = marker, id = 71) => ({
  id,
  body,
  user: { login: "github-actions[bot]" },
});
const issue = () => ({
  number: 12,
  repository: { nameWithOwner: repository },
  labels: page([{ name: "bug" }]),
});
const pullRequest = () => ({
  number: 42,
  body: "",
  author: { login: "visitor" },
  state: "OPEN",
  isDraft: false,
  labels: page<{ name: string }>([]),
  comments: page<ReturnType<typeof trusted>>([]),
  closingIssuesReferences: page<ReturnType<typeof issue>>([]),
});
type PR = ReturnType<typeof pullRequest>;
type Call = { url: string; method: string; body: Record<string, unknown> };
const json = (value: unknown, status = 200) =>
  new Response(JSON.stringify(value), { status });

function fixture(
  pr: PR = pullRequest(),
  respond?: (call: Call) => Response | undefined,
) {
  const calls: Call[] = [];
  const mockFetch: typeof fetch = async (resource, init) => {
    const call = {
      url: String(resource),
      method: init?.method ?? "GET",
      body: init?.body ? JSON.parse(String(init.body)) : {},
    };
    calls.push(call);
    const response = respond?.(call);
    if (response) return response;
    if (call.url.endsWith("/graphql")) {
      return json({ data: { repository: { pullRequest: pr } } });
    }
    if (call.method === "GET" && call.url.includes("/comments?")) {
      return json([]);
    }
    if (call.method !== "GET") return json({ id: 99 });
    assert.fail(`Unexpected request: ${call.method} ${call.url}`);
  };
  const run = (overrides: Partial<Parameters<typeof runIntake>[0]> = {}) =>
    runIntake({
      eventName: "pull_request_target",
      event: { action: "opened", number: 42 },
      repository,
      allowlist: "maintainer",
      token: ["synthetic", "value"].join("-"),
      fetch: mockFetch,
      ...overrides,
    });
  return { run, calls };
}

test("trusted comment keeps a numeric database ID before the REST ID", () => {
  assert.deepEqual(
    findGateComment([{ ...trusted(), databaseId: 0 }]),
    { id: 0, body: marker },
  );
});

test("invalid repository or missing token fails before calling GitHub", async () => {
  for (const overrides of [{ repository: "invalid" }, { token: "" }]) {
    const api = fixture();
    await assert.rejects(api.run(overrides), /Set GITHUB_REPOSITORY/);
    assert.deepEqual(api.calls, []);
  }
});

test("a successful label deletion with no response body completes reopening", async () => {
  const pr = pullRequest();
  pr.state = "CLOSED";
  pr.labels = page([{ name: gateLabel }]);
  pr.closingIssuesReferences = page([issue()]);
  pr.comments = page([trusted()]);
  const api = fixture(pr, ({ method }) =>
    method === "DELETE" ? new Response(null, { status: 204 }) : undefined,
  );
  await api.run();
  assert.ok(api.calls.some(({ url, method }) =>
    method === "PATCH" && url.endsWith("/comments/71"),
  ));
});

test("GraphQL errors reject partial data instead of acting on it", async () => {
  const api = fixture(pullRequest(), () => json({
    data: { repository: { pullRequest: pullRequest() } },
    errors: [{ message: "synthetic partial read" }],
  }));
  await assert.rejects(api.run(), /GraphQL could not read intake data/);
  assert.equal(api.calls.length, 1);
});

test("REST comment pagination starts at one and finds a raced comment after a full page", async () => {
  const api = fixture(pullRequest(), ({ url, method }) => {
    if (method !== "GET") return;
    if (url.endsWith("page=1")) {
      return json(Array.from({ length: 100 }, (_, id) => ({
        id,
        body: "ordinary comment",
        user: { login: "visitor" },
      })));
    }
    if (url.endsWith("page=2")) return json([trusted()]);
    assert.fail(`Unexpected comment page: ${url}`);
  });
  await api.run();
  assert.equal(api.calls.filter(({ method }) => method === "GET").length, 2);
  assert.ok(api.calls.some(({ url, method }) =>
    method === "PATCH" && url.endsWith("/comments/71"),
  ));
  assert.ok(!api.calls.some(({ method, url }) =>
    method === "POST" && url.endsWith("/comments"),
  ));
});

test("a short REST comment page ends pagination without an extra request", async () => {
  const api = fixture(pullRequest(), ({ url, method }) => {
    if (method !== "GET") return;
    assert.ok(url.endsWith("page=1"));
    return json(Array.from({ length: 99 }, (_, id) => trusted("ordinary", id)));
  });
  await api.run();
  assert.equal(api.calls.filter(({ method }) => method === "GET").length, 1);
});

test("PR connections and linked issue labels follow their own cursors", async () => {
  const pr = pullRequest();
  pr.labels = page([], true, "labels-next");
  pr.comments = page([], true, "comments-next");
  pr.closingIssuesReferences = page([], true, "issues-next");
  const linked = issue();
  linked.labels = page([], true, "issue-labels-next");
  const api = fixture(pr, ({ body, url }) => {
    if (!url.endsWith("/graphql")) return;
    const variables = body.variables as { cursor?: string; number: number };
    switch (variables.cursor) {
      case "labels-next":
        return json({ data: { repository: { pullRequest: {
          labels: page([{ name: gateLabel }]),
        } } } });
      case "comments-next":
        return json({ data: { repository: { pullRequest: {
          comments: page([trusted()]),
        } } } });
      case "issues-next":
        return json({ data: { repository: { pullRequest: {
          closingIssuesReferences: page([linked]),
        } } } });
      case "issue-labels-next":
        assert.equal(variables.number, 12);
        return json({ data: { repository: { issue: {
          labels: page([{ name: "accepted" }]),
        } } } });
    }
  });
  await api.run();
  assert.equal(api.calls.filter(({ url }) => url.endsWith("/graphql")).length, 5);
  assert.ok(api.calls.some(({ method }) => method === "DELETE"));
  const update = api.calls.find(({ url }) => url.endsWith("/comments/71"));
  assert.ok(update);
  assert.match(String(update.body.body), /#12/);
});

test("a connection advertising another page without a cursor fails clearly", async () => {
  const pr = pullRequest();
  pr.labels = page([], true);
  const api = fixture(pr);
  await assert.rejects(api.run(), /omitted a pagination cursor/);
  assert.equal(api.calls.length, 1);
});

test("drafts and merged PRs skip both pagination and linked issue lookups", async () => {
  for (const state of ["draft", "merged"]) {
    const pr = pullRequest();
    pr.isDraft = state === "draft";
    pr.state = state === "merged" ? "MERGED" : "OPEN";
    pr.body = "Part of #12";
    pr.labels = page([], true, "must-not-read");
    const api = fixture(pr, ({ url, body }) => {
      assert.ok(url.endsWith("/graphql"));
      assert.equal((body.variables as { cursor?: string }).cursor, undefined);
      return undefined;
    });
    await api.run();
    assert.equal(api.calls.length, 1);
  }
});

test("missing and gone Part of issues are ignored, other failures propagate", async () => {
  for (const status of [404, 410, 403, 500]) {
    const pr = pullRequest();
    pr.body = "Part of #12";
    const api = fixture(pr, ({ url }) =>
      url.endsWith("/issues/12") ? json({}, status) : undefined,
    );
    if (status === 404 || status === 410) {
      await api.run();
      assert.ok(api.calls.some(({ body }) => body.state === "closed"));
    } else {
      await assert.rejects(api.run(), /check the token permissions/);
    }
  }
});

test("non-HTTP failures reading a Part of issue retain the original error", async () => {
  const pr = pullRequest();
  pr.body = "Part of #12";
  const failure = new Error("synthetic transport failure");
  const api = fixture(pr, ({ url }) => {
    if (url.endsWith("/issues/12")) throw failure;
    return undefined;
  });
  await assert.rejects(api.run(), (error) => error === failure);
});

function reopening() {
  const pr = pullRequest();
  pr.state = "CLOSED";
  pr.labels = page([{ name: gateLabel }]);
  pr.closingIssuesReferences = page([issue()]);
  pr.comments = page([trusted()]);
  return pr;
}

test("reopen HTTP errors other than branch refusal propagate", async () => {
  const api = fixture(reopening(), ({ url }) =>
    url.endsWith("/pulls/42") ? json({}, 500) : undefined,
  );
  await assert.rejects(api.run(), /failed \(500\)/);
  assert.ok(!api.calls.some(({ method }) => method === "DELETE"));
});

test("a branch notice in either the initial or raced comments prevents another", async () => {
  for (const initial of [true, false]) {
    const pr = reopening();
    if (initial) pr.comments.nodes.push(trusted(branchMarker, 72));
    const api = fixture(pr, ({ url, method }) => {
      if (url.endsWith("/pulls/42")) return json({}, 422);
      if (method === "GET") return json(initial ? [] : [trusted(branchMarker, 72)]);
    });
    await api.run();
    assert.ok(!api.calls.some(({ method, url }) =>
      method === "POST" && url.endsWith("/comments"),
    ));
  }
});

test("a concurrently removed gate label is tolerated but other deletion failures propagate", async () => {
  for (const status of [404, 403, 500]) {
    const api = fixture(reopening(), ({ method }) =>
      method === "DELETE" ? json({}, status) : undefined,
    );
    if (status === 404) {
      await api.run();
      assert.ok(api.calls.some(({ url }) => url.endsWith("/comments/71")));
    } else {
      await assert.rejects(api.run(), /check the token permissions/);
    }
  }
});

test("transport errors deleting a gate label are not swallowed", async () => {
  const failure = new Error("synthetic delete failure");
  const api = fixture(reopening(), ({ method }) => {
    if (method === "DELETE") throw failure;
    return undefined;
  });
  await assert.rejects(api.run(), (error) => error === failure);
});

test("issue fan-out follows PR pages and rejects missing next cursors", async () => {
  for (const cursorPresent of [true, false]) {
    let pages = 0;
    const api = fixture(pullRequest(), ({ body }) => {
      const query = String(body.query);
      if (!query.includes("pullRequests(")) return;
      pages++;
      const variables = body.variables as { cursor: string | null };
      assert.equal(variables.cursor, pages === 1 ? null : "next-prs");
      return json({ data: { repository: { pullRequests: page(
        [],
        pages === 1,
        pages === 1 && cursorPresent ? "next-prs" : undefined,
      ) } } });
    });
    const pending = api.run({
      eventName: "issues",
      event: { action: "labeled", label: { name: "bug" }, issue: { number: 12 } },
    });
    if (cursorPresent) {
      await pending;
      assert.equal(pages, 2);
    } else {
      await assert.rejects(pending, /omitted a PR pagination cursor/);
      assert.equal(pages, 1);
    }
  }
});

test("the workflow entry point reports a missing event file with exit code one", () => {
  const env = { ...process.env };
  delete env.GITHUB_EVENT_PATH;
  const child = spawnSync(
    process.execPath,
    [new URL("./pr-intake.ts", import.meta.url).pathname],
    { env, encoding: "utf8" },
  );
  assert.equal(child.status, 1);
  assert.equal(
    child.stderr.trim(),
    "Set GITHUB_EVENT_PATH to the workflow event file and retry intake.",
  );
});
