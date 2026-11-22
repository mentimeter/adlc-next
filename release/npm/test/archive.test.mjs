import assert from 'node:assert/strict';
import { test } from 'node:test';
import { createHash } from 'node:crypto';
import { mkdtempSync, mkdirSync, writeFileSync, readFileSync, readdirSync, rmSync, statSync, symlinkSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { fileURLToPath } from 'node:url';
import { spawnSync } from 'node:child_process';

const script = fileURLToPath(new URL('../../archive.sh', import.meta.url));
const version = '0.1.0-alpha.5';
const target = 'aarch64-apple-darwin';
const targets = [target, 'aarch64-unknown-linux-musl', 'x86_64-unknown-linux-musl'];
const raw = `adlc-next-${version}-${target}`;
const archive = `${raw}.tar.gz`;

function fixture(t) {
  const root = mkdtempSync(join(tmpdir(), 'adlc archive test '));
  t.after(() => rmSync(root, { recursive: true, force: true }));
  const dist = join(root, 'raw assets');
  const output = join(root, 'archive assets');
  mkdirSync(dist);
  const bytes = Buffer.from(`#!/bin/sh\necho 'adlc-next ${version}'\n`);
  for (const entry of targets) writeFileSync(join(dist, `adlc-next-${version}-${entry}`), bytes, { mode: 0o644 });
  const manifest = targets.map((entry) => `${createHash('sha256').update(bytes).digest('hex')}  adlc-next-${version}-${entry}\n`).join('');
  writeFileSync(join(dist, 'SHA256SUMS'), manifest);
  return { root, dist, output, bytes, manifest };
}

function run(f, v = version) {
  return spawnSync('bash', [script, v, f.dist, f.output], { encoding: 'utf8' });
}

test('archive preserves raw inputs and extracts one executable with the expected version', (t) => {
  const f = fixture(t);
  const result = run(f);
  assert.equal(result.status, 0, result.stderr);
  assert.deepEqual(readdirSync(f.dist).sort(), ['SHA256SUMS', ...targets.map((entry) => `adlc-next-${version}-${entry}`)].sort());
  assert.equal(readFileSync(join(f.dist, 'SHA256SUMS'), 'utf8'), f.manifest);
  assert.deepEqual(readFileSync(join(f.dist, raw)), f.bytes);
  const archives = targets.map((entry) => `adlc-next-${version}-${entry}.tar.gz`);
  assert.deepEqual(readdirSync(f.output).sort(), ['SHA256SUMS', ...archives].sort());
  const manifest = readFileSync(join(f.output, 'SHA256SUMS'), 'utf8');
  assert.equal(manifest, archives.map((entry) => `${createHash('sha256').update(readFileSync(join(f.output, entry))).digest('hex')}  ${entry}\n`).join(''));
  const grep = spawnSync('bash', ['-o', 'pipefail', '-c', 'grep -F "  $ASSET" SHA256SUMS | shasum -a 256 --check'], {
    cwd: f.dist, encoding: 'utf8', env: { ...process.env, ASSET: raw },
  });
  assert.equal(grep.status, 0, grep.stderr);
  assert.equal(grep.stdout.trim(), `${raw}: OK`);
  assert.equal(f.manifest.split('\n').filter((line) => line.includes(`  ${raw}`)).length, 1);
  const list = spawnSync('tar', ['-tzf', join(f.output, archive)], { encoding: 'utf8' });
  assert.equal(list.status, 0, list.stderr);
  assert.equal(list.stdout, 'adlc-next\n');
  const extracted = join(f.root, 'extracted');
  mkdirSync(extracted);
  const unpack = spawnSync('tar', ['-xzf', join(f.output, archive), '-C', extracted], { encoding: 'utf8' });
  assert.equal(unpack.status, 0, unpack.stderr);
  assert.equal(statSync(join(extracted, 'adlc-next')).mode & 0o777, 0o755);
  const binary = spawnSync(join(extracted, 'adlc-next'), ['--version'], { encoding: 'utf8' });
  assert.equal(binary.status, 0, binary.stderr);
  assert.equal(binary.stdout.trim(), `adlc-next ${version}`);
});

test('archive rejects a corrupt raw binary without leaving output assets or temporary files', (t) => {
  const f = fixture(t);
  writeFileSync(join(f.dist, raw), 'tampered');
  const result = run(f);
  assert.notEqual(result.status, 0);
  assert.deepEqual(readdirSync(f.output), []);
});

test('archive refuses to overwrite existing output or write into raw inputs', (t) => {
  const f = fixture(t);
  mkdirSync(f.output);
  writeFileSync(join(f.output, archive), 'existing');
  assert.notEqual(run(f).status, 0);
  assert.equal(readFileSync(join(f.output, archive), 'utf8'), 'existing');
  const same = spawnSync('bash', [script, version, f.dist, f.dist], { encoding: 'utf8' });
  assert.notEqual(same.status, 0);
  assert.deepEqual(readdirSync(f.dist).sort(), ['SHA256SUMS', ...targets.map((entry) => `adlc-next-${version}-${entry}`)].sort());
});

test('archive cleans temporary files when tar fails', (t) => {
  const f = fixture(t);
  const bin = join(f.root, 'bin');
  mkdirSync(bin);
  writeFileSync(join(bin, 'tar'), '#!/bin/sh\nexit 1\n', { mode: 0o755 });
  const result = spawnSync('bash', [script, version, f.dist, f.output], {
    encoding: 'utf8', env: { ...process.env, PATH: `${bin}:${process.env.PATH}` },
  });
  assert.notEqual(result.status, 0);
  assert.deepEqual(readdirSync(f.output), []);
});

test('archive rejects a malformed target checksum even when another checksum is valid', (t) => {
  const f = fixture(t);
  const lines = f.manifest.trimEnd().split('\n');
  lines[0] = `not-a-hash  ${raw}`;
  writeFileSync(join(f.dist, 'SHA256SUMS'), `${lines.join('\n')}\n`);
  const result = run(f);
  assert.notEqual(result.status, 0, `archive accepted malformed checksum:\n${result.stdout}\n${result.stderr}`);
  assert.deepEqual(readdirSync(f.output), []);
  const mutant = join(f.root, 'without-strict.sh');
  const source = readFileSync(script, 'utf8');
  assert.ok(source.includes('shasum -a 256 --check --strict SHA256SUMS'));
  writeFileSync(mutant, source.replace('shasum -a 256 --check --strict SHA256SUMS', 'shasum -a 256 --check SHA256SUMS'));
  const control = spawnSync('bash', [mutant, version, f.dist, join(f.root, 'mutant-output')], { encoding: 'utf8' });
  assert.equal(control.status, 0, control.stderr);
});

test('archive refuses a manifest without exactly one named raw entry', (t) => {
  const f = fixture(t);
  writeFileSync(join(f.dist, 'SHA256SUMS'), f.manifest + f.manifest);
  assert.notEqual(run(f).status, 0);
  assert.deepEqual(readdirSync(f.output), []);
});

test('archive rejects three valid checksum lines with a duplicated target and a missing target', (t) => {
  const f = fixture(t);
  const lines = f.manifest.trimEnd().split('\n');
  lines[1] = lines[0];
  writeFileSync(join(f.dist, 'SHA256SUMS'), `${lines.join('\n')}\n`);
  const validHashes = spawnSync('shasum', ['-a', '256', '--check', '--strict', 'SHA256SUMS'], { cwd: f.dist, encoding: 'utf8' });
  assert.equal(validHashes.status, 0, validHashes.stderr);
  assert.notEqual(run(f).status, 0);
  assert.deepEqual(readdirSync(f.output), []);
  const source = readFileSync(script, 'utf8');
  const guard = `awk -v name="$name" '$2 == name { n++ } END { exit n != 1 }' SHA256SUMS`;
  assert.equal(source.split(guard).length, 2);
  const mutant = join(f.root, 'without-name-check.sh');
  writeFileSync(mutant, source.replace(guard, ':'));
  const control = spawnSync('bash', [mutant, version, f.dist, join(f.root, 'mutant-output')], { encoding: 'utf8' });
  assert.equal(control.status, 0, control.stderr);
});

for (const kind of ['missing-target', 'directory-target', 'symlink-target', 'symlink-manifest']) {
  test(`archive explicitly rejects ${kind} before checksum validation`, (t) => {
    const f = fixture(t);
    const path = join(f.dist, kind === 'symlink-manifest' ? 'SHA256SUMS' : raw);
    const original = readFileSync(path);
    rmSync(path);
    if (kind === 'directory-target') mkdirSync(path);
    if (kind.startsWith('symlink-')) {
      const external = join(f.root, 'external');
      writeFileSync(external, original);
      symlinkSync(external, path);
    }
    const result = run(f);
    assert.notEqual(result.status, 0);
    assert.match(result.stderr, /must be a regular file and not a symlink/);
    assert.deepEqual(readdirSync(f.output), []);
  });
}

test('archive rejects a missing raw binary and an unsafe version', (t) => {
  const f = fixture(t);
  rmSync(join(f.dist, raw));
  assert.notEqual(run(f).status, 0);
  assert.deepEqual(readdirSync(f.output), []);
  assert.notEqual(run(f, '../unsafe').status, 0);
  assert.deepEqual(readdirSync(f.output), []);
});
