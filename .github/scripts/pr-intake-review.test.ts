import assert from "node:assert/strict";
import test from "node:test";
import { decide, runIntake } from "./pr-intake.ts";

const gateLabel = "needs-accepted-issue";
const gateComment = {
  id: 71,
  body: "<!-- pr-intake:needs-accepted-issue -->\nClosing: no linked issue.",
};

test("manual close stays closed when intake still fails", () => {
  for (const comment of [null, gateComment]) {
    for (const linkedIssues of [[], [{ number: 12, labels: ["enhancement"] }]]) {
      const result = decide({
        author: "visitor",
        allowlist: "maintainer",
        draft: false,
        state: "closed",
        labels: [],
        linkedIssues,
        gateComment: comment,
        branchGoneNoticeExists: false,
      });
      assert.equal(result.verdict, "fail");
      assert.deepEqual(result.actions, []);
    }
  }
});

for (const scenario of [
  {
    name: "hand-closed unlabeled PR linking the changed issue",
    state: "CLOSED",
    labels: [],
    linkedIssue: 12,
    issueLabel: "bug",
    checked: false,
  },
  {
    name: "open PR linking only another nonqualifying issue",
    state: "OPEN",
    labels: [],
    linkedIssue: 13,
    issueLabel: "enhancement",
    checked: true,
  },
  {
    name: "gate-closed PR linking only another qualifying issue",
    state: "CLOSED",
    labels: [gateLabel],
    linkedIssue: 13,
    issueLabel: "bug",
    checked: true,
  },
] as const) {
  test(`issue fan-out ignores ${scenario.name}`, async () => {
    const requests: { url: string; method: string }[] = [];
    let enumerated = false;
    let loaded = false;
    const mockFetch: typeof fetch = async (resource, init) => {
      const url = String(resource);
      const method = init?.method ?? "GET";
      requests.push({ url, method });
      let response: unknown;
      if (url === "https://api.github.com/graphql") {
        assert.equal(method, "POST");
        const { query, variables } = JSON.parse(String(init?.body));
        if (query.includes("pullRequests(")) {
          enumerated = true;
          assert.match(query, /states: \$states, labels: \$labels/);
          const matches = variables.states.includes(scenario.state) &&
            (variables.labels === null || variables.labels.some(
              (label: string) => (scenario.labels as readonly string[]).includes(label),
            ));
          response = {
            data: {
              repository: {
                pullRequests: {
                  nodes: matches ? [{ number: 42, state: scenario.state }] : [],
                  pageInfo: { hasNextPage: false },
                },
              },
            },
          };
        } else {
          assert.match(query, /pullRequest\(/);
          assert.equal(variables.number, 42);
          loaded = true;
          response = {
            data: {
              repository: {
                pullRequest: {
                  number: 42,
                  body: `Part of #${scenario.linkedIssue}`,
                  author: { login: "visitor", __typename: "User" },
                  state: scenario.state,
                  isDraft: false,
                  labels: { nodes: scenario.labels.map((name) => ({ name })) },
                  comments: {
                    nodes: [{
                      ...gateComment,
                      author: { login: "github-actions", __typename: "Bot" },
                    }],
                  },
                  closingIssuesReferences: { nodes: [] },
                },
              },
            },
          };
        }
      } else {
        assert.equal(method, "GET", "excluded PRs must cause no writes");
        assert.equal(
          url,
          `https://api.github.com/repos/example/project/issues/${scenario.linkedIssue}`,
        );
        response = {
          number: scenario.linkedIssue,
          repository_url: "https://api.github.com/repos/example/project",
          labels: [{ name: scenario.issueLabel }],
        };
      }
      return new Response(JSON.stringify(response), {
        headers: { "content-type": "application/json" },
      });
    };

    await runIntake({
      eventName: "issues",
      event: { action: "labeled", label: { name: "bug" }, issue: { number: 12 } },
      repository: "example/project",
      allowlist: "maintainer",
      token: ["synthetic", "test", "value"].join("-"),
      fetch: mockFetch,
    });

    assert.ok(enumerated, "the issue event must enumerate PRs");
    assert.equal(loaded, scenario.checked, "only open or gate-labeled candidates are loaded");
    const restRequests = requests.filter(({ url }) => !url.endsWith("/graphql"));
    assert.equal(restRequests.length, scenario.checked ? 1 : 0);
    assert.deepEqual(
      restRequests.filter(({ method }) => method !== "GET"),
      [],
    );
  });
}

test("issue fan-out paginates open and gate-closed PRs without loading closed history", async () => {
  const enumerations: { state: string; cursor: string | null }[] = [];
  const loaded: number[] = [];
  const reopened: number[] = [];
  const mockFetch: typeof fetch = async (resource, init) => {
    const url = String(resource);
    const body = init?.body ? JSON.parse(String(init.body)) : {};
    let response: unknown = {};
    if (url.endsWith("/graphql")) {
      if (body.query.includes("pullRequests(")) {
        assert.match(body.query, /states: \$states, labels: \$labels/);
        const { states, labels, cursor } = body.variables;
        assert.equal(states.length, 1);
        const state = states[0];
        assert.ok(state === "OPEN" || state === "CLOSED");
        assert.deepEqual(labels, state === "CLOSED" ? [gateLabel] : null);
        enumerations.push({ state, cursor });
        const number = (state === "OPEN" ? 40 : 50) + (cursor ? 1 : 0);
        response = {
          data: {
            repository: {
              pullRequests: {
                nodes: [{ number, state }],
                pageInfo: { hasNextPage: !cursor, endCursor: `${state}-next` },
              },
            },
          },
        };
      } else {
        const number = body.variables.number;
        loaded.push(number);
        response = {
          data: {
            repository: {
              pullRequest: {
                number,
                body: "",
                author: { login: "visitor", __typename: "User" },
                state: number < 50 ? "OPEN" : "CLOSED",
                isDraft: false,
                labels: { nodes: number < 50 ? [] : [{ name: gateLabel }] },
                comments: {
                  nodes: [{
                    ...gateComment,
                    author: { login: "github-actions", __typename: "Bot" },
                  }],
                },
                closingIssuesReferences: {
                  nodes: [{
                    number: 12,
                    repository: { nameWithOwner: "example/project" },
                    labels: { nodes: [{ name: "bug" }] },
                  }],
                },
              },
            },
          },
        };
      }
    } else if (init?.method === "PATCH" && /\/pulls\/\d+$/.test(url)) {
      assert.equal(body.state, "open");
      reopened.push(Number(url.split("/").at(-1)));
    } else {
      assert.ok(
        (init?.method === "DELETE" && url.includes(`/labels/${gateLabel}`)) ||
        (init?.method === "PATCH" && url.endsWith(`/comments/${gateComment.id}`)),
        `Unexpected GitHub request: ${init?.method} ${url}`,
      );
    }
    return new Response(JSON.stringify(response));
  };
  await runIntake({
    eventName: "issues",
    event: { action: "labeled", label: { name: "bug" }, issue: { number: 12 } },
    repository: "example/project",
    allowlist: "maintainer",
    token: ["synthetic", "test", "value"].join("-"),
    fetch: mockFetch,
  });
  assert.deepEqual(enumerations, [
    { state: "OPEN", cursor: null },
    { state: "OPEN", cursor: "OPEN-next" },
    { state: "CLOSED", cursor: null },
    { state: "CLOSED", cursor: "CLOSED-next" },
  ]);
  assert.deepEqual(loaded, [40, 41, 50, 51]);
  assert.deepEqual(reopened, [50, 51]);
});
