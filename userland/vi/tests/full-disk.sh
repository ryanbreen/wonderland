#!/bin/sh
# Run in an isolated container with /work mounted as a one-page tmpfs,
# /pty = btest's bcapture-pty example and /editor = the static vi binary.
# The original owns the only page. A staged save cannot allocate another. /copies is a tmpfs of two
# pages, which the copy of the edits fills.
set -eu
cd /work
printf 'original\n' >doc
result=$(TERM=xterm /pty 2000 '[{"wait":"original","row":1,"col":1},
 {"send":"ichanged \u001b:wq\r"},
 {"wait":"No space left on device","row":24,"any_col":true},
 {"send":":q\r"},{"wait":"E37: No write since last change","row":24,"any_col":true},
 {"send":":e!\r:q"},{"wait":"original","row":1,"col":1},
 {"screen":true},{"send":"\r"},{"exit":true}]' /editor tty doc)
printf '%s\n' "$result"
case "$result" in
    "status 0
"*"1|original
"*) ;;
    *) exit 1 ;;
esac
{
    IFS= read -r line
    test "$line" = original
    if IFS= read -r extra || test -n "$extra"; then exit 1; fi
} <doc
test "$(printf '%s' .bu-lines-*)" = '.bu-lines-*'

# The disk of the copies is full while text is typed. vi says so once and keeps the text, the file
# stays as it was, and what the copy got until then comes back after a kill.
export EXINIT='set directory=/copies'
typed=abcdefghijklmnopqrstuvwxyz
typed=$typed$typed$typed
steps=
for line in 1 2 3 4 5 6; do steps="$steps$line$typed\\r"; done
result=$(TERM=xterm /pty 2000 '[{"wait":"original","row":1,"col":1},
 {"send":"O'"$steps"'"},{"wait":"original","row":8,"col":1},{"screen":true},
 {"send":"\u001b:pre\r"},{"wait":"Cannot preserve edit buffer","row":24,"any_col":true},
 {"signal":9},{"exit":true}]' /editor tty doc)
printf '%s\n' "$result"
case "$result" in *"6|6$typed"*"8|original"*) ;; *) exit 1 ;; esac
test "$(cat doc)" = original
result=$(TERM=xterm /pty 2000 '[{"wait":"abc","row":1,"col":2},{"screen":true},
 {"send":":q!\r"},{"exit":true}]' /editor tty -r doc)
printf '%s\n' "$result"
case "$result" in *"1|1$typed"*"|original"*) ;; *) exit 1 ;; esac
