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
          response = {
            data: {
              repository: {
                pullRequests: {
                  nodes: [{ number: 42, state: scenario.state }],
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
    assert.ok(loaded, "the candidate must be loaded before filtering");
    const restRequests = requests.filter(({ url }) => !url.endsWith("/graphql"));
    assert.equal(restRequests.length, scenario.checked ? 1 : 0);
    assert.deepEqual(
      restRequests.filter(({ method }) => method !== "GET"),
      [],
    );
  });
}
