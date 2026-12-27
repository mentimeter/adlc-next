// Stops a release while any CodeQL alert is open on main.
//
// A pull request dry run passes without reading alerts. A tag push and a manual run fail when at
// least one alert is open, and name each alert with its link. Fixed and dismissed alerts do not block.
import { alertLocation, alertRule, type Alert } from "./codeql-alerts.ts";

export type Verdict =
  | { kind: "pass"; message: string }
  | { kind: "fail"; message: string };

function checkedId(id: number): number {
  if (!Number.isSafeInteger(id) || id <= 0) {
    throw new Error("GitHub returned an invalid alert number; retry the release.");
  }
  return id;
}

export function decide(alerts: Alert[], repository: string): Verdict {
  if (!/^[\w.-]+\/[\w.-]+$/.test(repository)) {
    throw new Error("Set GITHUB_REPOSITORY to owner/repository and retry the release.");
  }
  const open = alerts.filter((alert) => alert.state === undefined || alert.state === "open");
  if (open.length === 0) return { kind: "pass", message: "No open CodeQL alerts on main." };
  const lines = open.map((alert) => {
    const number = checkedId(alert.number);
    const link = `https://github.com/${repository}/security/code-scanning/${number}`;
    return `- ${alertRule(alert)} at ${alertLocation(alert)}: ${link}`;
  });
  return {
    kind: "fail",
    message: `Open CodeQL alerts on main block this release:\n${lines.join("\n")}\n` +
      "Fix or dismiss each alert, then rerun the release.",
  };
}

type Options = { repository: string; event: string; ref: string; token: string; fetch?: typeof fetch };

export async function gate(options: Options): Promise<Verdict> {
  if (options.event === "pull_request") {
    return { kind: "pass", message: "Not a release run, so open CodeQL alerts do not block it." };
  }
  const release = options.event === "workflow_dispatch" ||
    (options.event === "push" && options.ref.startsWith("refs/tags/v"));
  if (!release) {
    return { kind: "pass", message: "Not a release, so open CodeQL alerts do not block it." };
  }
  if (!/^[\w.-]+\/[\w.-]+$/.test(options.repository)) {
    throw new Error("Set GITHUB_REPOSITORY to owner/repository and retry the release.");
  }
  if (!options.token) {
    throw new Error("Provide GITHUB_TOKEN with security-events: read and retry the release.");
  }
  const fetcher = options.fetch ?? fetch;
  const alerts: Alert[] = [];
  for (let page = 1; ; page++) {
    const url = `https://api.github.com/repos/${options.repository}/code-scanning/alerts` +
      `?state=open&ref=refs/heads/main&tool_name=CodeQL&per_page=100${page === 1 ? "" : `&page=${page}`}`;
    const response = await fetcher(url, {
      headers: {
        authorization: `Bearer ${options.token}`,
        accept: "application/vnd.github+json",
        "x-github-api-version": "2022-11-28",
      },
    });
    if (!response.ok) {
      throw new Error(`GitHub answered ${response.status} for the CodeQL alerts of ${options.repository}. ` +
        "Check the token's security-events: read permission and retry the release.");
    }
    const body = await response.json() as unknown;
    if (!Array.isArray(body)) throw new Error("GitHub returned no list of CodeQL alerts; retry the release.");
    alerts.push(...body as Alert[]);
    if (body.length < 100) break;
  }
  return decide(alerts, options.repository);
}

if (import.meta.main) {
  try {
    const event = process.env.GITHUB_EVENT_NAME;
    const ref = process.env.GITHUB_REF;
    if (!event || !ref) {
      throw new Error("GITHUB_EVENT_NAME and GITHUB_REF are not set. Run the CodeQL release gate in GitHub Actions.");
    }
    const verdict = await gate({
      repository: process.env.GITHUB_REPOSITORY ?? "",
      event,
      ref,
      token: process.env.GITHUB_TOKEN ?? "",
    });
    if (verdict.kind === "pass") console.log(verdict.message);
    else {
      console.error(verdict.message);
      process.exitCode = 1;
    }
  } catch (error) {
    console.error(error instanceof Error ? error.message : "The CodeQL release gate failed; retry the release.");
    process.exitCode = 1;
  }
}
