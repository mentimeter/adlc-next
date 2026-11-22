#!/usr/bin/env python3
import hashlib
import os
import re
import sys
import tarfile
from pathlib import Path

TARGETS = ('aarch64-apple-darwin', 'aarch64-unknown-linux-musl', 'x86_64-unknown-linux-musl')


def verify(version, directory, raw_dir=None):
    if not re.fullmatch(r'[0-9A-Za-z][0-9A-Za-z.+-]*', version):
        raise ValueError('invalid version')
    folder = Path(directory)
    archives = {f'adlc-next-{version}-{target}.tar.gz': target for target in TARGETS}
    entries = {entry.name: entry for entry in os.scandir(folder)}
    if set(entries) != set(archives) | {'SHA256SUMS'}:
        raise ValueError('expected exactly three archives and SHA256SUMS')
    if any(not entry.is_file(follow_symlinks=False) for entry in entries.values()):
        raise ValueError('assets must be regular files, not links')
    lines = (folder / 'SHA256SUMS').read_text(encoding='ascii').splitlines()
    hashes = {}
    for line in lines:
        match = re.fullmatch(r'([0-9a-f]{64})  ([0-9A-Za-z._+-]+\.tar\.gz)', line)
        if not match or match[2] in hashes:
            raise ValueError('malformed or duplicate checksum')
        hashes[match[2]] = match[1]
    if set(hashes) != set(archives):
        raise ValueError('checksum entries must name exactly the three archives')
    for name, target in archives.items():
        path = folder / name
        with path.open('rb') as file:
            digest = hashlib.sha256()
            for chunk in iter(lambda: file.read(1024 * 1024), b''):
                digest.update(chunk)
        if digest.hexdigest() != hashes[name]:
            raise ValueError(f'checksum mismatch: {name}')
        with tarfile.open(path, 'r:gz') as archive:
            members = archive.getmembers()
            if len(members) != 1 or members[0].name != 'adlc-next' or not members[0].isreg() or members[0].mode != 0o755:
                raise ValueError(f'unsafe or incorrect archive member: {name}')
            if raw_dir is not None:
                raw = Path(raw_dir) / f'adlc-next-{version}-{target}'
                if raw.is_symlink() or not raw.is_file():
                    raise ValueError(f'invalid raw input: {raw.name}')
                with archive.extractfile(members[0]) as member, raw.open('rb') as original:
                    while True:
                        a = member.read(1024 * 1024)
                        b = original.read(1024 * 1024)
                        if a != b:
                            raise ValueError(f'archive differs from raw input: {name}')
                        if not a:
                            break


if __name__ == '__main__':
    try:
        if len(sys.argv) not in (3, 4):
            raise ValueError('use: verify-archives.py VERSION ARCHIVE_DIRECTORY [RAW_DIRECTORY]')
        verify(*sys.argv[1:])
    except (OSError, ValueError, UnicodeError, tarfile.TarError) as error:
        print(f'Archive verification failed: {error}', file=sys.stderr)
        sys.exit(1)
