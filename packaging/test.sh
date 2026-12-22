#!/usr/bin/env bash
# Installs each package where there is no compiler and no network, and uses it.
set -euo pipefail

cd "$(dirname "$0")/../dist/packages"
sha256sum --check --quiet SHA256SUMS

use='
  set -eu
  cd "$(mktemp -d)"
  piecemeal --version
  piecemeal doctor
  piecemeal init
  piecemeal record --ledger try.sqlite --create --new-sandbox writer --policy writer-policy.yaml
  status=0
  piecemeal check --ledger try.sqlite --new-sandbox publisher --policy publisher-policy.yaml > result ||
    status=$?
  [ "$status" = 1 ]
  grep -q "customer-data → writer → docs → publisher → release-collector" result
  kernel=$(dirname "$(readlink -f "$(command -v piecemeal)")")/../libexec/piecemeal/kernel
  echo >> "$kernel"
  if piecemeal doctor 2> refusal; then exit 1; fi
  grep -q "is not the kernel this command was built with" refusal
'
in_container() {
  podman run --rm --network none -v "$PWD:/packages:ro,z" "$1" sh -c "$2 $use" \
    > "$3.log" 2>&1 || { cat "$3.log"; echo "$3 failed on $1" >&2; return 1; }
  rm "$3.log"
  echo "$3 works on $1"
}
ubuntu=docker.io/library/ubuntu:22.04
alma=docker.io/library/almalinux:9

in_container "$ubuntu" 'dpkg --force-depends -i /packages/*.deb
  dpkg-deb -c /packages/*.deb | grep -q LICENSES-rust || exit 1
  test -s /usr/share/piecemeal/skills/piecemeal/SKILL.md || exit 1;' deb &
in_container "$alma" 'rpm -i --nodeps /packages/*.rpm
  rpm -qlp /packages/*.rpm | grep -q LICENSES-rust || exit 1
  test -s /usr/share/piecemeal/skills/piecemeal/SKILL.md || exit 1;' rpm &
in_container "$ubuntu" 'mkdir /opt/p; tar -xzf /packages/*.tar.gz -C /opt/p --strip-components=1
  ln -s /opt/p/bin/piecemeal /usr/local/bin/piecemeal
  test -s /opt/p/LICENSES-rust && test -s /opt/p/skills/piecemeal/SKILL.md || exit 1;' archive &
failed=0
for job in $(jobs -p); do wait "$job" || failed=1; done
exit "$failed"
