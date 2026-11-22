import assert from 'node:assert/strict';
import { mkdtempSync, mkdirSync, readFileSync, readdirSync, rmSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { spawnSync } from 'node:child_process';
import { test } from 'node:test';

const guide = readFileSync(new URL('../../../docs/getting-started.md', import.meta.url), 'utf8');

test('archive installation sets ASSET and cleans its temporary folder', () => {
  const section = guide.split('The published `v0.1.0-alpha.6`')[0];
  assert.match(section, /ASSET=['"]?adlc-next-VERSION-aarch64-apple-darwin\.tar\.gz/);
  assert.match(section, /grep -F "  \$ASSET" SHA256SUMS \| shasum -a 256 --check/);
  assert.match(section, /trap 'rm -rf -- "\$work"' EXIT/);
});

test('the documented install block removes its temporary directory on success and failure', (t) => {
  const root = mkdtempSync(join(tmpdir(), 'adlc-doc-install-'));
  t.after(() => rmSync(root, { recursive: true, force: true }));
  const input = join(root, 'input');
  const home = join(root, 'home');
  const scratch = join(root, 'scratch');
  mkdirSync(input);
  mkdirSync(home);
  mkdirSync(scratch);
  writeFileSync(join(scratch, 'keep'), 'untouched');
  writeFileSync(join(input, 'adlc-next'), 'fixture');
  const archive = join(root, 'archive.tar.gz');
  const pack = spawnSync('tar', ['-czf', archive, '-C', input, 'adlc-next'], { encoding: 'utf8' });
  assert.equal(pack.status, 0, pack.stderr);
  const block = guide.match(/```sh\n(work=\$\(mktemp -d\)[\s\S]*?)\n```/)?.[1];
  assert.ok(block);
  const run = (asset) => spawnSync('sh', ['-c', block], {
    cwd: root, encoding: 'utf8', env: { ...process.env, ASSET: asset, HOME: home, TMPDIR: scratch },
  });
  const success = run(archive);
  assert.equal(success.status, 0, success.stderr);
  assert.equal(readFileSync(join(home, '.local/bin/adlc-next'), 'utf8'), 'fixture');
  assert.deepEqual(readdirSync(scratch), ['keep']);
  const failed = run(join(root, 'missing.tar.gz'));
  assert.notEqual(failed.status, 0);
  assert.deepEqual(readdirSync(scratch), ['keep']);
});

test('alpha.6 macOS archive uses its own manifest while raw Linux stays available', () => {
  assert.match(guide, /ASSET=adlc-next-0\.1\.0-alpha\.6-aarch64-apple-darwin\.tar\.gz\n(?:(?!```)[\s\S])*grep -F "  \$ASSET" SHA256SUMS\.archives \| shasum -a 256 --check/);
  assert.match(guide, /Linux, arm64 \| `aarch64-unknown-linux-musl`/);
  assert.match(guide, /Linux, x64 \| `x86_64-unknown-linux-musl`/);
});
