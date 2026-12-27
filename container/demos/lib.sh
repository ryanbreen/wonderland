# What the demos share. They are bash scripts, and the bash that runs them is Wonderland's.
set -u
export LC_ALL=C.UTF-8
originals=/usr/lib/debian/bin
everything=/usr/lib/wonderland/bu  # the one program that holds most of ours

# A folder that is gone when the demo ends. What the demo started ends too.
room=$(mktemp -d) || exit 1
started=()
leave() {
    trap - EXIT
    if [ ${#started[@]} -gt 0 ]; then
        kill "${started[@]}" 2> /dev/null
        wait "${started[@]}" 2> /dev/null
    fi
    cd / && rm -rf "$room"
}
trap leave EXIT
trap 'exit 130' INT TERM
cd "$room" || exit 1

failures=0
fail() {
    echo "  FAILED: $*"
    failures=$((failures + 1))
}
ending() {
    if [ "$failures" -gt 0 ]; then
        echo "$failures of the checks failed."
        exit 1
    fi
}

middle() { printf '%s\n' "$@" | sort -n | awk '{ v[NR] = $1 } END { print v[int((NR + 1) / 2)] }'; }

# clock FILE LINE: runs a line of shell with its output in FILE, and leaves its milliseconds in $took.
clock() {
    local from=${EPOCHREALTIME/./} status
    eval "$2" > "$1"
    status=$?
    took=$(((${EPOCHREALTIME/./} - from) / 10))
    took=$((took / 100)).$(printf %02d $((took % 100)))
    return $status
}

table() { printf '%-36s %10s %10s   %s\n' "$1" "Debian's" "ours" "ours / Debian's"; }

# race PAIRS LABEL THEIRS OURS: two lines of shell in turns. The one that goes first changes with each
# pair, and the middle time of each counts. Their output is in the files theirs and ours.
race() {
    local pairs=$1 label=$2 pair side a=() b=()
    for ((pair = 0; pair < pairs; pair++)); do
        for side in $((pair % 2)) $((1 - pair % 2)); do
            if [ "$side" = 0 ]; then
                clock theirs "$3" || fail "status $? from: $3"
                a+=("$took")
            else
                clock ours "$4" || fail "status $? from: $4"
                b+=("$took")
            fi
        done
    done
    their_ms=$(middle "${a[@]}") our_ms=$(middle "${b[@]}")
    awk -v label="$label" -v a="$their_ms" -v b="$our_ms" 'BEGIN {
        form = a < 10 && b < 10 ? "%-36s %7.1f ms %7.1f ms   %.2f\n" : "%-36s %7.0f ms %7.0f ms   %.2f\n"
        printf form, label, a, b, b / a
    }'
}
