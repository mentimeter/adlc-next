// Builds every entry the manifest names: the page and panel bundles (classic IIFE) and the service (Node ESM).
import { spawnSync } from 'node:child_process';
import { mkdirSync } from 'node:fs';
import { join } from 'node:path';

const root = join(import.meta.dir, '..');

function bundle(args: string[]): void {
  const res = spawnSync('bun', ['x', 'openchamber-guest-bundle', ...args], { cwd: root, stdio: 'inherit' });
  if (res.status !== 0) process.exit(res.status ?? 1);
}

for (const dir of ['ui/page', 'ui/panel']) {
  bundle([`${dir}/main.ts`, `${dir}/main.js`]);
  console.log(`built ${dir}/main.js`);
}
mkdirSync(join(root, 'build/service'), { recursive: true });
bundle(['--node', 'service/main.ts', 'build/service/main.js']);
console.log('built build/service/main.js');
