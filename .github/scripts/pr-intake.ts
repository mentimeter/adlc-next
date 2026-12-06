import { readFileSync } from "node:fs";

const gateLabel = "needs-accepted-issue";
const gateMarker = "<!-- pr-intake:needs-accepted-issue -->";
const branchMarker = "<!-- pr-intake:branch-gone -->";
const api = "https://api.github.com";

type Actor = { login: string; __typename?: string };
type GateComment = { id: number; body: string };
type Comment = {
  id?: number | string;
  databaseId?: number;
  body: string;
  author?: Actor | null;
  user?: Actor | null;
};
type Issue = { number: number; labels: string[] };
type Action =
  | { type: "close" | "reopen" }
  | { type: "addLabel" | "removeLabel"; label: string }
  | { type: "createComment"; body: string }
  | { type: "updateComment"; id: number; body: string };
type DecisionInput = {
  repository?: string;
  author: string;
  allowlist?: string;
  draft: boolean;
  state: "open" | "closed";
  labels: string[];
  linkedIssues: Issue[];
  gateComment: GateComment | null;
  branchGoneNoticeExists: boolean;
};

export function parseAllowlist(value?: string): Set<string> {
  return new Set(
    (value ?? "").split(",").map((login) => login.trim().toLowerCase()).filter(Boolean),
  );
}

export function isAllowed(login: string, allowlist?: string): boolean {
  return parseAllowlist(allowlist).has(login.toLowerCase());
}

export function normalizeActor(actor: Actor): string {
  return actor.__typename === "Bot" && !actor.login.endsWith("[bot]")
    ? `${actor.login}[bot]`
    : actor.login;
}

export function parsePartOf(body: string): number[] {
  return [...new Set(
    [...body.matchAll(/\bpart of\s+#([1-9]\d*)\b/gi)]
      .map((match) => Number(match[1])).filter(Number.isSafeInteger),
  )];
}

function findMarkedComment(comments: Comment[], marker: string): GateComment | null {
  for (const comment of comments) {
    const actor = comment.author ?? comment.user;
    const id = comment.databaseId ?? comment.id;
    if (actor && normalizeActor(actor).toLowerCase() === "github-actions[bot]" &&
        comment.body.includes(marker) && typeof id === "number") {
      return { id, body: comment.body };
    }
  }
  return null;
}

export function findGateComment(comments: Comment[]): GateComment | null {
  return findMarkedComment(comments, gateMarker);
}

export function closedComment(reason: string, repository?: string): string {
  const root = repository ? `https://github.com/${repository}` : "../..";
  return `${gateMarker}
Closing this automatically: ${reason}

- Bug fix: open a [bug report](${root}/issues/new?template=bug_report.yml) using the [.github/ISSUE_TEMPLATE/bug_report.yml](${root}/blob/HEAD/.github/ISSUE_TEMPLATE/bug_report.yml) form. A maintainer triages it first and then adds the \`bug\` label.
- Feature: open a [feature request](${root}/issues/new?template=feature_request.yml) using the [.github/ISSUE_TEMPLATE/feature_request.yml](${root}/blob/HEAD/.github/ISSUE_TEMPLATE/feature_request.yml) form and wait for \`accepted\`.
- See [CONTRIBUTING.md](${root}/blob/HEAD/CONTRIBUTING.md).

Link the issue with \`Fixes #N\`, \`Closes #N\`, \`Resolves #N\` or \`Part of #N\` in the PR description.
This PR reopens automatically once its description links an issue with the \`bug\` or \`accepted\` label, or once a linked issue gets one of those labels.
A link added only in the Development sidebar does not start a check: after you add one, comment \`/recheck-intake\`.`;
}

export function reopenedComment(reason: string): string {
  return `${gateMarker}\nReopened automatically because ${reason}`;
}

export function branchGoneComment(): string {
  return `${branchMarker}
This PR qualifies, but GitHub cannot reopen it because its head branch is gone.
Restore the branch and comment \`/recheck-intake\`, or open a new PR linking the same issue.`;
}

export function decide(input: DecisionInput): {
  verdict: "skip" | "pass" | "fail";
  reason: string;
  actions: Action[];
} {
  const actions: Action[] = [];
  if (!parseAllowlist(input.allowlist).size) {
    return { verdict: "skip", reason: "PR intake allowlist is empty; set PR_INTAKE_ALLOWLIST.", actions };
  }
  if (input.draft) {
    return { verdict: "skip", reason: "Draft PR; mark it ready for review to run intake.", actions };
  }
  const qualifying = input.linkedIssues.find(
    (issue) => issue.labels.some((label) => label === "bug" || label === "accepted"),
  );
  const allowed = isAllowed(input.author, input.allowlist);
  const passes = allowed || Boolean(qualifying);
  const reason = allowed
    ? "the author is on the maintainer allowlist."
    : qualifying
      ? `#${qualifying.number} is a bug report or an accepted issue.`
      : input.linkedIssues.length
        ? input.linkedIssues.map((issue) => `#${issue.number} is not a bug report and isn't accepted yet`).join("; ") + "."
        : "no linked issue.";
  const labeled = input.labels.includes(gateLabel);
  const comment = (body: string) => {
    actions.push(input.gateComment
      ? { type: "updateComment", id: input.gateComment.id, body }
      : { type: "createComment", body });
  };
  if (passes && labeled) {
    if (input.state === "closed") actions.push({ type: "reopen" });
    actions.push({ type: "removeLabel", label: gateLabel });
    comment(input.state === "closed"
      ? reopenedComment(reason)
      : `${gateMarker}\nThis PR now passes intake because ${reason}`);
  } else if (!passes && (input.state === "open" || labeled)) {
    if (!labeled) actions.push({ type: "addLabel", label: gateLabel });
    comment(closedComment(reason, input.repository));
    if (input.state === "open") actions.push({ type: "close" });
  }
  return { verdict: passes ? "pass" : "fail", reason, actions };
}

type Page<T> = {
  nodes: T[];
  pageInfo?: { hasNextPage: boolean; endCursor?: string };
};
type Label = { name: string };
type LinkedIssue = {
  number: number;
  repository: { nameWithOwner: string };
  labels: Page<Label>;
};
type PullRequest = {
  number: number;
  body: string | null;
  author: Actor | null;
  state: "OPEN" | "CLOSED" | "MERGED";
  isDraft: boolean;
  labels: Page<Label>;
  comments: Page<Comment>;
  closingIssuesReferences: Page<LinkedIssue>;
};
type IntakeEvent = {
  action?: string;
  number?: number;
  label?: { name?: string };
  issue?: { number?: number; pull_request?: unknown };
  comment?: { body?: string };
};
type Options = {
  eventName: string;
  event: IntakeEvent;
  repository: string;
  allowlist?: string;
  token: string;
  fetch?: typeof fetch;
  warn?: (message: string) => void;
};

class GitHubError extends Error {
  readonly status: number;
  constructor(status: number, message: string) {
    super(message);
    this.status = status;
  }
}

function githubRequest(options: Pick<Options, "repository" | "token" | "fetch">) {
  if (!/^[\w.-]+\/[\w.-]+$/.test(options.repository) || !options.token) {
    throw new Error("Set GITHUB_REPOSITORY to owner/repository and provide GITHUB_TOKEN.");
  }
  const fetcher = options.fetch ?? fetch;
  return async function request<T>(path: string, method = "GET", body?: unknown): Promise<T> {
    const response = await fetcher(`${api}${path}`, {
      method,
      headers: {
        authorization: `Bearer ${options.token}`,
        accept: "application/vnd.github+json",
        "content-type": "application/json",
        "x-github-api-version": "2022-11-28",
      },
      ...(body === undefined ? {} : { body: JSON.stringify(body) }),
    });
    if (!response.ok) {
      // Do not echo API bodies, which may contain untrusted PR content.
      throw new GitHubError(response.status, `GitHub ${method} ${path} failed (${response.status}); check the token permissions and retry intake.`);
    }
    return response.status === 204 ? undefined as T : await response.json() as T;
  };
}

export async function ensureLabels(
  options: Pick<Options, "repository" | "token" | "fetch">,
): Promise<void> {
  const request = githubRequest(options);
  const path = `/repos/${options.repository}/labels`;
  for (const [name, description] of [
    ["accepted", "Accepted by a maintainer for a contribution."],
    ["needs-triage", "Bug report that a maintainer has not triaged yet."],
    [gateLabel, "Pull request needs a linked bug report or accepted issue."],
  ]) {
    try {
      await request(`${path}/${encodeURIComponent(name)}`);
      continue;
    } catch (error) {
      if (!(error instanceof GitHubError) || error.status !== 404) throw error;
    }
    try {
      await request(path, "POST", { name, description });
    } catch (error) {
      if (!(error instanceof GitHubError) || error.status !== 422) throw error;
    }
  }
}

const pageInfo = "pageInfo { hasNextPage endCursor }";
const labelFields = `nodes { name } ${pageInfo}`;
const issueFields = `number repository { nameWithOwner } labels(first: 100) { ${labelFields} }`;
const commentFields = "databaseId body author { login __typename }";

export async function runIntake(options: Options): Promise<void> {
  const warn = options.warn ?? console.warn;
  if (!parseAllowlist(options.allowlist).size) {
    warn("PR intake allowlist is empty; set PR_INTAKE_ALLOWLIST to enable the gate.");
    return;
  }
  const { event, eventName, repository } = options;
  let number: number | undefined;
  let issueNumber: number | undefined;
  if (eventName === "pull_request_target") {
    if (!["opened", "reopened", "edited", "ready_for_review"].includes(event.action ?? "")) return;
    number = event.number;
  } else if (eventName === "issue_comment") {
    if (event.action !== "created" || !event.issue?.pull_request ||
        !event.comment?.body?.startsWith("/recheck-intake")) return;
    number = event.issue.number;
  } else if (eventName === "issues") {
    if (!["labeled", "unlabeled"].includes(event.action ?? "") ||
        !["bug", "accepted"].includes(event.label?.name ?? "")) return;
    issueNumber = event.issue?.number;
  } else {
    return;
  }
  if (!number && !issueNumber) return;
  const request = githubRequest(options);
  const [owner, repo] = repository.split("/");
  const repoPath = `/repos/${repository}`;
  async function graphql<T>(query: string, variables: Record<string, unknown>): Promise<T> {
    const result = await request<{ data?: T; errors?: unknown[] }>(
      "/graphql", "POST", { query, variables: { owner, repo, ...variables } },
    );
    if (!result.data || result.errors?.length) {
      throw new Error("GitHub GraphQL could not read intake data; check repository access and retry intake.");
    }
    return result.data;
  }
  async function restComments(prNumber: number): Promise<Comment[]> {
    const comments: Comment[] = [];
    for (let page = 1; ; page++) {
      const batch = await request<Comment[]>(
        `${repoPath}/issues/${prNumber}/comments?per_page=100&page=${page}`,
      );
      comments.push(...batch);
      if (batch.length < 100) return comments;
    }
  }
  async function collect<T>(
    initial: Page<T>,
    next: (cursor: string) => Promise<Page<T>>,
  ): Promise<T[]> {
    const nodes = [...initial.nodes];
    let page = initial;
    while (page.pageInfo?.hasNextPage) {
      const cursor = page.pageInfo.endCursor;
      if (!cursor) throw new Error("GitHub omitted a pagination cursor; retry intake.");
      page = await next(cursor);
      nodes.push(...page.nodes);
    }
    return nodes;
  }
  async function loadPR(prNumber: number): Promise<PullRequest> {
    const data = await graphql<{ repository: { pullRequest: PullRequest | null } }>(
      `query($owner: String!, $repo: String!, $number: Int!) {
        repository(owner: $owner, name: $repo) {
          pullRequest(number: $number) {
            number body state isDraft author { login __typename }
            labels(first: 100) { ${labelFields} }
            comments(first: 100) { nodes { ${commentFields} } ${pageInfo} }
            closingIssuesReferences(first: 100) { nodes { ${issueFields} } ${pageInfo} }
          }
        }
      }`, { number: prNumber },
    );
    const pr = data.repository.pullRequest;
    if (!pr) throw new Error(`PR #${prNumber} was not found; check its number and retry intake.`);
    // Drafts and merged PRs need no further reads and must never be changed.
    if (pr.isDraft || pr.state === "MERGED") return pr;
    async function connection<T>(
      field: string,
      fields: string,
      initial: Page<T>,
    ): Promise<Page<T>> {
      const nodes = await collect(initial, async (cursor) => {
        const more = await graphql<{
          repository: { pullRequest: Record<string, Page<T>> };
        }>(
          `query($owner: String!, $repo: String!, $number: Int!, $cursor: String!) {
            repository(owner: $owner, name: $repo) {
              pullRequest(number: $number) {
                ${field}(first: 100, after: $cursor) { nodes { ${fields} } ${pageInfo} }
              }
            }
          }`, { number: prNumber, cursor },
        );
        return more.repository.pullRequest[field];
      });
      return { nodes };
    }
    pr.labels = await connection("labels", "name", pr.labels);
    pr.comments = await connection("comments", commentFields, pr.comments);
    pr.closingIssuesReferences = await connection(
      "closingIssuesReferences", issueFields, pr.closingIssuesReferences,
    );
    return pr;
  }
  async function linkedIssues(pr: PullRequest): Promise<Issue[]> {
    const issues = new Map<number, Issue>();
    for (const issue of pr.closingIssuesReferences.nodes) {
      if (issue.repository.nameWithOwner.toLowerCase() !== repository.toLowerCase()) continue;
      const labels = await collect(issue.labels, async (cursor) => {
        const more = await graphql<{ repository: { issue: { labels: Page<Label> } } }>(
          `query($owner: String!, $repo: String!, $number: Int!, $cursor: String!) {
            repository(owner: $owner, name: $repo) {
              issue(number: $number) { labels(first: 100, after: $cursor) { ${labelFields} } }
            }
          }`, { number: issue.number, cursor },
        );
        return more.repository.issue.labels;
      });
      issues.set(issue.number, { number: issue.number, labels: labels.map((item) => item.name) });
    }
    for (const issue of parsePartOf(pr.body ?? "")) {
      if (issues.has(issue)) continue;
      try {
        const result = await request<{
          number: number; repository_url: string; labels: Label[]; pull_request?: unknown;
        }>(`${repoPath}/issues/${issue}`);
        // A transferred issue can redirect to another repository.
        if (result.repository_url.toLowerCase() !== `${api}${repoPath}`.toLowerCase() ||
            result.pull_request) continue;
        issues.set(result.number, {
          number: result.number, labels: result.labels.map((item) => item.name),
        });
      } catch (error) {
        if (!(error instanceof GitHubError) || ![404, 410].includes(error.status)) throw error;
      }
    }
    return [...issues.values()];
  }
  async function check(pr: PullRequest): Promise<void> {
    if (pr.isDraft || pr.state === "MERGED") return;
    const issues = await linkedIssues(pr);
    // Fan-out checks only actual links, not arbitrary mentions of the issue.
    if (issueNumber && !issues.some((issue) => issue.number === issueNumber)) return;
    const comments = pr.comments.nodes;
    const result = decide({
      repository,
      author: pr.author ? normalizeActor(pr.author) : "",
      allowlist: options.allowlist,
      draft: pr.isDraft,
      state: pr.state === "OPEN" ? "open" : "closed",
      labels: pr.labels.nodes.map((item) => item.name),
      linkedIssues: issues,
      gateComment: findGateComment(comments),
      branchGoneNoticeExists: Boolean(findMarkedComment(comments, branchMarker)),
    });
    for (const action of result.actions) {
      const issuePath = `${repoPath}/issues/${pr.number}`;
      switch (action.type) {
        case "reopen":
          try {
            await request(`${repoPath}/pulls/${pr.number}`, "PATCH", { state: "open" });
          } catch (error) {
            if (!(error instanceof GitHubError) || error.status !== 422) throw error;
            const latest = await restComments(pr.number);
            if (!findMarkedComment(comments, branchMarker) &&
                !findMarkedComment(latest, branchMarker)) {
              await request(`${issuePath}/comments`, "POST", { body: branchGoneComment() });
            }
            // Keep the marker label and closing comment if GitHub refused to reopen.
            return;
          }
          break;
        case "close":
          await request(`${repoPath}/pulls/${pr.number}`, "PATCH", { state: "closed" });
          break;
        case "addLabel":
          await request(`${issuePath}/labels`, "POST", { labels: [action.label] });
          break;
        case "removeLabel":
          try {
            await request(`${issuePath}/labels/${encodeURIComponent(action.label)}`, "DELETE");
          } catch (error) {
            if (!(error instanceof GitHubError) || error.status !== 404) throw error;
          }
          break;
        case "createComment": {
          // Issue fan-out and PR events have different concurrency groups.
          const existing = findGateComment(await restComments(pr.number));
          if (existing) {
            await request(`${repoPath}/issues/comments/${existing.id}`, "PATCH", { body: action.body });
          } else {
            await request(`${issuePath}/comments`, "POST", { body: action.body });
          }
          break;
        }
        case "updateComment":
          await request(`${repoPath}/issues/comments/${action.id}`, "PATCH", { body: action.body });
          break;
      }
    }
  }
  if (number) {
    await check(await loadPR(number));
    return;
  }
  // Enumerate rather than search: search results can lag behind a label change.
  let cursor: string | null = null;
  do {
    const data: {
      repository: { pullRequests: Page<{ number: number; state: string; labels: Page<Label> }> };
    } = await graphql(
      `query($owner: String!, $repo: String!, $cursor: String) {
        repository(owner: $owner, name: $repo) {
          pullRequests(first: 100, after: $cursor, states: [OPEN, CLOSED]) {
            nodes { number state labels(first: 100) { ${labelFields} } } ${pageInfo}
          }
        }
      }`, { cursor },
    );
    const page = data.repository.pullRequests;
    for (const candidate of page.nodes) {
      // Load another label page only when it could still contain the gate label.
      if (candidate.state === "CLOSED" && !candidate.labels.pageInfo?.hasNextPage &&
          !candidate.labels.nodes.some((item) => item.name === gateLabel)) continue;
      const pr = await loadPR(candidate.number);
      if (pr.state === "OPEN" || pr.labels.nodes.some((item) => item.name === gateLabel)) {
        await check(pr);
      }
    }
    cursor = page.pageInfo?.hasNextPage ? page.pageInfo.endCursor ?? null : null;
    if (page.pageInfo?.hasNextPage && !cursor) {
      throw new Error("GitHub omitted a PR pagination cursor; retry intake.");
    }
  } while (cursor);
}

if (import.meta.main) {
  try {
    const eventPath = process.env.GITHUB_EVENT_PATH;
    if (!eventPath) throw new Error("Set GITHUB_EVENT_PATH to the workflow event file and retry intake.");
    const options: Options = {
      eventName: process.env.GITHUB_EVENT_NAME ?? "",
      event: JSON.parse(readFileSync(eventPath, "utf8")) as IntakeEvent,
      repository: process.env.GITHUB_REPOSITORY ?? "",
      token: process.env.GITHUB_TOKEN ?? "",
      allowlist: process.env.PR_INTAKE_ALLOWLIST,
    };
    if (parseAllowlist(options.allowlist).size) await ensureLabels(options);
    await runIntake(options);
  } catch (error) {
    console.error(error instanceof Error ? error.message : "Intake failed; rerun the workflow.");
    process.exitCode = 1;
  }
}
