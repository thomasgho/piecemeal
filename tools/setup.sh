#!/usr/bin/env bash
set -euo pipefail

if [[ ! -e .git ]]; then
  git init -b main
fi

if [[ $(git rev-parse --show-toplevel) != "$PWD" ]]; then
  echo 'Run setup at the root of a writable Git repository.' >&2
  exit 1
fi

if ! git remote get-url origin >/dev/null 2>&1; then
  git remote add origin https://github.com/thomasgho/piecemeal.git
fi

hooks=$(git config --get core.hooksPath || true)
if [[ -n $hooks && $hooks != .githooks ]]; then
  echo "Existing hooks directory: $hooks. Leaving it unchanged." >&2
  exit 1
fi

git config --local user.useConfigOnly true
git config --local core.hooksPath .githooks
git remote get-url origin
git var GIT_AUTHOR_IDENT
git var GIT_COMMITTER_IDENT
