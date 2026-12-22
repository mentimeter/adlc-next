#!/usr/bin/env bash
# Install the Python tools that the Python pack tests run into a new virtual environment in
# <folder>, and print the folder of its programs. Put that folder first on PATH, so that the
# tests find `python3 -m pytest`, `ruff` and `mypy` there.
set -euo pipefail
folder=${1:?Run: bash scripts/python-tools.sh <empty folder>}
if [ -e "$folder" ]; then
  echo "Refusing to use $folder: it exists. Name a new folder." >&2
  exit 1
fi
python3 -m venv "$folder" >&2
bin="$folder/bin"
"$bin/python3" -m pip install --quiet --disable-pip-version-check \
  'pytest==9.1.1' 'ruff==0.16.9' 'mypy==2.3.1' >&2
"$bin/python3" -m pytest --version >&2
echo "$bin"
