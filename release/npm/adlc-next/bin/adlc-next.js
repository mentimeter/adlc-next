#!/usr/bin/env node
'use strict';

const { spawnSync } = require('node:child_process');
const supported = {
  'darwin-arm64': '@mentimeter/adlc-next-darwin-arm64',
  'darwin-x64': '@mentimeter/adlc-next-darwin-x64',
  'linux-arm64': '@mentimeter/adlc-next-linux-arm64',
  'linux-x64': '@mentimeter/adlc-next-linux-x64',
};
const platform = `${process.platform}-${process.arch}`;
const name = supported[platform];
if (!name) {
  console.error(`adlc-next: unsupported platform ${platform}. Use macOS or Linux on arm64 or x64.`);
  process.exit(1);
}

let binary;
try {
  binary = require.resolve(`${name}/bin/adlc-next`);
} catch {
  console.error(`adlc-next: missing platform package ${name}. Reinstall @mentimeter/adlc-next with optional dependencies enabled (npm install --include=optional @mentimeter/adlc-next).`);
  process.exit(1);
}
const result = spawnSync(binary, process.argv.slice(2), { stdio: 'inherit' });
if (result.error) {
  console.error(`adlc-next: cannot start ${binary}: ${result.error.message}. Reinstall @mentimeter/adlc-next and check that the binary is executable.`);
  process.exit(1);
}
if (result.signal) {
  process.kill(process.pid, result.signal);
} else {
  process.exit(result.status ?? 1);
}
