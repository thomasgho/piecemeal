#!/usr/bin/env bash
set -euo pipefail

destination=$1
version=$(sed -n 's/^leanprover\/lean4:v//p' "$2")
sha=7b808df6098591a7f3ce1d473e7a6d55043683fc9fb35242db744ce871f25a43

archive=$(mktemp)
trap 'rm -f "$archive"' EXIT
curl -fsSL --retry 3 -o "$archive" \
  "https://github.com/leanprover/lean4/releases/download/v$version/lean-$version-linux.tar.zst"
echo "$sha  $archive" | sha256sum --check --quiet
mkdir -p "$destination"
tar -I zstd -xf "$archive" -C "$destination" --strip-components=1
