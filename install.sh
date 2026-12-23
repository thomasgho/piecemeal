#!/bin/sh
# Installs the deb or rpm of a Piecemeal release:
#   curl -LsSf https://raw.githubusercontent.com/thomasgho/piecemeal/main/install.sh | sh
# PIECEMEAL_VERSION picks a release other than the latest, PIECEMEAL_RELEASES a mirror.
set -eu

repository=https://github.com/thomasgho/piecemeal
releases=${PIECEMEAL_RELEASES:-$repository/releases/download}
version=${PIECEMEAL_VERSION:-}

fail() {
  echo "install.sh: $*" >&2
  exit 1
}

[ "$(uname -sm)" = "Linux x86_64" ] || fail "Piecemeal is built for Linux on x86-64"
command -v curl > /dev/null || fail "curl is needed"
if [ -z "$version" ]; then
  latest=$(curl -fsSL -o /dev/null -w '%{url_effective}' "$repository/releases/latest")
  version=${latest##*/}
fi
version=${version#v}
case $version in
  [0-9]*) ;;
  *) fail "found no release at $repository/releases" ;;
esac

if command -v apt-get > /dev/null; then
  package=piecemeal_${version}_amd64.deb
  manager=apt-get
elif command -v dnf > /dev/null; then
  package=piecemeal-$version-1.x86_64.rpm
  manager=dnf
else
  fail "found neither apt-get nor dnf. Unpack the archive from $repository/releases instead"
fi

work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT
chmod 755 "$work"
cd "$work"
curl -fsSLO "$releases/v$version/$package"
curl -fsSLO "$releases/v$version/SHA256SUMS"
grep "  $package\$" SHA256SUMS | sha256sum --check --quiet \
  || fail "$package does not match the release's SHA256SUMS"

sudo=
[ "$(id -u)" = 0 ] || sudo=sudo
$sudo "$manager" install -y "./$package"
piecemeal doctor
