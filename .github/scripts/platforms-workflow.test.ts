import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import test from "node:test";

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
function evaluate(expression: string, event: Event): unknown {
  const github = {
    event_name: event.event_name, run_id: 99,
    event: { action: event.action, label: { name: event.label }, pull_request: { number: 7 } },
  };
  const js = expression.replaceAll("github.event.pull_request.labels.*.name", "labels");
  return new Function("github", "inputs", "labels", "contains", "always", `return (${js});`)(
    github, { platforms: event.platforms }, event.labels ?? [],
    (list: string[], value: string) => list.includes(value), () => true,
  );
}

function condition(name: string): string {
  const text = job(platforms, name);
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
    assert.equal(Boolean(evaluate(condition("macos"), event)), macos, JSON.stringify(event));
    for (const name of windows) {
      assert.equal(Boolean(evaluate(condition(name), event)), wantWindows, `${name} ${JSON.stringify(event)}`);
    }
  }
  assert.match(condition("windows"), /^always\(\) && /);
});

test("only pull request runs that want a job share its concurrency group", () => {
  for (const { event, macos, windows: wantWindows } of cases) {
    const shared = (want: boolean) => event.event_name === "pull_request" && want ? 7 : 99;
    assert.equal(evaluate(group("macos"), event), shared(macos), JSON.stringify(event));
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

test("the platform suites run the same steps as the required Linux job", () => {
  // The steps, without the blank lines and comments before the next job.
  const steps = (text: string) => text.slice(text.indexOf("    steps:")).replace(/(?:\n(?: {2}#.*)?)+$/, "");
  assert.equal(steps(job(platforms, "macos")), steps(job(ci, "rust")));
  assert.match(job(platforms, "macos"), /^ {4}name: on request \/ rust \(macos-latest\)$/m);
  assert.match(job(platforms, "macos"), /^ {4}runs-on: macos-latest$/m);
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

test("CI runs one Linux Rust job and no macOS or Windows job", () => {
  assert.match(job(ci, "rust"), /^ {8}os: \[ubuntu-latest\]$/m);
  assert.doesNotMatch(ci, /macos|windows/);
  assert.match(ci, /^on:\n {2}push:\n {4}branches: \[main\]\n {2}pull_request:\n {2}merge_group:\n {2}workflow_dispatch:\n/m);
  for (const name of ["scripts", "secret-scan"]) assert.match(job(ci, name), /runs-on: ubuntu-latest/);
});
