# What the traced script of the demo `steps` calls, in bash. The script comes from
# userland/batteries/fresh-scripts, whose README says how such a copy is made.
#   hop LINE.N COMMAND...      runs a command that starts a pipe or stands alone
#   stage LINE.N COMMAND...    runs a later stage of a pipe
#   see LINE [NAME...] [-- FILE...]   keeps the variables, and the files
# Each keeps what it saw in files of the folder $STEPS that begin with LINE.N and the count of its
# passes. A stage waits until it has all of its input, so its time is its own. What the trace itself
# needs is Debian's cat on both sides.
cat=/usr/lib/debian/bin/cat

step_begin() {
    # The stages of a pipe are subshells, where a variable would be lost, so a file has the count.
    local pass=0
    if [ -f "$STEPS/$1.passes" ]; then read -r pass < "$STEPS/$1.passes"; fi
    echo $((++pass)) > "$STEPS/$1.passes"
    step=$STEPS/$1.$pass
}

# The words of a command, as somebody would type them.
as_typed() {
    local word
    for word; do
        case $word in
            '' | *[!A-Za-z0-9_./:=+-]*) if [[ $word = *\'* ]]; then printf '%q ' "$word"; else printf "'%s' " "$word"; fi ;;
            *) printf '%s ' "$word" ;;
        esac
    done
}

step_run() {
    local from status
    as_typed "$@" > "$step.command"
    if [ "$(type -t "$1")" = file ]; then
        hash "$1"
        from=${EPOCHREALTIME/./}
        "$@" > "$step.out" 2> "$step.err"
        status=$?
        echo $((${EPOCHREALTIME/./} - from)) > "$step.time"
    else
        "$@" > "$step.out" 2> "$step.err"
        status=$?
    fi
    echo $status > "$step.status"
    $cat "$step.out"
    if [ -s "$step.err" ]; then $cat "$step.err" >&2; fi
    return $status
}

hop() {
    step_begin "$1"
    shift
    step_run "$@"
}

stage() {
    step_begin "$1"
    shift
    $cat > "$step.in"
    step_run "$@" < "$step.in"
}

see() {
    step_begin "$1.0"
    shift
    while [ $# -gt 0 ] && [ "$1" != -- ]; do
        printf '%s=%s\n' "$1" "${!1-(unset)}"
        shift
    done > "$step.see"
    if [ $# -gt 0 ]; then shift; fi
    local file number=0
    for file in "$@"; do
        if [ -f "$file" ]; then $cat "$file" > "$step.file$((++number))"; fi
    done
}
