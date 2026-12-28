#!/bin/sh
# Run each case in a fresh /work with static /ed, /ex, /vi, and /pty as in
# vi/suite/README.md. Check the actual files after the PTY is gone.
# Signal numbers per signal(7), interrupt byte per termios(3).
set -eu
cd /work
export TERM=xterm
HOME=$(printf 'home\377')
export HOME
mkdir "$HOME"
printf 'one\ntwo\377\n' >original
cp original doc

case $1 in
    hangup|fallback|stale|current)
        target=ed.hup
        if [ "$1" = stale ]; then
            HOME=$PWD
            printf 'OLD\n' >ed.hup
            ln ed.hup previous
        elif [ "$1" = current ]; then
            mv doc ed.hup
            ln -s ed.hup doc
            target=$HOME/ed.hup
        elif [ "$1" = fallback ]; then
            mkdir ed.hup
            target=$HOME/ed.hup
        fi
        /pty 3000 '[{"wait":">","row":2,"col":1},
          {"send":"1d\r"},{"wait":">","row":3,"col":1},
          {"send":"q\r"},{"wait":">","row":5,"col":1},
          {"signal":1},{"exit":true}]' /ed tty -p '>' doc >capture
        grep -Fx 'status 0' capture || { cat capture; exit 1; }
        cmp original doc
        printf 'two\377\n' | cmp - "$target"
        if [ "$1" = stale ]; then printf 'OLD\n' | cmp - previous; fi
        if [ "$1" = hangup ]; then test ! -e "$HOME/ed.hup"; fi
        ;;
    term)
        # POSIX ex, Asynchronous Events: SIGTERM has SIGHUP semantics.
        # No folder takes a copy for -r here, as only /work can be written, and ex says so after 1d.
        /pty 3000 '[{"wait":":","row":3,"col":1},
          {"send":"1d\r"},{"wait":":","row":6,"col":1},
          {"signal":15},{"exit":true}]' /ex tty doc >capture
        grep -Fx 'status 1' capture || { cat capture; exit 1; }
        cmp original doc
        printf 'two\377\n' | cmp - ed.hup
        ;;
    ex|vi)
        # Every changed text is kept, and an ed.hup that is there stays.
        printf 'OLD\n' >ed.hup
        printf 'three\nfour\n' >other
        set -- "$1" tty -c 'set hidden' -c 1d -c 'e other' -c 1d
        if [ "$1" = ex ]; then
            /pty 5000 '[{"exit":true}]' "/$@" -c '!kill -TERM $PPID' doc >capture
        else
            /pty 5000 '[{"wait":"four","row":1,"col":1},{"signal":15},{"exit":true}]' "/$@" doc >capture 2>&1
            grep -F 'The unsaved text is in ed.hup' capture
        fi
        cmp original doc
        printf 'three\nfour\n' | cmp - other
        printf 'OLD\n' | cmp - ed.hup
        printf 'four\n' | cmp - ed.hup.2
        printf 'two\377\n' | cmp - ed.hup.3
        ;;
    cancel)
        # Signal the process directly with an unfinished destructive command.
        # Unlike a terminal-generated interrupt this leaves input queued.
        /pty 3000 '[{"wait":":","row":3,"col":1},
          {"send":"1d\r"},{"wait":":","row":6,"col":1},
          {"send":"q!"},{"wait":":q!","row":6,"col":1},
          {"signal":2},{"wait":":","row":7,"col":1},
          {"send":"wq\r"},{"exit":true}]' /ex tty doc
        printf 'two\377\n' | cmp - doc
        ;;
    *) exit 2 ;;
esac
