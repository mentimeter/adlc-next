import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import test from "node:test";
import {
  decide,
  findGateComment,
  isAllowed,
  normalizeActor,
  parseAllowlist,
  parsePartOf,
  runIntake,
} from "./pr-intake.ts";

const marker = "<!-- pr-intake:needs-accepted-issue -->";
const branchMarker = "<!-- pr-intake:branch-gone -->";
const label = "needs-accepted-issue";
const repository = "example/project";
const repositoryUrl = `https://api.github.com/repos/${repository}`;
const gateComment = { id: 71, body: `${marker}\nClosing: no linked issue.` };

function input(overrides: Partial<Parameters<typeof decide>[0]> = {}) {
  return {
    author: "visitor",
    allowlist: "maintainer,dependabot[bot]",
    draft: false,
    state: "open" as const,
    labels: [] as string[],
    linkedIssues: [] as { number: number; labels: string[] }[],
    gateComment: null,
    branchGoneNoticeExists: false,
    ...overrides,
  };
}

function actionTypes(result: ReturnType<typeof decide>) {
  return result.actions.map((action) => action.type);
}

function commentBody(result: ReturnType<typeof decide>) {
  const action = result.actions.find(
    (candidate) =>
      candidate.type === "createComment" || candidate.type === "updateComment",
  );
  assert.ok(action && "body" in action, "expected a visible gate comment");
  return action.body;
}

test("allowlist passes", () => {
  assert.deepEqual([...parseAllowlist(" Maintainer, ,DEPENDABOT[bot], ")], [
    "maintainer",
    "dependabot[bot]",
  ]);
  assert.equal(isAllowed("MAINTAINER", " maintainer "), true);
  assert.equal(isAllowed("maintain", "maintainer"), false);
  for (const author of ["MAINTAINER", "dependabot[bot]"]) {
    const result = decide(input({ author }));
    assert.equal(result.verdict, "pass");
    assert.deepEqual(result.actions, []);
  }
  assert.equal(
    decide(input({ author: "other[bot]" })).verdict,
    "fail",
    "bots have no implicit exemption",
  );
});

test("linked issue passes", () => {
  for (const issueLabel of ["bug", "accepted"]) {
    const result = decide(
      input({ linkedIssues: [{ number: 12, labels: [issueLabel] }] }),
    );
    assert.equal(result.verdict, "pass");
    assert.deepEqual(result.actions, []);
  }
  assert.equal(
    decide(
      input({
        linkedIssues: [
          { number: 11, labels: [] },
          { number: 12, labels: ["accepted"] },
        ],
      }),
    ).verdict,
    "pass",
  );
  assert.deepEqual(parsePartOf("Part of #12\npart OF #34\nPart of #12"), [
    12, 34,
  ]);
  assert.deepEqual(
    parsePartOf("Fixes #12\nPart of other/project#34\nNot part of #0"),
    [],
  );
});

test("failing pr closes", () => {
  for (const linkedIssues of [[], [{ number: 12, labels: ["enhancement"] }]]) {
    const result = decide(input({ linkedIssues }));
    assert.equal(result.verdict, "fail");
    assert.ok(result.reason.trim());
    assert.deepEqual(actionTypes(result), ["addLabel", "createComment", "close"]);
    assert.deepEqual(result.actions[0], { type: "addLabel", label });
    const body = commentBody(result);
    assert.ok(body.includes(marker));
    if (linkedIssues.length) {
      assert.match(body, /#12/);
      assert.match(body, /not.*bug|isn't.*bug|neither.*bug/i);
      assert.match(body, /accepted/i);
    } else {
      assert.match(body, /no linked issue/i);
      assert.match(body, /\.github\/ISSUE_TEMPLATE\/.*bug/);
      assert.match(body, /\.github\/ISSUE_TEMPLATE\/.*feature/);
      assert.match(body, /CONTRIBUTING\.md/);
    }
  }
});

test("skips", () => {
  for (const overrides of [
    { draft: true },
    { allowlist: "" },
    { allowlist: " ,  , " },
    { allowlist: undefined },
  ]) {
    const result = decide(input(overrides));
    assert.equal(result.verdict, "skip");
    assert.deepEqual(result.actions, []);
    assert.ok(result.reason.trim());
  }
});

test("an untriaged bug report does not pass", () => {
  for (const labels of [["needs-triage"], ["needs-triage", "needs-accepted-issue"]]) {
    const result = decide(input({ linkedIssues: [{ number: 12, labels }] }));
    assert.equal(result.verdict, "fail");
    assert.match(result.reason, /#12 is not a bug report and isn't accepted yet/);
    assert.ok(result.actions.some((action) => action.type === "close"));
  }
});

test("lift reopens", () => {
  for (const qualifying of [
    { author: "MAINTAINER" },
    { linkedIssues: [{ number: 12, labels: ["bug"] }] },
    { linkedIssues: [{ number: 12, labels: ["accepted"] }] },
  ]) {
    const result = decide(
      input({ state: "closed", labels: [label], gateComment, ...qualifying }),
    );
    assert.equal(result.verdict, "pass");
    assert.deepEqual(actionTypes(result), [
      "reopen",
      "removeLabel",
      "updateComment",
    ]);
    assert.deepEqual(result.actions[1], { type: "removeLabel", label });
    assert.ok(
      result.actions.some(
        (action) => action.type === "updateComment" && action.id === gateComment.id,
      ),
    );
    const body = commentBody(result);
    assert.ok(body.includes(marker), "keep the marker for later failures");
    assert.match(body.replace(marker, ""), /reopened/i);
    assert.doesNotMatch(body.replace(marker, ""), /closing|no linked issue/i);
    assert.match(body, qualifying.author ? /allowlist|maintainer/i : /#12/);
  }
});

test("fail again", () => {
  const liftedComment = {
    id: gateComment.id,
    body: `${marker}\nReopened because #12 is a bug report.`,
  };
  const result = decide(
    input({
      gateComment: liftedComment,
      linkedIssues: [{ number: 12, labels: [] }],
    }),
  );
  assert.equal(result.verdict, "fail");
  assert.deepEqual(actionTypes(result), ["addLabel", "updateComment", "close"]);
  assert.ok(
    result.actions.some(
      (action) => action.type === "updateComment" && action.id === gateComment.id,
    ),
  );
  assert.match(commentBody(result), /#12/);
  assert.doesNotMatch(commentBody(result).replace(marker, ""), /reopened/i);
});

test("reopen by author", () => {
  const result = decide(input({ labels: [label], gateComment }));
  assert.equal(result.verdict, "fail");
  assert.ok(actionTypes(result).includes("close"));
  assert.ok(!actionTypes(result).includes("createComment"));
  assert.ok(!actionTypes(result).includes("addLabel"));
  assert.match(commentBody(result), /no linked issue/i);
});

test("manual close stays closed", () => {
  for (const priorComment of [null, gateComment]) {
    const result = decide(
      input({
        state: "closed",
        author: "maintainer",
        gateComment: priorComment,
      }),
    );
    assert.ok(!actionTypes(result).includes("reopen"));
    assert.deepEqual(result.actions, []);
  }
});

test("trusted comment", () => {
  assert.equal(
    normalizeActor({ login: "dependabot", __typename: "Bot" }),
    "dependabot[bot]",
  );
  assert.equal(
    normalizeActor({ login: "github-actions[bot]", __typename: "Bot" }),
    "github-actions[bot]",
  );
  assert.equal(
    normalizeActor({ login: "github-actions", __typename: "User" }),
    "github-actions",
  );
  const spoof = {
    id: 70,
    body: marker,
    author: { login: "visitor", __typename: "User" },
  };
  const trusted = {
    ...gateComment,
    author: { login: "github-actions", __typename: "Bot" },
  };
  assert.equal(findGateComment([spoof]), null);
  assert.equal(findGateComment([spoof, trusted])?.id, gateComment.id);
  assert.equal(
    findGateComment([
      {
        ...spoof,
        author: { login: "github-actions", __typename: "User" },
      },
    ]),
    null,
  );
});

type RequestRecord = {
  url: string;
  method: string;
  body: Record<string, unknown>;
};

function fixture(options: {
  body?: string;
  draft?: boolean;
  author?: { login: string; __typename: string };
  state?: "OPEN" | "CLOSED";
  labels?: string[];
  closingIssues?: unknown[];
  comments?: unknown[];
  restComments?: unknown[];
  restIssue?: Record<string, unknown>;
  reopenRefused?: boolean;
} = {}) {
  const requests: RequestRecord[] = [];
  const warnings: string[] = [];
  const pr = {
    number: 42,
    body: options.body ?? "",
    isDraft: options.draft ?? false,
    state: options.state ?? "OPEN",
    author: options.author ?? { login: "visitor", __typename: "User" },
    labels: { nodes: (options.labels ?? []).map((name) => ({ name })) },
    comments: { nodes: options.comments ?? [], pageInfo: { hasNextPage: false } },
    closingIssuesReferences: {
      nodes: options.closingIssues ?? [],
      pageInfo: { hasNextPage: false },
    },
    repository: { nameWithOwner: repository },
  };
  const mockFetch: typeof fetch = async (resource, init) => {
    const url = String(resource);
    const method = init?.method ?? "GET";
    const body = init?.body ? JSON.parse(String(init.body)) : {};
    requests.push({ url, method, body });
    const respond = (value: unknown, status = 200) =>
      new Response(JSON.stringify(value), {
        status,
        headers: { "content-type": "application/json" },
      });
    if (url.endsWith("/graphql")) {
      return respond({
        data: {
          repository: {
            pullRequest: pr,
            pullRequests: {
              nodes: [pr],
              pageInfo: { hasNextPage: false },
            },
          },
        },
      });
    }
    if (method === "GET" && /\/pulls(?:\?|$)/.test(url)) {
      return respond([
        { number: 42, state: pr.state.toLowerCase(), labels: pr.labels.nodes },
      ]);
    }
    if (method === "GET" && /\/issues\/42\/comments(?:\?|$)/.test(url)) {
      return respond(options.restComments ?? []);
    }
    if (method === "GET" && /\/issues\/12(?:\?|$)/.test(url)) {
      return respond(
        options.restIssue ?? {
          number: 12,
          labels: [{ name: "bug" }],
          repository_url: repositoryUrl,
        },
      );
    }
    if (method === "PATCH" && /\/pulls\/42$/.test(url)) {
      return options.reopenRefused && body.state === "open"
        ? respond({ message: "The head branch was deleted." }, 422)
        : respond({ number: 42, state: body.state });
    }
    if (
      (method === "POST" && /\/issues\/42\/(?:comments|labels)$/.test(url)) ||
      (method === "PATCH" && /\/issues\/comments\/\d+$/.test(url)) ||
      (method === "DELETE" && /\/issues\/42\/labels\//.test(url))
    ) {
      return respond({ id: 99 });
    }
    assert.fail(`Unexpected GitHub request: ${method} ${url}`);
  };
  const run = (
    eventName = "pull_request_target",
    event: Record<string, unknown> = { action: "opened", number: 42 },
    ...allowlists: [allowlist?: string]
  ) =>
    runIntake({
      eventName,
      event,
      repository,
      allowlist: allowlists.length ? allowlists[0] : "maintainer",
      token: ["synthetic", "test", "value"].join("-"),
      fetch: mockFetch,
      warn: (message: string) => warnings.push(message),
    });
  const writes = () =>
    requests.filter(
      ({ method, url }) => method !== "GET" && !url.endsWith("/graphql"),
    );
  return { run, requests, writes, warnings };
}

function closingIssue(nameWithOwner = repository, issueLabel = "bug") {
  return {
    number: 12,
    repository: { nameWithOwner },
    labels: { nodes: [{ name: issueLabel }] },
  };
}

test("linked issue passes through GraphQL and Part of REST", async () => {
  for (const options of [
    { closingIssues: [closingIssue()] },
    { closingIssues: [closingIssue(repository, "accepted")] },
    { body: "Part of #12" },
  ]) {
    const api = fixture(options);
    await api.run();
    assert.deepEqual(api.writes(), []);
  }
});

test("failing pr closes: cross-repository references and transferred issues are ignored", async () => {
  for (const options of [
    { closingIssues: [closingIssue("other/project")] },
    {
      body: "Part of #12",
      restIssue: {
        number: 12,
        labels: [{ name: "bug" }],
        repository_url: "https://api.github.com/repos/other/project",
      },
    },
  ]) {
    const api = fixture(options);
    await api.run();
    assert.ok(
      api.writes().some(({ body }) => body.state === "closed"),
      "an issue outside this repository cannot qualify a PR",
    );
  }
});

test("allowlist passes: GraphQL bot author is normalized", async () => {
  const api = fixture({ author: { login: "dependabot", __typename: "Bot" } });
  await api.run(
    "pull_request_target",
    { action: "opened", number: 42 },
    "DEPENDABOT[bot]",
  );
  assert.deepEqual(api.writes(), []);
});

test("trusted comment race rereads before creating and updates the existing comment", async () => {
  const api = fixture({
    restComments: [{ ...gateComment, user: { login: "github-actions[bot]" } }],
  });
  await api.run();
  assert.ok(
    api.requests.some(
      ({ method, url }) => method === "GET" && url.includes("/comments"),
    ),
  );
  assert.equal(
    api.writes().filter(
      ({ method, url }) => method === "POST" && url.endsWith("/comments"),
    ).length,
    0,
  );
  assert.ok(
    api.writes().some(
      ({ method, url, body }) =>
        method === "PATCH" &&
        url.endsWith(`/comments/${gateComment.id}`) &&
        typeof body.body === "string" &&
        /no linked issue/i.test(body.body),
    ),
  );
});

test("branch gone: refusal posts a separately marked notice at most once", async () => {
  for (const alreadyNotified of [false, true]) {
    const notice = {
      id: 72,
      body: `${branchMarker}\nCannot reopen: branch is gone.`,
      author: { login: "github-actions", __typename: "Bot" },
    };
    const api = fixture({
      state: "CLOSED",
      labels: [label],
      closingIssues: [closingIssue()],
      comments: [
        { ...gateComment, author: { login: "github-actions", __typename: "Bot" } },
        ...(alreadyNotified ? [notice] : []),
      ],
      restComments: alreadyNotified
        ? [{ ...notice, user: { login: "github-actions[bot]" } }]
        : [],
      reopenRefused: true,
    });
    await api.run();
    const notices = api.writes().filter(
      ({ body }) =>
        typeof body.body === "string" && body.body.includes(branchMarker),
    );
    assert.equal(notices.length, alreadyNotified ? 0 : 1);
    if (!alreadyNotified) {
      assert.match(String(notices[0].body.body), /branch/i);
      assert.doesNotMatch(String(notices[0].body.body), /\breopened because\b/i);
    }
    assert.ok(
      !api.writes().some(({ method }) => method === "DELETE"),
      "a failed reopen must retain the gate label",
    );
  }
});

test("skips: missing or empty allowlist warns without API calls", async () => {
  for (const allowlist of ["", " , ", undefined]) {
    const api = fixture();
    await api.run(
      "pull_request_target",
      { action: "opened", number: 42 },
      allowlist,
    );
    assert.deepEqual(api.requests, []);
    assert.equal(api.warnings.length, 1);
    assert.match(api.warnings[0], /allowlist/i);
  }
});

test("skips: draft event makes no changes", async () => {
  const api = fixture({ draft: true });
  await api.run();
  assert.deepEqual(api.writes(), []);
});

test("lift reopens: issue label events recheck gate-closed PRs", async () => {
  const api = fixture({
    state: "CLOSED",
    labels: [label],
    closingIssues: [closingIssue()],
    comments: [
      { ...gateComment, author: { login: "github-actions", __typename: "Bot" } },
    ],
  });
  await api.run("issues", {
    action: "labeled",
    label: { name: "bug" },
    issue: { number: 12 },
  });
  assert.ok(api.writes().some(({ body }) => body.state === "open"));
});

test("fail again: issue label removal rechecks open referencing PRs", async () => {
  const api = fixture({ closingIssues: [closingIssue(repository, "enhancement")] });
  await api.run("issues", {
    action: "unlabeled",
    label: { name: "bug" },
    issue: { number: 12 },
  });
  assert.ok(api.writes().some(({ body }) => body.state === "closed"));
});

test("skips: unrelated issue events and non-PR recheck comments", async () => {
  for (const [eventName, event] of [
    [
      "issues",
      {
        action: "labeled",
        label: { name: "question" },
        issue: { number: 12 },
      },
    ],
    [
      "issue_comment",
      {
        action: "created",
        issue: { number: 42 },
        comment: { body: "/recheck-intake" },
      },
    ],
    [
      "issue_comment",
      {
        action: "created",
        issue: { number: 42, pull_request: {} },
        comment: { body: "please /recheck-intake" },
      },
    ],
  ] as const) {
    const api = fixture();
    await api.run(eventName, event);
    assert.deepEqual(api.requests, []);
  }
});

test("reopen by author: recheck command checks the PR", async () => {
  const api = fixture({ labels: [label] });
  await api.run("issue_comment", {
    action: "created",
    issue: { number: 42, pull_request: {} },
    comment: { body: "/recheck-intake please" },
  });
  assert.ok(api.writes().some(({ body }) => body.state === "closed"));
});

test("safety", () => {
  const workflow = readFileSync(
    new URL("../workflows/pr-intake.yml", import.meta.url),
    "utf8",
  );
  assert.match(workflow, /^permissions:\s*\{\s*\}/m);
  for (const permission of [
    "contents: read",
    "pull-requests: write",
    "issues: write",
  ]) {
    assert.ok(workflow.includes(permission));
  }
  for (const trigger of ["pull_request_target:", "issues:", "issue_comment:"]) {
    assert.ok(workflow.includes(trigger));
  }
  for (const action of [
    "opened",
    "reopened",
    "edited",
    "ready_for_review",
    "labeled",
    "unlabeled",
    "created",
  ]) {
    assert.ok(workflow.includes(action));
  }
  assert.match(workflow, /vars\.PR_INTAKE_ALLOWLIST/);
  assert.match(workflow, /node-version:\s*['"]?24['"]?/);
  assert.match(workflow, /run:\s*node \.github\/scripts\/pr-intake\.ts/);
  assert.match(workflow, /persist-credentials:\s*false/);
  assert.doesNotMatch(workflow, /^\s*ref:/m);
  assert.doesNotMatch(workflow, /pull_request\.head|head\.sha|head\.ref/);
  assert.doesNotMatch(workflow, /\bnpm\b|github-script|write-all/);
  for (const match of workflow.matchAll(/secrets\.([A-Za-z_]\w*)/g)) {
    assert.equal(match[1], "GITHUB_TOKEN");
  }
  assert.match(workflow, /GITHUB_TOKEN/);
  const actions = [...workflow.matchAll(/uses:\s*(\S+)/g)].map((match) => match[1]);
  assert.equal(actions.length, 2);
  for (const action of actions) {
    assert.match(action, /^actions\/(?:checkout|setup-node)@[0-9a-f]{40}$/);
  }
  assert.match(workflow, /concurrency:/);
  assert.match(workflow, /group:.*(?:number|issue)/);
  assert.match(workflow, /startsWith\([^)]*\/recheck-intake/);
  assert.match(workflow, /['"]bug['"]/);
  assert.match(workflow, /['"]accepted['"]/);
});
