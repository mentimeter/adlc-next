import assert from 'node:assert/strict';
import { test } from 'node:test';
import { readFileSync, mkdtempSync, mkdirSync, writeFileSync, copyFileSync, chmodSync, rmSync } from 'node:fs';
import { constants, tmpdir } from 'node:os';
import { join } from 'node:path';
import { fileURLToPath } from 'node:url';
import { spawn, spawnSync } from 'node:child_process';
import { EventEmitter, once } from 'node:events';
import { setTimeout as delay } from 'node:timers/promises';
import vm from 'node:vm';

const launcher = fileURLToPath(new URL('../adlc-next/bin/adlc-next.js', import.meta.url));

for (const platform of ['darwin', 'linux']) {
  for (const arch of platform === 'darwin' ? ['arm64'] : ['arm64', 'x64']) {
    test(`maps ${platform}-${arch} to its platform package`, () => {
      let resolved;
      let spawned;
      const child = new EventEmitter();
      const require = Object.assign((name) => {
        if (name === 'node:os') return { constants };
        assert.equal(name, 'node:child_process');
        return { spawn: (...args) => { spawned = args; return child; } };
      }, { resolve: (name) => { resolved = name; return '/fake/adlc-next'; } });
      const process = Object.assign(new EventEmitter(), { platform, arch, argv: ['node', launcher, '--version'], exit: (code) => { assert.equal(code, 0); }, kill: () => assert.fail('unexpected signal') });
      vm.runInNewContext(readFileSync(launcher, 'utf8'), { require, process, console });
      assert.equal(resolved, `@mentimeter/adlc-next-${platform}-${arch}/bin/adlc-next`);
      assert.equal(spawned[0], '/fake/adlc-next');
      assert.deepEqual(Array.from(spawned[1]), ['--version']);
      assert.equal(spawned[2].stdio, 'inherit');
      child.emit('exit', 0, null);
    });
  }
}

test('macOS x64 Node on Intel or Rosetta refuses before package resolution', () => {
  let code;
  let error = '';
  let resolved = false;
  const require = Object.assign((name) => name === 'node:os' ? { constants } : {}, {
    resolve: () => { resolved = true; throw new Error('unexpected resolution'); },
  });
  assert.throws(() => vm.runInNewContext(readFileSync(launcher, 'utf8'), {
    require,
    process: { platform: 'darwin', arch: 'x64', exit: (value) => { code = value; throw new Error('exit'); } },
    console: { error: (text) => { error += text; } },
  }), /exit/);
  assert.equal(code, 1);
  assert.equal(resolved, false);
  assert.match(error, /unsupported.*darwin-x64/i);
  assert.match(error, /Intel/i);
  assert.match(error, /Rosetta/i);
  assert.match(error, /arm64.*Node/i);
});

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
  assert.match(result.stderr, /-g.*global/i);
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

test('an ignored SIGPIPE from the child does not become success', (t) => {
  const entry = fixture(t, '#!/bin/sh\nkill -PIPE $$\n');
  const result = spawnSync(process.execPath, [entry]);
  assert.ok(result.status === 141 || result.signal === 'SIGPIPE', JSON.stringify({ status: result.status, signal: result.signal }));
});

test('SIGTERM to the launcher stops its child', { timeout: 10000 }, async (t) => {
  const entry = fixture(t, '#!/bin/sh\nprintf "%s" "$$" > "$1"\nexec sleep 30\n');
  const pidFile = join(entry, '..', 'child.pid');
  const parent = spawn(process.execPath, [entry, pidFile], { stdio: 'ignore' });
  const exited = once(parent, 'exit');
  let childPid;
  t.after(() => {
    parent.kill('SIGKILL');
    if (childPid) {
      try { process.kill(childPid, 'SIGKILL'); } catch (error) {
        if (error.code !== 'ESRCH') throw error;
      }
    }
  });
  for (let attempt = 0; attempt < 100; attempt++) {
    try { childPid = Number(readFileSync(pidFile, 'utf8')); } catch (error) {
      if (error.code !== 'ENOENT') throw error;
    }
    if (childPid) break;
    await delay(20);
  }
  assert.ok(childPid > 0, 'the child must start and write its pid');
  parent.kill('SIGTERM');
  for (let attempt = 0; attempt < 100; attempt++) {
    try { process.kill(childPid, 0); } catch (error) {
      assert.equal(error.code, 'ESRCH');
      assert.deepEqual(await exited, [null, 'SIGTERM']);
      return;
    }
    await delay(20);
  }
  assert.fail(`launcher left child ${childPid} running after SIGTERM`);
});
