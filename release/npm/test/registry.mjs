// Test-only registry. Binds to loopback and serves only the supplied tarballs.
import { createServer } from 'node:http';
import { createHash } from 'node:crypto';
import { readFileSync, readdirSync, writeFileSync } from 'node:fs';
import { join } from 'node:path';
import { execFileSync } from 'node:child_process';

const [folder, readyFile] = process.argv.slice(2);
if (!folder || !readyFile) {
  console.error('Use: node release/npm/test/registry.mjs <tarballs-folder> <registry-url-file>.');
  process.exit(1);
}
const packages = new Map();
const tarballs = new Map();
for (const name of readdirSync(folder).filter((file) => file.endsWith('.tgz'))) {
  const path = join(folder, name);
  const manifest = JSON.parse(execFileSync('tar', ['-xOf', path, 'package/package.json'], { encoding: 'utf8' }));
  const bytes = readFileSync(path);
  const versions = packages.get(manifest.name) ?? {};
  versions[manifest.version] = {
    ...manifest,
    dist: {
      tarball: name,
      integrity: `sha512-${createHash('sha512').update(bytes).digest('base64')}`,
      shasum: createHash('sha1').update(bytes).digest('hex'),
    },
  };
  packages.set(manifest.name, versions);
  tarballs.set(`/tarballs/${name}`, bytes);
}
let origin;
const server = createServer((request, response) => {
  const path = decodeURIComponent(new URL(request.url, origin).pathname);
  if (tarballs.has(path)) {
    response.setHeader('Content-Type', 'application/octet-stream');
    response.end(tarballs.get(path));
  } else if (packages.has(path.slice(1))) {
    const name = path.slice(1);
    const versions = Object.fromEntries(Object.entries(packages.get(name)).map(([version, manifest]) => [version, {
      ...manifest, dist: { ...manifest.dist, tarball: `${origin}/tarballs/${manifest.dist.tarball}` },
    }]));
    response.setHeader('Content-Type', 'application/json');
    response.end(JSON.stringify({ name, 'dist-tags': { latest: Object.keys(versions).at(-1) }, versions }));
  } else {
    response.writeHead(404, { 'Content-Type': 'application/json' });
    response.end(JSON.stringify({ error: 'Package not in this test registry. Pack it first.' }));
  }
});
server.listen(0, '127.0.0.1', () => {
  origin = `http://127.0.0.1:${server.address().port}`;
  writeFileSync(readyFile, `${origin}\n`);
});
process.on('SIGTERM', () => server.close());
process.on('SIGINT', () => server.close());
