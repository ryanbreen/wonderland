#!/bin/sh
# Mount the editor and bcapture-pty as in full-disk.sh, with a fresh /work.
set -eu
cd /work
printf 'one\ntwo\none more\nfour\n' >doc
# Check the child's actual tty, output on the main screen and a complete
# repaint after each acknowledgement, including the two pipe directions.
result=$(TERM=xterm /pty 3000 '[{"wait":"one","row":1,"col":1},
 {"send":":!stty -g >settings; echo hi; echo there\r"},
 {"wait":"hi","row":2,"col":1},{"wait":"there","row":3,"col":1},
 {"wait":"Press ENTER","row":5,"col":1},{"send":"\r"},
 {"wait":"one","row":1,"col":1},{"wait":"four","row":4,"col":1},
 {"send":":2w !cat\r"},{"wait":"two","row":22,"col":1},
 {"wait":"Press ENTER","row":24,"col":1},{"send":" "},
 {"wait":"one more","row":3,"col":1},
 {"send":":r !echo inserted; echo notice >&2\r"},{"wait":"inserted","row":2,"col":1},
 {"wait":"notice","row":3,"col":1},{"wait":"four","row":6,"col":1},{"send":":q!\r"},{"exit":true}]' /editor tty doc)
printf '%s\n' "$result"
test "$(printf '%s\n' "$result" | head -1)" = 'status 0'
# A mapping that waits for a longer one until its time is over uses the terminal like any
# other. A substitution that asks does so in the line interface where Q starts it.
printf 'one\ntwo\n' >doc
result=$(TERM=xterm /pty 5000 '[{"wait":"one","row":1,"col":1},
 {"send":":nnoremap ,m :!echo made<CR>\r:nnoremap ,mx dd\r,m"},
 {"wait":"made","row":2,"col":1},{"wait":"Press ENTER","row":4,"col":1},{"send":"\r"},
 {"wait":"two","row":2,"col":1},{"send":":unmap Q\rQ"},{"wait":"Entering Ex mode.","row":5,"col":1},{"wait":":","row":6,"col":1},
 {"send":"s/one/1/c\r"},{"wait":"^^^","row":8,"col":1},
 {"send":"y\r"},{"wait":"1","row":10,"col":1},{"send":"wq\r"},{"exit":true}]' /editor tty doc)
printf '%s\n' "$result"
test "$(printf '%s\n' "$result" | head -1)" = 'status 0'
printf '1\ntwo\n' | cmp - doc
# Compare input, output, control and local flags to the initial PTY.
before=$(printf '%s\n' "$result" | sed -n 's/^before [^ ]* //p')
test "$(cut -d: -f1-4 settings)" = "$(echo "$before" | cut -d: -f1-4)"
