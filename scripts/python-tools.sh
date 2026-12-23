#!/usr/bin/env bash
# Install the Python tools that the Python pack tests run into a new virtual environment in
# <folder>, and print the folder of its programs. Put that folder first on PATH, so that the
# tests find `python3 -m pytest`, `ruff` and `mypy` there.
#
# On Windows, a virtual environment keeps its programs in Scripts, and its Python is
# python.exe only. The script copies it to python3.exe, because the tests run `python3`.
set -euo pipefail
folder=${1:?Run: bash scripts/python-tools.sh <empty folder>}
if [ -e "$folder" ]; then
  echo "Refusing to use $folder: it exists. Name a new folder." >&2
  exit 1
fi
python=python3
if ! python3 -c '' >/dev/null 2>&1; then
  python=python
fi
"$python" -m venv "$folder" >&2
if [ -d "$folder/Scripts" ]; then
  bin="$folder/Scripts"
  [ -e "$bin/python3.exe" ] || cp "$bin/python.exe" "$bin/python3.exe"
else
  bin="$folder/bin"
fi
"$bin/python3" -m pip install --quiet --disable-pip-version-check \
  'pytest==9.1.1' 'ruff==0.16.9' 'mypy==2.3.1' >&2
"$bin/python3" -m pytest --version >&2
echo "$bin"
