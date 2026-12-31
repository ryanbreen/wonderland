#!/bin/sh
# run.sh LIST: runs each line of the list, and tells what it printed and its status.
out=$(mktemp) || exit
while IFS= read -r line; do
  echo "\$ $line"
  sh -c "$line" > "$out" 2> "$out.err" < /dev/null
  status=$?
  cat "$out"
  sed 's/^/E| /' "$out.err"
  echo "=> $status"
done < "$1"
rm -f "$out" "$out.err"
