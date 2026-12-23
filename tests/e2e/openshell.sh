#!/usr/bin/env bash
# Runs the installed piecemeal as the interceptor of a real OpenShell gateway.
#
# The gateway is started for this test on port 17690 with its own configuration, state and
# certificates, apart from any gateway already installed. Needs openshell 0.1.12, podman
# and a built bundle (make build). It is not part of make check.
#
#   openshell.sh         run the scenario, then stop the gateway and the interceptor
#   openshell.sh up      start both and leave them running
#   openshell.sh env     print the exports that point the openshell command at this gateway
#   openshell.sh scenario  run the scenario against what up started
#   openshell.sh down    stop both
set -euo pipefail

root=$(cd "$(dirname "$0")/../.." && pwd)
run=${PIECEMEAL_E2E_RUN:-/tmp/piecemeal-e2e}
piecemeal=$root/dist/bin/piecemeal
example=$root/examples/shared-store
catalog=${PIECEMEAL_E2E_CATALOG:-$example/catalog.yaml}
image=${PIECEMEAL_E2E_IMAGE:-docker.io/library/fedora:43}
export XDG_CONFIG_HOME=$run/config XDG_STATE_HOME=$run/state
export OPENSHELL_LOCAL_TLS_DIR=$run/state/openshell/tls

pids() { # those recorded at start that are still alive
  for pid in $(cat "$run/pids" 2> /dev/null); do
    kill -0 "$pid" 2> /dev/null && echo "$pid"
  done
  return 0
}

interceptor() {
  : > "$run/interceptor.out"
  "$piecemeal" serve "$@" --gateway openshell --catalog "$catalog" --state "$run/piecemeal" \
    --trace "$run/trace.jsonl" > "$run/interceptor.out" 2>> "$run/interceptor.log" < /dev/null &
  echo $! | tee "$run/interceptor.pid" >> "$run/pids"
  for _ in $(seq 50); do
    grep -q '^Gateway' "$run/interceptor.out" 2> /dev/null && break
    sleep 0.1
  done
}

up() {
  [[ -z $(pids) ]] || { echo 'already running; use openshell.sh down' >&2; exit 1; }
  mkdir -p "$run/config/openshell/gateways/openshell/mtls"
  rm -rf "$run/piecemeal" "$run/pids" "$run/trace.jsonl" "$run/interceptor.log"
  interceptor --create
  [[ -e $OPENSHELL_LOCAL_TLS_DIR/ca.crt ]] || openshell-gateway generate-certs \
    --output-dir "$OPENSHELL_LOCAL_TLS_DIR" --server-san host.openshell.internal > /dev/null
  {
    printf '[openshell]\nversion = 2\n\n[openshell.gateway]\n'
    printf 'bind_address = "127.0.0.1:17690"\ncompute_driver = "podman"\n\n'
    printf '[openshell.drivers.podman]\nhealth_check_interval_secs = 10\n'
  } > "$run/config/openshell/gateway.toml"
  install -d -m 700 "$run/config/openshell/gateway.d"
  install -m 600 "$run/piecemeal/gateway.toml" "$run/config/openshell/gateway.d/90-piecemeal.toml"
  openshell-gateway config preflight > /dev/null
  (cd "$run" && exec nohup openshell-gateway --name piecemeal-e2e \
    > "$run/gateway.log" 2>&1 < /dev/null) &
  echo $! >> "$run/pids"
  sleep 5
  openshell gateway add https://127.0.0.1:17690 --name openshell --local > /dev/null 2>&1 || true
  cp "$OPENSHELL_LOCAL_TLS_DIR/ca.crt" "$OPENSHELL_LOCAL_TLS_DIR"/client/tls.{crt,key} \
    "$run/config/openshell/gateways/openshell/mtls/"
  openshell status | grep 17690 > /dev/null || { echo 'the openshell command is not on the test gateway' >&2; exit 1; }
}

down() {
  local running
  running=$(pids)
  # shellcheck disable=SC2086
  [[ -z $running ]] || kill $running
  for _ in $(seq 100); do
    [[ -z $(pids) ]] && return
    sleep 0.1
  done
}

revision() {
  "$piecemeal" status --state "$run/piecemeal" --json 2> /dev/null | sed -n 's/.*"revision":\([0-9]*\).*/\1/p'
}

await_revision() { # the gateway asks the interceptor before the create returns
  for _ in $(seq 300); do
    [[ $(revision) == "$1" ]] && return
    sleep 0.2
  done
  echo "the ledger did not reach revision $1" >&2
  exit 1
}

await_created() { # count: the gateway reports a sandbox once it has created it
  for _ in $(seq 300); do
    [[ $(grep -c 'CreateSandbox observed' "$run/interceptor.log") -ge $1 ]] && return
    sleep 0.2
  done
  echo "the gateway did not report $1 sandboxes created" >&2
  exit 1
}
denied() { # code command...
  local code=$1 output; shift
  if output=$("$@" 2>&1 < /dev/null); then
    echo "expected $code, but this was allowed: $*" >&2
    exit 1
  fi
  grep -q "$code" <<< "$output" || { echo "expected $code in: $output" >&2; exit 1; }
  echo "$output" | grep "$code" | sed -n 1p
}

create() { # name policy flag...
  local name=$1 policy=$2; shift 2
  openshell sandbox create --name "$name" --policy "$policy" --from "$image" "$@" -- sleep 600 \
    > "$run/$name.log" 2>&1 < /dev/null &
}

profile() { # id host
  cat > "$run/$1.yaml" << EOF_PROFILE
id: $1
display_name: $1
credentials:
  - name: token
    env_vars: [${1^^}_TOKEN]
    required: true
    auth_style: bearer
    header_name: Authorization
discovery:
  credentials: [token]
endpoints:
  - host: $2
    port: 443
    protocol: rest
    access: read-only
    enforcement: enforce
binaries: [/usr/bin/curl]
EOF_PROFILE
}

delete_providers() { # a provider cannot be deleted while a sandbox has it, nor its profile
  local left
  for _ in $(seq 60); do
    openshell provider delete docs records > /dev/null 2>&1 || true
    openshell provider profile delete docs > /dev/null 2>&1 || true
    openshell provider profile delete records --global > /dev/null 2>&1 || true
    if left=$(openshell provider list --names && openshell provider profile list -o json); then
      grep -qE '^(docs|records)$|"id": "(docs|records)"' <<< "$left" || return 0
    fi
    sleep 1
  done
  echo 'providers of an earlier run are still there' >&2
  exit 1
}

scenario() {
  local reader=$run/reader.yaml name
  sed '/^  collector:/,$d' "$example/publisher-policy.yaml" > "$reader"
  printf 'version: 1\nnetwork_policies: {}\n' > "$run/none.yaml"
  { printf 'version: 1\nnetwork_policies:\n'
    sed -n '/^  collector:/,$p' "$example/publisher-policy.yaml"; } > "$run/sender.yaml"

  # Sandboxes a run that was cut short left behind were not created through this
  # interceptor, and their names would be taken.
  for name in $(openshell sandbox list --names 2> /dev/null); do
    openshell sandbox delete "$name" > /dev/null 2>&1 || true
  done
  delete_providers

  # Every creation the gateway is allowed and every sandbox it reports is an entry, so
  # each step waits for the report of the one before it.
  create writer "$example/writer-policy.yaml"
  await_created 1
  await_revision 3
  denied PM001 openshell sandbox create --name publisher --policy "$example/publisher-policy.yaml" \
    --from "$image" -- sleep 600
  await_revision 4
  create reader "$reader"
  await_created 2
  await_revision 6
  denied PM001 openshell policy update reader --add-endpoint example.com:443 \
    --binary /usr/bin/curl
  await_revision 7
  denied PM002 openshell sandbox create --name bare --from "$image" -- sleep 600
  [[ $(revision) == 7 ]]

  # A provider adds what its profile names to the sandbox that has it. The command creates
  # the first from the environment, as it does for an agent that names a profile.
  export DOCS_TOKEN=not-a-token RECORDS_TOKEN=not-a-token
  profile docs docs.internal.test
  profile records customers.internal.test
  openshell provider profile import -f "$run/docs.yaml" > /dev/null
  openshell provider profile import -f "$run/records.yaml" --global > /dev/null
  openshell provider create --name records --type records --global-profile \
    --credential RECORDS_TOKEN > /dev/null
  await_revision 13
  create helper "$run/none.yaml" --provider docs --auto-providers
  await_created 3
  await_revision 17
  denied PM001 openshell policy update helper --add-endpoint example.com:443 \
    --binary /usr/bin/curl
  denied PM001 openshell sandbox create --name sender --policy "$run/sender.yaml" \
    --provider records --from "$image" -- sleep 600
  await_revision 19
  openshell sandbox provider attach helper records > /dev/null
  await_revision 20
  profile docs example.com
  sed -i '1i resource_version: 1' "$run/docs.yaml"
  denied PM002 openshell provider profile update docs -f "$run/docs.yaml"
  # The sandboxes send the policy they run by as they start, with what a provider added.
  sleep 5
  [[ $(revision) == 20 ]]
  if grep 'UpdateConfig unresolved' "$run/interceptor.log"; then exit 1; fi

  "$piecemeal" status --state "$run/piecemeal"
  "$piecemeal" explain 3 --state "$run/piecemeal"
  echo 'The gateway refused what the interceptor refused.'

  # The gateway reports the deletion of a running sandbox as accepted, and says nothing when
  # it is done. The interceptor asks it, once it has shown that it asks this interceptor.
  grants() { "$piecemeal" status --state "$run/piecemeal" --json | sed 's/.*"grants"://'; }
  grants | grep '"default/helper"' > /dev/null
  for name in writer reader; do
    openshell sandbox delete "$name" > /dev/null 2>&1 || true
  done
  for _ in $(seq 60); do
    grants | grep -E '"default/(writer|reader)"' > /dev/null || break
    sleep 1
  done
  if grants | grep -E '"default/(writer|reader)"' > /dev/null; then
    echo 'deleted sandboxes kept their grants' >&2
    exit 1
  fi
  grants | grep '"default/helper"' > /dev/null
  # Nobody hears of the last deletion, until the interceptor starts again.
  kill "$(cat "$run/interceptor.pid")"
  while kill -0 "$(cat "$run/interceptor.pid")" 2> /dev/null; do sleep 0.1; done
  openshell sandbox delete helper > /dev/null 2>&1 || true
  interceptor
  for _ in $(seq 60); do
    "$piecemeal" status --state "$run/piecemeal" | grep '^Flows    none' > /dev/null && break
    sleep 1
  done
  grep 'default/helper (.*) is gone' "$run/interceptor.log"
  "$piecemeal" status --state "$run/piecemeal" | grep '^Flows    none'
  grep -q 'ImportProviderProfiles probed' "$run/interceptor.log"

  # A name that was given back is of a new sandbox, once no change to the last is on its way.
  denied PM002 openshell sandbox create --name reader --policy "$reader" --from "$image" -- sleep 600
  echo 'Every sandbox that was deleted lost its grants.'
}

case ${1:-run} in
  up) up ;;
  env) printf 'export XDG_CONFIG_HOME=%q XDG_STATE_HOME=%q\n' "$XDG_CONFIG_HOME" "$XDG_STATE_HOME" ;;
  down) down ;;
  scenario) scenario ;;
  run)
    trap down EXIT
    up
    scenario
    ;;
  *)
    sed -n '2,12p' "$0" >&2
    exit 2
    ;;
esac
