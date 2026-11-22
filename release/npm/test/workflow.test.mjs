import assert from 'node:assert/strict';
import { test } from 'node:test';
import { mkdtempSync, mkdirSync, writeFileSync, readFileSync, copyFileSync, rmSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { fileURLToPath } from 'node:url';
import { spawnSync } from 'node:child_process';

const root = fileURLToPath(new URL('../../../', import.meta.url));
const workflow = readFileSync(join(root, '.github/workflows/release.yml'), 'utf8');

function job(name) {
  const lines = workflow.split('\n');
  const start = lines.indexOf(`  ${name}:`);
  assert.notEqual(start, -1, `missing job ${name}`);
  const next = lines.findIndex((line, index) => index > start && /^  [\w-]+:$/.test(line));
  return lines.slice(start, next === -1 ? undefined : next).join('\n');
}

function runScript(t, step, env, transform = (script) => script) {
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
  for (const command of ['gh', 'git', 'python3', 'sha256sum', 'cmp']) {
    writeFileSync(join(bin, command), `#!/usr/bin/env node
const fs = require('node:fs');
const command = require('node:path').basename(process.argv[1]);
const args = process.argv.slice(2);
fs.appendFileSync(process.env.WORKFLOW_LOG, JSON.stringify([command, ...args]) + '\\n');
if (command === 'sha256sum' && args.at(-1) === process.env.FAIL_SUMS) process.exit(1);
if (command === 'cmp' && process.env.FAIL_CMP === 'true') process.exit(1);
if (command === 'python3') {
  if (args[0] === 'release/verify-archives.py' && process.env.FAIL_VERIFY === 'true') process.exit(1);
  if (args[0] === '-c') console.log(process.env.V);
}
if (command === 'git') process.exit(process.env.ANCESTOR === 'true' ? 0 : 1);
if (command === 'gh' && args[1] === 'view') {
  if (args.includes('assets')) {
    console.log(['SHA256SUMS', ...['aarch64-apple-darwin', 'aarch64-unknown-linux-musl', 'x86_64-unknown-linux-musl'].map((target) => 'adlc-next-' + process.env.V + '-' + target + '.tar.gz'), ...(process.env.EXTRA_ASSET ? [process.env.EXTRA_ASSET] : [])].join('\\n'));
    process.exit(0);
  }
  if (process.env.EXISTING_DRAFT === 'missing') { console.error('release not found'); process.exit(1); }
  if (process.env.EXISTING_DRAFT === 'error') { console.error('HTTP 403: access denied'); process.exit(1); }
  console.log(process.env.EXISTING_DRAFT);
}
`, { mode: 0o755 });
  }
  mkdirSync(join(temp, 'dist'));
  writeFileSync(join(temp, 'dist', 'SHA256SUMS'), '');
  for (const target of (env.SETUP_FILES ?? '').split(' ').filter(Boolean)) {
    writeFileSync(join(temp, `adlc-next-${env.V}-${target}.sha256`), '');
  }
  const result = spawnSync('bash', ['-euo', 'pipefail', '-c', transform(script.join('\n'))], {
    cwd: temp,
    encoding: 'utf8',
    env: { ...process.env, ...env, PATH: `${bin}:${process.env.PATH}`, WORKFLOW_LOG: log, GITHUB_OUTPUT: join(temp, 'output'), RUNNER_TEMP: temp },
  });
  return { ...result, output: result.status === 0 && step === 'plan' ? readFileSync(join(temp, 'output'), 'utf8') : '', calls: readFileSync(log, 'utf8').trim().split('\n').filter(Boolean).map((line) => JSON.parse(line)) };
}

for (const version of ['0.1.0-alpha.1', '1.2.3']) {
  test(`plan marks ${version} as prerelease=${version.includes('-')}`, (t) => {
    const result = runScript(t, 'plan', { V: version, EVENT_NAME: 'push', REF: `refs/tags/v${version}`, REF_NAME: `v${version}`, GITHUB_SHA: 'HEAD', ANCESTOR: 'true' });
    assert.equal(result.status, 0, result.stderr);
    assert.match(result.output, new RegExp(`^prerelease=${version.includes('-')}$`, 'm'));
    assert.match(result.output, /^publish=true$/m);
  });
}

const allTargets = ['aarch64-apple-darwin', 'x86_64-unknown-linux-musl', 'aarch64-unknown-linux-musl'];
const linuxTargets = ['x86_64-unknown-linux-musl', 'aarch64-unknown-linux-musl'];

for (const [event, ref, full] of [
  ['push', 'refs/tags/v1.2.3', true],
  ['workflow_dispatch', 'refs/heads/topic', true],
  ['pull_request', 'refs/pull/7/merge', false],
]) {
  test(`plan builds ${full ? 'every target' : 'the Linux targets only'} on ${event}`, (t) => {
    const result = runScript(t, 'plan', { V: '1.2.3', EVENT_NAME: event, REF: ref, REF_NAME: ref.split('/').at(-1), GITHUB_SHA: 'HEAD', ANCESTOR: 'true' });
    assert.equal(result.status, 0, result.stderr);
    assert.match(result.output, new RegExp(`^full=${full}$`, 'm'));
    assert.match(result.output, new RegExp(`^publish=${event === 'push'}$`, 'm'));
    if (event !== 'push') assert.match(result.output, /^publish=false$/m);
    const targets = JSON.parse(result.output.match(/^targets=(.+)$/m)[1]);
    assert.deepEqual(targets.map((entry) => entry.target), full ? allTargets : linuxTargets);
    for (const entry of targets) assert.equal(entry.os, entry.target.includes('apple') ? 'macos-15' : 'ubuntu-24.04');
  });
}

test('build takes its targets from plan', () => {
  assert.match(job('build'), /^    needs: plan$/m);
  assert.match(job('build'), /^        include: \$\{\{ fromJSON\(needs\.plan\.outputs\.targets\) \}\}$/m);
});

function checksums(t, { targets, full, files }) {
  const result = runScript(t, 'checksums', {
    V: '1.2.3', FULL: String(full), TARGETS: JSON.stringify(targets.map((target) => ({ target, os: 'any' }))), SETUP_FILES: files.join(' '),
  });
  return result;
}

for (const [label, options, ok] of [
  ['the planned Linux targets on a pull request', { targets: linuxTargets, full: false, files: linuxTargets }, true],
  ['all three targets on a full run', { targets: allTargets, full: true, files: allTargets }, true],
  ['a missing planned target', { targets: linuxTargets, full: false, files: linuxTargets.slice(1) }, false],
  ['an unplanned extra target', { targets: linuxTargets, full: false, files: allTargets }, false],
  ['an extra Intel Mac checksum on a full run', { targets: allTargets, full: true, files: [...allTargets, 'x86_64-apple-darwin'] }, false],
  ['a full run that planned four targets', { targets: [...allTargets, 'x86_64-apple-darwin'], full: true, files: [...allTargets, 'x86_64-apple-darwin'] }, false],
  ['a full run that planned fewer than three targets', { targets: linuxTargets, full: true, files: linuxTargets }, false],
]) {
  test(`checksums ${ok ? 'accept' : 'refuse'} ${label}`, (t) => {
    const result = checksums(t, options);
    assert.equal(result.status === 0, ok, result.stderr);
  });
}

test('npm packing and everything after it need a full run', () => {
  assert.ok(job('npm-pack').includes("\n    if: needs.plan.outputs.full == 'true'\n"));
  assert.match(job('npm-pack'), /test "\$\(find tarballs -name '\*\.tgz' \| wc -l\)" -eq 4/);
  assert.match(job('npm-install'), /needs: \[plan, npm-pack\]/);
  assert.match(job('release'), /needs: \[plan, npm-install, checksums, archives\]/);
  assert.match(job('checksums'), /needs: \[plan, build\]/);
});

test('archive job runs independently after checksums on full runs and checks the extracted binary', () => {
  const text = job('archives');
  assert.match(text, /^    needs: \[plan, checksums\]$/m);
  assert.match(text, /^    if: needs\.plan\.outputs\.full == 'true'$/m);
  assert.match(text, /^    runs-on: macos-15$/m);
  assert.match(text, /    permissions:\n      contents: read\n/);
  assert.match(text, /name: binaries/);
  assert.match(text, /bash release\/archive\.sh/);
  assert.match(text, /tar -xzf/);
  assert.match(text, /--version/);
  assert.match(text, /name: archives/);
  assert.doesNotMatch(job('npm-pack'), /name: archives|SHA256SUMS\.archives/);
});

test('release stages only verified archives after the raw checksum gate', () => {
  const text = job('release');
  assert.doesNotMatch(text, /name: binaries|SHA256SUMS\.archives/);
  assert.match(text, /name: archives/);
  const verifier = text.indexOf('python3 release/verify-archives.py');
  const archiveCheck = text.indexOf('sha256sum -c --strict SHA256SUMS)');
  const staging = text.indexOf('gh release upload');
  assert.ok(verifier !== -1 && archiveCheck !== -1 && staging > verifier && staging > archiveCheck);
  assert.match(text, /gh release upload "v\$V" "\$\{assets\[@\]\}" --clobber/);
  assert.match(text, /gh release create "v\$V" "\$\{args\[@\]\}" "\$\{assets\[@\]\}"/);
  const sums = job('checksums');
  assert.match(sums, /cat \.\/\*\.sha256 > SHA256SUMS/);
  assert.match(sums, /sha256sum -c --strict SHA256SUMS/);
  assert.doesNotMatch(sums, /SHA256SUMS\.archives|\.tar\.gz/);
  assert.match(job('archives'), /needs: \[plan, checksums\]/);
  assert.match(readFileSync(join(root, 'release/archive.sh'), 'utf8'), /shasum -a 256 --check --strict SHA256SUMS/);
});

test('pull requests run the release dry run only for release files', () => {
  const paths = workflow.match(/  pull_request:\n    paths:\n((?:      - .+\n)+)/)[1].trim().split('\n').map((line) => line.replace(/^\s*- /, ''));
  assert.deepEqual(paths, ['.github/workflows/release.yml', 'release/**', 'scripts/check-no-fixture-tables.sh', 'Cargo.toml', 'Cargo.lock', 'crates/*/Cargo.toml', 'rust-toolchain.toml']);
});

test('plan exposes the prerelease output', () => {
  assert.match(job('plan'), /prerelease: \$\{\{ steps\.plan\.outputs\.prerelease \}\}/);
});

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

for (const [label, failure] of [['checksum', { FAIL_SUMS: 'SHA256SUMS' }], ['archive verifier', { FAIL_VERIFY: 'true' }]]) {
  test(`a failing ${label} prevents all release operations`, (t) => {
    const result = runScript(t, 'release', { V: '1.2.3', EXISTING_DRAFT: 'missing', ...failure });
    assert.notEqual(result.status, 0);
    assert.ok(!result.calls.some((call) => call[0] === 'gh'));
  });
}

test('an existing draft with a raw or extra asset is not staged', (t) => {
  const result = runScript(t, 'release', { V: '1.2.3', EXISTING_DRAFT: 'true', EXTRA_ASSET: 'adlc-next-1.2.3-aarch64-apple-darwin' });
  assert.notEqual(result.status, 0);
  assert.match(result.stderr, /Unexpected asset/);
  assert.ok(!result.calls.some((call) => ['create', 'upload'].includes(call[2])));
});

test('a newly created draft with an extra asset fails the post-upload asset check', (t) => {
  const env = { V: '1.2.3', EXISTING_DRAFT: 'missing', EXTRA_ASSET: 'raw-binary' };
  const result = runScript(t, 'release', env);
  assert.notEqual(result.status, 0);
  assert.ok(result.calls.some((call) => call[0] === 'gh' && call[2] === 'create'));
  assert.ok(result.calls.some((call) => call[0] === 'gh' && call[2] === 'view' && call.includes('assets')));
  const control = runScript(t, 'release', env, (script) => {
    const guard = 'test "$actual" = "$expected"';
    assert.equal(script.split(guard).length, 2);
    return script.replace(guard, ':');
  });
  assert.equal(control.status, 0, control.stderr);
});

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
  for (const name of ['release', 'npm-publish', 'publish-release']) {
    const text = job(name);
    assert.match(text, /^    environment: release$/m);
    if (name !== 'publish-release') {
      const condition = "needs.plan.outputs.publish == 'true' && github.event_name == 'push' && startsWith(github.ref, 'refs/tags/v')";
      const expected = name === 'npm-publish' ? `${condition} && needs.plan.outputs.prerelease == 'false'` : condition;
      assert.ok(text.includes(`\n    if: ${expected}\n`));
    }
    assert.match(text, name === 'npm-publish'
      ? /    permissions:\n      contents: read\n      id-token: write\n    timeout/
      : /    permissions:\n      contents: write\n    timeout/);
  }
  assert.match(job('plan'), /fetch-depth: 0/);
  assert.match(job('npm-publish'), /needs: \[plan, npm-install, release\]/);
  assert.match(job('publish-release'), /needs: \[plan, release, npm-publish\]/);
  assert.match(job('publish-release'), /gh release edit "v\$V" --draft=false/);
  assert.match(job('npm-publish'), /actions\/checkout@3d3c42e5aac5ba805825da76410c181273ba90b1/);
  assert.match(job('npm-publish'), /ref: \$\{\{ github.sha \}\}/);
  assert.match(job('npm-publish'), /persist-credentials: false/);
  assert.doesNotMatch(workflow, /npm-publish-script/);
});

for (const [label, failure] of [
  ['checksum', { FAIL_SUMS: 'SHA256SUMS' }],
  ['archive verifier', { FAIL_VERIFY: 'true' }],
  ['changed staged artifact', { FAIL_CMP: 'true' }],
  ['unexpected asset', { EXTRA_ASSET: 'raw-binary' }],
]) {
  test(`final publication refuses a failing ${label}`, (t) => {
    const result = runScript(t, 'publish-release', { V: '1.2.3', ...failure });
    assert.notEqual(result.status, 0);
    assert.ok(!result.calls.some((call) => call[0] === 'gh' && call[2] === 'edit'));
  });
}

test('final publication verifies the exact downloaded release before publishing', (t) => {
  const result = runScript(t, 'publish-release', { V: '1.2.3' });
  assert.equal(result.status, 0, result.stderr);
  const edit = result.calls.findIndex((call) => call[0] === 'gh' && call[2] === 'edit');
  const download = result.calls.findIndex((call) => call[0] === 'gh' && call[2] === 'download');
  const verify = result.calls.findIndex((call) => call[0] === 'python3' && call[1] === 'release/verify-archives.py');
  const checksum = result.calls.findIndex((call) => call[0] === 'sha256sum');
  const comparison = result.calls.findIndex((call) => call[0] === 'cmp');
  assert.ok(download >= 0 && verify > download && checksum > verify && comparison > checksum && edit > comparison);
  assert.match(job('publish-release'), /name: archives/);
});

test('final publication requires successful staging and npm success or a prerelease skip', () => {
  // This test checks the rule, not the GitHub runner.
  const condition = job('publish-release').match(/^    if: (.+)$/m)?.[1];
  assert.ok(condition);
  assert.ok(condition.startsWith('${{ !cancelled() &&'));
  const expression = condition.replace(/^\$\{\{\s*|\s*\}\}$/g, '').replaceAll('needs.npm-publish', 'needs["npm-publish"]');
  const evaluate = new Function('needs', 'github', 'cancelled', 'startsWith', `return (${expression});`);
  const results = ['success', 'failure', 'skipped', 'cancelled'];
  for (const plan of results) for (const release of results) for (const npm of results) {
    for (const prerelease of ['true', 'false']) for (const publish of ['true', 'false']) {
      for (const event of ['push', 'pull_request', 'workflow_dispatch']) {
        for (const ref of ['refs/tags/v1.2.3', 'refs/tags/other', 'refs/heads/main']) {
          for (const cancelled of [true, false]) {
            const needs = { plan: { result: plan, outputs: { publish, prerelease } }, release: { result: release }, 'npm-publish': { result: npm } };
            const github = { event_name: event, ref };
            const expected = !cancelled && plan === 'success' && release === 'success'
              && (npm === 'success' || (npm === 'skipped' && prerelease === 'true'))
              && publish === 'true' && event === 'push' && ref.startsWith('refs/tags/v');
            assert.equal(evaluate(needs, github, () => cancelled, (value, prefix) => value.startsWith(prefix)), expected,
              JSON.stringify({ needs, github, cancelled }));
          }
        }
      }
    }
  }
});
