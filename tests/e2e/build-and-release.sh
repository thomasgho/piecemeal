#!/usr/bin/env bash
# The three histories of examples/build-and-release, made behind a real OpenShell gateway, each
# with a gateway of its own as tests/e2e/openshell.sh starts it on port 17690. Each step must get
# what the example's guide says.
#
# Needs what openshell.sh needs. It is not part of make check.
set -euo pipefail

root=$(cd "$(dirname "$0")/../.." && pwd)
example=$root/examples/build-and-release
piecemeal=$root/dist/bin/piecemeal
image=${PIECEMEAL_E2E_IMAGE:-docker.io/library/fedora:43}
base=${PIECEMEAL_E2E_RUN:-/tmp/piecemeal-build-and-release}
history=

gateway() { # up|down|env
  PIECEMEAL_E2E_RUN=$base/$history PIECEMEAL_E2E_CATALOG=$example/catalog.yaml \
    bash "$root/tests/e2e/openshell.sh" "$1"
}

state() {
  echo "$base/$history/piecemeal"
}

grants() {
  "$piecemeal" status --state "$(state)" --json | sed 's/.*"grants"://'
}

start() { # history
  history=$1
  rm -rf "${base:?}/$history"
  mkdir -p "$base/$history"
  gateway up
  eval "$(gateway env)"
  echo
  echo "$history"
}

made() { # name policy
  local reported
  reported=$(grep -c 'CreateSandbox observed' "$base/$history/interceptor.log" || true)
  openshell sandbox create --name "$1" --policy "$example/$2-policy.yaml" --from "$image" \
    --detach -- sleep 600 > /dev/null 2>&1 < /dev/null
  for _ in $(seq 300); do
    [[ $(grep -c 'CreateSandbox observed' "$base/$history/interceptor.log") -gt $reported ]] && break
    sleep 0.2
  done
  echo "  $1: created"
}

refused() { # name policy
  local output revision
  if output=$(openshell sandbox create --name "$1" --policy "$example/$2-policy.yaml" \
    --from "$image" --detach -- sleep 600 2>&1 < /dev/null); then
    echo "$1 was let through" >&2
    exit 1
  fi
  grep PM001 <<< "$output" > /dev/null || { echo "expected PM001 in: $output" >&2; exit 1; }
  revision=$("$piecemeal" status --state "$(state)" --json | sed -n 's/.*"revision":\([0-9]*\).*/\1/p')
  echo "  $1: refused"
  "$piecemeal" explain "$revision" --state "$(state)" | sed -n '/^Route/,$p' | sed 's/^/    /'
}

gone() { # name: deleted, and its grants ended
  openshell sandbox delete "$1" > /dev/null 2>&1 < /dev/null
  for _ in $(seq 150); do
    grants | grep "\"default/$1\"" > /dev/null || break
    sleep 1
  done
  if grants | grep "\"default/$1\"" > /dev/null; then
    echo "$1 kept its grants" >&2
    exit 1
  fi
  echo "  $1: deleted"
}

trap '[[ -n $history ]] && gateway down' EXIT

start sequential
made builder builder
gone builder
made debug-agent debug-agent
gone debug-agent
made packager packager
gateway down

start overlapping
made builder builder
made debug-agent debug-agent
gone builder
gone debug-agent
refused packager packager
"$piecemeal" status --state "$(state)" | grep '^Exposed' | sed 's/^/  /'
gateway down

start bridged
made builder builder
made packager packager
refused debug-agent debug-agent
gone builder
made debug-agent debug-agent
refused builder-2 builder
