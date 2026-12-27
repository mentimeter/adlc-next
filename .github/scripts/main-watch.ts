type Run = {
  id: number;
  run_attempt: number;
  head_sha: string;
  head_branch: string;
  event: string;
  status: string;
  conclusion: string | null;
  head_repository: { full_name: string } | null;
  path?: string;
};
type Job = { id: number; name: string; conclusion: string; html_url?: string };
type Comment = { body: string; user?: { login: string } };
type Issue = Comment & { number: number; labels: { name: string }[]; pull_request?: unknown };
type Input = {
  repository: string;
  runs: Run[];
  jobs: Job[];
  issue: Issue | null;
  comments: Comment[];
  // Jobs of the run the open issue last recorded, read only when every decisive run is green.
  recorded?: Job[];
  // Jobs of every decisive green run of each watched workflow, read when an issue is open.
  passedJobs?: Job[];
};
type Action =
  | { type: "createIssue"; title: string; body: string; labels: string[] }
  | { type: "updateIssue"; title: string; labels: string[] }
  | { type: "createComment"; body: string }
  | { type: "close" };
type Options = { repository: string; token: string; fetch?: typeof fetch };

const api = "https://api.github.com";
const labels = [
  { name: "main-red", color: "b60205", description: "CI on main is red on a required platform. Fix or revert before merging." },
  { name: "main-windows", color: "fbca04", description: "CI on main fails only on Windows. A signal, not a block." },
];
const watchMarker = /<!-- main-watch:v1 run=\d+:\d+ -->/;
const failedConclusions = ["failure", "timed_out", "cancelled", "startup_failure"];
const inconclusive = ["cancelled", "skipped", "neutral", "stale", "action_required"];
const decisiveEvents = ["push", "workflow_dispatch", "schedule"];
const watchSources = [
  { workflow: "ci.yml", events: ["push", "workflow_dispatch"] },
  { workflow: "codeql.yml", events: ["push", "workflow_dispatch", "schedule"] },
];

function validateRepository(repository: string): void {
  if (!/^[\w.-]+\/[\w.-]+$/.test(repository)) {
    throw new Error("Set GITHUB_REPOSITORY to owner/repository and retry the main watch.");
  }
}

function checkedId(id: number): number {
  if (!Number.isSafeInteger(id) || id <= 0) {
    throw new Error("GitHub returned an invalid identifier; check the run and retry the main watch.");
  }
  return id;
}

function decisiveRun(runs: Run[], repository: string): Run | undefined {
  for (const run of runs) {
    if (!decisiveEvents.includes(run.event) ||
        run.head_branch !== "main" || run.head_repository?.full_name !== repository) continue;
    if (run.status !== "completed") {
      // A re-run replaces the previous attempt; do not fall back to an older run.
      if (run.run_attempt > 1) return;
      continue;
    }
    if (run.conclusion === null || inconclusive.includes(run.conclusion)) {
      // A cancelled re-run hides the attempt it replaced; an older run is not its result.
      if (run.run_attempt > 1) return;
      continue;
    }
    return run;
  }
}

// The newest decisive run of each watched workflow, newest first. A newer green run of one workflow
// never hides a failed run of the other workflow.
export function decisiveRuns(runs: Run[], repository: string): Run[] {
  const byWorkflow = new Map<string, Run[]>();
  for (const run of runs) {
    const key = run.path ?? "";
    const group = byWorkflow.get(key);
    if (group) group.push(run);
    else byWorkflow.set(key, [run]);
  }
  const latest: Run[] = [];
  for (const group of byWorkflow.values()) {
    const run = decisiveRun(group, repository);
    if (run) latest.push(run);
  }
  latest.sort((a, b) => b.id - a.id);
  return latest;
}

// The run and attempt of the last marker the watch wrote on the issue.
function recordedRun(issue: Issue, comments: Comment[]): { id: number; attempt: number } | undefined {
  let last: RegExpMatchArray | undefined;
  for (const text of [issue.body, ...comments.filter((comment) =>
    comment.user?.login === "github-actions[bot]").map((comment) => comment.body)]) {
    for (const match of text.matchAll(/<!-- main-watch:v1 run=(\d+):(\d+) -->/g)) last = match;
  }
  return last ? { id: checkedId(Number(last[1])), attempt: checkedId(Number(last[2])) } : undefined;
}

function isWatchIssue(issue: Issue | null): issue is Issue {
  return Boolean(issue && !("pull_request" in issue) &&
    issue.user?.login === "github-actions[bot]" && watchMarker.test(issue.body));
}

export function decide(input: Input): { actions: Action[] } {
  validateRepository(input.repository);
  const actions: Action[] = [];
  const decisive = decisiveRuns(input.runs, input.repository);
  if (!decisive.length) return { actions };
  for (const candidate of decisive) {
    checkedId(candidate.id);
    checkedId(candidate.run_attempt);
    if (!/^[a-fA-F0-9]{40}$/.test(candidate.head_sha)) {
      throw new Error("GitHub returned an invalid commit SHA; check the run and retry the main watch.");
    }
  }
  const failedRun = decisive.find((candidate) => candidate.conclusion !== "success");
  const run = failedRun ?? decisive[0];
  const issue = isWatchIssue(input.issue) ? input.issue : null;
  const marker = `<!-- main-watch:v1 run=${run.id}:${run.run_attempt} -->`;
  if (issue && (issue.body.includes(marker) || input.comments.some((comment) =>
    comment.user?.login === "github-actions[bot]" && comment.body.includes(marker),
  ))) return { actions };
  const root = `https://github.com/${input.repository}`;
  const sha7 = run.head_sha.slice(0, 7);
  const links = `[Run](${root}/actions/runs/${run.id}) at [${sha7}](${root}/commit/${run.head_sha}).

See [the red-main rule](${root}/blob/main/CONTRIBUTING.md#a-red-main).`;
  if (!failedRun) {
    // A green run that did not run a job the issue recorded as failed, such as a Linux-only
    // run after a Windows failure, says nothing about that job. Leave the issue open.
    const passed = new Set((input.passedJobs ?? input.jobs)
      .filter((job) => job.conclusion === "success").map((job) => job.name));
    if (issue && !(input.recorded ?? []).some((job) =>
      failedConclusions.includes(job.conclusion) && !passed.has(job.name))) {
      actions.push({ type: "createComment", body: `${marker}\nCI on main is green again.\n\n${links}` });
      actions.push({ type: "close" });
    }
    return { actions };
  }
  const failed = input.jobs.filter((job) => failedConclusions.includes(job.conclusion));
  const name = (job: Job) => job.name.replace(/[^A-Za-z0-9 ()/,._-]/g, "?");
  const label = failed.length && failed.every((job) => /^rust \(windows-latest(?:\)|,)/.test(job.name))
    ? "main-windows" : "main-red";
  const summary = !input.jobs.length ? "workflow file invalid or no jobs ran"
    : failed.length ? `${failed.map(name).join(", ")} failed` : "CI failed";
  const suffix = ` at ${sha7}`;
  const title = `main: ${summary.slice(0, 200 - "main: ".length - suffix.length)}${suffix}`;
  const jobs = failed.map((job) =>
    `- [${name(job)}](${root}/actions/runs/${run.id}/job/${checkedId(job.id)})`,
  ).join("\n");
  const body = `${marker}\n${summary}.\n\n${jobs ? `${jobs}\n\n` : ""}${links}`;
  if (issue) {
    actions.push({
      type: "updateIssue", title,
      labels: [...issue.labels.map((item) => item.name).filter((name) =>
        name !== "main-red" && name !== "main-windows"), label],
    });
    actions.push({ type: "createComment", body });
  } else {
    actions.push({ type: "createIssue", title, body, labels: [label] });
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
  if (!options.token) throw new Error("Provide GITHUB_TOKEN and retry the main watch.");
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
      // Never echo API bodies: they can contain untrusted run or issue content.
      throw new GitHubError(response.status, `GitHub ${method} ${path} failed (${response.status}); check the token permissions and retry the main watch.`);
    }
    return response.status === 204 ? undefined as T : await response.json() as T;
  };
}

export async function runWatch(options: Options): Promise<void> {
  const request = githubRequest(options);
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
  // One list per watched workflow and per event that decides main. A fork can name its branch main,
  // so its pull_request runs share head_branch main; an unfiltered page could hold only those.
  const runs: Run[] = [];
  for (const source of watchSources) {
    for (const event of source.events) {
      const { workflow_runs: batch } = await request<{ workflow_runs: Run[] }>(
        `${repoPath}/actions/workflows/${source.workflow}/runs?branch=main&event=${event}&per_page=30`,
      );
      runs.push(...batch);
    }
  }
  // Newest first, as GitHub lists them. A run id grows with each new run.
  runs.sort((a, b) => b.id - a.id);
  const decisive = decisiveRuns(runs, options.repository);
  if (!decisive.length) return;
  async function list<T>(path: string): Promise<T[]> {
    const items: T[] = [];
    for (let page = 1; ; page++) {
      const batch = await request<T[]>(`${path}${page === 1 ? "" : `&page=${page}`}`);
      items.push(...batch);
      if (batch.length < 100) return items;
    }
  }
  const issues = await list<Issue>(`${repoPath}/issues?state=open&creator=github-actions[bot]&per_page=100`);
  const issue = issues.find(isWatchIssue) ?? null;
  const issuePath = issue ? `${repoPath}/issues/${checkedId(issue.number)}` : "";
  const comments = issue ? await list<Comment>(`${issuePath}/comments?per_page=100`) : [];
  async function jobsOf(id: number, attempt: number): Promise<Job[]> {
    const jobs: Job[] = [];
    const jobsPath = `${repoPath}/actions/runs/${checkedId(id)}/attempts/${checkedId(attempt)}/jobs?per_page=100`;
    for (let page = 1; ; page++) {
      const batch = await request<{ jobs: Job[] }>(`${jobsPath}${page === 1 ? "" : `&page=${page}`}`);
      jobs.push(...batch.jobs);
      if (batch.jobs.length < 100) return jobs;
    }
  }
  const failedRun = decisive.find((run) => run.conclusion !== "success");
  const jobs = failedRun ? await jobsOf(failedRun.id, failedRun.run_attempt) : [];
  const passedJobs: Job[] = [];
  if (!failedRun && issue) {
    for (const run of decisive) passedJobs.push(...await jobsOf(run.id, run.run_attempt));
  }
  const recorded = issue && !failedRun ? recordedRun(issue, comments) : undefined;
  const recordedJobs = recorded ? await jobsOf(recorded.id, recorded.attempt) : [];
  const result = decide({
    repository: options.repository, runs, jobs, issue, comments, recorded: recordedJobs, passedJobs,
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
  try {
    await runWatch({
      repository: process.env.GITHUB_REPOSITORY ?? "",
      token: process.env.GITHUB_TOKEN ?? "",
    });
  } catch (error) {
    console.error(error instanceof Error ? error.message : "Main watch failed; rerun the workflow.");
    process.exitCode = 1;
  }
}
