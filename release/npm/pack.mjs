import { chmodSync, copyFileSync, cpSync, mkdirSync, mkdtempSync, readFileSync, rmSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { dirname, join, resolve } from 'node:path';
import { fileURLToPath } from 'node:url';
import { execFileSync, spawnSync } from 'node:child_process';
import { createHash } from 'node:crypto';

const here = dirname(fileURLToPath(import.meta.url));
const targets = {
  'darwin-arm64': 'aarch64-apple-darwin',
  'linux-arm64': 'aarch64-unknown-linux-musl',
  'linux-x64': 'x86_64-unknown-linux-musl',
};

function main(args) {
  if (args[0] === 'publish') {
    const [, version, folder] = args;
    if (args.length !== 3) throw new Error('Use: node release/npm/pack.mjs publish <version> <tarballs-folder>.');
    // release.yml skips npm publishing for pre-releases. Refuse here too, so a pre-release can
    // never take the latest dist-tag.
    if (version.includes('-')) {
      throw new Error(`${version} is a pre-release, and pre-releases are not published to npm. Publish a stable version.`);
    }
    const names = Object.keys(targets).map((platform) => `@mentimeter/adlc-next-${platform}`).concat('@mentimeter/adlc-next');
    for (const name of names) {
      const tarball = join(resolve(folder), `${name.slice(1).replace('/', '-')}-${version}.tgz`);
      try {
        const existing = spawnSync('npm', ['view', `${name}@${version}`, 'version'], { encoding: 'utf8' });
        if (existing.error) throw existing.error;
        if (existing.status === 0 && existing.stdout.trim() === version) {
          const published = execFileSync('npm', ['view', `${name}@${version}`, 'dist.integrity'], { encoding: 'utf8' }).trim();
          const local = `sha512-${createHash('sha512').update(readFileSync(tarball)).digest('base64')}`;
          if (published !== local) {
            const error = new Error(`${name}@${version} came from another build; its integrity differs from the local tarball`);
            error.nextAction = 'Re-run failed jobs rather than all jobs to keep the original build, or release a new version.';
            throw error;
          }
          console.log(`Already published ${name}@${version} with matching integrity; skipping.`);
          continue;
        }
        execFileSync('npm', ['publish', tarball, '--provenance', '--access', 'public'], { stdio: 'inherit' });
      } catch (error) {
        throw new Error(`${error.message}. ${error.nextAction ?? `Check npm trusted publishing for ${name}, then re-run the failed job.`}`);
      }
    }
    return;
  }
  if (args[0] === 'check-tag') {
    const [, tag, version] = args;
    if (args.length !== 3 || tag !== `v${version}`) {
      throw new Error(`Tag must be v${version}. Use the exact workspace version, including the v prefix.`);
    }
    return;
  }
  const [version, source, destination, ...selected] = args;
  if (!version || !source || !destination || !/^\d+\.\d+\.\d+(?:-[0-9A-Za-z.-]+)?$/.test(version)) {
    throw new Error('Use: node release/npm/pack.mjs <version> <binaries-folder> <tarballs-folder> [platform ...].');
  }
  const platforms = selected.length ? selected : Object.keys(targets);
  for (const platform of platforms) {
    if (!Object.hasOwn(targets, platform)) throw new Error(`Unknown platform ${platform}. Use ${Object.keys(targets).join(', ')}.`);
  }
  const output = resolve(destination);
  mkdirSync(output, { recursive: true });
  const staging = mkdtempSync(join(tmpdir(), 'adlc-npm-'));
  try {
    const pack = (folder) => {
      copyFileSync(join(here, '../../LICENSE'), join(folder, 'LICENSE'));
      execFileSync('npm', ['pack', '--json', '--ignore-scripts', '--pack-destination', output], { cwd: folder, stdio: 'inherit' });
    };
    const template = readFileSync(join(here, 'platform/package.json.tmpl'), 'utf8');
    for (const platform of platforms) {
      const [os, cpu] = platform.split('-');
      const folder = join(staging, platform);
      mkdirSync(join(folder, 'bin'), { recursive: true });
      const manifest = template.replace(/\{\{(platform|version|os|cpu)\}\}/g, (_, field) => ({ platform, version, os, cpu })[field]);
      writeFileSync(join(folder, 'package.json'), manifest);
      const binary = join(folder, 'bin/adlc-next');
      copyFileSync(join(resolve(source), `adlc-next-${version}-${targets[platform]}`), binary);
      chmodSync(binary, 0o755);
      pack(folder);
    }
    const folder = join(staging, 'main');
    cpSync(join(here, 'adlc-next'), folder, { recursive: true });
    const manifest = JSON.parse(readFileSync(join(folder, 'package.json'), 'utf8'));
    manifest.version = version;
    manifest.optionalDependencies = Object.fromEntries(Object.keys(targets).map((p) => [`@mentimeter/adlc-next-${p}`, version]));
    writeFileSync(join(folder, 'package.json'), `${JSON.stringify(manifest, null, 2)}\n`);
    chmodSync(join(folder, 'bin/adlc-next.js'), 0o755);
    pack(folder);
  } finally {
    rmSync(staging, { recursive: true, force: true });
  }
}

try {
  main(process.argv.slice(2));
} catch (error) {
  const nextAction = process.argv[2] === 'publish' ? '' : '. Check the arguments and input binaries, then retry.';
  console.error(`adlc-next pack: ${error.message}${nextAction}`);
  process.exitCode = 1;
}
