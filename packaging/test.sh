#!/usr/bin/env bash
# Installs each package with install.sh, and the archive where there is no network, and uses them.
set -euo pipefail

cd "$(dirname "$0")/../dist/packages"
sha256sum --check --quiet SHA256SUMS

use='
  set -eu
  work=$(mktemp -d)
  piecemeal --version
  piecemeal doctor
  examples=/usr/share/piecemeal/examples
  [ -d "$examples" ] || examples=/opt/p/examples
  cd "$examples/shared-store"
  piecemeal check writer-policy.yaml --new-sandbox default/writer --catalog catalog.yaml \
    --state ledgers/empty
  status=0
  piecemeal check publisher-policy.yaml --new-sandbox default/publisher --catalog catalog.yaml \
    --state ledgers/writer-running > "$work/result" || status=$?
  [ "$status" = 1 ]
  grep -q "customer-data → default/writer → docs → default/publisher → release-collector" "$work/result"
  cd "$work"
  kernel=$(dirname "$(readlink -f "$(command -v piecemeal)")")/../libexec/piecemeal/kernel
  echo >> "$kernel"
  if piecemeal doctor 2> refusal; then exit 1; fi
  grep -q "is not the kernel this command was built with" refusal
'
deb=$(printf %s piecemeal_*_amd64.deb)
version=${deb#piecemeal_}
version=${version%_amd64.deb}
installer=$(realpath ../../install.sh)
in_container() {
  image=$1 setup=$2 name=$3
  shift 3
  podman run --rm "$@" -v "$PWD:/releases/v$version:ro,z" -v "$installer:/install.sh:ro,z" \
    -e PIECEMEAL_RELEASES=file:///releases -e "PIECEMEAL_VERSION=$version" \
    "$image" sh -c "$setup $use" > "$name.log" 2>&1 \
    || { cat "$name.log"; echo "$name failed on $image" >&2; return 1; }
  rm "$name.log"
  echo "$name works on $image"
}
ubuntu=docker.io/library/ubuntu:22.04
alma=docker.io/library/almalinux:9

in_container "$ubuntu" 'apt-get update -qq && apt-get install -qq curl > /dev/null && sh /install.sh
  dpkg -L piecemeal > contents
  grep -q LICENSES-rust contents && grep -q doc/piecemeal/README.md contents || exit 1
  test -s /usr/share/piecemeal/skills/piecemeal/SKILL.md || exit 1;' deb &
in_container "$alma" 'sh /install.sh
  rpm -ql piecemeal > contents
  grep -q LICENSES-rust contents && grep -q doc/piecemeal/README.md contents || exit 1
  test -s /usr/share/piecemeal/skills/piecemeal/SKILL.md || exit 1;' rpm &
in_container "$ubuntu" 'mkdir /opt/p; tar -xzf /releases/*/*.tar.gz -C /opt/p --strip-components=1
  ln -s /opt/p/bin/piecemeal /usr/local/bin/piecemeal
  test -s /opt/p/LICENSES-rust && test -s /opt/p/skills/piecemeal/SKILL.md \
    && test -s /opt/p/README.md || exit 1;' archive --network none &
failed=0
for job in $(jobs -p); do wait "$job" || failed=1; done
exit "$failed"
