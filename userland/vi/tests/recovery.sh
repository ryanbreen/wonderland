#!/bin/sh
# Run from the checkout root on macOS. POSIX ex treats piped
# input as -s, so use a tty for startup and pipes for explicit commands.
set -eu
ex=$PWD/userland/target/debug/ex
kill=$PWD/userland/vi/tests/kill.py
work=$(mktemp -d "${TMPDIR:-/tmp}/vi-recovery.XXXXXXXX")
trap 'rm -rf "$work"' EXIT
cd "$work"
mkdir home snapshots
export HOME=$PWD/home
unset EXINIT
printf 'original\n' >doc

recovery_startup() (
    printf '\nset number\n' >home/.exrc
    printf 'set nonumber\n' >.exrc
    script -q /dev/null "$ex" -c 1p -c 'q!' doc >startup
    grep -q '1 original' startup
    EXINIT='set number exrc' script -q /dev/null "$ex" -c 1p -c 'q!' doc >local
    # script may echo EOF and backspaces before the first command.
    eof=$(printf '\\^D\010\010')
    sed "s/^$eof//" local | grep -q '^original'
    mv .exrc commands
    ln -s commands .exrc
    EXINIT='set number exrc' script -q /dev/null "$ex" -c 1p -c 'q!' doc >unsafe 2>&1 || :
    grep -q 'exrc' unsafe
    ! sed "s/^$eof//" unsafe | grep -q '^original'
    grep -q '1 original' unsafe
    chmod 664 home/.exrc
    script -q /dev/null "$ex" -c 1p -c 'q!' doc >writable 2>&1 || :
    grep -q 'exrc' writable
    sed "s/^$eof//" writable | grep -q '^original'
    chmod 600 home/.exrc
    ln home/.exrc home/alias
    script -q /dev/null "$ex" -c 1p -c 'q!' doc >linked
    grep -q '1 original' linked
    # A command that fails is named with its place, and the ones after it still run.
    rm home/alias
    printf 'set nosuch\n\nfrobnicate\nset number\n' >home/.exrc
    script -q /dev/null "$ex" -c 1p -c 'q!' doc >wrong || :
    grep -q '~/.exrc line 1: E518: Unknown option: nosuch' wrong
    grep -q '~/.exrc line 3: E492: Not an editor command: frobnicate' wrong
    grep -q '1 original' wrong
)

recovery_roundtrip() (
    printf 'original\nunsaved\377\n' >expected
    printf 'set directory=snapshots\na\nunsaved\377\n.\npreserve\nq\n' | "$ex" doc
    printf 'set directory=snapshots\nrecover doc\nw restored\nq!\n' | "$ex"
    cmp expected restored
    printf 'original\n' | cmp - doc
)

# A hangup leaves the text where -r finds it, and nothing in the folder of the file.
recovery_hangup() (
    mkdir hung hung/copies
    cd hung
    export EXINIT="set directory=$PWD/copies"
    printf 'original\n' >doc
    script -q /dev/null "$ex" -c 's/orig/unsaved orig/' -c '!kill -HUP $PPID' doc >screen </dev/null || :
    printf 'original\n' | cmp - doc
    test "$(echo *)" = 'copies doc screen'
    printf 'set directory=copies\nrecover doc\nw restored\nq!\n' | "$ex"
    printf 'unsaved original\n' | cmp - restored
)

# Keys in a file go to vi before those of the terminal, so one vi can start another here.
recovery_question() (
    vi=$(dirname "$ex")/vi
    mkdir copies
    export EXINIT="set directory=$PWD/copies"
    try() {
        printf "$1" >keys
        script -q /dev/null "$vi" -s keys doc >screen </dev/null
    }
    asks_nothing() {
        if grep -q ATTENTION screen; then return 1; fi
    }
    printf 'original\n' >doc
    # Another vi has the file open: q leaves with 1, o only reads it, and e edits it.
    printf 'q\033:qa!\r' >quit
    printf 'o\033:set ro?\rx:w\r:q!\r' >only
    printf 'e:s/original/both/|x\r' >edit
    # The file is not what it was, so there is a question about that when edit is done.
    try ":!$vi -s quit doc; echo \$? >left\r:!$vi -s only doc\r:!$vi -s edit doc\ro\r:q!\r"
    grep -q 'STILL RUNNING' screen
    grep -q '  readonly' screen
    printf '1\n' | cmp - left
    printf 'both\n' | cmp - doc
    # An unchanged copy asks nothing, and the edits of a vi that ended come back with r.
    try ':q\r'
    asks_nothing
    try 'x:preserve\r:q!\r'
    printf 'both\n' | cmp - doc
    try 'r\033:x\r'
    grep -q ATTENTION screen
    printf 'oth\n' | cmp - doc
    try 'x:w\r:q\r'
    asks_nothing
    try 'd\033:q\r'
    try ':q\r'
    asks_nothing
    printf 'th\n' | cmp - doc
    # Each copy has its own question, the newest first, and d deletes one.
    printf 'original\n' >doc
    try 'x:preserve\r:q!\r'
    try 'exxx:preserve\r:q!\r'
    try 'dr\033:x\r'
    printf 'riginal\n' | cmp - doc
    test "$(ls -A copies | wc -l)" -eq 1
)

# What comes after the command that opens the file waits for the answer: q drops it, and
# with e it goes on.
recovery_waits() (
    vi=$(dirname "$ex")/vi
    mkdir waiting
    export EXINIT="set directory=$PWD/waiting"
    waits() {
        for answer in q e
        do
            printf 'original\n' >doc
            printf 'other\n' >other
            printf "$2$answer\033${5-}:qa!\r" >inner
            # Enter also answers the question about a file that is not what it was.
            printf ":!$vi -s inner $1\r\r\r:q!\r" >outer
            script -q /dev/null "$vi" -s outer doc >screen </dev/null
            grep -q 'STILL RUNNING' screen
            if test "$answer" = q
            then printf 'original\n' | cmp - doc
            else printf "$3\n" | cmp - doc
            fi
        done
        printf "$4\n" | cmp - other
    }
    waits other ':e doc|%%s/orig/X/|w\r' Xinal other
    # Measured: an answer drops the keys of a mapping or of :normal that are still to come.
    waits other ':map Z :e doc\026\rxx:w\026\rx\rZ' original other
    waits other ':normal :e doc\026\rxx:w\026\r\r' original other
    # A window's file is opened, and asked about, before the first key.
    waits '-o other doc' '' Xoriginal Xother ':windo s/^/X/|w\r'
    waits 'other doc' ':set hidden\r:argdo s/^/X/|w\r' Xoriginal Xother
    waits "-c 's/^/X/|w' doc" '' Xoriginal other
    waits '-c n -c s/^/X/ -c w other doc' '' Xoriginal other
)

recovery_kill() (
    python3 -B "$kill" "$(dirname "$ex")/vi"
)

status=0
for case_name in recovery_startup recovery_roundtrip recovery_hangup recovery_question recovery_waits recovery_kill
do
    echo "$case_name"
    set +e
    (set -e; "$case_name")
    result=$?
    set -e
    if test "$result" != 0; then
        echo "$case_name failed ($result)" >&2
        status=1
    fi
done
exit "$status"
