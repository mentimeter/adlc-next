#!/usr/bin/env python3
"""Fail when an internal name appears in tracked files or in commit messages.

The list of names is not in this repository, because the repository is public.
It comes from the ADLC_INTERNAL_TERMS environment variable: one term per line,
matched as a case-insensitive substring. Blank lines and lines that start with
'#' are ignored.

A finding prints only where it is (file and line, or commit and message line).
It never prints the term, so the log does not leak the list.

Usage:
    internal_names.py                 scan tracked files and every commit message
    internal_names.py BASE HEAD       scan tracked files and messages in BASE..HEAD

When ADLC_INTERNAL_TERMS is unset or empty, the script prints a warning and
exits 0. This is the case on pull requests from forks, which get no secrets.
"""

import os
import subprocess
import sys

ENV_VAR = "ADLC_INTERNAL_TERMS"
IN_ACTIONS = os.environ.get("GITHUB_ACTIONS") == "true"


def warn(message):
    print(f"::warning::{message}" if IN_ACTIONS else f"warning: {message}")


def error(message, file=None, line=None):
    if IN_ACTIONS and file is not None:
        print(f"::error file={file},line={line}::{message}")
    else:
        where = f"{file}:{line}: " if file is not None else ""
        print(f"error: {where}{message}")


def git(*args):
    return subprocess.run(
        ["git", *args], check=True, capture_output=True
    ).stdout


def load_terms():
    raw = os.environ.get(ENV_VAR, "")
    terms = []
    for line in raw.splitlines():
        term = line.strip()
        if term and not term.startswith("#"):
            terms.append(term.casefold())
    return terms


def matches(text, terms):
    folded = text.casefold()
    return any(term in folded for term in terms)


def scan_files(terms):
    findings = 0
    for raw_path in git("ls-files", "-z").split(b"\0"):
        if not raw_path:
            continue
        path = raw_path.decode("utf-8", errors="replace")
        # The path itself can hold a name.
        if matches(path, terms):
            error("internal name in the file path", file=path, line=0)
            findings += 1
        try:
            with open(raw_path, "rb") as handle:
                data = handle.read()
        except (FileNotFoundError, IsADirectoryError):
            # Deleted in the work tree, or a submodule.
            continue
        if b"\0" in data:
            # Binary file: skip it. Text in binaries is out of scope.
            continue
        text = data.decode("utf-8", errors="replace")
        for number, line in enumerate(text.splitlines(), start=1):
            if matches(line, terms):
                error("internal name in this line", file=path, line=number)
                findings += 1
    return findings


def scan_messages(terms, revision_range):
    findings = 0
    args = ["log", "--format=%H%x00%B%x00"]
    args.append(revision_range if revision_range else "HEAD")
    fields = git(*args).decode("utf-8", errors="replace").split("\0")
    # Pairs of (sha, message); the last field is the trailing newline.
    for index in range(0, len(fields) - 1, 2):
        sha = fields[index].strip()
        message = fields[index + 1]
        for number, line in enumerate(message.splitlines(), start=1):
            if matches(line, terms):
                error(f"internal name in commit {sha}, message line {number}")
                findings += 1
    return findings


def main(argv):
    if len(argv) not in (1, 3):
        print(__doc__, file=sys.stderr)
        return 2
    revision_range = f"{argv[1]}..{argv[2]}" if len(argv) == 3 else None

    terms = load_terms()
    if not terms:
        warn(
            f"{ENV_VAR} is not set, so the internal-name scan did not run. "
            "This is expected on pull requests from forks and from Dependabot "
            "without a Dependabot secret."
        )
        return 0

    findings = scan_files(terms)
    findings += scan_messages(terms, revision_range)
    scope = revision_range or "all history"
    if findings:
        print(
            f"Found {findings} internal name(s) in tracked files or commit "
            f"messages ({scope}). Remove them; rewrite a commit message before "
            "merge. The terms are not printed on purpose."
        )
        return 1
    print(f"No internal names found (commits: {scope}).")
    return 0


if __name__ == "__main__":
    sys.exit(main(sys.argv))
