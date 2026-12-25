#!/bin/sh
# Run as root in a disposable Linux container with the path to zstd.
set -eu
dir=$(mktemp -d)
trap 'rm -rf "$dir"' EXIT
cd "$dir"
printf 'data\n' > a
chmod 640 a
chown 65534:7 a
chmod 777 .

# Root keeps the owner and the group, and others the group, if it is theirs.
"$1" -q --rm a
test "$(stat -c '%u:%g:%a' a.zst)" = 65534:7:640
chown 1:7 a.zst
setpriv --reuid=65534 --regid=65534 --groups=7 "$1" -dq a.zst
test "$(stat -c '%u:%g:%a' a)" = 65534:7:640
printf 'data\n' | cmp - a
