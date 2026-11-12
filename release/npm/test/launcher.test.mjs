import assert from 'node:assert/strict';
import { test } from 'node:test';
import { readFileSync, mkdtempSync, mkdirSync, writeFileSync, copyFileSync, chmodSync, rmSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { fileURLToPath } from 'node:url';
import { spawnSync } from 'node:child_process';
import vm from 'node:vm';

const launcher = fileURLToPath(new URL('../adlc-next/bin/adlc-next.js', import.meta.url));

for (const platform of ['darwin', 'linux']) {
  for (const arch of ['arm64', 'x64']) {
    test(`maps ${platform}-${arch} to its platform package`, () => {
      let resolved;
      let spawned;
      const require = Object.assign((name) => {
        assert.equal(name, 'node:child_process');
        return { spawnSync: (...args) => { spawned = args; return { status: 0, signal: null }; } };
      }, { resolve: (name) => { resolved = name; return '/fake/adlc-next'; } });
      const process = { platform, arch, argv: ['node', launcher, '--version'], exit: (code) => { assert.equal(code, 0); }, kill: () => assert.fail('unexpected signal') };
      vm.runInNewContext(readFileSync(launcher, 'utf8'), { require, process, console });
      assert.equal(resolved, `@mentimeter/adlc-next-${platform}-${arch}/bin/adlc-next`);
      assert.equal(spawned[0], '/fake/adlc-next');
      assert.deepEqual(Array.from(spawned[1]), ['--version']);
      assert.equal(spawned[2].stdio, 'inherit');
    });
  }
}

test('unsupported platform names the next action', () => {
  let code;
  let error = '';
  assert.throws(() => vm.runInNewContext(readFileSync(launcher, 'utf8'), {
    require: () => ({}),
    process: { platform: 'win32', arch: 'x64', exit: (value) => { code = value; throw new Error('exit'); } },
    console: { error: (text) => { error += text; } },
  }, { timeout: 1000, breakOnSigint: true }), /exit/);
  assert.equal(code, 1);
  assert.match(error, /unsupported.*win32.*x64/i);
  assert.match(error, /use.*(?:macOS|Linux)/i);
});

// Run a copy, so resolution cannot accidentally find a developer's installation.
function fixture(t, script) {
  const root = mkdtempSync(join(tmpdir(), 'adlc-launcher-'));
  t.after(() => rmSync(root, { recursive: true, force: true }));
  const entry = join(root, 'adlc-next.cjs');
  copyFileSync(launcher, entry);
  if (script) {
    const dir = join(root, 'node_modules', '@mentimeter', `adlc-next-${process.platform}-${process.arch}`, 'bin');
    mkdirSync(dir, { recursive: true });
    const binary = join(dir, 'adlc-next');
    writeFileSync(binary, script);
    chmodSync(binary, 0o755);
  }
  return entry;
}

test('missing platform package names the next action', (t) => {
  const result = spawnSync(process.execPath, [fixture(t)], { encoding: 'utf8' });
  assert.equal(result.status, 1);
  assert.match(result.stderr, /missing.*@mentimeter\/adlc-next-/i);
  assert.match(result.stderr, /(?:reinstall|install).*optional/i);
});

test('passes binary arguments and exit code through', (t) => {
  const entry = fixture(t, '#!/bin/sh\n[ "$1" = "expected" ] || exit 99\nexit 23\n');
  assert.equal(spawnSync(process.execPath, [entry, 'expected']).status, 23);
});

test('passes binary signal through', (t) => {
  const entry = fixture(t, '#!/bin/sh\nkill -TERM $$\n');
  const result = spawnSync(process.execPath, [entry]);
  assert.equal(result.status, null);
  assert.equal(result.signal, 'SIGTERM');
});
