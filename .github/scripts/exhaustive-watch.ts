// Reports the nightly full exhaustive checks on main as one marked issue, in the same way
// main-watch.ts reports a red main. A failed run opens or updates the issue; a green run comments
// and closes it.
type Comment = { body: string; user?: { login: string } };
type Issue = Comment & { number: number; labels: { name: string }[]; pull_request?: unknown };
type Check = { name: string; outcome: string };
type Input = {
  repository: string;
  ref: string;
  runId: number;
  runAttempt: number;
  headSha: string;
  result: string;
  checks: Check[];
  issue: Issue | null;
  comments: Comment[];
};
type Action =
  | { type: "createIssue"; title: string; body: string; labels: string[] }
  | { type: "updateIssue"; title: string; labels: string[] }
  | { type: "createComment"; body: string }
  | { type: "close" };
type Options = {
  repository: string;
  token: string;
  ref: string;
  runId: number;
  runAttempt: number;
  headSha: string;
  result: string;
  checks: Check[];
  fetch?: typeof fetch;
};

const api = "https://api.github.com";
const labels = [
  { name: "main-red", color: "b60205", description: "CI on main is red on a required platform. Fix or revert before merging." },
];
const watchMarker = /<!-- exhaustive-watch:v1 run=\d+:\d+ -->/;
const bot = "github-actions[bot]";

function validateRepository(repository: string): void {
  if (!/^[\w.-]+\/[\w.-]+$/.test(repository)) {
    throw new Error("Set GITHUB_REPOSITORY to owner/repository and retry the exhaustive watch.");
  }
}

function checkedId(id: number, name: string): number {
  if (!Number.isSafeInteger(id) || id <= 0) {
    throw new Error(`GitHub returned an invalid ${name}; check the run and retry the exhaustive watch.`);
  }
  return id;
}

function checkedSha(sha: string): string {
  if (!/^[a-fA-F0-9]{40}$/.test(sha)) {
    throw new Error("GitHub returned an invalid commit SHA; check the run and retry the exhaustive watch.");
  }
  return sha;
}

function isWatchIssue(issue: Issue | null): issue is Issue {
  return Boolean(issue && !("pull_request" in issue) &&
    issue.user?.login === bot && watchMarker.test(issue.body));
}

function safeName(name: string): string {
  return name.replace(/[^A-Za-z0-9 ()/,._-]/g, "?").slice(0, 100);
}

function safeOutcome(outcome: string): string {
  return outcome.replace(/[^A-Za-z0-9_-]/g, "?").slice(0, 40);
}

export function decide(input: Input): { actions: Action[] } {
  validateRepository(input.repository);
  const actions: Action[] = [];
  if (input.ref !== "refs/heads/main") return { actions };
  if (input.result !== "success" && input.result !== "failure") return { actions };
  const runId = checkedId(input.runId, "run identifier");
  const attempt = checkedId(input.runAttempt, "run attempt");
  const headSha = checkedSha(input.headSha);
  const issue = isWatchIssue(input.issue) ? input.issue : null;
  const marker = `<!-- exhaustive-watch:v1 run=${runId}:${attempt} -->`;
  if (issue && (issue.body.includes(marker) || input.comments.some((comment) =>
    comment.user?.login === bot && comment.body.includes(marker),
  ))) return { actions };
  const root = `https://github.com/${input.repository}`;
  const sha7 = headSha.slice(0, 7);
  const links = `[Run](${root}/actions/runs/${runId}) at [${sha7}](${root}/commit/${headSha}).

See [the red-main rule](${root}/blob/main/CONTRIBUTING.md#a-red-main).`;
  if (input.result === "success") {
    if (issue) {
      actions.push({
        type: "createComment",
        body: `${marker}\nNightly exhaustive checks on main are green again.\n\n${links}`,
      });
      actions.push({ type: "close" });
    }
    return { actions };
  }
  const failed = input.checks.filter((check) => check.outcome !== "success");
  const summary = failed.length
    ? `${failed.map((check) => safeName(check.name)).join(", ")} failed`
    : "nightly exhaustive checks failed";
  const suffix = ` at ${sha7}`;
  const title = `main: ${summary.slice(0, 200 - "main: ".length - suffix.length)}${suffix}`;
  const checks = failed.length
    ? failed.map((check) =>
      `- ${safeName(check.name)}: ${safeOutcome(check.outcome)}`,
    ).join("\n")
    : input.checks.map((check) => `- ${safeName(check.name)}: ${safeOutcome(check.outcome)}`).join("\n");
  const body = `${marker}\nNightly exhaustive full checks on main failed: ${summary}.\n\n` +
    `${checks ? `${checks}\n\n` : ""}${links}`;
  if (issue) {
    actions.push({
      type: "updateIssue",
      title,
      labels: [...issue.labels.map((item) => item.name).filter((name) => name !== "main-red"), "main-red"],
    });
    actions.push({ type: "createComment", body });
  } else {
    actions.push({ type: "createIssue", title, body, labels: ["main-red"] });
  }
  return { actions };
}

class GitHubError extends Error {
  readonly status: number;
  constructor(status: number, message: string) {
    super(message);
    this.status = status;
  }
}

function githubRequest(options: Options) {
  validateRepository(options.repository);
  if (!options.token) {
    throw new Error("Provide GITHUB_TOKEN and retry the exhaustive watch.");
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
      // Never echo API bodies: they can contain untrusted issue or check text.
      throw new GitHubError(
        response.status,
        `GitHub ${method} ${path} failed (${response.status}); check the token permissions and retry the exhaustive watch.`,
      );
    }
    return response.status === 204 ? undefined as T : await response.json() as T;
  };
}

export async function runWatch(options: Options): Promise<void> {
  const request = githubRequest(options);
  checkedId(options.runId, "run identifier");
  checkedId(options.runAttempt, "run attempt");
  checkedSha(options.headSha);
  const repoPath = `/repos/${options.repository}`;
  for (const label of labels) {
    try {
      await request(`${repoPath}/labels/${label.name}`);
      continue;
    } catch (error) {
      if (!(error instanceof GitHubError) || error.status !== 404) throw error;
    }
    try {
      await request(`${repoPath}/labels`, "POST", label);
    } catch (error) {
      // Another invocation may have created the label since the read.
      if (!(error instanceof GitHubError) || error.status !== 422) throw error;
    }
  }
  async function list<T>(path: string): Promise<T[]> {
    const items: T[] = [];
    for (let page = 1; ; page++) {
      const batch = await request<T[]>(`${path}${page === 1 ? "" : `&page=${page}`}`);
      items.push(...batch);
      if (batch.length < 100) return items;
    }
  }
  const issues = await list<Issue>(`${repoPath}/issues?state=open&creator=${bot}&per_page=100`);
  const issue = issues.find(isWatchIssue) ?? null;
  const issuePath = issue ? `${repoPath}/issues/${checkedId(issue.number, "issue number")}` : "";
  const comments = issue ? await list<Comment>(`${issuePath}/comments?per_page=100`) : [];
  const result = decide({
    repository: options.repository,
    ref: options.ref,
    runId: options.runId,
    runAttempt: options.runAttempt,
    headSha: options.headSha,
    result: options.result,
    checks: options.checks,
    issue,
    comments,
  });
  for (const action of result.actions) {
    switch (action.type) {
      case "createIssue":
        await request(`${repoPath}/issues`, "POST", { title: action.title, body: action.body, labels: action.labels });
        break;
      case "updateIssue":
        await request(issuePath, "PATCH", { title: action.title, labels: action.labels });
        break;
      case "createComment":
        await request(`${issuePath}/comments`, "POST", { body: action.body });
        break;
      case "close":
        await request(issuePath, "PATCH", { state: "closed" });
        break;
    }
  }
}

if (import.meta.main) {
  const checks: Check[] = [
    { name: "levels-exhaustive", outcome: process.env.LEVELS_OUTCOME ?? "" },
    { name: "glob-exhaustive", outcome: process.env.GLOB_OUTCOME ?? "" },
  ];
  try {
    await runWatch({
      repository: process.env.GITHUB_REPOSITORY ?? "",
      token: process.env.GITHUB_TOKEN ?? "",
      ref: process.env.GITHUB_REF ?? "",
      runId: Number(process.env.GITHUB_RUN_ID ?? ""),
      runAttempt: Number(process.env.GITHUB_RUN_ATTEMPT ?? ""),
      headSha: process.env.GITHUB_SHA ?? "",
      result: process.env.RESULT ?? "",
      checks,
    });
  } catch (error) {
    console.error(error instanceof Error ? error.message : "Exhaustive watch failed; rerun the workflow.");
    process.exitCode = 1;
  }
}
