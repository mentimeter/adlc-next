import assert from 'node:assert/strict';
import { test } from 'node:test';
import { mkdtempSync, mkdirSync, writeFileSync, readFileSync, rmSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { fileURLToPath } from 'node:url';
import { spawnSync } from 'node:child_process';

const pack = fileURLToPath(new URL('../pack.mjs', import.meta.url));
const packages = ['darwin-arm64', 'darwin-x64', 'linux-arm64', 'linux-x64']
  .map((platform) => `@mentimeter/adlc-next-${platform}`).concat('@mentimeter/adlc-next');

function fixture(t, existing = {}) {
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
  console.log(value);
} else if (args[0] === 'publish') {
  const file = require('node:path').basename(args[1]);
  const [name, version] = JSON.parse(process.env.PUBLISH_PACKAGES)[file];
  versions[name + '@' + version] = version;
  fs.writeFileSync(process.env.PUBLISH_STATE, JSON.stringify(versions));
} else { process.exit(99); }
`, { mode: 0o755 });
  return {
    folder: root,
    run(version) {
      const tarballs = Object.fromEntries(packages.map((name) => [`${name.slice(1).replace('/', '-')}-${version}.tgz`, [name, version]]));
      return spawnSync(process.execPath, [pack, 'publish', version, root], {
        encoding: 'utf8',
        env: { ...process.env, PATH: `${bin}:${process.env.PATH}`, PUBLISH_LOG: log, PUBLISH_STATE: state, PUBLISH_PACKAGES: JSON.stringify(tarballs) },
      });
    },
    calls() { return readFileSync(log, 'utf8').trim().split('\n').filter(Boolean).map((line) => JSON.parse(line)); },
  };
}

for (const version of ['1.2.3', '1.2.3-rc.1']) {
  test(`publishes ${version} platforms before the launcher with the right dist-tag`, (t) => {
    const npm = fixture(t);
    const result = npm.run(version);
    assert.equal(result.status, 0, result.stderr);
    const calls = npm.calls();
    assert.equal(calls.length, 10);
    for (const [index, name] of packages.entries()) {
      assert.deepEqual(calls[index * 2], ['view', `${name}@${version}`, 'version']);
      assert.deepEqual(calls[index * 2 + 1], [
        'publish', join(npm.folder, `${name.slice(1).replace('/', '-')}-${version}.tgz`),
        '--provenance', '--access', 'public', ...(version.includes('-') ? ['--tag', 'next'] : []),
      ]);
    }
  });
}

test('a partial publish can be rerun without republishing existing versions', (t) => {
  const version = '1.2.3-rc.1';
  const npm = fixture(t, { [`${packages[0]}@${version}`]: version, [`${packages[1]}@${version}`]: '1.2.2' });
  const first = npm.run(version);
  assert.equal(first.status, 0, first.stderr);
  assert.equal(npm.calls().filter((args) => args[0] === 'publish').length, 4);
  const second = npm.run(version);
  assert.equal(second.status, 0, second.stderr);
  assert.equal(npm.calls().filter((args) => args[0] === 'publish').length, 4);
  assert.equal(npm.calls().filter((args) => args[0] === 'view').length, 10);
});
