#!/bin/sh
# Run from the checkout root on macOS. POSIX ex treats piped
# input as -s, so use a tty for startup and pipes for explicit commands.
set -eu
ex=$PWD/userland/target/debug/ex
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

status=0
for case_name in recovery_startup recovery_roundtrip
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
