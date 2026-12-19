#!/usr/bin/env bash
set -euo pipefail

tmp=$(mktemp -d)
trap 'rm -rf "$tmp"' EXIT
cp -R dist "$tmp/install path"
cd "$tmp"
ln -s "install path/bin/piecemeal" piecemeal
worker="install path/libexec/piecemeal/kernel"

env -i PATH=/nonexistent ./piecemeal doctor
./piecemeal --version
./piecemeal init --example release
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

mv "$worker" kernel
expect_failure 'cannot start'
printf '#!/bin/sh\necho piecemeal/0\n' > "$worker"
chmod +x "$worker"
expect_failure 'unexpected kernel response'
printf '#!/bin/sh\nexit 1\n' > "$worker"
expect_failure 'kernel failed'
cat > "$worker" <<'EOF2'
#!/bin/sh
if [ "$1" = --protocol ]; then echo piecemeal/1; exit; fi
cat > /dev/null
echo '{"protocol":"piecemeal/1","decisions":[{"approve":[]},{"approve":[]}],"grants":[],"exposed":[]}'
EOF2
expect_failure 'did not reject a known leak'
chmod -x "$worker"
expect_failure 'cannot start'
printf '#!/bin/sh\nhead -c 70000000 /dev/zero\n' > "$worker"
chmod +x "$worker"
expect_failure 'response too large'
printf '#!/bin/sh\nexec sleep 30\n' > "$worker"
expect_failure 'did not respond'
