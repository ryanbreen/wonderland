#!/bin/bash
# One run of one script, in its private space of the throwaway container (see README.md).
#   guest.sh SIDE MODE SECONDS RUN ABSENT NAME...  < tar of the work folder  > tar of the results
# SIDE is reference or wonderland, and says what the NAMEs lead to. Either way each NAME is
# a link in /box/first, which comes first in PATH, so the two sides look alike to the
# script. MODE is plain; or watched, which puts the timer between the link and the
# program; or timed, which does that and leaves the files made out of the results. ABSENT
# lists commands this machine is to lack, or is -.
#
# With no NAME, SIDE is debian, ours, or breenix, and the machine's own shells and commands run
# everything: box.sh put ours in the place of Debian's, and Breenix has no others. Then MODE can
# also be trace, for a copy that keeps its hops in /box/out/trace (see trace.sh). When the tar has a
# folder .from, with the trace of the original programs, each hop runs alone on what is in it.
set -eu
umask 022
side=$1 mode=$2 seconds=$3 run=$4 absent=$5
shift 5
lib=/usr/local/lib/real-world
if [ "$side" = breenix ]; then find /box /work /home/user /tmp -mindepth 1 -delete; fi
mkdir /box/first /box/target /box/out
tar -xf - -C /work
if [ "$mode" = trace ]; then
    mkdir /box/out/trace
    ln -s "$BASH" /box/bash
    if [ -d /work/.from ]; then mv /work/.from /box/from; mode=timed; fi
fi
for name; do
    if [ "$side" = wonderland ]; then
        program=$lib/programs/$name
        # Without this, the script would find Debian's program of that name later in PATH.
        [ -x "$program" ] || { echo "guest.sh: the image has no $name of ours" >&2; exit 1; }
    else
        program=$(type -P -- "$name") || continue
    fi
    ln -s "$program" "/box/target/$name"
    if [ "$mode" = plain ]; then ln -s "/box/target/$name" "/box/first/$name"; else ln -s $lib/timed "/box/first/$name"; fi
done

rest=/usr/bin:/usr/sbin
if [ "$side" = breenix ]; then rest=$rest:/bin:/sbin; fi  # Debian's /bin is /usr/bin, and Breenix's is not.
if [ "$absent" != - ]; then
    rest=/box/rest:/usr/sbin
    mkdir /box/rest
    ln -s /usr/bin/* /box/rest/
    for name in $absent; do rm -f "/box/rest/$name" "/box/first/$name"; done
fi

control() {
    case $side in debian | ours | breenix) return ;; esac
    for ((i = 0; i < 100; i++)); do
        if { exec 3<>/dev/tcp/control.real-world.invalid/80; } 2>/dev/null; then
            printf 'GET /%s HTTP/1.1\r\nHost: control.real-world.invalid\r\n\r\n' "$1" >&3
            cat <&3
            exec 3>&-
            return
        fi
        sleep 0.1
    done
    echo 'guest.sh: the proxy did not answer' >&2
    exit 1
}

control begin > /box/out/begin
: > /box/out/times
cd /work
date +%s > /box/out/started
status=0
limit=$(type -P timeout)
from=${EPOCHREALTIME/./}
env -i PATH="/box/first:$rest" HOME=/home/user USER=user LOGNAME=user \
    SHELL=/bin/bash LANG=C.UTF-8 TZ=UTC TERM=dumb \
    "$limit" -k 5 "$seconds" /bin/bash -c "$run" < /dev/null > /box/out/stdout 2> /box/out/stderr || status=$?
echo $((${EPOCHREALTIME/./} - from)) > /box/out/elapsed
echo $status > /box/out/status
control end > /box/out/requests
if [ "$mode" = timed ]; then tar -cf - -C / box/out; else tar -cf - -C / box/out work home/user tmp; fi
