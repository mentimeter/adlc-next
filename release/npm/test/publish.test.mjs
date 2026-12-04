import assert from 'node:assert/strict';
import { test } from 'node:test';
import { mkdtempSync, mkdirSync, writeFileSync, readFileSync, rmSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { fileURLToPath } from 'node:url';
import { spawnSync } from 'node:child_process';
import { createHash } from 'node:crypto';

const pack = fileURLToPath(new URL('../pack.mjs', import.meta.url));
const packages = ['darwin-arm64', 'linux-arm64', 'linux-x64']
  .map((platform) => `@mentimeter/adlc-next-${platform}`).concat('@mentimeter/adlc-next');

function fixture(t, existing = {}, options = {}) {
  const root = mkdtempSync(join(tmpdir(), 'adlc-publish-'));
  t.after(() => rmSync(root, { recursive: true, force: true }));
  const bin = join(root, 'bin');
  mkdirSync(bin);
  const log = join(root, 'calls.jsonl');
  const state = join(root, 'versions.json');
  writeFileSync(log, '');
  writeFileSync(state, JSON.stringify(existing));
  writeFileSync(join(bin, 'npm'), `#!/usr/bin/env node
const fs = require('node:fs');
const args = process.argv.slice(2);
fs.appendFileSync(process.env.PUBLISH_LOG, JSON.stringify(args) + '\\n');
const versions = JSON.parse(fs.readFileSync(process.env.PUBLISH_STATE, 'utf8'));
if (args[0] === 'view') {
  const value = versions[args[1]];
  if (!value) process.exit(1);
  if (args[2] === 'dist.integrity') console.log(value.integrity);
  else console.log(typeof value === 'string' ? value : value.version);
} else if (args[0] === 'publish') {
  if (process.env.PUBLISH_FAIL === 'true') process.exit(1);
  const file = require('node:path').basename(args[1]);
  const [name, version] = JSON.parse(process.env.PUBLISH_PACKAGES)[file];
  versions[name + '@' + version] = { version, integrity: require('node:crypto').createHash('sha512').update(fs.readFileSync(args[1])).digest('base64') };
  versions[name + '@' + version].integrity = 'sha512-' + versions[name + '@' + version].integrity;
  fs.writeFileSync(process.env.PUBLISH_STATE, JSON.stringify(versions));
} else { process.exit(99); }
`, { mode: 0o755 });
  return {
    folder: root,
    run(version) {
      const tarballs = Object.fromEntries(packages.map((name) => [`${name.slice(1).replace('/', '-')}-${version}.tgz`, [name, version]]));
      for (const file of Object.keys(tarballs)) writeFileSync(join(root, file), 'synthetic tarball');
      return spawnSync(process.execPath, [pack, 'publish', version, root], {
        encoding: 'utf8',
        env: { ...process.env, PATH: `${bin}:${process.env.PATH}`, PUBLISH_LOG: log, PUBLISH_STATE: state, PUBLISH_PACKAGES: JSON.stringify(tarballs), PUBLISH_FAIL: String(options.fail ?? false) },
      });
    },
    calls() { return readFileSync(log, 'utf8').trim().split('\n').filter(Boolean).map((line) => JSON.parse(line)); },
  };
}

test('publishes 1.2.3 platforms before the launcher with the default dist-tag', (t) => {
  const version = '1.2.3';
  const npm = fixture(t);
  const result = npm.run(version);
  assert.equal(result.status, 0, result.stderr);
  const calls = npm.calls();
  assert.equal(calls.length, 8);
  for (const [index, name] of packages.entries()) {
    assert.deepEqual(calls[index * 2], ['view', `${name}@${version}`, 'version']);
    assert.deepEqual(calls[index * 2 + 1], [
      'publish', join(npm.folder, `${name.slice(1).replace('/', '-')}-${version}.tgz`),
      '--provenance', '--access', 'public',
    ]);
  }
});

// release.yml skips npm publishing for pre-releases; pack.mjs refuses them as well.
test('a pre-release is refused before any npm call', (t) => {
  const npm = fixture(t);
  const result = npm.run('1.2.3-rc.1');
  assert.notEqual(result.status, 0);
  assert.match(result.stderr, /1\.2\.3-rc\.1 is a pre-release, and pre-releases are not published to npm\. Publish a stable version\./);
  assert.deepEqual(npm.calls(), []);
});

test('a partial publish can be rerun without republishing existing versions', (t) => {
  const version = '1.2.3';
  const integrity = `sha512-${createHash('sha512').update('synthetic tarball').digest('base64')}`;
  const npm = fixture(t, { [`${packages[0]}@${version}`]: { version, integrity }, [`${packages[1]}@${version}`]: '1.2.2' });
  const first = npm.run(version);
  assert.equal(first.status, 0, first.stderr);
  assert.equal(npm.calls().filter((args) => args[0] === 'publish').length, 3);
  const second = npm.run(version);
  assert.equal(second.status, 0, second.stderr);
  assert.equal(npm.calls().filter((args) => args[0] === 'publish').length, 3);
  assert.equal(npm.calls().filter((args) => args[0] === 'view' && args[2] === 'version').length, 8);
  assert.equal(npm.calls().filter((args) => args[2] === 'dist.integrity').length, 5);
});

test('a different published build fails instead of skipping', (t) => {
  const version = '1.2.3';
  const integrity = `sha512-${createHash('sha512').update('another build').digest('base64')}`;
  const npm = fixture(t, { [`${packages[0]}@${version}`]: { version, integrity } });
  const result = npm.run(version);
  assert.notEqual(result.status, 0);
  assert.match(result.stderr, /another build/i);
  assert.match(result.stderr, /Re-run failed jobs.*new version/i);
  assert.doesNotMatch(result.stderr, /Re-run all jobs|input binaries/i);
  assert.equal(npm.calls().filter((args) => args[0] === 'publish').length, 0);
});

test('publish failure names trusted publishing and the failed job', (t) => {
  const npm = fixture(t, {}, { fail: true });
  const result = npm.run('1.2.3');
  assert.notEqual(result.status, 0);
  assert.match(result.stderr, /Check npm trusted publishing for @mentimeter\/adlc-next-darwin-arm64, then re-run the failed job/);
  assert.doesNotMatch(result.stderr, /input binaries/);
});
