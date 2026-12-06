import assert from "node:assert/strict";
import { existsSync, readFileSync } from "node:fs";
import test from "node:test";
import { closedComment } from "./pr-intake.ts";

const root = new URL("../../", import.meta.url);
const read = (path: string) => readFileSync(new URL(path, root), "utf8");

test("CONTRIBUTING", () => {
  const guide = read("CONTRIBUTING.md").replace(/\s+/g, " ");
  assert.match(guide, /maintainer-led/i);
  assert.match(guide, /\bissues\b/i);
  assert.doesNotMatch(guide, /\bdiscussions?\b/i, "Discussions are off, so the guide must not offer them");
  assert.match(guide, /needs-triage/);
  assert.match(guide, /\btriages?\b/i);
  assert.match(guide, /\bopen\b/i);
  assert.match(guide, /\beveryone\b/i);
  assert.match(guide, /\bbug\b/i);
  assert.match(guide, /\blink(?:ed)?\b/i);
  assert.match(guide, /Fixes #N/);
  assert.match(
    guide,
    /\bmaintainers?\b.*\baccepted\b|\baccepted\b.*\bmaintainers?\b/i,
  );
  assert.match(guide, /\bother\b|\banything else\b/i);
  assert.match(
    guide,
    /\bclos(?:e[ds]?|ing)\b.*\bautomatically\b|\bautomatically\b.*\bclos(?:e[ds]?|ing)\b/i,
  );
  assert.match(
    guide,
    /\breopen\w*\b.*(?:automatically|on their own)|(?:automatically|on their own).*\breopen\w*\b/i,
  );
  assert.match(guide, /\/recheck-intake/);
});

test("bug-form", () => {
  const form = read(".github/ISSUE_TEMPLATE/bug_report.yml");
  assert.match(form, /^name:\s*\S/m);
  assert.match(form, /^description:\s*\S/m);
  assert.match(form, /^body:\s*$/m);
  assert.match(form, /^\s*-\s+type:\s*(?:input|textarea|dropdown|checkboxes)\b/m);
  // A maintainer triages a report before it gets bug, the label that passes PR intake.
  assert.match(form, /^labels:\s*\[\s*["']?needs-triage["']?\s*\]\s*$/m);
  assert.doesNotMatch(form, /\bbug\b\s*["']?\s*[,\]]/);
});

test("feature-form", () => {
  const form = read(".github/ISSUE_TEMPLATE/feature_request.yml");
  assert.match(form, /^name:\s*\S/m);
  assert.match(form, /^description:\s*\S/m);
  assert.match(form, /^body:\s*$/m);
  assert.match(form, /^\s*-\s+type:\s*(?:input|textarea|dropdown|checkboxes)\b/m);
  assert.doesNotMatch(form, /^\s*labels\s*:/m);
});

test("security-policy", () => {
  const policy = read("SECURITY.md").replace(/\s+/g, " ");
  assert.match(policy, /privately/i);
  assert.match(policy, /Report a vulnerability/);
  assert.match(policy, /Do not open a public issue/i);
  assert.match(read("CONTRIBUTING.md"), /\]\(SECURITY\.md\)/);
  assert.match(
    read(".github/ISSUE_TEMPLATE/config.yml"),
    /^\s+url:\s*https:\/\/github\.com\/[\w.-]+\/[\w.-]+\/security\/advisories\/new\s*$/m,
  );
});

test("blank-issues", () => {
  assert.match(
    read(".github/ISSUE_TEMPLATE/config.yml"),
    /^blank_issues_enabled:\s*false\s*$/m,
  );
});

test("closing-links", () => {
  const paths = [
    ...closedComment("no linked issue.").matchAll(/blob\/HEAD\/([^)\s]+)/g),
  ].map((match) => match[1]);
  assert.ok(paths.length > 0, "the closing comment must link contributor pages");
  for (const path of paths) {
    assert.ok(
      existsSync(new URL(path, root)),
      `Missing closing-comment page: ${path}`,
    );
  }
});
