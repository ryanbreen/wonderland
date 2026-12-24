# What ours does where the original does harm: safer.txt is written by hand,
# and start-stop-daemon(8) names each difference. Run as
#
#     sh safer.sh PROGRAM
#
# in an empty directory. As root it also starts a program in a root directory
# that has no accounts.
program=$1
here=$(pwd -P)
cp "$(command -v sleep)" nap
cp "$(command -v true)" brief

hide() {
    sed "s|$here/||g;s/\b$pid\b/PID/g"
}
say() {
    "$program" "$@" > out 2> err < /dev/null
    status=$?
    echo "\$ $(printf '%s ' "$@" | sed 's/ $//' | hide)"
    cat out err | hide
    echo "= $status"
}

echo "== a process that has ended, whose parent has not noticed"
sh -c './brief & echo $! > pid; exec ./nap 60' &
parent=$!
while ! grep -q '^State:.*Z' "/proc/$(cat pid 2> /dev/null)/status" 2> /dev/null; do sleep 0.01; done
pid=$(cat pid)
say -T -p "$here/pid"
say -T -n brief
say -S -t -n brief -a /bin/true
say -K -p "$here/pid"
say -K -R 5 -n brief
kill $parent

echo "== a process that cannot be signaled"
./nap 60 &
pid=$!
echo $pid > pid
say -K -s 99 -p "$here/pid"
say -K -s 99 -o -p "$here/pid" --remove-pidfile
say -K -s 99 -o -R 5 -p "$here/pid" --remove-pidfile
say -K -R forever/-99/1 -n nap -p "$here/pid"
test -e pid && echo "the PID file is left"

echo "== a link to a PID file"
ln -s pid link
say -K -p "$here/link"
say -T -p "$here/link"
say -S -t -p "$here/link" -a /bin/true
say -T -p "$here/link" -n nap
kill $pid

echo "== a PID file that cannot be written"
rm pid
(
    trap '' XFSZ
    ulimit -f 0
    "$program" -S -b -m -p "$here/pid" -x "$here/nap" -- 60 2> /dev/null
    echo "= $?"
)
sleep 0.2
say -T -x "$here/nap"
wc -c < pid

[ "$(id -u)" = 0 ] || exit 0
echo "== a root directory without accounts"
mkdir root
for file in /usr/bin/id $(ldd /usr/bin/id | grep -o '/[^ ]*'); do
    mkdir -p "root$(dirname "$file")"
    cp "$file" "root$file"
done
say -S -r "$here/root" -n none -c games:daemon -a /usr/bin/id -- -G

echo "== a root directory where no socket can be made"
rm pid
say -S -b -m -p "$here/pid" --notify-await -r "$here/root" -x /usr/bin/id
test -e pid || echo "no PID file is made"
echo 99999999 > pid
say -S -b -m -p "$here/pid" --notify-await -r "$here/root" -x /usr/bin/id
cat pid
