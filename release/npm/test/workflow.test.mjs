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

const stage = 'release > Stage the verified archives';
const finalPublish = 'release > Publish the draft after the release checks';

// `step` names a job, or a step inside a job as `job > step name`.
// A bare job name runs the first `run` script of that job.
function runScript(t, step, env, transform = (script) => script) {
  const [jobName, stepName] = step.split(' > ');
  const lines = workflow.split('\n');
  let start = lines.findIndex((line) => line === `  ${jobName}:`);
  assert.notEqual(start, -1, `missing workflow job ${jobName}`);
  if (stepName !== undefined) {
    const end = lines.findIndex((line, index) => index > start && /^  [\w-]+:$/.test(line));
    start = lines.findIndex((line, index) => index > start && (end === -1 || index < end) && line === `      - name: ${stepName}`);
    assert.notEqual(start, -1, `missing workflow step ${step}`);
  }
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
  return { ...result, output: result.status === 0 && jobName === 'plan' ? readFileSync(join(temp, 'output'), 'utf8') : '', calls: readFileSync(log, 'utf8').trim().split('\n').filter(Boolean).map((line) => JSON.parse(line)) };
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
const runnerFor = {
  'aarch64-apple-darwin': 'macos-15',
  'x86_64-unknown-linux-musl': 'ubuntu-24.04',
  'aarch64-unknown-linux-musl': 'ubuntu-24.04-arm',
};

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
    for (const entry of targets) assert.equal(entry.os, runnerFor[entry.target]);
  });
}

test('build takes its targets from plan', () => {
  const build = job('build');
  assert.match(build, /^    needs: \[codeql-alerts, plan\]$/m);
  assert.match(build, /^        include: \$\{\{ fromJSON\(needs\.plan\.outputs\.targets\) \}\}$/m);
  assert.match(build, /ADLC_RELEASE_COMMIT="\$\(git rev-parse HEAD\)"/);
  assert.match(build, /export ADLC_BUILD_COMMIT_TIME ADLC_RELEASE_COMMIT/);
  assert.doesNotMatch(build, /ADLC_BUILD_COMMIT=/);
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
  assert.match(job('npm-pack'), /needs: \[codeql-alerts, plan, checksums, node-tests\]/);
  assert.match(job('npm-install'), /needs: \[codeql-alerts, plan, npm-pack\]/);
  assert.match(job('release'), /needs: \[codeql-alerts, plan, npm-install, checksums, archives, sign\]/);
  assert.match(job('checksums'), /needs: \[codeql-alerts, plan, build\]/);
});

test('archive job runs independently after checksums on full runs and checks the extracted binary', () => {
  const text = job('archives');
  assert.match(text, /^    needs: \[codeql-alerts, plan, checksums\]$/m);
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
  assert.match(job('archives'), /needs: \[codeql-alerts, plan, checksums\]/);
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
    const result = runScript(t, stage, { V: version, EXISTING_DRAFT: 'missing' });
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
    const result = runScript(t, stage, { V: '1.2.3', EXISTING_DRAFT: 'missing', ...failure });
    assert.notEqual(result.status, 0);
    assert.ok(!result.calls.some((call) => call[0] === 'gh'));
  });
}

test('an existing draft with a raw or extra asset is not staged', (t) => {
  const result = runScript(t, stage, { V: '1.2.3', EXISTING_DRAFT: 'true', EXTRA_ASSET: 'adlc-next-1.2.3-aarch64-apple-darwin' });
  assert.notEqual(result.status, 0);
  assert.match(result.stderr, /Unexpected asset/);
  assert.ok(!result.calls.some((call) => ['create', 'upload'].includes(call[2])));
});

test('a newly created draft with an extra asset fails the post-upload asset check', (t) => {
  const env = { V: '1.2.3', EXISTING_DRAFT: 'missing', EXTRA_ASSET: 'raw-binary' };
  const result = runScript(t, stage, env);
  assert.notEqual(result.status, 0);
  assert.ok(result.calls.some((call) => call[0] === 'gh' && call[2] === 'create'));
  assert.ok(result.calls.some((call) => call[0] === 'gh' && call[2] === 'view' && call.includes('assets')));
  const control = runScript(t, stage, env, (script) => {
    const guard = 'test "$actual" = "$expected"';
    assert.equal(script.split(guard).length, 2);
    return script.replace(guard, ':');
  });
  assert.equal(control.status, 0, control.stderr);
});

test('an existing draft gets its assets replaced on rerun', (t) => {
  const result = runScript(t, stage, { V: '1.2.3', EXISTING_DRAFT: 'true' });
  assert.equal(result.status, 0, result.stderr);
  assert.ok(result.calls.some((call) => call[0] === 'gh' && call[2] === 'upload' && call.includes('--clobber')));
  assert.ok(!result.calls.some((call) => call[2] === 'create'));
});

test('a published release is not overwritten', (t) => {
  const result = runScript(t, stage, { V: '1.2.3', EXISTING_DRAFT: 'false' });
  assert.notEqual(result.status, 0);
  assert.match(result.stderr, /new version/i);
  assert.ok(!result.calls.some((call) => ['create', 'upload'].includes(call[2])));
});

test('a release lookup error stops without creating a release', (t) => {
  const result = runScript(t, stage, { V: '1.2.3', EXISTING_DRAFT: 'error' });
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

function jobNames() {
  return [...workflow.matchAll(/^  ([\w-]+):$/gm)].map((match) => match[1])
    .filter((name) => workflow.indexOf(`\n  ${name}:\n`) > workflow.indexOf('\njobs:\n'));
}

// The steps of one job, as text, in order.
function steps(name) {
  return job(name).split(/\n {6}- /).slice(1);
}

test('one job holds the release environment and every write permission', () => {
  const names = jobNames();
  assert.deepEqual(names, ['codeql-alerts', 'full-ci', 'plan', 'node-tests', 'build', 'checksums', 'archives', 'sign', 'npm-pack', 'npm-install', 'release']);
  assert.equal(workflow.match(/^\s*environment:/gm).length, 1);
  assert.match(workflow, /^permissions: \{\}$/m);
  for (const name of names) {
    const text = job(name);
    const permissions = text.match(/^    permissions:\n((?: {6}.+\n)+)/m)?.[1];
    assert.ok(permissions, `job ${name} must set its own permissions`);
    if (name === 'release') {
      assert.match(text, /^    environment: release$/m);
      assert.equal(permissions, '      contents: write\n      id-token: write\n');
    } else if (name === 'sign') {
      // Only the signing job can store attestations, and it needs an OIDC token to sign them.
      assert.doesNotMatch(text, /environment:/);
      assert.deepEqual(
        permissions.trim().split('\n').map((line) => line.trim()).sort(),
        ['attestations: write', 'id-token: write'],
        'job sign must hold only attestations: write and id-token: write',
      );
    } else if (name === 'full-ci') {
      // The release gate reads the CI runs of the tagged commit, so it needs actions: read. It writes nothing.
      assert.doesNotMatch(text, /environment:/);
      assert.equal(permissions, '      actions: read\n      contents: read\n', 'job full-ci must be read-only');
    } else if (name === 'codeql-alerts') {
      // The CodeQL gate reads the open alerts on main, so it needs security-events: read. It writes nothing.
      assert.doesNotMatch(text, /environment:/);
      assert.equal(permissions, '      contents: read\n      security-events: read\n', 'job codeql-alerts must be read-only');
    } else {
      assert.doesNotMatch(text, /environment:/);
      assert.equal(permissions, '      contents: read\n', `job ${name} must be read-only`);
    }
  }
  // Only the release job passes a write token to a step. The release and CodeQL gates pass their read-only
  // token to their scripts, and nothing else.
  for (const name of names.filter((name) => !['release', 'full-ci', 'codeql-alerts'].includes(name))) {
    assert.doesNotMatch(job(name), /github\.token|GH_TOKEN|secrets\./);
  }
  assert.equal(job('full-ci').match(/github\.token|GH_TOKEN|secrets\./g)?.length, 1);
  assert.match(job('full-ci'), /^ {10}GITHUB_TOKEN: \$\{\{ github\.token \}\}\n {8}run: node \.github\/scripts\/release-gate\.ts$/m);
  assert.equal(job('codeql-alerts').match(/github\.token|GH_TOKEN|secrets\./g)?.length, 1);
  assert.match(job('codeql-alerts'), /^ {10}GITHUB_TOKEN: \$\{\{ github\.token \}\}\n {8}run: node \.github\/scripts\/codeql-gate\.ts$/m);
  // Nothing builds or publishes before the gates: every other job needs codeql-alerts, and plan needs full-ci too.
  assert.doesNotMatch(job('codeql-alerts'), /^    needs:/m);
  assert.match(job('full-ci'), /^    needs: codeql-alerts$/m);
  assert.match(job('plan'), /^    needs: \[codeql-alerts, full-ci\]$/m);
  assert.match(job('node-tests'), /^    needs: codeql-alerts$/m);
  for (const name of names.filter((name) => !['codeql-alerts', 'full-ci', 'plan', 'node-tests'].includes(name))) {
    assert.match(job(name), /^    needs: \[codeql-alerts, plan(?:, .+)?\]$/m, `job ${name} must need codeql-alerts and plan`);
  }
  // npm publishing uses trusted publishing, never a stored token.
  assert.doesNotMatch(workflow, /secrets\.|NODE_AUTH_TOKEN|NPM_TOKEN|^\s+registry-url:/m);
});

test('the release job runs only for a planned tag push on main', () => {
  const text = job('release');
  assert.match(text, /^    needs: \[codeql-alerts, plan, npm-install, checksums, archives, sign\]$/m);
  const condition = "needs.plan.outputs.publish == 'true' && github.event_name == 'push' && startsWith(github.ref, 'refs/tags/v')";
  assert.ok(text.includes(`\n    if: ${condition}\n`));
  assert.match(job('plan'), /fetch-depth: 0/);
});

test('the release attests each archive and SHA256SUMS in a sign job that runs no code', () => {
  const text = job('sign');
  assert.match(text, /^    needs: \[codeql-alerts, plan, archives\]$/m);
  const condition = "needs.plan.outputs.publish == 'true' && github.event_name == 'push' && startsWith(github.ref, 'refs/tags/v')";
  assert.ok(text.includes(`\n    if: ${condition}\n`), 'sign must run only for a planned tag push');
  assert.doesNotMatch(text, /actions\/checkout@/, 'sign must check out no code');
  assert.doesNotMatch(text, /^\s*(?:- )?run:/m, 'sign must run no script');
  assert.match(text, /name: archives/);
  assert.match(text, /actions\/attest-build-provenance@4d101475d8b20a2381f78447822ac1eab6504dd8/);
  for (const subject of [
    'SHA256SUMS',
    'aarch64-apple-darwin',
    'aarch64-unknown-linux-musl',
    'x86_64-unknown-linux-musl',
  ]) {
    assert.ok(text.includes(subject), `sign must attest ${subject}:\n${text}`);
  }
});

test('the release job stages the draft, publishes npm, then publishes the draft, each only after the last succeeded', () => {
  const list = steps('release');
  const index = (pattern) => {
    const found = list.findIndex((step) => pattern.test(step));
    assert.notEqual(found, -1, `missing step ${pattern}`);
    return found;
  };
  const checkout = index(/^uses: actions\/checkout@3d3c42e5aac5ba805825da76410c181273ba90b1/);
  const tarballs = index(/name: npm-tarballs\n {10}path: tarballs/);
  const staging = index(/^name: Stage the verified archives\n/);
  const npm = index(/^name: Publish platform packages, then the launcher\n/);
  const expected = index(/name: archives\n {10}path: expected-archives/);
  const publish = index(/^name: Publish the draft after the release checks\n/);
  assert.ok(checkout < staging && tarballs < npm && staging < npm && npm < expected && expected < publish);
  assert.equal(publish, list.length - 1);
  assert.match(list[checkout], /ref: \$\{\{ github.sha \}\}/);
  assert.match(list[checkout], /persist-credentials: false/);
  // npm publishing is skipped for pre-releases. Every other step runs only when all steps before it succeeded.
  assert.match(list[npm], /^ {8}if: needs\.plan\.outputs\.prerelease == 'false'$/m);
  assert.match(list[npm], /node release\/npm\/pack\.mjs publish "\$V" tarballs/);
  for (const [i, step] of list.entries()) {
    if (i !== npm) assert.doesNotMatch(step, /^ {8}if:/m, step);
  }
  assert.doesNotMatch(job('release'), /continue-on-error|always\(\)|cancelled\(\)|failure\(\)/);
  // The npm step gets no GitHub token. Only the two release steps do.
  assert.doesNotMatch(list[npm], /GH_TOKEN|github\.token/);
  assert.deepEqual(list.map((step, i) => /GH_TOKEN: \$\{\{ github\.token \}\}/.test(step) ? i : -1).filter((i) => i >= 0), [staging, publish]);
  // Node downloads do not get the job token, which can write releases.
  const node = index(/^uses: actions\/setup-node@/);
  assert.match(list[node], /^ {10}token: ''$/m);
  assert.match(list[publish], /gh release edit "v\$V" --draft=false/);
  assert.doesNotMatch(workflow, /npm-publish-script/);
});

for (const [label, failure] of [
  ['checksum', { FAIL_SUMS: 'SHA256SUMS' }],
  ['archive verifier', { FAIL_VERIFY: 'true' }],
  ['changed staged artifact', { FAIL_CMP: 'true' }],
  ['unexpected asset', { EXTRA_ASSET: 'raw-binary' }],
]) {
  test(`final publication refuses a failing ${label}`, (t) => {
    const result = runScript(t, finalPublish, { V: '1.2.3', ...failure });
    assert.notEqual(result.status, 0);
    assert.ok(!result.calls.some((call) => call[0] === 'gh' && call[2] === 'edit'));
  });
}

test('final publication verifies the exact downloaded release before publishing', (t) => {
  const result = runScript(t, finalPublish, { V: '1.2.3' });
  assert.equal(result.status, 0, result.stderr);
  const edit = result.calls.findIndex((call) => call[0] === 'gh' && call[2] === 'edit');
  const download = result.calls.findIndex((call) => call[0] === 'gh' && call[2] === 'download');
  const verify = result.calls.findIndex((call) => call[0] === 'python3' && call[1] === 'release/verify-archives.py');
  const checksum = result.calls.findIndex((call) => call[0] === 'sha256sum');
  const comparison = result.calls.findIndex((call) => call[0] === 'cmp');
  assert.ok(download >= 0 && verify > download && checksum > verify && comparison > checksum && edit > comparison);
  assert.match(steps('release').slice(0, -1).at(-1), /name: archives\n {10}path: expected-archives/);
});
