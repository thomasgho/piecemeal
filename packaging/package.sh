#!/usr/bin/env bash
# Packs dist/ into a deb, an rpm and an archive.
set -euo pipefail

VERSION=$(dist/bin/piecemeal --version | cut -d ' ' -f 2)
export VERSION
out=dist/packages
name=piecemeal-$VERSION-x86_64-linux-gnu

rm -rf "$out"
mkdir -p "$out"
nfpm package --config packaging/nfpm.yaml --packager deb --target "$out/"
nfpm package --config packaging/nfpm.yaml --packager rpm --target "$out/"
tar -czf "$out/$name.tar.gz" --owner=0 --group=0 --sort=name --transform "s,^,$name/," \
  -C dist bin libexec LICENSES-lean LICENSES-rust -C ../crates/piecemeal examples -C ../.. LICENSE
cd "$out"
sha256sum -- * > SHA256SUMS
