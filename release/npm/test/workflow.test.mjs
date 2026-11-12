import assert from 'node:assert/strict';
import { test } from 'node:test';
import { mkdtempSync, mkdirSync, writeFileSync, readFileSync, copyFileSync, rmSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { fileURLToPath } from 'node:url';
import { spawnSync } from 'node:child_process';

const root = fileURLToPath(new URL('../../../', import.meta.url));
const workflow = readFileSync(join(root, '.github/workflows/release.yml'), 'utf8');

function runScript(t, step, env) {
  const lines = workflow.split('\n');
  const start = lines.findIndex((line) => line === `  ${step}:`);
  assert.notEqual(start, -1, `missing workflow step ${step}`);
  const run = lines.findIndex((line, index) => index > start && line === '        run: |');
  assert.notEqual(run, -1);
  const script = [];
  for (const line of lines.slice(run + 1)) {
    if (line && !line.startsWith('          ')) break;
    script.push(line.slice(10));
  }
  const temp = mkdtempSync(join(tmpdir(), 'adlc-workflow-'));
  t.after(() => rmSync(temp, { recursive: true, force: true }));
  const bin = join(temp, 'bin');
  mkdirSync(bin);
  mkdirSync(join(temp, 'release/npm'), { recursive: true });
  copyFileSync(join(root, 'release/npm/pack.mjs'), join(temp, 'release/npm/pack.mjs'));
  const log = join(temp, 'calls.jsonl');
  writeFileSync(log, '');
  for (const command of ['gh', 'git', 'python3', 'sha256sum']) {
    writeFileSync(join(bin, command), `#!/usr/bin/env node
const fs = require('node:fs');
const command = require('node:path').basename(process.argv[1]);
const args = process.argv.slice(2);
fs.appendFileSync(process.env.WORKFLOW_LOG, JSON.stringify([command, ...args]) + '\\n');
if (command === 'python3') console.log(process.env.V);
if (command === 'git') process.exit(process.env.ANCESTOR === 'true' ? 0 : 1);
if (command === 'gh' && args[1] === 'view') {
  if (process.env.EXISTING_DRAFT === 'missing') { console.error('release not found'); process.exit(1); }
  if (process.env.EXISTING_DRAFT === 'error') { console.error('HTTP 403: access denied'); process.exit(1); }
  console.log(process.env.EXISTING_DRAFT);
}
`, { mode: 0o755 });
  }
  mkdirSync(join(temp, 'dist'));
  writeFileSync(join(temp, 'dist', 'SHA256SUMS'), '');
  const result = spawnSync('bash', ['-euo', 'pipefail', '-c', script.join('\n')], {
    cwd: temp,
    encoding: 'utf8',
    env: { ...process.env, ...env, PATH: `${bin}:${process.env.PATH}`, WORKFLOW_LOG: log, GITHUB_OUTPUT: join(temp, 'output'), RUNNER_TEMP: temp },
  });
  return { ...result, calls: readFileSync(log, 'utf8').trim().split('\n').filter(Boolean).map((line) => JSON.parse(line)) };
}

for (const version of ['1.2.3', '1.2.3-rc.1']) {
  test(`stages ${version} as a draft with the right prerelease flag`, (t) => {
    const result = runScript(t, 'release', { V: version, EXISTING_DRAFT: 'missing' });
    assert.equal(result.status, 0, result.stderr);
    const create = result.calls.find((call) => call[0] === 'gh' && call[2] === 'create');
    assert.ok(create);
    assert.ok(create.includes('--draft'));
    assert.equal(create.includes('--prerelease'), version.includes('-'));
    assert.ok(create.includes('--verify-tag'));
  });
}

test('an existing draft gets its assets replaced on rerun', (t) => {
  const result = runScript(t, 'release', { V: '1.2.3', EXISTING_DRAFT: 'true' });
  assert.equal(result.status, 0, result.stderr);
  assert.ok(result.calls.some((call) => call[0] === 'gh' && call[2] === 'upload' && call.includes('--clobber')));
  assert.ok(!result.calls.some((call) => call[2] === 'create'));
});

test('a published release is not overwritten', (t) => {
  const result = runScript(t, 'release', { V: '1.2.3', EXISTING_DRAFT: 'false' });
  assert.notEqual(result.status, 0);
  assert.match(result.stderr, /new version/i);
  assert.ok(!result.calls.some((call) => ['create', 'upload'].includes(call[2])));
});

test('a release lookup error stops without creating a release', (t) => {
  const result = runScript(t, 'release', { V: '1.2.3', EXISTING_DRAFT: 'error' });
  assert.notEqual(result.status, 0);
  assert.match(result.stderr, /access denied/);
  assert.match(result.stderr, /Check.*(?:access|GitHub).*re-run/i);
  assert.ok(!result.calls.some((call) => ['create', 'upload'].includes(call[2])));
});

test('plan refuses a tag outside main before enabling publication', (t) => {
  const result = runScript(t, 'plan', { V: '1.2.3', EVENT_NAME: 'push', REF: 'refs/tags/v1.2.3', REF_NAME: 'v1.2.3', GITHUB_SHA: 'HEAD', ANCESTOR: 'false' });
  assert.notEqual(result.status, 0);
  assert.match(result.stderr, /main.*(?:merge|tag)|(?:merge|tag).*main/i);
  assert.deepEqual(result.calls.find((call) => call[0] === 'git'), ['git', 'merge-base', '--is-ancestor', 'HEAD', 'origin/main']);
});

test('release approval and final publication surround npm trusted publishing', () => {
  const job = (name) => {
    const lines = workflow.split('\n');
    const start = lines.indexOf(`  ${name}:`);
    assert.notEqual(start, -1, `missing job ${name}`);
    const next = lines.findIndex((line, index) => index > start && /^  [\w-]+:$/.test(line));
    return lines.slice(start, next === -1 ? undefined : next).join('\n');
  };
  for (const name of ['release', 'npm-publish', 'publish-release']) {
    const text = job(name);
    assert.match(text, /^    environment: release$/m);
    assert.match(text, /^    if: needs\.plan\.outputs\.publish == 'true' && github\.event_name == 'push' && startsWith\(github\.ref, 'refs\/tags\/v'\)$/m);
    assert.match(text, name === 'npm-publish'
      ? /    permissions:\n      contents: read\n      id-token: write\n    timeout/
      : /    permissions:\n      contents: write\n    timeout/);
  }
  assert.match(job('plan'), /fetch-depth: 0/);
  assert.match(job('publish-release'), /needs: \[plan, npm-publish\]/);
  assert.match(job('publish-release'), /gh release edit "v\$V" --draft=false/);
  assert.match(job('npm-publish'), /actions\/checkout@3d3c42e5aac5ba805825da76410c181273ba90b1/);
  assert.match(job('npm-publish'), /ref: \$\{\{ github.sha \}\}/);
  assert.match(job('npm-publish'), /persist-credentials: false/);
  assert.doesNotMatch(workflow, /npm-publish-script/);
});
