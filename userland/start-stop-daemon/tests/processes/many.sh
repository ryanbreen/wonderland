# One file that holds many commands, as bu does: links with their names lead to it, and
# --exec means the command of its name. many.txt is written by hand, because the original goes
# by the file alone and ends them all. Run as
#
#     bash many.sh PROGRAM
#
# in an empty directory. Here sleep stands for every command.
program=$1
here=$(pwd -P)
cp "$(command -v sleep)" bu
for name in cron tail xz; do ln -s bu $name; done
printf '#!%s\nwhile :; do sleep 0.1; done\n' "$here/bash" > script

hide() {
    sed -E "s|$here/||g
        s/(to|pid) $cron\b/\1 CRON/;s/(to|pid) $tail\b/\1 TAIL/;s/(to|pid) ${reader:-0}\b/\1 READER/"
}
say() {
    "$program" "$@" > out 2> err < /dev/null
    status=$?
    echo "\$ $(printf '%s ' "$@" | sed 's/ $//' | hide)"
    cat out err | hide
    echo "= $status"
}
runs() {
    kill -0 "$1" 2> /dev/null && echo "$2 goes on"
}

echo "== two commands of one file"
"$here/cron" 60 &
cron=$!
"$here/tail" 60 &
tail=$!
sleep 0.2
say -K -t -x "$here/cron"
say -K -t -x "$here/tail"
say -K -t -x "$here/xz"
say -T -x "$here/xz"
say -S -t -x "$here/xz"
say -S -t -x "$here/cron"
say -K -t -x "$here/bu"

echo "== with another condition"
echo $tail > pid
say -K -t -p "$here/pid" -x "$here/tail"
say -K -t -p "$here/pid" -x "$here/cron"
say -S -t -p "$here/pid" -x "$here/cron"
say -K -t -n tail -x "$here/cron"
say -K -t -u nobody -x "$here/cron"
say -K -R 5 -p "$here/pid" -x "$here/xz"

echo "== a file that was replaced while they ran"
cp bu new
mv new bu
say -T -x "$here/cron"
say -K -t -x "$here/cron"
say -K -t -x "$here/xz"
say -K -v -R 5 -x "$here/xz"
say -K -v -R 5 -x "$here/cron"
wait $cron 2> /dev/null
runs $tail tail

echo "== a command that the file's own name starts, or that has another name"
kill $tail
wait $tail 2> /dev/null
(exec -a cron "$here/tail" 60) &
tail=$!
(exec -a cron "$here/bu" 60) &
cron=$!
sleep 0.2
say -K -t -x "$here/cron"
say -K -t -x "$here/tail"
kill $cron $tail

echo "== a script with the name of a command, which bash of that file reads"
cp "$(command -v bash)" new
mv new bu
ln -s bu bash
mkdir init.d
mv script init.d/cron
chmod 755 init.d/cron
"$here/init.d/cron" &
reader=$!
sleep 0.2
say -K -t -x "$here/cron"
say -K -t -x "$here/bash"
kill $reader

echo "== hard links to a file that says that it holds many"
mkdir hard
cp "$(command -v sleep)" hard/cron
printf '\nsleep: refused, because this file holds every command\n' >> hard/cron
ln hard/cron hard/tail
"$here/hard/cron" 60 &
cron=$!
"$here/hard/tail" 60 &
tail=$!
sleep 0.2
say -K -t -x "$here/hard/cron"
say -K -t -x "$here/hard/tail"
kill $cron $tail

echo "== hard links to another file"
cp "$(command -v sleep)" hard/one
ln hard/one hard/two
"$here/hard/one" 60 &
cron=$!
sleep 0.2
say -K -t -x "$here/hard/two"
kill $cron
