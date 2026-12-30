#!/bin/sh
# No message is lost, whichever moment mail ends at while it writes a mailbox, or whatever fails.
#
# steps.sh DIR: DIR has mail. strace ends it at its Nth call of one kind, for every kind and every N,
# from the start to the end of a session. Then a new message comes, and the next mail opens the
# mailbox. After that each call that writes fails once as on a full disk. It replaces the mail of a
# user ann, so it runs only as root in a container.
[ -e /.dockerenv ] || { echo "run this in a container: it replaces the mail" >&2; exit 2; }
dir=${1:?the folder of the program}
at=/tmp/steps box=/var/mail/ann home=/home/ann
bad=0 steps=0 twice=0 finished=0
wrong() { echo "WRONG with \"$keys\" and $how at $call $n: $1"; bad=$((bad + 1)); }
message() { printf 'From %s Mon Dec 28 09:15:00 2026\nSubject: %s\n%s\n%s\n\n' "$1" "$1" "$2" "$3"; }
as() { (cd "$at" && runuser -u ann -- env -i PATH=/usr/bin:/bin HOME=$home "$@"); }
start() {
    rm -rf $box $home/mbox $home/.m* $home/mail-saved*
    { message one "" "the first"; message two "" "the second"; message three "" "the third"; } > $box
    chown ann:mail $box
    chmod 660 $box
    message old "Status: RO
" "an old one" > $home/mbox
    chown ann:ann $home/mbox
}
count() { cat "$2" 2>/dev/null | grep -c "$1"; }

id ann >/dev/null 2>&1 || useradd -m ann
rm -rf "$at"
mkdir -m 1777 "$at"
for keys in "d 1;p 2;q" "set hold;p 2;q" "d 3;q" "s 1 kept;q"; do
    echo "$keys" | tr ';' '\n' > "$at/keys"
    message late "" "a late one" > "$at/late"
    # What q alone leaves is right when the save before it failed.
    start
    echo q | as "$dir/mail" -n > /dev/null 2>&1
    cat $box "$at/late" > "$at/unsaved"
    start
    as strace -f -qq -o "$at/calls" "$dir/mail" -n < "$at/keys" > "$at/log" 2>&1
    cp $box "$at/done"
    all=$(sed -n 's/^[0-9]* *\([a-z0-9_]*\)(.*/\1:signal=KILL/p' "$at/calls" | sort -u)
    for call in $all pwrite64:error=ENOSPC write:error=ENOSPC ftruncate:error=EIO fsync:error=EIO renameat:error=ENOSPC rename:error=ENOSPC; do
        how=${call#*:} call=${call%%:*} n=0
        while n=$((n + 1)); do
            start
            rm -f "$at/kept"
            cp $box "$at/before"
            as strace -f -qq -o "$at/calls" -e trace="$call" -e inject="$call:$how:when=$n" "$dir/mail" -n < "$at/keys" > "$at/log" 2>&1
            [ "$(count 'killed by SIGKILL\|INJECTED' "$at/calls")" -gt 0 ] || break
            steps=$((steps + 1))
            # Everybody waits five minutes for the lock of a program that was ended. That is not the point here.
            rm -f $box.lock
            as sh -c "cat late >> $box"
            echo x | as "$dir/mail" -n > "$at/log" 2>&1 || wrong "the next mail failed: $(cat "$at/log")"
            [ "$(count 'finished now' "$at/log")" = 0 ] || finished=$((finished + 1))
            cat "$at/before" "$at/late" > "$at/either"
            cat "$at/done" "$at/late" > "$at/or"
            case $keys in s*1*) cmp -s $box "$at/unsaved" && cp $box "$at/or" ;; esac
            cmp -s $box "$at/either" || cmp -s $box "$at/or" || wrong "the mailbox is neither the old one nor the new one: $(cat $box)"
            [ "$(count 'an old one' $home/mbox)" = 1 ] || wrong "the old message in mbox is gone"
            copies=$(($(count 'the second' $box) + $(count 'the second' $home/mbox)))
            case $copies in 1) ;; 2) twice=$((twice + 1)) ;; *) wrong "there are $copies of the second message" ;; esac
            [ "$(count '^From ' $home/mbox)" = "$(count '^Subject' $home/mbox)" ] || wrong "mbox has a part of a message"
            case $keys in s*) [ $(($(count 'the first' $box) + $(count 'the first' "$at/kept"))) -ge 1 ] || wrong "the saved message is gone" ;; esac
            left=$(cd $home && ls -d .mail-saved* mail-saved* 2>/dev/null)
            [ -z "$left" ] || wrong "left over: $left"
        done
    done
done
rm -rf "$at"
echo "$steps steps, $bad wrong. The next mail finished $finished of them, and $twice left a message in both files"
[ "$bad" = 0 ]
