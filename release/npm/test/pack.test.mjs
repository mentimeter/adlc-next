import assert from 'node:assert/strict';
import { test } from 'node:test';
import { mkdtempSync, mkdirSync, writeFileSync, readdirSync, rmSync, readFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { fileURLToPath } from 'node:url';
import { spawnSync } from 'node:child_process';

const pack = fileURLToPath(new URL('../pack.mjs', import.meta.url));
const platforms = {
  'darwin-arm64': 'aarch64-apple-darwin',
  'linux-arm64': 'aarch64-unknown-linux-musl',
  'linux-x64': 'x86_64-unknown-linux-musl',
};

test('packs matching versions, exact optional dependencies and executable platform binaries', (t) => {
  const root = mkdtempSync(join(tmpdir(), 'adlc-pack-'));
  t.after(() => rmSync(root, { recursive: true, force: true }));
  const binaries = join(root, 'binaries');
  const output = join(root, 'tarballs');
  mkdirSync(binaries);
  const version = '1.2.3';
  for (const target of Object.values(platforms)) {
    writeFileSync(join(binaries, `adlc-next-${version}-${target}`), '#!/bin/sh\nexit 0\n', { mode: 0o644 });
  }
  const result = spawnSync(process.execPath, [pack, version, binaries, output], { encoding: 'utf8' });
  assert.equal(result.status, 0, result.stderr);
  const archives = readdirSync(output).filter((name) => name.endsWith('.tgz'));
  assert.equal(archives.length, 4);
  const manifests = archives.map((name) => {
    const archive = join(output, name);
    const result = spawnSync('tar', ['-xOf', archive, 'package/package.json'], { encoding: 'utf8' });
    assert.equal(result.status, 0, result.stderr);
    const manifest = JSON.parse(result.stdout);
    assert.equal(manifest.version, version);
    assert.equal(manifest.license, 'MIT');
    assert.equal(manifest.repository.url, 'https://github.com/mentimeter/adlc-next');
    if (manifest.name !== '@mentimeter/adlc-next') {
      const suffix = manifest.name.replace('@mentimeter/adlc-next-', '');
      assert.ok(suffix in platforms);
      const [os, cpu] = suffix.split('-');
      assert.deepEqual(manifest.os, [os]);
      assert.deepEqual(manifest.cpu, [cpu]);
      assert.equal(manifest.libc, undefined);
      const listing = spawnSync('tar', ['-tvzf', archive], { encoding: 'utf8' });
      assert.equal(listing.status, 0, listing.stderr);
      assert.match(listing.stdout, /^-rwxr-xr-x[^\n]*package\/bin\/adlc-next$/m);
    } else {
      assert.equal(manifest.bin['adlc-next'], 'bin/adlc-next.js');
      assert.deepEqual(manifest.optionalDependencies, Object.fromEntries(Object.keys(platforms).map((p) => [`@mentimeter/adlc-next-${p}`, version])));
    }
    return manifest.name;
  });
  assert.equal(new Set(manifests).size, 4);
});

test('source manifest has exactly the supported optional packages', () => {
  const manifest = JSON.parse(readFileSync(new URL('../adlc-next/package.json', import.meta.url), 'utf8'));
  assert.deepEqual(Object.keys(manifest.optionalDependencies).sort(), Object.keys(platforms).map((p) => `@mentimeter/adlc-next-${p}`).sort());
});

test('packing explicitly rejects the removed macOS x64 platform', (t) => {
  const root = mkdtempSync(join(tmpdir(), 'adlc-pack-'));
  t.after(() => rmSync(root, { recursive: true, force: true }));
  const result = spawnSync(process.execPath, [pack, '1.2.3', root, join(root, 'out'), 'darwin-x64'], { encoding: 'utf8' });
  assert.notEqual(result.status, 0);
  assert.match(result.stderr, /Unknown platform darwin-x64/);
});

test('check-tag accepts only v followed by the exact version', () => {
  const check = (tag) => spawnSync(process.execPath, [pack, 'check-tag', tag, '1.2.3'], { encoding: 'utf8' });
  assert.equal(check('v1.2.3').status, 0);
  for (const tag of ['v1.2.4', '1.2.3']) {
    const result = check(tag);
    assert.notEqual(result.status, 0);
    assert.match(result.stderr, /v1\.2\.3/);
  }
});

test('check-tag accepts the prerelease only with its exact version', () => {
  const check = (version) => spawnSync(process.execPath, [pack, 'check-tag', 'v0.1.0-alpha.1', version], { encoding: 'utf8' });
  assert.equal(check('0.1.0-alpha.1').status, 0);
  const result = check('0.1.0');
  assert.notEqual(result.status, 0);
  assert.match(result.stderr, /v0\.1\.0/);
});
