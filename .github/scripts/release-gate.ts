// Stops a release unless the full CI suite passed on the tagged commit.
//
// A pull request runs only the tests that its changes can affect. A push to main, a merge queue run and a manual
// run test everything. So a release tag needs one such full CI run, on exactly its commit, that passed.
// While such a run is still going, the gate waits for it. Other events, such as a pull request's dry run, pass.
import { isFullRun } from "./ci-changes.ts";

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

// How to get a full CI run of exactly the tagged commit. A manual run tests the head of the ref it is given, so
// it must be the tag, not main. It has its own concurrency group, so a newer push to main cannot cancel it.
function runOnTag(tag: string): string {
  return `Run the CI workflow by hand on the tag (gh workflow run ci.yml --ref ${tag}), then rerun the release when it has passed.`;
}

// The verdict for the CI runs of one commit. GitHub lists the newest run first.
export function decide(runs: Run[], sha: string, repository: string, tag: string): Verdict {
  const full = runs.filter((run) => run.head_sha === sha && isFullRun(run.event) &&
    run.head_repository?.full_name === repository);
  const passed = full.find((run) => run.status === "completed" && run.conclusion === "success");
  if (passed) return { kind: "pass", message: `The full CI suite passed on ${sha}: ${passed.html_url ?? `run ${passed.id}`}.` };
  const running = full.find((run) => run.status !== "completed");
  if (running) return { kind: "wait", message: `The full CI suite is still running on ${sha}: ${running.html_url ?? `run ${running.id}`}.` };
  const last = full[0];
  if (last?.conclusion === "cancelled") {
    return {
      kind: "fail",
      message: `The full CI run on ${sha} was cancelled, for example by a newer push to main: ${last.html_url ?? `run ${last.id}`}. ${runOnTag(tag)}`,
    };
  }
  if (last) {
    return {
      kind: "fail",
      message: `The full CI suite did not pass on ${sha} (${last.conclusion}): ${last.html_url ?? `run ${last.id}`}. ` +
        `Fix main and tag a commit whose CI run passed. If the run failed for an outside reason, ${runOnTag(tag).replace(/^R/, "r")}`,
    };
  }
  return {
    kind: "fail",
    message: `No full CI run exists for ${sha}. A push of several commits runs CI only on the last one. ${runOnTag(tag)}`,
  };
}

type Options = { repository: string; sha: string; tag: string; token: string; fetch?: typeof fetch; sleep?: (ms: number) => Promise<void>; waitMinutes?: number };

export async function gate(options: Options): Promise<Verdict> {
  if (!/^[\w.-]+\/[\w.-]+$/.test(options.repository)) throw new Error("Set GITHUB_REPOSITORY to owner/repository and retry the release.");
  if (!/^[0-9a-f]{40}$/.test(options.sha)) throw new Error("Set GITHUB_SHA to the tagged commit and retry the release.");
  if (!/^v[\w.+-]+$/.test(options.tag)) throw new Error("Set GITHUB_REF_NAME to the release tag and retry the release.");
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
    const verdict = decide(body.workflow_runs, options.sha, options.repository, options.tag);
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
    // The runner sets these for every step, so a workflow edit cannot turn the gate off by dropping a variable.
    // Without them the gate cannot tell whether this is a release, so it stops.
    const event = process.env.GITHUB_EVENT_NAME;
    const ref = process.env.GITHUB_REF;
    if (!event || !ref) {
      throw new Error("GITHUB_EVENT_NAME and GITHUB_REF are not set. Run the release gate in GitHub Actions.");
    }
    if (event !== "push" || !ref.startsWith("refs/tags/v")) {
      console.log("Not a release tag, so the release needs no full CI run.");
    } else {
      const verdict = await gate({
        repository: process.env.GITHUB_REPOSITORY ?? "",
        sha: process.env.GITHUB_SHA ?? "",
        tag: process.env.GITHUB_REF_NAME ?? "",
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
