#!/bin/sh
# Run as root in a disposable Linux container with the path to xz.
set -eu
dir=$(mktemp -d)
trap 'rm -rf "$dir"' EXIT
cd "$dir"
printf 'data\n' > a
chmod 664 a
chown 0:7 a
chown 65534 .

# Another user's file can be converted. If the caller is not in its group, the
# caller's own group gets no more than everyone does, and a warning says so.
status=0
setpriv --reuid=65534 --regid=65534 --clear-groups "$1" a 2>err || status=$?
test $status = 2
grep -q 'xz: a.xz: Cannot set the file group: ' err
test "$(stat -c '%u:%g:%a' a.xz)" = 65534:65534:644
test ! -e a

chown 0:7 a.xz
chmod 660 a.xz
setpriv --reuid=65534 --regid=65534 --groups=7 "$1" -d a.xz
test "$(stat -c '%u:%g:%a' a)" = 65534:7:660
printf 'data\n' | cmp - a
