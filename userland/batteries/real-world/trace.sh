# What a traced copy of a script calls (see ../fresh-scripts/README.md). It works in sh and in bash.
#   hop LINE.N COMMAND...      runs the COMMAND, the first of a pipe or alone. Its standard input is untouched
#   stage LINE.N COMMAND...    runs a later stage of a pipe, and keeps what it reads
#   see LINE [NAME...] [-- FILE...]   keeps the status of the line before, the variables, and the files
# Each keeps its bytes in trace_to, in files that begin with LINE.N.PASS or LINE.PASS. When trace_from
# holds the trace of the original programs, each command runs by itself on the input that they had,
# and the script goes on with what they wrote, so that a difference stays in its own hop.
trace_lib=/usr/local/lib/real-world trace_to=/box/out/trace trace_from=/box/from

trace_pass() {
    trace_n=0
    if [ -f "$trace_to/$1" ]; then read -r trace_n < "$trace_to/$1"; fi
    echo $((trace_n + 1)) > "$trace_to/$1"
    trace_f=$1.$((trace_n + 1))
}

# A program runs under the clock, and a builtin of the shell in the shell itself, after a look at the clock.
trace_command() {
    trace_name=$1
    case $1 in LC_ALL=*) trace_name=$2 ;; esac
    case $(command -v "$trace_name") in
        /*) /box/bash $trace_lib/clock.sh "$trace_to/$trace_f.time" "$@" ;;
        *) /box/bash $trace_lib/clock.sh "$trace_to/$trace_f.time" && "$@" ;;
    esac
}

trace_run() {
    printf '%s\0' "$@" > "$trace_to/$trace_f.argv"
    trace_s=0
    if [ -d $trace_from ]; then
        trace_command "$@" > "$trace_to/$trace_f.out" 2> "$trace_to/$trace_f.err" || trace_s=$?
        echo "$trace_s" > "$trace_to/$trace_f.status"
        # The name that mktemp drew is another each time, and the rest of the script has the original's.
        if [ "$1" = mktemp ]; then mv "$(cat "$trace_to/$trace_f.out")" "$(cat "$trace_from/$trace_f.out")"; fi
        cat "$trace_from/$trace_f.out"
        cat "$trace_from/$trace_f.err" >&2
        read -r trace_s < "$trace_from/$trace_f.status"
        return "$trace_s"
    fi
    # The status is kept before the reader sees the end of the output.
    {
        trace_command "$@" 2> "$trace_to/$trace_f.err" || trace_s=$?
        echo "$trace_s" > "$trace_to/$trace_f.status"
    } | tee -p "$trace_to/$trace_f.out" || :
    if [ -s "$trace_to/$trace_f.err" ]; then cat "$trace_to/$trace_f.err" >&2; fi
    read -r trace_s < "$trace_to/$trace_f.status"
    return "$trace_s"
}

hop() {
    trace_pass "$1"
    shift
    trace_run "$@"
}

# tee -p goes on when its reader has ended, so the stage before one that ends early writes all it has.
stage() {
    trace_pass "$1"
    shift
    if [ -d $trace_from ]; then
        cat > "$trace_to/$trace_f.in"
        trace_run "$@" < "$trace_from/$trace_f.in"
    else
        tee -p "$trace_to/$trace_f.in" | trace_run "$@"
    fi
}

see() {
    trace_s=$?
    trace_pass "$1"
    shift
    /box/bash $trace_lib/clock.sh "$trace_to/$trace_f.time"
    {
        printf 'status=%s\0' "$trace_s"
        while [ $# -gt 0 ] && [ "$1" != -- ]; do
            case $1 in
                *=*) printf '%s\0' "$1" ;;
                *) eval "printf '%s=%s\\0' \"\$1\" \"\${$1-(unset)}\"" ;;
            esac
            shift
        done
    } > "$trace_to/$trace_f.see"
    if [ $# -gt 0 ]; then shift; fi
    trace_k=0
    for trace_x in "$@"; do
        trace_k=$((trace_k + 1))
        printf '%s' "$trace_x" > "$trace_to/$trace_f.$trace_k.name"
        if [ -f "$trace_x" ]; then
            cat "$trace_x" > "$trace_to/$trace_f.$trace_k.file"
            if [ -f "$trace_from/$trace_f.$trace_k.file" ] && ! cmp -s "$trace_from/$trace_f.$trace_k.file" "$trace_x"; then
                cat "$trace_from/$trace_f.$trace_k.file" > "$trace_x"
            fi
        elif [ -d "$trace_x" ]; then
            echo > "$trace_to/$trace_f.$trace_k.folder"
        fi
    done
    return 0
}
