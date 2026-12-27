// Syncs open CodeQL alerts on main to one issue per alert.
//
// Each issue carries a hidden marker with its alert number, so a re-run creates no duplicate issue.
// The script closes the marked issue of an alert that is no longer open, because it is fixed or dismissed.
const api = "https://api.github.com";
const label = { name: "codeql", color: "d93f0b", description: "Open CodeQL code scanning alert on main." };

export type Alert = {
  number: number;
  state?: string;
  rule: {
    id: string;
    severity?: string | null;
    security_severity_level?: string | null;
    description?: string | null;
  };
  most_recent_instance?: {
    location?: { path?: string | null; start_line?: number | null } | null;
  } | null;
};
type Issue = { number: number; body: string | null; user?: { login?: string } | null; pull_request?: unknown };
type Input = { repository: string; alerts: Alert[]; issues: Issue[] };
type Action =
  | { type: "createIssue"; title: string; body: string; labels: string[] }
  | { type: "closeIssue"; number: number };
type Options = { repository: string; token: string; fetch?: typeof fetch };

function validateRepository(repository: string): void {
  if (!/^[\w.-]+\/[\w.-]+$/.test(repository)) {
    throw new Error("Set GITHUB_REPOSITORY to owner/repository and retry the CodeQL alert sync.");
  }
}

function checkedId(id: number): number {
  if (!Number.isSafeInteger(id) || id <= 0) {
    throw new Error("GitHub returned an invalid identifier; check the alert and retry the CodeQL alert sync.");
  }
  return id;
}

function singleLine(value: string): string {
  return value.replace(/[\u0000-\u001f\u007f]+/g, "?");
}

function codeSpan(value: string): string {
  const clean = singleLine(value);
  if (!clean.includes("`")) return `\`${clean}\``;
  return `\`\` ${clean.replace(/`/g, " ")} \`\``;
}

function alertPath(alert: Alert): string {
  const path = alert.most_recent_instance?.location?.path;
  return typeof path === "string" && path.trim() ? singleLine(path) : "unknown file";
}

export function alertRule(alert: Alert): string {
  const id = alert.rule?.id;
  if (typeof id !== "string" || !id.trim()) {
    throw new Error("GitHub returned a CodeQL alert with no rule; rerun the CodeQL alert sync.");
  }
  return singleLine(id);
}

export function alertLocation(alert: Alert): string {
  const path = alertPath(alert);
  const line = alert.most_recent_instance?.location?.start_line;
  if (typeof line === "number" && Number.isSafeInteger(line) && line > 0) return `${path}:${line}`;
  return path;
}

function markerFor(number: number): string {
  return `<!-- codeql-alert:v1 ${number} -->`;
}

function markerAlert(issue: Issue): number | undefined {
  if ("pull_request" in issue || issue.user?.login !== "github-actions[bot]") return undefined;
  const matches = [...(issue.body ?? "").matchAll(/<!-- codeql-alert:v1 (\d+) -->/g)];
  if (!matches.length) return undefined;
  return checkedId(Number(matches[0][1]));
}

function truncate(value: string, limit: number): string {
  return value.length <= limit ? value : value.slice(0, limit - 1) + "…";
}

export function decide(input: Input): { actions: Action[] } {
  validateRepository(input.repository);
  const root = `https://github.com/${input.repository}`;
  const open = new Map<number, Alert>();
  for (const alert of input.alerts) {
    if (alert.state !== undefined && alert.state !== "open") continue;
    const number = checkedId(alert.number);
    alertRule(alert);
    open.set(number, alert);
  }
  const tracked = new Map<number, Issue[]>();
  for (const issue of input.issues) {
    const alert = markerAlert(issue);
    if (alert === undefined) continue;
    checkedId(issue.number);
    const list = tracked.get(alert);
    if (list) list.push(issue);
    else tracked.set(alert, [issue]);
  }
  const actions: Action[] = [];
  for (const [number, issues] of tracked) {
    if (open.has(number)) continue;
    for (const issue of issues) actions.push({ type: "closeIssue", number: issue.number });
  }
  for (const [number, alert] of open) {
    if (tracked.has(number)) continue;
    const rule = alertRule(alert);
    const path = alertPath(alert);
    const location = alertLocation(alert);
    const severity = singleLine(String(alert.rule?.security_severity_level ?? alert.rule?.severity ?? "unknown"));
    const link = `${root}/security/code-scanning/${number}`;
    const title = truncate(`CodeQL: ${rule} in ${path}`, 200);
    const body = `${markerFor(number)}
CodeQL found ${codeSpan(rule)} in ${codeSpan(location)}.

- Severity: ${severity}
- Location: ${codeSpan(location)}
- Alert: ${link}

Fix the finding or dismiss the alert. This issue closes when the alert is fixed or dismissed.`;
    actions.push({ type: "createIssue", title, body, labels: [label.name] });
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
  if (!options.token) throw new Error("Provide GITHUB_TOKEN and retry the CodeQL alert sync.");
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
      // Never echo API bodies: they can contain untrusted alert or issue content.
      throw new GitHubError(response.status, `GitHub ${method} ${path} failed (${response.status}); check the token permissions and retry the CodeQL alert sync.`);
    }
    return response.status === 204 ? undefined as T : await response.json() as T;
  };
}

export async function runSync(options: Options): Promise<void> {
  const request = githubRequest(options);
  const repoPath = `/repos/${options.repository}`;
  try {
    await request(`${repoPath}/labels/${label.name}`);
  } catch (error) {
    if (!(error instanceof GitHubError) || error.status !== 404) throw error;
    try {
      await request(`${repoPath}/labels`, "POST", label);
    } catch (createError) {
      // Another invocation may have created the label since the read.
      if (!(createError instanceof GitHubError) || createError.status !== 422) throw createError;
    }
  }
  async function list<T>(path: string): Promise<T[]> {
    const items: T[] = [];
    for (let page = 1; ; page++) {
      const batch = await request<T[]>(`${path}${page === 1 ? "" : `&page=${page}`}`);
      if (!Array.isArray(batch)) {
        throw new Error("GitHub returned no list; retry the CodeQL alert sync.");
      }
      items.push(...batch);
      if (batch.length < 100) return items;
    }
  }
  const alerts = await list<Alert>(
    `${repoPath}/code-scanning/alerts?state=open&ref=refs/heads/main&tool_name=CodeQL&per_page=100`,
  );
  const issues = await list<Issue>(`${repoPath}/issues?state=open&creator=github-actions[bot]&per_page=100`);
  const result = decide({ repository: options.repository, alerts, issues });
  for (const action of result.actions) {
    switch (action.type) {
      case "createIssue":
        await request(`${repoPath}/issues`, "POST", { title: action.title, body: action.body, labels: action.labels });
        break;
      case "closeIssue":
        await request(`${repoPath}/issues/${checkedId(action.number)}`, "PATCH", { state: "closed" });
        break;
    }
  }
}

if (import.meta.main) {
  try {
    await runSync({
      repository: process.env.GITHUB_REPOSITORY ?? "",
      token: process.env.GITHUB_TOKEN ?? "",
    });
  } catch (error) {
    console.error(error instanceof Error ? error.message : "CodeQL alert sync failed; rerun the workflow.");
    process.exitCode = 1;
  }
}
