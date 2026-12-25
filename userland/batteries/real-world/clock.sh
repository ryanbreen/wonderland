#!/bin/bash
# clock.sh FILE [COMMAND...]: run COMMAND, and write when it began and ended to FILE, in microseconds.
file=$1
shift
case ${1-} in LC_ALL=*) export "$1" && shift ;; esac
start=${EPOCHREALTIME/./} status=0
if [ $# -eq 0 ]; then
    echo "$start" > "$file"
    exit
fi
"$@" || status=$?
echo "$start ${EPOCHREALTIME/./}" > "$file"
exit $status
