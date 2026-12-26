// Warns when a pull request adds more than THRESHOLD_SECONDS of test time over main.
//
// Run from the repository root:
//   node .github/scripts/test-delta.ts <shard-artifacts-dir> <shards> <timings.json>
//
// The baseline timings file is the one that main saves and that rust-build restores for the
// shard plan. Missing baseline timings print a notice and exit 0. A warning does not fail the step.
import { appendFileSync, readFileSync } from "node:fs";
import { readShards } from "./shard-coverage.ts";
import { collectTimings, readTimings, type Timings } from "./shard-plan.ts";

// A pull request may add at most this many test-seconds over main.
export const THRESHOLD_SECONDS = 30;
// The warning names at most this many of the slowest tests.
export const MAX_NAMED = 10;

export type Increase = {
  identity: string;
  added: number;
  current: number;
  baseline: number;
};

export type Delta = {
  added: number;
  increases: Increase[];
};

// JUnit times hold milliseconds. Round to milliseconds so a sum near the limit compares as written.
const roundMs = (seconds: number) => Math.round(seconds * 1000) / 1000;

export function testDelta(current: Timings, baseline: Timings): Delta {
  const increases: Increase[] = [];
  for (const [identity, seconds] of current) {
    const before = baseline.get(identity) ?? 0;
    const added = roundMs(seconds - before);
    if (added > 0) increases.push({ identity, added, current: seconds, baseline: before });
  }
  increases.sort((a, b) => b.added - a.added || (a.identity < b.identity ? -1 : a.identity > b.identity ? 1 : 0));
  const added = roundMs(increases.reduce((sum, increase) => sum + increase.added, 0));
  return { added, increases };
}

export function formatSeconds(seconds: number): string {
  return `${roundMs(seconds).toFixed(3).replace(/\.?0+$/, "")} s`;
}

function escapeWorkflowData(value: string): string {
  return value.replace(/%/g, "%25").replace(/\r/g, "%0D").replace(/\n/g, "%0A");
}

export function formatWarning(result: Delta): string | undefined {
  if (result.added <= THRESHOLD_SECONDS) return undefined;
  const named = result.increases.slice(0, MAX_NAMED)
    .map((increase) => `${increase.identity} (+${formatSeconds(increase.added)})`)
    .join(", ");
  const more = result.increases.length > MAX_NAMED
    ? ` and ${result.increases.length - MAX_NAMED} more` : "";
  const message = `This pull request adds ${formatSeconds(result.added)} of test time over main, over the ${THRESHOLD_SECONDS} s limit. Slowest added time: ${named}${more}.`;
  return `::warning title=Test time added over ${THRESHOLD_SECONDS} s::${escapeWorkflowData(message)}`;
}

export function formatSummary(result: Delta): string | undefined {
  if (result.added <= THRESHOLD_SECONDS) return undefined;
  const rows = result.increases.slice(0, MAX_NAMED).map((increase, index) =>
    `| ${index + 1} | \`${increase.identity}\` | ${formatSeconds(increase.added)} |`);
  return `### Added test time\n\nThis pull request adds **${formatSeconds(result.added)}** of test time over main, more than ${THRESHOLD_SECONDS} s.\n\n` +
    `| # | Test | Added |\n| --- | --- | --- |\n${rows.join("\n")}\n`;
}

if (import.meta.main) {
  try {
    const [dir, rawCount, timingsPath, ...extra] = process.argv.slice(2);
    if (!dir || !rawCount || !timingsPath || extra.length || !/^[1-9]\d*$/.test(rawCount)) {
      throw new Error("Usage: node .github/scripts/test-delta.ts <shard-artifacts-dir> <shards> <timings.json>");
    }
    const count = Number(rawCount);
    if (!Number.isSafeInteger(count)) throw new Error("Invalid shard count.");
    const junits = readShards(dir, count).map((shard, index) => {
      if (!shard?.junit) throw new Error(`Shard ${index + 1} is missing its junit.xml.`);
      return shard.junit;
    });
    const current = collectTimings(junits);
    let baselineText: string | undefined;
    try {
      baselineText = readFileSync(timingsPath, "utf8");
    } catch (error) {
      if ((error as NodeJS.ErrnoException).code !== "ENOENT") throw error;
    }
    if (baselineText === undefined) {
      console.log(`::notice title=Test time delta not checked::No baseline test timings were found at ${timingsPath}. The check runs after main saves test timings.`);
    } else {
      const result = testDelta(current, readTimings(baselineText));
      const warning = formatWarning(result);
      if (warning) {
        console.log(warning);
        const summary = formatSummary(result);
        const summaryPath = process.env.GITHUB_STEP_SUMMARY;
        if (summary && summaryPath) appendFileSync(summaryPath, summary);
      } else {
        console.log(`Added test time: ${formatSeconds(result.added)} (limit ${THRESHOLD_SECONDS} s).`);
      }
    }
  } catch (error) {
    console.error(error instanceof Error ? error.message : "Test time delta failed.");
    process.exitCode = 1;
  }
}
