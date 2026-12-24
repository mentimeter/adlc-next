import assert from "node:assert/strict";
import { execFileSync } from "node:child_process";
import { mkdirSync, mkdtempSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import test from "node:test";
import { fileURLToPath } from "node:url";

const read = (path: string) => readFileSync(new URL(`../workflows/${path}`, import.meta.url), "utf8");
const platforms = read("platforms.yml");
const ci = read("ci.yml");

function job(workflow: string, name: string): string {
  const lines = workflow.split("\n");
  const start = lines.indexOf(`  ${name}:`);
  assert.notEqual(start, -1, `missing job ${name}`);
  const next = lines.findIndex((line, index) => index > start && /^ {2}[\w-]+:$/.test(line));
  return lines.slice(start, next === -1 ? undefined : next).join("\n");
}

type Event = {
  event_name: string; action?: string; label?: string; labels?: string[]; platforms?: string;
};

// Evaluates a GitHub expression with the operators these workflows use. String
// comparison in GitHub ignores case; the label names here are lower case.
function evaluate(
  expression: string, event: Event, needs: Record<string, { outputs: Record<string, string> }> = {},
): unknown {
  const github = {
    event_name: event.event_name, run_id: 99,
    event: { action: event.action, label: { name: event.label }, pull_request: { number: 7 } },
  };
  const js = expression.replaceAll("github.event.pull_request.labels.*.name", "labels");
  return new Function("github", "inputs", "labels", "contains", "always", "needs", `return (${js});`)(
    github, { platforms: event.platforms }, event.labels ?? [],
    (list: string[] | string, value: string) => typeof list === "string" ? list.includes(value) : list.includes(value),
    () => true, needs,
  );
}

function condition(workflow: string, name: string): string {
  const text = job(workflow, name);
  const lines = text.split("\n");
  const start = lines.indexOf("    if: >-");
  assert.notEqual(start, -1, `${name} has no folded if`);
  const body: string[] = [];
  for (const line of lines.slice(start + 1)) {
    if (!line.startsWith("      ")) break;
    body.push(line.trim());
  }
  return body.join(" ");
}

function group(name: string): string {
  const match = job(platforms, name).match(/^ {6}group: ci-platforms-[\w-]+?-(?:\$\{\{ matrix\.slice \}\}-)?\$\{\{ (.+) \}\}$/m);
  assert.ok(match, `${name} has no concurrency group`);
  assert.match(job(platforms, name), /^ {6}cancel-in-progress: true$/m);
  return match[1];
}

const windows = ["windows-lint", "windows-tests", "windows-conformance", "windows"];
const macosJobs = ["macos"];
const cases: { event: Event; macos: boolean; windows: boolean }[] = [
  { event: { event_name: "pull_request", action: "labeled", label: "ci:mac", labels: ["ci:mac"] }, macos: true, windows: false },
  { event: { event_name: "pull_request", action: "labeled", label: "ci:windows", labels: ["ci:windows"] }, macos: false, windows: true },
  // Adding one platform label does not restart the other platform's suite.
  { event: { event_name: "pull_request", action: "labeled", label: "ci:windows", labels: ["ci:mac", "ci:windows"] }, macos: false, windows: true },
  { event: { event_name: "pull_request", action: "labeled", label: "bug", labels: ["ci:mac", "ci:windows", "bug"] }, macos: false, windows: false },
  { event: { event_name: "pull_request", action: "synchronize", labels: ["ci:mac", "ci:windows"] }, macos: true, windows: true },
  { event: { event_name: "pull_request", action: "synchronize", labels: ["ci:windows"] }, macos: false, windows: true },
  { event: { event_name: "pull_request", action: "synchronize", labels: ["bug"] }, macos: false, windows: false },
  { event: { event_name: "pull_request", action: "reopened", labels: ["ci:mac"] }, macos: true, windows: false },
  { event: { event_name: "workflow_dispatch", platforms: "all" }, macos: true, windows: true },
  { event: { event_name: "workflow_dispatch", platforms: "macos" }, macos: true, windows: false },
  { event: { event_name: "workflow_dispatch", platforms: "windows" }, macos: false, windows: true },
];

test("labels and manual runs pick the suites", () => {
  for (const { event, macos, windows: wantWindows } of cases) {
    for (const name of macosJobs) {
      assert.equal(Boolean(evaluate(condition(platforms, name), event)), macos, `${name} ${JSON.stringify(event)}`);
    }
    for (const name of windows) {
      assert.equal(Boolean(evaluate(condition(platforms, name), event)), wantWindows, `${name} ${JSON.stringify(event)}`);
    }
  }
  assert.match(condition(platforms, "windows"), /^always\(\) && /);
});

test("only pull request runs that want a job share its concurrency group", () => {
  for (const { event, macos, windows: wantWindows } of cases) {
    const shared = (want: boolean) => event.event_name === "pull_request" && want ? 7 : 99;
    for (const name of macosJobs) {
      assert.equal(evaluate(group(name), event), shared(macos), `${name} ${JSON.stringify(event)}`);
    }
    for (const name of windows.slice(0, 3)) {
      assert.equal(evaluate(group(name), event), shared(wantWindows), `${name} ${JSON.stringify(event)}`);
    }
  }
  assert.match(job(platforms, "windows-tests"), /group: ci-platforms-windows-tests-\$\{\{ matrix\.slice \}\}-/);
});

test("the platform workflow runs pull request code with a read-only token", () => {
  assert.match(platforms, /^on:\n {2}pull_request:\n {4}types: \[labeled, synchronize, reopened\]\n {2}workflow_dispatch:\n/m);
  assert.doesNotMatch(platforms, /pull_request_target|workflow_run|secrets\.|write/);
  assert.match(platforms, /^permissions:\n {2}contents: read\n\n/m);
  for (const name of ["macos", "windows-lint", "windows-tests", "windows-conformance"]) {
    assert.match(job(platforms, name), /persist-credentials: false/);
  }
});

test("the platform suites run the same steps as the required Linux jobs", () => {
  // The steps, without the blank lines and comments before the next job.
  const steps = (text: string) => text.slice(text.indexOf("    steps:")).replace(/(?:\n(?: {2}#.*)?)+$/, "");
  const mac = steps(job(platforms, "macos"));
  const nextest = "      - name: cargo nextest\n" +
    "        # The guard test fails, not skips, when the git-isolation setup script did not run.\n" +
    "        env:\n          ADLC_TEST_REQUIRE_GIT_ISOLATION: 1\n" +
    "        run: cargo nextest run --locked --workspace --profile ci\n\n";
  assert.ok(mac.includes(nextest));
  const build = job(ci, "rust-build");
  const shards = job(ci, "rust-tests");
  const setup = mac.slice(0, mac.indexOf("      - name: cargo fmt"));
  const plain = "      - uses: ./.github/actions/rust-setup\n";
  // Linux runs the macOS steps other than nextest in two jobs: lint, then binary conformance.
  const ownLint = "      # Clippy only checks the code and builds no binary, so this job keeps its own cache;\n" +
    "      # otherwise the lint job, finishing first, saves a cache without the conformance build.\n" +
    "      - uses: ./.github/actions/rust-setup\n        with:\n          tests: 'false'\n          cache-key: rust-lint\n";
  const lint = steps(job(ci, "rust-lint"));
  assert.ok(lint.includes(ownLint));
  const conformance = steps(job(ci, "rust-conformance"));
  assert.ok(conformance.startsWith(setup));
  assert.equal(mac.replace(nextest, ""), `${lint.replace(ownLint, plain)}\n\n${conformance.slice(setup.length)}`);
  const ownCache = "      # This job builds the test binaries, which the conformance job does not, so it keeps its own\n" +
    "      # cache; otherwise the conformance job, finishing first, saves a cache without them.\n" +
    "      - uses: ./.github/actions/rust-setup\n        with:\n          cache-key: rust-tests\n";
  assert.ok(steps(build).includes(ownCache));
  assert.ok(steps(build).replace(ownCache, plain).startsWith(setup));
  const noCache = "      # The tests still run cargo, rustc and node in their fixtures, but the shards compile\n" +
    "      # nothing of the workspace, so they restore no cargo cache.\n" +
    "      - uses: ./.github/actions/rust-setup\n        with:\n          cache: 'false'\n";
  assert.ok(steps(shards).includes(noCache));
  assert.ok(steps(shards).replace(noCache, plain).startsWith(setup));
  // The build job archives the tests once, and every shard runs its slice of that archive.
  assert.match(build, /^ {4}timeout-minutes: 30$/m);
  // A pull request builds and lists only the crates and tests that ci-changes.ts selects.
  assert.match(build, /^ {6}PACKAGES: \$\{\{ needs\.changes\.outputs\.packages \}\}\n {6}SELECT_FILTER: \$\{\{ needs\.changes\.outputs\.filter \}\}$/m);
  assert.match(build, /^ {10}cargo nextest archive --locked \$PACKAGES --profile ci --archive-file "\$RUNNER_TEMP\/nextest-archive\.tar\.zst"$/m);
  assert.match(build, /^ {10}name: nextest-archive\n(?: {10}#.*\n)* {10}path: \|\n {12}\$\{\{ runner\.temp \}\}\/nextest-archive\.tar\.zst\n {12}\$\{\{ runner\.temp \}\}\/shard-plan\/$/m);
  assert.match(build, /^ {10}cargo nextest list --locked \$PACKAGES --profile ci -E "\$SELECT_FILTER" --message-format json > "\$RUNNER_TEMP\/shard-plan\/list\.json"$/m);
  // The build job counts the shards, up to 12, and the test matrix takes that list.
  assert.match(build, /^ {10}shards=\$\(node \.github\/scripts\/shard-plan\.ts count "\$RUNNER_TEMP\/shard-plan\/list\.json" "\$RUNNER_TEMP\/shard-plan\/timings\.json" 12\)$/m);
  assert.match(build, /^ {6}shards: \$\{\{ steps\.shards\.outputs\.shards \}\}$/m);
  assert.match(build, /^ {10}path: \$\{\{ runner\.temp \}\}\/shard-plan\/timings\.json\n {10}key: test-timings-\$\{\{ github\.run_id \}\}-\$\{\{ github\.run_attempt \}\}\n {10}restore-keys: test-timings-$/m);
  assert.match(build, /if-no-files-found: error/);
  assert.match(shards, /^ {10}name: nextest-archive\n {10}path: \$\{\{ runner\.temp \}\}$/m);
  assert.match(shards, /^ {4}timeout-minutes: 30$/m);
  assert.match(shards, /^ {8}shard: \$\{\{ fromJSON\(needs\.rust-build\.outputs\.shards\) \}\}$/m);
  assert.match(shards, /^ {6}fail-fast: false$/m);
  assert.match(shards, /run: cargo nextest run --archive-file "\$RUNNER_TEMP\/nextest-archive\.tar\.zst" --workspace-remap \. --extract-to \. --extract-overwrite --profile ci -E "\$SHARD_FILTER"$/m);
  assert.match(shards, /run: cargo nextest list --binaries-metadata target\/nextest\/binaries-metadata\.json --cargo-metadata target\/nextest\/cargo-metadata\.json --workspace-remap \. --profile ci -E "\$SELECT_FILTER" --message-format json > target\/nextest\/ci\/list\.json/);
  assert.match(shards, /^ {10}SELECT_FILTER: \$\{\{ needs\.changes\.outputs\.filter \}\}$/m);
  assert.match(shards, /name: nextest-shard-\$\{\{ matrix\.shard \}\}/);
  assert.match(shards, /target\/nextest\/ci\/junit\.xml/);
  assert.match(shards, /if-no-files-found: error/);
  assert.match(shards, /overwrite: true/);
  assert.match(shards, /shards: \$\{\{ steps\.count\.outputs\.shards \}\}/);
  assert.match(shards, /shards=\$\{\{ strategy\.job-total \}\}/);
  assert.match(job(platforms, "macos"), /^ {4}name: on request \/ rust \(macos-latest\)$/m);
  assert.match(job(platforms, "macos"), /^ {4}runs-on: macos-latest$/m);
});

// Each shard runs the step's script on the same list and timings, so together they run each test once,
// and the longest tests land in different shards.
test("the shards pick disjoint tests that cover the list, split by time", () => {
  const shards = job(ci, "rust-tests");
  const start = shards.indexOf("      - name: Pick the shard's tests\n");
  assert.notEqual(start, -1, "missing step Pick the shard's tests");
  const step = shards.slice(start, shards.indexOf("\n      - ", start + 1));
  assert.match(step, /^ {10}SHARD: \$\{\{ matrix\.shard \}\}\n {10}SHARDS: \$\{\{ strategy\.job-total \}\}$/m);
  const script = step.slice(step.indexOf("        run: |\n") + "        run: |\n".length)
    .split("\n").map((line) => line.replace(/^ {10}/, "")).join("\n");
  const root = fileURLToPath(new URL("../..", import.meta.url));
  const dir = mkdtempSync(join(tmpdir(), "shard-pick-"));
  try {
    mkdirSync(join(dir, "shard-plan"));
    const names = ["slow_a", "slow_b", ...Array.from({ length: 10 }, (_, index) => `fast_${index}`)];
    writeFileSync(join(dir, "shard-plan", "list.json"), JSON.stringify({ "rust-suites": { bin: {
      "binary-id": "bin", testcases: Object.fromEntries(names.map((name) => [name, { "filter-match": { status: "matches" } }])),
    } } }));
    writeFileSync(join(dir, "shard-plan", "timings.json"), JSON.stringify(Object.fromEntries(
      names.map((name) => [`bin ${name}`, name.startsWith("slow") ? 60 : 1]))));
    const pick = (shard: number, total: number) => {
      const env = join(dir, `env-${shard}-${total}`);
      execFileSync("bash", ["-e", "-c", script], { cwd: root, env: { ...process.env, SHARD: `${shard}`, SHARDS: `${total}`, RUNNER_TEMP: dir, GITHUB_ENV: env } });
      const line = readFileSync(env, "utf8");
      assert.match(line, /^SHARD_FILTER=[^\n]+\n$/);
      return [...line.matchAll(/test\(=(\w+)\)/g)].map((match) => match[1]);
    };
    for (const total of [1, 2, 3]) {
      const picked = Array.from({ length: total }, (_, index) => pick(index + 1, total));
      assert.deepEqual(picked.flat().sort(), [...names].sort(), `${total} shards`);
      if (total > 1) assert.ok(picked.every((tests) => tests.filter((name) => name.startsWith("slow")).length <= 1), `${total} shards`);
    }
  } finally {
    rmSync(dir, { recursive: true, force: true });
  }
});

test("the Linux tests run in at most 12 shards, counted from the selected tests", () => {
  assert.match(job(ci, "rust-tests"), /^ {8}shard: \$\{\{ fromJSON\(needs\.rust-build\.outputs\.shards\) \}\}$/m);
  assert.match(job(ci, "rust-build"), /shard-plan\.ts count "\$RUNNER_TEMP\/shard-plan\/list\.json" "\$RUNNER_TEMP\/shard-plan\/timings\.json" 12\)$/m);
});

// A shard compiles nothing, so it frees no disk and its tests start as soon as the archive is
// in place. A background watcher records the free disk, and the step after the tests prints the
// lowest value, so a log shows how close a shard came to full.
test("the test shards watch the free disk and start the tests without a cleanup", () => {
  const shards = job(ci, "rust-tests");
  const names = [...shards.matchAll(/^ {6}- (?:name|uses): (.+)$/gm)].map((match) => match[1]);
  const at = (name: string) => {
    const index = names.indexOf(name);
    assert.notEqual(index, -1, `missing step ${name}`);
    return index;
  };
  const order = ["Watch the free disk", "Hostile global git config", "Hostile personal settings", "Download the test archive", "Pick the shard's tests", "Make the scratch folder", "cargo nextest", "Disk use after the tests"];
  for (let index = 1; index < order.length; index++) {
    assert.equal(at(order[index]), at(order[index - 1]) + 1, `${order[index]} must follow ${order[index - 1]}`);
  }
  const step = (name: string) => {
    const start = shards.indexOf(`      - name: ${name}\n`);
    const end = shards.indexOf("\n      - ", start + 1);
    return shards.slice(start, end === -1 ? undefined : end);
  };
  // A shard compiles nothing: it runs the archive of the build job.
  assert.doesNotMatch(shards, /cargo (?:build|test|nextest run --no-run)|--locked|--workspace /);
  assert.doesNotMatch(shards, /sudo rm/);
  assert.match(step("Make the scratch folder"), /^ {8}run: mkdir -p target\/tmp$/m);
  assert.match(step("Watch the free disk"), /^ {10}nohup bash -c '[^'\n]*df [^'\n]*' > "\$RUNNER_TEMP\/free-disk\.log" 2>&1 &$/m);
  const after = step("Disk use after the tests");
  assert.match(after, /^ {8}if: always\(\)$/m);
  assert.match(after, /sort -n "\$RUNNER_TEMP\/free-disk\.log" \| head -n 1/);
});

// The macOS job runs every step in one job. Nextest took 23 to 26 minutes there, and
// conformance takes a few more, so 30 minutes cut it off before it (#634).
test("the macOS job has time for conformance after nextest", () => {
  const limit = job(platforms, "macos").match(/^ {4}timeout-minutes: (\d+)$/m);
  assert.ok(limit, "the macos job has no timeout-minutes");
  assert.ok(Number(limit[1]) >= 45, `macOS timeout is ${limit[1]} minutes; it needs at least 45`);
});

// A cold Windows runner compiles for about 20 minutes before the first test starts. Whole
// test slices took 33 to 68 minutes and conformance took 18 to 28, so 20 minutes cut them off.
test("the Windows test and conformance jobs have time to compile and run", () => {
  for (const [name, minimum] of [["windows-tests", 90], ["windows-conformance", 45]] as const) {
    const limit = job(platforms, name).match(/^ {4}timeout-minutes: (\d+)$/m);
    assert.ok(limit, `the ${name} job has no timeout-minutes`);
    assert.ok(Number(limit[1]) >= minimum, `${name} timeout is ${limit[1]} minutes; it needs at least ${minimum}`);
  }
});

// A skipped job still reports its check, and GitHub counts a skipped required check as
// passed, so an on-request job must never share a name with a CI check.
test("no on-request check can stand in for a CI check", () => {
  const names = [...platforms.matchAll(/^ {4}name: (.+)$/gm)].map((match) => match[1]);
  assert.equal(names.length, 5);
  for (const name of names) assert.ok(name.startsWith("on request / "), name);
  const ciNames = [...ci.matchAll(/^ {4}name: (.+)$/gm)].map((match) => match[1]);
  for (const name of names) assert.ok(!ciNames.includes(name), name);
});

test("CI requires every Linux Rust job, runs the Python tests on macOS and runs no Windows job", () => {
  const result = job(ci, "rust");
  assert.match(result, /^ {4}name: rust \(ubuntu-latest\)$/m);
  assert.match(result, /^ {4}needs: \[changes, rust-lint, rust-conformance, rust-tests\]$/m);
  assert.match(result, /^ {4}if: always\(\)$/m);
  assert.match(result, /LINT: \$\{\{ needs\.rust-lint\.result \}\}/);
  assert.match(result, /CONFORMANCE: \$\{\{ needs\.rust-conformance\.result \}\}/);
  assert.match(result, /TESTS: \$\{\{ needs\.rust-tests\.result \}\}/);
  assert.match(result, /pattern: nextest-shard-\*/);
  assert.match(result, /SHARDS: \$\{\{ needs\.rust-tests\.outputs\.shards \}\}/);
  assert.match(result, /node \.github\/scripts\/shard-coverage\.ts shard-artifacts "\$SHARDS"/);
  for (const name of ["changes", "rust", "rust-lint", "rust-conformance", "rust-build", "rust-tests", "scripts", "secret-scan"]) {
    assert.match(job(ci, name), /runs-on: ubuntu-latest/);
  }
  assert.doesNotMatch(ci, /windows/);
  assert.doesNotMatch(ci.replace(job(ci, "python-macos"), ""), /macos/);
  assert.match(ci, /^on:\n {2}push:\n {4}branches: \[main\]\n {2}pull_request:\n {2}merge_group:\n {2}workflow_dispatch:\n/m);
});

test("only the Linux result job has the required Rust check name", () => {
  const jobs = [...ci.matchAll(/^ {2}(rust(?:-[\w-]+)?):$/gm)].map((match) => match[1]);
  assert.deepEqual(jobs, ["rust-lint", "rust-conformance", "rust-build", "rust-tests", "rust"]);
  const names = jobs.map((name) => job(ci, name).match(/^ {4}name: (.+)$/m)?.[1]);
  for (const name of names) assert.ok(name?.startsWith("rust (ubuntu-latest"), name);
  assert.equal(names.filter((name) => name === "rust (ubuntu-latest)").length, 1);
  assert.equal(names.at(-1), "rust (ubuntu-latest)");
});

// A required check must always report. GitHub leaves a required check pending forever when its
// job never starts, and counts a skipped one as passed, so a required job is never skipped.
test("every required check runs on every event and reports", () => {
  for (const name of ["rust", "secret-scan"]) {
    const text = job(ci, name);
    const condition = text.match(/^ {4}if: (.+)$/m)?.[1];
    assert.ok(condition === undefined || condition === "always()", `${name}: ${condition}`);
  }
  assert.doesNotMatch(job(ci, "secret-scan"), /^ {4}needs:/m);
  assert.doesNotMatch(ci, /^ {4}paths(-ignore)?:/m);
  assert.doesNotMatch(ci, /^ {2}pull_request:\n {4}/m);
});

test("the Rust jobs skip only on the plan, and the result job passes a skip only when the plan allows it", () => {
  for (const [name, needs] of [["rust-lint", "changes"], ["rust-conformance", "changes"], ["rust-build", "changes"], ["rust-tests", "[changes, rust-build]"]]) {
    const text = job(ci, name);
    assert.ok(text.includes(`\n    needs: ${needs}\n`), `${name} must need ${needs}`);
    assert.match(text, /^ {4}if: needs\.changes\.outputs\.rust == 'true'$/m);
  }
  const result = job(ci, "rust");
  assert.match(result, /CHANGES: \$\{\{ needs\.changes\.result \}\}/);
  assert.match(result, /RUST: \$\{\{ needs\.changes\.outputs\.rust \}\}/);
  // Every later step of the result job runs only when the Rust jobs ran.
  const steps = result.split(/\n {6}- /).slice(2);
  assert.ok(steps.length > 0);
  for (const step of steps) assert.match(step, /^ {8}if: steps\.result\.outputs\.ran == 'true'$/m, step);
  const plan = job(ci, "changes");
  assert.doesNotMatch(plan, /^ {4}if:/m);
  assert.match(plan, /run: node \.github\/scripts\/ci-changes\.ts/);
  // A shallow clone has no merge base, and the three-dot diff fails.
  assert.match(plan, /^ {10}fetch-depth: 0$/m);
});

// Runs the step that decides the required result on each mix of job results. Only a passed plan
// lets the Rust jobs skip, and then only all of them. Every other mix needs every job to pass.
test("the result job passes only when every Linux job passes, or the plan skips them all", () => {
  const result = job(ci, "rust");
  const start = result.indexOf("      - name: Require every Linux job to pass\n");
  assert.notEqual(start, -1, "missing step Require every Linux job to pass");
  const step = result.slice(start, result.indexOf("\n      - ", start + 1));
  const script = step.slice(step.indexOf("        run: |\n") + "        run: |\n".length)
    .split("\n").map((line) => line.replace(/^ {10}/, "")).join("\n");
  // Every job that the result needs is an input of the step, so no job can fail without notice.
  const needs = result.match(/^ {4}needs: \[(.+)\]$/m)?.[1].split(", ") ?? [];
  const inputs = Object.fromEntries([...step.matchAll(/^ {10}(\w+): \$\{\{ needs\.([\w-]+)\.result \}\}$/gm)].map((match) => [match[2], match[1]]));
  assert.deepEqual(Object.keys(inputs).sort(), [...needs].sort());
  const rust = ["rust-lint", "rust-conformance", "rust-tests"];
  assert.deepEqual(needs.filter((name) => name !== "changes").sort(), [...rust].sort());
  const dir = mkdtempSync(join(tmpdir(), "rust-result-"));
  try {
    let run = 0;
    const decide = (changes: string, plan: string, results: Record<string, string>) => {
      const output = join(dir, `output-${run++}`);
      writeFileSync(output, "");
      const env: NodeJS.ProcessEnv = { ...process.env, GITHUB_OUTPUT: output, RUST: plan, [inputs.changes]: changes };
      for (const name of rust) env[inputs[name]] = results[name];
      try {
        execFileSync("bash", ["-e", "-c", script], { env, stdio: "pipe" });
      } catch {
        return "fail";
      }
      return readFileSync(output, "utf8").trim();
    };
    const all = (value: string) => Object.fromEntries(rust.map((name) => [name, value]));
    const one = (name: string, value: string) => ({ ...all("success"), [name]: value });
    const cases: [string, string, string, Record<string, string>, string][] = [
      ["every job passes", "success", "true", all("success"), "ran=true"],
      ["the plan skips every Rust job", "success", "false", all("skipped"), "ran=false"],
      ["the plan fails", "failure", "", all("skipped"), "fail"],
      ["the plan is cancelled", "cancelled", "", all("skipped"), "fail"],
      ["the plan fails after it chose the Rust jobs", "failure", "true", all("success"), "fail"],
      ["the plan needs Rust but every job skipped", "success", "true", all("skipped"), "fail"],
      ["the plan skips Rust but a job ran", "success", "false", one("rust-lint", "skipped"), "fail"],
    ];
    for (const name of rust) {
      for (const value of ["failure", "cancelled", "skipped"]) {
        cases.push([`${name} is ${value}`, "success", "true", one(name, value), "fail"]);
      }
      cases.push([`only ${name} skips without the plan`, "success", "false", { ...all("skipped"), [name]: "success" }, "fail"]);
    }
    for (const [name, changes, plan, results, expected] of cases) {
      assert.equal(decide(changes, plan, results), expected, name);
    }
  } finally {
    rmSync(dir, { recursive: true, force: true });
  }
});

// The release builds the CLI and its npm packages. Site and app dependencies are not part of it.
test("the release workflow never installs workspace or app dependencies", () => {
  const release = read("release.yml");
  assert.doesNotMatch(release, /apps\//);
  assert.doesNotMatch(release, /\b(pnpm|yarn|bun|corepack)\b/);
  assert.doesNotMatch(release, /\bnpm (ci|i|add|install-ci-test|it)\b/);
  const installs = [...release.matchAll(/\bnpm install\b.*$/gm)].map((match) => match[0]);
  assert.equal(installs.length, 1);
  // The one install runs in a fresh folder outside the checkout, from the packed release tarballs.
  assert.match(release, /project=\$\(mktemp -d "\$RUNNER_TEMP\/npm-install\.XXXXXX"\)\n\s+cd "\$project"/);
});

// The site build runs on the plan, needs no registry token and is never a required check.
test("the site job builds on the plan with a frozen lockfile and no registry token", () => {
  const site = job(ci, "site");
  assert.match(site, /^ {4}name: site$/m);
  assert.match(site, /^ {4}needs: changes$/m);
  assert.match(site, /^ {4}if: needs\.changes\.outputs\.site == 'true'$/m);
  assert.match(site, /runs-on: ubuntu-latest/);
  assert.match(site, /run: pnpm install --frozen-lockfile$/m);
  assert.match(site, /run: pnpm --filter site build$/m);
  assert.doesNotMatch(site, /secrets\.|NODE_AUTH_TOKEN|NPM_TOKEN|registry-url/);
  // A required job may not need the site job, so a skipped site build never blocks a pull request.
  for (const name of ["rust", "secret-scan"]) assert.doesNotMatch(job(ci, name), /^ {4}needs: .*\bsite\b/m);
});

test("CI plants a hostile personal settings file before every Rust test and conformance run", () => {
  for (const [workflow, name, runner] of [
    [ci, "rust-conformance", "conformance (ADLC_NEXT_BIN)"],
    [ci, "rust-tests", "cargo nextest"],
    [platforms, "macos", "cargo nextest"],
    [platforms, "windows-tests", "cargo nextest"],
    [ci, "python-macos", "cargo nextest"],
    [platforms, "windows-conformance", "conformance (ADLC_NEXT_BIN)"],
  ] as const) {
    const text = job(workflow, name);
    const hostile = text.indexOf("run: bash scripts/hostile-personal-settings.sh ");
    const target = text.indexOf(`- name: ${runner}`);
    assert.ok(hostile !== -1 && target !== -1 && hostile < target, `${name} must plant hostile personal settings before ${runner}`);
  }
  const script = fileURLToPath(new URL("../../scripts/hostile-personal-settings.sh", import.meta.url));
  const dir = mkdtempSync(join(tmpdir(), "hostile-personal-settings-"));
  try {
    const target = join(dir, ".config", "adlc", "settings.json");
    execFileSync("bash", [script, dir]);
    const written = readFileSync(target, "utf8");
    assert.throws(() => JSON.parse(written), "hostile settings must be invalid JSON");
    // Re-running on its own marker file succeeds.
    execFileSync("bash", [script, dir]);
    assert.equal(readFileSync(target, "utf8"), written);
    // Refuses to overwrite a person's real file.
    const real = mkdtempSync(join(tmpdir(), "real-personal-settings-"));
    try {
      const realTarget = join(real, ".config", "adlc", "settings.json");
      execFileSync("bash", ["-c", 'mkdir -p "$(dirname "$1")" && printf "%s\\n" "$2" > "$1"', "sh", realTarget, '{"pullRequest":{"hold":true}}']);
      assert.throws(() => execFileSync("bash", [script, real], { stdio: "pipe" }));
      assert.equal(readFileSync(realTarget, "utf8"), '{"pullRequest":{"hold":true}}\n');
    } finally {
      rmSync(real, { recursive: true, force: true });
    }
  } finally {
    rmSync(dir, { recursive: true, force: true });
  }
});

// rust-cache does not read the root manifest, so the setup action adds its hash to the cache key.
test("the Rust cache key follows the root manifest but not the workspace version", () => {
  const action = readFileSync(new URL("../actions/rust-setup/action.yml", import.meta.url), "utf8");
  const start = action.indexOf("    - name: Hash the root manifest\n");
  assert.notEqual(start, -1, "missing step Hash the root manifest");
  const step = action.slice(start, action.indexOf("\n    - ", start + 1));
  const id = step.match(/^ {6}id: (\w+)$/m)?.[1];
  assert.ok(id, "the hash step has no id");
  assert.ok(action.includes(`        shared-key: \${{ inputs.cache-key }}-\${{ steps.${id}.outputs.hash }}\n`));
  const script = step.slice(step.indexOf("      run: |\n") + "      run: |\n".length)
    .split("\n").map((line) => line.replace(/^ {8}/, "")).join("\n");
  const manifest = (version: string, profile: string) =>
    `[workspace]\nmembers = ["crates/*"]\n\n[workspace.package]\nversion = "${version}"\nedition = "2024"\n\n${profile}`;
  const sha2 = "[profile.dev.package.sha2]\nopt-level = 3\n";
  const dir = mkdtempSync(join(tmpdir(), "manifest-hash-"));
  try {
    let run = 0;
    const hash = (text: string) => {
      const output = join(dir, `output-${run++}`);
      writeFileSync(join(dir, "Cargo.toml"), text);
      writeFileSync(output, "");
      execFileSync("bash", ["-e", "-o", "pipefail", "-c", script], { cwd: dir, env: { ...process.env, GITHUB_OUTPUT: output } });
      const line = readFileSync(output, "utf8");
      assert.match(line, /^hash=[0-9a-f]+\n$/);
      return line;
    };
    const base = hash(manifest("0.1.0", sha2));
    const cases: [string, string, boolean][] = [
      ["the same manifest", manifest("0.1.0", sha2), true],
      ["a new workspace version", manifest("0.2.0", sha2), true],
      ["a changed profile", manifest("0.1.0", sha2.replace("3", "2")), false],
      ["a removed profile", manifest("0.1.0", ""), false],
    ];
    for (const [name, text, same] of cases) assert.equal(hash(text) === base, same, name);
    // A checkout without the root manifest fails the step, so the key never silently loses the hash.
    rmSync(join(dir, "Cargo.toml"));
    assert.throws(() => execFileSync("bash", ["-e", "-o", "pipefail", "-c", script], { cwd: dir, env: { ...process.env, GITHUB_OUTPUT: join(dir, "missing") }, stdio: "pipe" }));
  } finally {
    rmSync(dir, { recursive: true, force: true });
  }
});

// The Python tests run on macOS in CI with the pinned tools of the setup, when the plan tests
// adlc-packs or the whole workspace.
test("CI runs the Python tests on macOS with the pinned tools", () => {
  const text = job(ci, "python-macos");
  assert.match(text, /^ {4}name: python \(macos-latest\)$/m);
  assert.match(text, /^ {4}needs: changes$/m);
  assert.match(text, /^ {4}runs-on: macos-latest$/m);
  const limit = text.match(/^ {4}timeout-minutes: (\d+)$/m);
  assert.ok(limit && Number(limit[1]) >= 45, "the python-macos job needs at least 45 minutes");
  assert.match(text, /^ {6}- uses: \.\/\.github\/actions\/rust-setup$/m);
  assert.match(text, /^ {10}cache-key: python$/m);
  assert.match(text, /^ {6}PACKAGES: \$\{\{ needs\.changes\.outputs\.packages \}\}$/m);
  assert.match(text, /^ {6}SELECT_FILTER: \$\{\{ needs\.changes\.outputs\.filter \}\}$/m);
  assert.match(text, /^ {8}run: \|$/m);
  assert.match(text, /^ {10}cargo nextest run --locked \$PACKAGES --profile ci --no-tests=pass -E "test\(\/python\/\) & \(\$SELECT_FILTER\)"$/m);
  assert.doesNotMatch(job(ci, "rust"), /python-macos/);
  const plans = [
    ["the whole workspace", { rust: "true", packages: "--workspace" }, true],
    ["a plan with adlc-packs", { rust: "true", packages: "-p adlc-core -p adlc-packs" }, true],
    ["a plan without adlc-packs", { rust: "true", packages: "-p adlc-gate" }, false],
    ["no Rust work", { rust: "false", packages: "" }, false],
  ] as const;
  for (const [name, outputs, expected] of plans) {
    const needs = { changes: { outputs: { ...outputs, filter: "all()" } } };
    assert.equal(
      Boolean(evaluate(condition(ci, "python-macos"), { event_name: "pull_request" }, needs)),
      expected,
      name,
    );
  }
  const action = readFileSync(new URL("../actions/rust-setup/action.yml", import.meta.url), "utf8");
  const start = action.indexOf("    - name: Install Python fixture tools\n");
  assert.notEqual(start, -1, "missing step Install Python fixture tools");
  assert.match(action.slice(start), /^ {6}if: inputs\.tests == 'true'$/m);
});
