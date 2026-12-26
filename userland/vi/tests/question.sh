#!/bin/sh
# Mount the editor and bcapture-pty as in full-disk.sh, with a fresh /work.
set -eu
cd /work
# ex asks before it writes over a file that another program changed. One key without Enter is the
# answer, a key that is none has it ask again, and after a no the rest of the line runs. A yes
# takes the question's row.
printf 'one\n' >doc
answers=$(TERM=xterm /pty 5000 '[{"wait":":","row":3,"col":1},
 {"send":"s/one/ours/\r"},{"wait":":","row":5,"col":1},{"send":"!echo theirs >doc\r"},{"wait":":","row":8,"col":1},
 {"send":"w|1p\r"},{"wait":"(y/n)?","row":11,"col":35},{"send":"z"},{"wait":"z","row":11,"col":41},
 {"wait":"(y/n)?","row":12,"col":35},{"send":"n"},{"wait":"n","row":12,"col":41},{"wait":"ours","row":13,"col":1},
 {"wait":":","row":14,"col":1},{"send":"!cat doc\r"},{"wait":"theirs","row":16,"col":1},{"wait":":","row":18,"col":1},
 {"send":"x\r"},{"wait":"(y/n)?","row":21,"col":35},{"send":"y"},{"exit":true}]' /editor tty -e doc)
printf '%s\n' "$answers"
test "$(printf '%s\n' "$answers" | head -1)" = 'status 0'
printf 'ours\n' | cmp - doc
