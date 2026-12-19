#!/usr/bin/env bash
set -euo pipefail

tmp=$(mktemp -d)
trap 'rm -rf "$tmp"' EXIT
cp -R .githooks .gitignore tools "$tmp/"
cd "$tmp"
export GIT_CONFIG_GLOBAL=/dev/null GIT_CONFIG_NOSYSTEM=1
git init -q -b main
git config user.name Tester
git config user.email test@example.org
bash tools/setup.sh >/dev/null
[[ $(git config core.hooksPath) == .githooks ]]

message() {
  printf '%s\n' "$1" > subject
  git hook run commit-msg -- subject
}

message 'feat(kernel): retain prior exposure'
message 'fix: handle missing worker'
for invalid in 'update' 'fix: ' 'ci: add tests.' "feat: $(printf '%070d' 0)"; do
  if message "$invalid" 2>/dev/null; then
    echo "Accepted invalid subject: $invalid" >&2
    exit 1
  fi
done

touch source.rs
git add source.rs
git hook run pre-commit
mkdir target
touch target/piecemeal
git check-ignore -q target/piecemeal
git add -f target/piecemeal
if git hook run pre-commit 2>/dev/null; then
  echo 'Accepted an ignored build artifact' >&2
  exit 1
fi
