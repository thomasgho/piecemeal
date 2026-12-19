#!/usr/bin/env bash
set -euo pipefail

root=$PWD
tmp=$(mktemp -d)
trap 'rm -rf "$tmp"' EXIT
cp -R dist "$tmp/install path"
cd "$tmp"
ln -s "install path/bin/piecemeal" piecemeal
worker="install path/libexec/piecemeal/kernel"

env -i PATH=/nonexistent ./piecemeal doctor
./piecemeal --version
./piecemeal init --example release
for created in plan.yaml piecemeal.yaml writer.yaml publisher.yaml; do
  [[ -f $created ]]
done
rm writer.yaml
if ./piecemeal init --example release 2>/dev/null || [[ -e writer.yaml ]]; then
  echo 'Overwrote existing work' >&2
  exit 1
fi
if ./piecemeal init 2>/dev/null; then
  echo 'Overwrote an existing plan' >&2
  exit 1
fi
status=0
./piecemeal check > result || status=$?
[[ $status == 1 ]]
grep -q 'customer-data → writer → docs → publisher → public' result

expect_failure() {
  local result=0
  ./piecemeal doctor 2>error.log || result=$?
  [[ $result == 1 ]]
  grep -q "$1" error.log
}

# The installed command records its kernel's digest and runs nothing else.
cp "$worker" kernel
printf '#!/bin/sh\necho piecemeal/1\n' > "$worker"
expect_failure 'is not the kernel this command was built with'
rm "$worker"
expect_failure 'cannot read'

# A test build records no digest, so it reaches the handling of a kernel that misbehaves.
cp "$root/target/debug/piecemeal" "install path/bin/piecemeal"
cp kernel "$worker"
./piecemeal doctor | grep -q 'did not record which kernel'
rm "$worker"
expect_failure 'cannot start'
printf '#!/bin/sh\necho piecemeal/0\n' > "$worker"
chmod +x "$worker"
expect_failure 'unexpected kernel response'
printf '#!/bin/sh\nexit 1\n' > "$worker"
expect_failure 'kernel failed'
cat > "$worker" <<'EOF2'
#!/bin/sh
if [ "$1" = --protocol ]; then echo piecemeal/1; exit; fi
cat
printf '\napprove\napprove\ngrants\nexposed secret\n'
EOF2
expect_failure 'did not reject a known leak'
cat > "$worker" <<'EOF2'
#!/bin/sh
if [ "$1" = --protocol ]; then echo piecemeal/1; exit; fi
sed 's/secret worker/worker secret/'
printf '\napprove worker\nreject secret worker public\ngrants secret worker\nexposed secret worker\n'
EOF2
expect_failure 'understood the request differently'
chmod -x "$worker"
expect_failure 'cannot start'
printf '#!/bin/sh\nhead -c 70000000 /dev/zero\n' > "$worker"
chmod +x "$worker"
expect_failure 'response too large'
printf '#!/bin/sh\nexec sleep 30\n' > "$worker"
expect_failure 'did not respond'
