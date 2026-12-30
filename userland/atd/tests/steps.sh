#!/bin/sh
# No job is lost and none runs twice, whichever moment its atd ends at, or whatever fails.
#
# steps.sh DIR: DIR has at, atd, and sendmail. strace ends each process of `atd -s` at its Nth call
# of one kind, for every kind and every N, and then lets calls fail that only atd and sendmail make.
# Each time the next atd finishes the job. It installs the programs and replaces the jobs, so it runs
# only as root in a container.
[ -e /.dockerenv ] || { echo "run this in a container: it replaces the jobs" >&2; exit 2; }
dir=${1:?the folder of the programs}
jobs=/var/spool/cron/atjobs
at=/tmp/steps
bad=0 steps=0 twice=0 never=0
wrong() { echo "WRONG with $how at $call $n: $1"; bad=$((bad + 1)); }
lines() { grep -c "$1" "$2" 2>/dev/null; }
add() {
    rm -f /var/mail/ann "$at/ran"
    runuser -u ann -- sh -c "cd $at; echo 'echo x >> $at/ran; echo said' | at now" 2> "$at/made" || { cat "$at/made"; exit 1; }
}

grep -q '^daemon:' /etc/group || echo 'daemon:x:1:' >> /etc/group
id ann >/dev/null 2>&1 || useradd -m ann
rm -f /usr/bin/at /usr/sbin/atd /usr/sbin/sendmail
install -o root -g daemon -m 2755 "$dir/at" /usr/bin/at
install -o root -g root -m 755 "$dir/atd" /usr/sbin/atd
install -o root -g mail -m 2755 "$dir/sendmail" /usr/sbin/sendmail
rm -rf "$jobs" /run/atd.pid "$at"
mkdir -m 1777 "$at"
: > /etc/at.deny
atd -s

add
strace -f -qq -o "$at/calls" atd -d -s
all=$(sed -n 's/^[0-9]* *\([a-z0-9_]*\)(.*/\1:signal=KILL/p' "$at/calls" | sort -u)
for call in $all execve:error=ENOMEM fchmod:error=EIO fsync:error=EIO flock:error=ENOLCK setresuid:error=EAGAIN clone:error=EAGAIN; do
    how=${call#*:} call=${call%%:*} n=0
    while n=$((n + 1)); do
        add
        strace -f -qq -o "$at/calls" -e trace="$call" -e inject="$call:$how:when=$n" atd -d -s > "$at/log" 2>&1
        ended=$(lines 'killed by SIGKILL\|INJECTED' "$at/calls")
        # Everybody waits five minutes for the lock of a sendmail that was ended. That is not the point here.
        rm -f /var/mail/ann.lock
        # The first may only find out how far the job is.
        atd -d -s >> "$at/log" 2>&1
        atd -d -s >> "$at/log" 2>&1 || wrong "the next atd failed: $(cat "$at/log")"
        ran=$(lines x "$at/ran") said=$(lines '^said' /var/mail/ann) told=$(lines 'may not have done' /var/mail/ann)
        case ${ran:-0},${said:-0},${told:-0} in
            [2-9]*) wrong "the job ran $ran times" ;;
            *,0,0) wrong "the job is gone without a word (it ran ${ran:-0} times)" ;;
            0,[1-9]*) wrong "it said something and did not run" ;;
            0,*) never=$((never + 1)) ;;
            1,[01],*) ;;
            *) twice=$((twice + 1)) ;;
        esac
        left=$(ls -A "$jobs" | grep -v '^\.SEQ$\|^\.wake$\|^\.batch$')
        [ -z "$left" ] || { wrong "left over: $left"; rm -f "$jobs"/a* "$jobs"/.*.out; }
        [ "${ended:-0}" -gt 0 ] || break
        steps=$((steps + 1))
    done
done
rm -rf "$at"
echo "$steps steps, $bad wrong. $never jobs did not run, and their mail says so. $twice letters came twice"
[ "$bad" = 0 ]
