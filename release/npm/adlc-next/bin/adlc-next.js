#!/usr/bin/env node
'use strict';

const { spawn } = require('node:child_process');
const { constants } = require('node:os');
const supported = {
  'darwin-arm64': '@mentimeter/adlc-next-darwin-arm64',
  'linux-arm64': '@mentimeter/adlc-next-linux-arm64',
  'linux-x64': '@mentimeter/adlc-next-linux-x64',
};
const platform = `${process.platform}-${process.arch}`;
const name = supported[platform];
if (!name) {
  if (platform === 'darwin-x64') {
    console.error('adlc-next: unsupported platform darwin-x64. Intel Macs are not supported. On Apple silicon, use arm64 Node instead of x64 Node under Rosetta.');
  } else {
    console.error(`adlc-next: unsupported platform ${platform}. Use macOS on arm64 or Linux on arm64 or x64.`);
  }
  process.exit(1);
}

let binary;
try {
  binary = require.resolve(`${name}/bin/adlc-next`);
} catch {
  console.error(`adlc-next: missing platform package ${name}. Reinstall with optional dependencies: npm install --include=optional @mentimeter/adlc-next, or add -g for a global install.`);
  process.exit(1);
}
const child = spawn(binary, process.argv.slice(2), { stdio: 'inherit' });
const handlers = new Map(['SIGINT', 'SIGTERM', 'SIGHUP'].map((signal) => [signal, () => child.kill(signal)]));
for (const [signal, handler] of handlers) process.on(signal, handler);

function removeHandlers() {
  for (const [signal, handler] of handlers) process.removeListener(signal, handler);
}

child.on('error', (error) => {
  removeHandlers();
  console.error(`adlc-next: cannot start ${binary}: ${error.message}. Reinstall @mentimeter/adlc-next and check that the binary is executable.`);
  process.exit(1);
});
child.on('exit', (code, signal) => {
  removeHandlers();
  if (signal) {
    process.kill(process.pid, signal);
    process.exit(128 + constants.signals[signal]);
  } else {
    process.exit(code ?? 1);
  }
});
