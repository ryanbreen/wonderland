# Start, signal, and stop real processes. Run as
#
#     sh user.sh PROGRAM
#
# in an empty directory. With Debian's start-stop-daemon as PROGRAM this wrote
# user.txt. Process numbers are written as PID.
program=$1
here=$(pwd -P)
cp "$(command -v sleep)" nap
cat > stubborn <<'END'
#!/bin/sh
for name in TERM HUP USR1; do trap "echo $name >> signals" "$name"; done
: > ready
while :; do sleep 0.05; done
END
cat > slow <<'END'
#!/bin/sh
trap 'sleep 0.5; exit' TERM
: > ready
while :; do sleep 0.05; done
END
cat > files <<'END'
#!/bin/sh
for fd in 0 1 2 7; do
    if [ -e /proc/$$/fd/$fd ]; then readlink /proc/$$/fd/$fd | sed "s|^$HERE|HERE|;s|^|$fd: |"; fi
done 8> "$HERE/open" >&8
END
cat > show <<'END'
#!/bin/sh
echo "$# arguments: $*"
echo "directory $(pwd -P | sed "s|^$HERE|HERE|"), mask $(umask), nice $(nice)"
echo "session led: $(($(cut -d ' ' -f 6 /proc/$$/stat) == $$))"
echo error >&2
END
chmod 755 stubborn slow show files
export HERE="$here"
unset NOTIFY_SOCKET

# Leave out what differs from run to run.
hide() {
    sed "s|$here/||g;s|$here|.|g;s/\b$pid\b/PID/g;s/\b$$\b/PARENT/g;s/-u $(id -u)\b/-u USER/"
}
say() {
    "$program" "$@" > out 2> err < /dev/null
    status=$?
    echo "\$ $(printf '%s ' "$@" | sed 's/ $//' | hide)"
    cat out err | hide
    echo "= $status"
}
# Run a program that this script did not start through PROGRAM.
begin() {
    rm -f ready signals
    "$@" &
    pid=$!
    echo $pid > pid
    case $1 in ./*) while [ ! -e ready ]; do sleep 0.01; done ;; *) sleep 0.1 ;; esac
}
state() {
    sleep 0.1
    case $(sed -n 's/^State:[^A-Z]*\([A-Z]\).*/\1/p' /proc/$pid/status 2> /dev/null) in
        ''|Z) echo gone ;;
        *) echo running ;;
    esac
    if [ -e signals ]; then tr '\n' ' ' < signals; echo; fi
}
pid=none

echo "== start"
say -S -p "$here/pid" -x "$here/nap" -b -m -- 60
pid=$(cat pid)
state
say -T -p "$here/pid"
say -T -x "$here/nap"
say -T -n nap -u "$(id -u)" -p "$here/pid"
say -T --pid "$pid" -n other
say -S -p "$here/pid" -x "$here/nap" -b -m -- 60
say -S -q -o -p "$here/pid" -x "$here/nap"
say -K -t -p "$here/pid" -s HUP -R 5
say -K -p "$here/pid" -x "$here/nap" -v --remove-pidfile
state
test -e pid && echo "the PID file is left"
say -T -p "$here/pid"

echo "== signals"
begin ./stubborn
say -K -s USR1 -v -p "$here/pid" -n stubborn
state
say -K -s 1 -p "$here/pid"
state
say -K -s KILL --pid "$pid" --ppid $$
state
say -T -p "$here/pid" -n stubborn
say -T -p "$here/absent" -n stubborn

echo "== retry"
begin ./slow
say -K -v -R 5 -p "$here/pid"
state
begin ./stubborn
say -K -v -R TERM/1/HUP/1 -p "$here/pid" --remove-pidfile
state
test -e pid && echo "the PID file is left"
rm signals
say -K -v -R 1 -s USR1 -p "$here/pid" -n stubborn
state
begin ./stubborn
(sleep 2.5; kill -9 $pid) &
say -K -R forever/TERM/1 -p "$here/pid" -n stubborn
state
say -K -R TERM/5 -p "$here/pid" -n stubborn

echo "== PID files"
begin "$here/nap" 60
chmod 666 pid
say -K -p "$here/pid"
state
chmod 644 pid
for text in '' x "x$pid"; do
    echo "$text" > pid
    say -K -p "$here/pid"
    say -T -p "$here/pid"
done
printf '\n %s and more\n' "$pid" > pid
say -K -p "$here/pid"
state

echo "== a file with many names"
ln -s nap doze
ln nap rest
begin "$here/doze" 60
for name in nap doze rest; do say -K -t -v -x "$here/$name"; done
say -S -t -x "$here/rest"
say -K -t -x /bin/true
# An upgrade replaces the file while it runs.
cp nap new
mv new nap
say -K -v -R 5 -x "$here/doze"
state
rm doze rest

echo "== the program's surroundings"
exec 7> seven
say -S -n none -a "$here/show" -- a 'b  c'
say -S -n none -a "$here/files"
cat open
say -S -n none -k 027 -d "$here" -N 3 -a "$here/show"
say -S -n none -b -O "$here/log" -a "$here/show" -- a
sleep 0.5
cat log
say -S -n none -b -O "$here/log" -a "$here/files"
sleep 0.5
cat open
say -S -n none -b -a "$here/files"
sleep 0.5
cat open
say -S -n none -b -C -a "$here/files"
sleep 0.5
cat open
rm pid
(umask 077; say -S -n none -m -p "$here/pid" -a "$here/show"; ls -l pid | cut -c 1-10)
rm pid
(umask 077; say -S -n none -b -m -p "$here/pid" -a "$here/show"; ls -l pid | cut -c 1-10)

echo "== programs that cannot start"
say -S -x "$here/absent"
say -S -n none -a "$here/absent"
say -S -n none -a "$here"
say -S -n none -a nap
say -S -n none -d "$here/absent" -a "$here/nap"
say -S -n none -b -O "$here/absent/log" -a "$here/nap"
