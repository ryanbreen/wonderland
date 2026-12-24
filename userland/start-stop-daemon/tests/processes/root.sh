# Start and stop processes of other users. Run as root, as
#
#     sh root.sh PROGRAM
#
# in an empty directory. With Debian's start-stop-daemon as PROGRAM this wrote
# root.txt. The accounts are the ones that every Debian system has.
program=$1
here=$(pwd -P)
chmod 755 .
cp "$(command -v sleep)" nap
say() {
    "$program" "$@" > out 2> err < /dev/null
    status=$?
    echo "\$ $(printf '%s ' "$@" | sed "s|$here/||g;s/ $//")"
    cat out err | sed "s|$here/||g;s/pid [0-9][0-9]*/pid PID/"
    echo "= $status"
}
state() {
    sleep 0.1
    case $(sed -n 's/^State:[^A-Z]*\([A-Z]\).*/\1/p' "/proc/$pid/status" 2> /dev/null) in
        ''|Z) echo gone ;;
        *) echo running ;;
    esac
}

echo "== users and groups"
say -S -n none -c games -a /usr/bin/id
say -S -n none -c games:daemon -a /usr/bin/id
say -S -n none -c games -g daemon -a /usr/bin/id
say -S -n none -c 5:1 -a /usr/bin/id
say -S -n none -c games -a /bin/sh -- -c 'echo $HOME'
say -S -n none -c absent -a /usr/bin/id
say -S -n none -c games: -a /usr/bin/id
say -S -t -n none -c games:daemon -r /srv -N 3 -P rr:4 -I idle -a /bin/true -- a b

echo "== a service of another user"
say -S -b -m -p "$here/pid" -c games -x "$here/nap" -- 60
pid=$(cat pid)
sleep 0.2
ls -l pid | cut -d ' ' -f 1-4
sed -n 's/^\([UG]id:\)/\1/p' "/proc/$pid/status"
say -T -u games -n nap
say -T -u 5 -n nap
say -T -u root -n nap
chown games pid
say -K -p "$here/pid"
state
say -K -v -p "$here/pid" -u games
state

echo "== a root directory"
mkdir -p tree/bin
cp /bin/pwd tree/bin
say -S -r "$here/tree" -x /bin/absent
say -S -r "$here/absent" -n none -a /bin/true
say -S -t -r "$here/tree" -x /bin/pwd
