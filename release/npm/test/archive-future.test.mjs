import assert from 'node:assert/strict';
import { createHash } from 'node:crypto';
import { spawnSync } from 'node:child_process';
import { mkdtempSync, mkdirSync, readFileSync, readdirSync, rmSync, statSync, symlinkSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { test } from 'node:test';
import { fileURLToPath } from 'node:url';

const root = fileURLToPath(new URL('../../../', import.meta.url));
const script = join(root, 'release/archive.sh');
const version = '1.2.3';
const targets = ['aarch64-apple-darwin', 'aarch64-unknown-linux-musl', 'x86_64-unknown-linux-musl'];
const name = (target) => `adlc-next-${version}-${target}`;
const digest = (bytes) => createHash('sha256').update(bytes).digest('hex');

function fixture(t) {
  const temp = mkdtempSync(join(tmpdir(), 'archive future '));
  t.after(() => rmSync(temp, { recursive: true, force: true }));
  const raw = join(temp, 'raw');
  const out = join(temp, 'out');
  mkdirSync(raw);
  const manifest = targets.map((target) => {
    const bytes = Buffer.from(`#!/bin/sh\n# ${target}\necho 'adlc-next ${version}'\n`);
    writeFileSync(join(raw, name(target)), bytes, { mode: 0o644 });
    return `${digest(bytes)}  ${name(target)}\n`;
  }).join('');
  writeFileSync(join(raw, 'SHA256SUMS'), manifest);
  return { temp, raw, out, manifest };
}

function run(f) {
  return spawnSync('bash', [script, version, f.raw, f.out], { encoding: 'utf8' });
}

test('future archive set contains only three archives and their public checksum manifest', (t) => {
  const f = fixture(t);
  const result = run(f);
  assert.equal(result.status, 0, result.stderr);
  const archives = targets.map((target) => `${name(target)}.tar.gz`);
  assert.deepEqual(readdirSync(f.out).sort(), ['SHA256SUMS', ...archives].sort());
  assert.equal(readFileSync(join(f.raw, 'SHA256SUMS'), 'utf8'), f.manifest);
  const manifest = readFileSync(join(f.out, 'SHA256SUMS'), 'utf8');
  assert.equal(manifest, archives.map((archive) => `${digest(readFileSync(join(f.out, archive)))}  ${archive}\n`).join(''));
  for (const target of targets) {
    const path = join(f.out, `${name(target)}.tar.gz`);
    const list = spawnSync('tar', ['-tzf', path], { encoding: 'utf8' });
    assert.equal(list.status, 0, list.stderr);
    assert.equal(list.stdout, 'adlc-next\n');
    const extracted = join(f.temp, target);
    mkdirSync(extracted);
    const unpack = spawnSync('tar', ['-xzf', path, '-C', extracted], { encoding: 'utf8' });
    assert.equal(unpack.status, 0, unpack.stderr);
    assert.equal(statSync(join(extracted, 'adlc-next')).mode & 0o777, 0o755);
    assert.deepEqual(readFileSync(join(extracted, 'adlc-next')), readFileSync(join(f.raw, name(target))));
    const execution = spawnSync(join(extracted, 'adlc-next'), ['--version'], { encoding: 'utf8' });
    assert.equal(execution.status, 0, execution.stderr);
    assert.equal(execution.stdout.trim(), `adlc-next ${version}`);
  }
});

test('future archive set refuses a symlinked raw target', (t) => {
  const f = fixture(t);
  const target = join(f.raw, name(targets[1]));
  const bytes = readFileSync(target);
  rmSync(target);
  writeFileSync(join(f.temp, 'outside'), bytes);
  symlinkSync(join(f.temp, 'outside'), target);
  assert.notEqual(run(f).status, 0);
  assert.deepEqual(readdirSync(f.out), []);
});

test('future archive set refuses a corrupt Linux target without partial outputs', (t) => {
  const f = fixture(t);
  writeFileSync(join(f.raw, name(targets[2])), 'corrupt');
  assert.notEqual(run(f).status, 0);
  assert.deepEqual(readdirSync(f.out), []);
});

for (const kind of ['symlink', 'traversal']) {
  test(`archive verifier refuses a ${kind} member even with a matching checksum`, (t) => {
    const f = fixture(t);
    const built = run(f);
    assert.equal(built.status, 0, built.stderr);
    const valid = spawnSync('python3', [join(root, 'release/verify-archives.py'), version, f.out, f.raw], { encoding: 'utf8' });
    assert.equal(valid.status, 0, valid.stderr);
    const archive = `${name(targets[0])}.tar.gz`;
    const make = spawnSync('python3', ['-c', `import io, sys, tarfile\nwith tarfile.open(sys.argv[1], 'w:gz') as tar:\n    info = tarfile.TarInfo('adlc-next' if sys.argv[2] == 'symlink' else '../adlc-next')\n    info.mode = 0o755\n    if sys.argv[2] == 'symlink':\n        info.type = tarfile.SYMTYPE\n        info.linkname = '/outside'\n        tar.addfile(info)\n    else:\n        data = b'bad'\n        info.size = len(data)\n        tar.addfile(info, io.BytesIO(data))`, join(f.out, archive), kind], { encoding: 'utf8' });
    assert.equal(make.status, 0, make.stderr);
    const entries = targets.map((target) => `${name(target)}.tar.gz`);
    writeFileSync(join(f.out, 'SHA256SUMS'), entries.map((entry) => `${digest(readFileSync(join(f.out, entry)))}  ${entry}\n`).join(''));
    const verify = spawnSync('python3', [join(root, 'release/verify-archives.py'), version, f.out], { encoding: 'utf8' });
    assert.notEqual(verify.status, 0);
  });
}

for (const mutation of ['extra-file', 'missing-file', 'bad-checksum', 'duplicate-checksum', 'symlink-asset']) {
  test(`archive verifier rejects ${mutation}`, (t) => {
    const f = fixture(t);
    assert.equal(run(f).status, 0);
    const verify = () => spawnSync('python3', [join(root, 'release/verify-archives.py'), version, f.out, f.raw], { encoding: 'utf8' });
    const valid = verify();
    assert.equal(valid.status, 0, valid.stderr);
    const path = join(f.out, `${name(targets[0])}.tar.gz`);
    const manifestPath = join(f.out, 'SHA256SUMS');
    if (mutation === 'extra-file') writeFileSync(join(f.out, name(targets[0])), 'raw');
    if (mutation === 'missing-file') rmSync(path);
    if (mutation === 'bad-checksum') writeFileSync(path, 'corrupt');
    if (mutation === 'duplicate-checksum') writeFileSync(manifestPath, readFileSync(manifestPath, 'utf8').repeat(2));
    if (mutation === 'symlink-asset') { rmSync(path); symlinkSync(join(f.raw, name(targets[0])), path); }
    assert.notEqual(verify().status, 0);
  });
}

for (const [kind, guard, replacement] of [
  ['different-bytes', 'if a != b:', 'if False:'],
  ['mode-0644', 'members[0].mode != 0o755', 'False'],
  ['mode-4755', 'members[0].mode != 0o755', 'False'],
  ['two-members', 'len(members) != 1 or ', ''],
  ['non-regular', 'not members[0].isreg() or ', ''],
]) {
  test(`archive verifier rejects rehashed ${kind} and detects removal of its guard`, (t) => {
    const f = fixture(t);
    const built = run(f);
    assert.equal(built.status, 0, built.stderr);
    const verifier = join(root, 'release/verify-archives.py');
    const valid = spawnSync('python3', [verifier, version, f.out, f.raw], { encoding: 'utf8' });
    assert.equal(valid.status, 0, valid.stderr);
    const path = join(f.out, `${name(targets[0])}.tar.gz`);
    const make = spawnSync('python3', ['-c', `import io, sys, tarfile\nkind, path, raw = sys.argv[1:]\ndata = open(raw, 'rb').read()\nif kind == 'different-bytes': data = b'different'\nwith tarfile.open(path, 'w:gz') as tar:\n    info = tarfile.TarInfo('adlc-next')\n    info.mode = 0o644 if kind == 'mode-0644' else 0o4755 if kind == 'mode-4755' else 0o755\n    if kind == 'non-regular':\n        info.type = tarfile.SYMTYPE\n        info.linkname = 'elsewhere'\n        tar.addfile(info)\n    else:\n        info.size = len(data)\n        tar.addfile(info, io.BytesIO(data))\n    if kind == 'two-members':\n        extra = tarfile.TarInfo('extra')\n        extra.size = 1\n        tar.addfile(extra, io.BytesIO(b'x'))`, kind, path, join(f.raw, name(targets[0]))], { encoding: 'utf8' });
    assert.equal(make.status, 0, make.stderr);
    writeFileSync(join(f.out, 'SHA256SUMS'), targets.map((target) => {
      const archive = `${name(target)}.tar.gz`;
      return `${digest(readFileSync(join(f.out, archive)))}  ${archive}\n`;
    }).join(''));
    const raw = kind === 'non-regular' ? [] : [f.raw];
    const rejected = spawnSync('python3', [verifier, version, f.out, ...raw], { encoding: 'utf8' });
    assert.notEqual(rejected.status, 0, `accepted ${kind}`);
    const source = readFileSync(verifier, 'utf8');
    assert.equal(source.split(guard).length, 2, `guard changed: ${guard}`);
    const mutant = join(f.temp, `mutant-${kind}.py`);
    writeFileSync(mutant, source.replace(guard, replacement));
    const control = spawnSync('python3', [mutant, version, f.out, ...raw], { encoding: 'utf8' });
    assert.equal(control.status, 0, `guard-disabled ${kind}: ${control.stderr}`);
  });
}

test('future release stages only the public archive artifact', () => {
  const workflow = readFileSync(join(root, '.github/workflows/release.yml'), 'utf8');
  const release = workflow.split('\n  release:\n')[1].split('\n      - name: Publish platform packages, then the launcher\n')[0];
  assert.ok(release.includes('\n      - name: Stage the verified archives\n'));
  assert.match(release, /name: archives/);
  assert.doesNotMatch(release, /name: binaries|SHA256SUMS\.archives/);
  assert.match(release, /sha256sum -c --strict SHA256SUMS/);
  assert.match(release, /needs: \[codeql-alerts, plan, npm-install, checksums, archives, sign\]/);
});
