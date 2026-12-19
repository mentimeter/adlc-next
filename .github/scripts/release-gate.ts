// Stops a release unless the full CI suite passed on the tagged commit.
//
// A pull request runs only the tests that its changes can affect. A push to main, a merge queue run and a manual
// run test everything. So a release tag needs one such full CI run, on exactly its commit, that passed.
// While such a run is still going, the gate waits for it. Other events, such as a pull request's dry run, pass.
type Run = {
  id: number;
  head_sha: string;
  event: string;
  status: string;
  conclusion: string | null;
  html_url?: string;
  head_repository: { full_name: string } | null;
};

export type Verdict =
  | { kind: "pass"; message: string }
  | { kind: "wait"; message: string }
  | { kind: "fail"; message: string };

// The CI events that run every test. ci-changes.ts selects tests only on pull_request.
const FULL_EVENTS = ["push", "merge_group", "workflow_dispatch"];

// The verdict for the CI runs of one commit. GitHub lists the newest run first.
export function decide(runs: Run[], sha: string, repository: string): Verdict {
  const full = runs.filter((run) => run.head_sha === sha && FULL_EVENTS.includes(run.event) &&
    run.head_repository?.full_name === repository);
  const passed = full.find((run) => run.status === "completed" && run.conclusion === "success");
  if (passed) return { kind: "pass", message: `The full CI suite passed on ${sha}: ${passed.html_url ?? `run ${passed.id}`}.` };
  const running = full.find((run) => run.status !== "completed");
  if (running) return { kind: "wait", message: `The full CI suite is still running on ${sha}: ${running.html_url ?? `run ${running.id}`}.` };
  const failed = full[0];
  if (failed) {
    return {
      kind: "fail",
      message: `The full CI suite did not pass on ${sha} (${failed.conclusion}): ${failed.html_url ?? `run ${failed.id}`}. ` +
        "Fix main, then tag a commit whose CI run passed, or rerun that run if it failed for an outside reason.",
    };
  }
  return {
    kind: "fail",
    message: `No full CI run exists for ${sha}. A newer push can cancel the run of an older commit. ` +
      "Run the CI workflow on main by hand (workflow_dispatch) for this commit, or tag the commit of a passed run.",
  };
}

type Options = { repository: string; sha: string; token: string; fetch?: typeof fetch; sleep?: (ms: number) => Promise<void>; waitMinutes?: number };

export async function gate(options: Options): Promise<Verdict> {
  if (!/^[\w.-]+\/[\w.-]+$/.test(options.repository)) throw new Error("Set GITHUB_REPOSITORY to owner/repository and retry the release.");
  if (!/^[0-9a-f]{40}$/.test(options.sha)) throw new Error("Set GITHUB_SHA to the tagged commit and retry the release.");
  if (!options.token) throw new Error("Provide GITHUB_TOKEN with actions: read and retry the release.");
  const fetcher = options.fetch ?? fetch;
  const sleep = options.sleep ?? ((ms: number) => new Promise((resolve) => setTimeout(resolve, ms)));
  const deadline = Date.now() + (options.waitMinutes ?? 45) * 60_000;
  for (;;) {
    const response = await fetcher(
      `https://api.github.com/repos/${options.repository}/actions/workflows/ci.yml/runs?head_sha=${options.sha}&per_page=100`,
      { headers: { authorization: `Bearer ${options.token}`, accept: "application/vnd.github+json" } },
    );
    if (!response.ok) throw new Error(`GitHub answered ${response.status} for the CI runs of ${options.sha}. Check the token's actions: read permission and retry.`);
    const body = await response.json() as { workflow_runs?: Run[] };
    if (!Array.isArray(body.workflow_runs)) throw new Error("GitHub returned no list of CI runs; retry the release.");
    const verdict = decide(body.workflow_runs, options.sha, options.repository);
    if (verdict.kind !== "wait") return verdict;
    if (Date.now() >= deadline) {
      return { kind: "fail", message: `${verdict.message} It did not finish in time. Rerun the release job when it has passed.` };
    }
    console.log(`${verdict.message} Waiting.`);
    await sleep(30_000);
  }
}

if (import.meta.main) {
  try {
    const event = process.env.EVENT_NAME ?? "";
    const ref = process.env.REF ?? "";
    if (event !== "push" || !ref.startsWith("refs/tags/v")) {
      console.log("Not a release tag, so the release needs no full CI run.");
    } else {
      const verdict = await gate({
        repository: process.env.GITHUB_REPOSITORY ?? "",
        sha: process.env.GITHUB_SHA ?? "",
        token: process.env.GITHUB_TOKEN ?? "",
      });
      if (verdict.kind === "pass") console.log(verdict.message);
      else {
        console.error(verdict.message);
        process.exitCode = 1;
      }
    }
  } catch (error) {
    console.error(error instanceof Error ? error.message : "The release gate failed; retry the release.");
    process.exitCode = 1;
  }
}
