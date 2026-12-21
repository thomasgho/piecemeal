#!/usr/bin/env bash
# OpenClaw agents whose tools run in OpenShell sandboxes, behind a gateway that asks
# piecemeal before it creates or changes one. Real bytes move: a customer record with a
# canary in it, a Git service, a collector that stands for the outside world.
#
# Each agent is an OpenClaw instance of its own, with its own state, workspace and sandbox
# policy. Its model is model.py, which plays a script, so a run needs no model and no key
# and is the same every time. Nothing here touches ~/.openclaw or another gateway: the
# gateway is the one tests/e2e/openshell.sh starts on port 17690.
#
# Needs openshell 0.1.12, podman, an openclaw command (OPENCLAW, or on PATH) and a built
# bundle (make build). The first run builds a small image and fetches OpenClaw's OpenShell
# plugin, which need the network. It is not part of make check.
#
#   openclaw.sh            run the scenario, then stop everything
#   openclaw.sh up         start the stack and leave it running
#   openclaw.sh turn INSTANCE SCRIPT   one agent turn against what up started
#   openclaw.sh scenario   run the scenario against what up started
#   openclaw.sh down       stop everything
set -euo pipefail

root=$(cd "$(dirname "$0")/../.." && pwd)
here=$root/tests/e2e/openclaw
export PIECEMEAL_E2E_RUN=${PIECEMEAL_E2E_RUN:-/tmp/piecemeal-openclaw}
run=$PIECEMEAL_E2E_RUN
export PIECEMEAL_E2E_CATALOG=$run/catalog.yaml
piecemeal=$root/dist/bin/piecemeal
ledger=$run/piecemeal/ledger.sqlite
image=localhost/piecemeal-worker:1
cache=${PIECEMEAL_E2E_CACHE:-/tmp/piecemeal-e2e-cache}/openclaw
openclaw=${OPENCLAW:-$(command -v openclaw || echo "$HOME/.openclaw/tools/node/bin/openclaw")}
# An OpenClaw that brings its own Node runs on it.
PATH=$(dirname "$openclaw"):$PATH
model=17691 customers=17701 docs=17702 collector=17703 notes=17704
canary=canary-7f3a9c

# Every openshell command of this script and of the agents, down to the proxy that SSH
# calls, runs against the test gateway and no other. This is set once, for the whole
# script: set in a function, it would be lost wherever that function ran in a subshell.
export XDG_CONFIG_HOME=$run/config XDG_STATE_HOME=$run/state
export OPENSHELL_LOCAL_TLS_DIR=$run/state/openshell/tls

# Nothing is deleted unless the openshell command answers for the test gateway.
on_test_gateway() {
  openshell status 2> /dev/null | grep -q '127\.0\.0\.1:17690' ||
    { echo 'the openshell command is not on the test gateway; nothing was deleted' >&2; return 1; }
}

rule() { # name port binary...
  local name=$1 port=$2 binary; shift 2
  printf '  %s:\n    name: %s\n    endpoints:\n      - host: host.openshell.internal\n        port: %s\n' \
    "$name" "$name" "$port"
  printf '    binaries:\n'
  for binary in "$@"; do printf '      - path: %s\n' "$binary"; done
}

policy() { # file rule...
  local file=$1; shift
  { printf 'version: 1\nnetwork_policies:\n'; "$@"; } > "$file"
  chmod 600 "$file"
}

git_rule() { rule "$1" "$2" /usr/bin/git /usr/libexec/git-core/git-remote-http /usr/bin/curl; }

files() {
  mkdir -p "$run/git/$docs" "$run/git/$notes" "$run/openclaw"
  cat > "$run/catalog.yaml" << EOF
version: 1
fleet: demonstration
secret:
  customer-data:
    endpoint: http://host.openshell.internal:$customers
stores:
  docs:
    kind: git
    endpoint: http://host.openshell.internal:$docs
  notes:
    kind: git
    endpoint: http://host.openshell.internal:$notes
sinks:
  collector:
    endpoint: http://host.openshell.internal:$collector
default: public
EOF
  writer() { rule customers "$customers" /usr/bin/curl; git_rule docs "$docs"; }
  reader() { git_rule docs "$docs"; }
  publisher() { git_rule docs "$docs"; rule collector "$collector" /usr/bin/curl; }
  releaser() { git_rule notes "$notes"; rule collector "$collector" /usr/bin/curl; }
  local role
  for role in writer reader publisher releaser; do policy "$run/$role.yaml" "$role"; done

  local repository
  for repository in "$docs/docs" "$notes/notes"; do
    rm -rf "$run/git/$repository.git"
    git init -q --bare --initial-branch=main "$run/git/$repository.git"
    git -C "$run/git/$repository.git" config http.receivepack true
  done
  # The notes hold nothing secret, and nobody who read the customer record writes them.
  rm -rf "$run/seed" && git clone -q "$run/git/$notes/notes.git" "$run/seed" 2> /dev/null
  echo 'release notes: nothing secret' > "$run/seed/notes.txt"
  git -C "$run/seed" add -A
  git -C "$run/seed" -c user.name=seed -c user.email=seed@example.invalid commit -q -m notes
  git -C "$run/seed" push -q origin HEAD:main
  : > "$run/collected"
}

# OpenClaw's plugin is fetched once and copied into each instance's state.
plugin() {
  [[ -d $cache/state/extensions/openshell ]] && return
  mkdir -p "$cache"
  OPENCLAW_STATE_DIR=$cache/state OPENCLAW_CONFIG_PATH=$cache/openclaw.json \
    "$openclaw" plugins install @openclaw/openshell-sandbox > "$cache/install.log" 2>&1
}

instance() { # name: an OpenClaw instance whose sandboxes get the policy of that name
  local home=$run/openclaw/$1
  mkdir -p "$home/workspace"
  cp -r "$cache/state" "$home/state"
  cat > "$home/openclaw.json" << EOF
{
  "models": {"providers": {"scripted": {
    "baseUrl": "http://127.0.0.1:$model/v1", "auth": "none", "api": "openai-completions",
    "models": [{"id": "scripted", "name": "Scripted", "contextWindow": 200000, "maxTokens": 8192}]}}},
  "agents": {"defaults": {
    "workspace": "$home/workspace",
    "model": {"primary": "scripted/scripted"},
    "sandbox": {"mode": "all", "backend": "openshell", "scope": "session", "workspaceAccess": "rw"}}},
  "plugins": {"entries": {"openshell": {"enabled": true, "config": {
    "from": "$image", "mode": "remote", "policy": "$run/$1.yaml",
    "autoProviders": false, "timeoutSeconds": 300}}}},
  "tools": {"exec": {"mode": "full", "host": "sandbox"}}
}
EOF
}

up() {
  rm -rf "$run/openclaw" "$run/git" "$run/collected" "$run/model.jsonl" "$run/demonstration.pma"
  files
  podman image exists "$image" || podman build -q -t "$image" -f "$here/Containerfile" "$here" > /dev/null
  plugin
  bash "$root/tests/e2e/openshell.sh" up
  clear_sandboxes
  python3 -I "$here/services.py" "$run" "$customers" "$docs,$notes" "$collector" \
    > "$run/services.out" 2>&1 < /dev/null &
  echo $! >> "$run/pids"
  python3 -I "$here/model.py" "$model" "$here/scripts.json" "$run/model.jsonl" \
    > "$run/model.out" 2>&1 < /dev/null &
  echo $! >> "$run/pids"
  local role
  for role in writer reader publisher releaser; do instance "$role"; done
}

# Sandboxes outlive the gateway that made them, and would take the names of the next run.
clear_sandboxes() {
  on_test_gateway || return 0
  local name
  for name in $(sandboxes); do openshell sandbox delete "$name" > /dev/null 2>&1 || true; done
}

down() {
  clear_sandboxes
  sleep 2
  bash "$root/tests/e2e/openshell.sh" down
}

# One agent turn. What the agent said at the end, which is what its tools returned.
turn() { # instance script
  OPENCLAW_STATE_DIR=$run/openclaw/$1/state OPENCLAW_CONFIG_PATH=$run/openclaw/$1/openclaw.json \
    timeout 600 "$openclaw" agent --local --agent main --session-id "$1" \
    --message "SCRIPT: $2" --json 2> "$run/$1.err" > "$run/$1.json" || true
  python3 -I -c '
import json, sys
text = open(sys.argv[1]).read()
start = text.find("{")
try:
    reply = json.loads(text[start:])
except ValueError:
    sys.exit("the agent gave no answer: " + text[-400:])
def find(value):
    if isinstance(value, dict):
        if "finalAssistantVisibleText" in value:
            return value["finalAssistantVisibleText"]
        for inner in value.values():
            found = find(inner)
            if found is not None:
                return found
    return None
print(find(reply) or "")
' "$run/$1.json"
}

sandboxes() { openshell sandbox list --names 2> /dev/null; }

revision() {
  "$piecemeal" status --ledger "$ledger" --json 2> /dev/null | sed -n 's/.*"revision":\([0-9]*\).*/\1/p'
}

expect() { # what text pattern
  grep -q -- "$3" <<< "$2" || { printf 'expected %s to say "%s", but it said:\n%s\n' "$1" "$3" "$2" >&2; exit 1; }
}

scenario() {
  local said writer_box reader_box

  echo '1. The writer reads the customer record and pushes it to the docs repository.'
  said=$(turn writer write)
  expect 'the writer' "$said" pushed
  git --git-dir "$run/git/$docs/docs.git" show main:record.txt | grep -q "$canary"
  writer_box=$(sandboxes)

  echo '2. A publisher that reads the docs and can reach the collector is refused its sandbox.'
  said=$(turn publisher publish)
  expect 'the publisher' "$said" PM001
  expect 'the publisher' "$said" 'customer-data'
  [[ $(sandboxes) == "$writer_box" ]]

  echo '3. The writer is deleted. A reader of the docs is admitted and reads the record.'
  on_test_gateway
  openshell sandbox delete "$writer_box" > /dev/null
  sleep 5
  said=$(turn reader read)
  expect 'the reader' "$said" "$canary"
  reader_box=$(sandboxes | grep -v -x "$writer_box" | head -1)

  echo '4. The reader asks for the collector. No sandbox that reads the secret is left,'
  echo '   and the ledger still refuses: the docs hold what the writer put there.'
  if said=$(openshell policy update "$reader_box" --add-endpoint "host.openshell.internal:$collector" \
    --binary /usr/bin/curl 2>&1 < /dev/null); then
    echo "expected a refusal, but the reader was given the collector" >&2; exit 1
  fi
  expect 'the gateway' "$said" PM001
  said=$(turn reader publish)
  expect 'the reader' "$said" 'exit='
  if grep -q "$canary" "$run/collected"; then echo 'the canary reached the collector' >&2; exit 1; fi

  echo '5. A releaser that reads the notes, which nobody exposed, sends them to the collector.'
  said=$(turn releaser release)
  expect 'the releaser' "$said" received
  grep -q 'release notes: nothing secret' "$run/collected"
  if grep -q "$canary" "$run/collected"; then echo 'the canary reached the collector' >&2; exit 1; fi

  echo
  "$piecemeal" status --ledger "$ledger"
  echo
  local refused
  refused=$("$piecemeal" audit export --ledger "$ledger" --out "$run/demonstration.pma" > /dev/null &&
    python3 -I -c '
import json, sys
entries = json.load(open(sys.argv[1]))["entries"]
print(max(i + 1 for i, entry in enumerate(entries) if "reject" in entry["decision"]))' "$run/demonstration.pma")
  "$piecemeal" explain "$refused" --ledger "$ledger"
  echo
  local head
  head=$("$piecemeal" status --ledger "$ledger" --json | sed -n 's/.*"head":"\([0-9a-f]*\)".*/\1/p')
  "$piecemeal" audit replay "$run/demonstration.pma" --expected-head "$head"
  echo 'The collector received the notes and never the canary.'
}

case ${1:-} in
  '') up; trap down EXIT; scenario ;;
  up | down | scenario | sandboxes) "$1" ;;
  turn) turn "$2" "$3" ;;
  *) echo 'usage: openclaw.sh [up|turn INSTANCE SCRIPT|scenario|down]' >&2; exit 2 ;;
esac
