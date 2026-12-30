#!/bin/sh
# Mount the editor and bcapture-pty as in full-disk.sh, with a fresh /work.
set -eu
cd /work
printf 'one\ntwo\n' >doc
# POSIX ex Asynchronous Events. Wait for command mode after each signal
# without sending an Escape that could hide a lost interrupt.
result=$(TERM=xterm /pty 2000 '[{"wait":"one","row":1,"col":1},
 {"send":"Ahello"},{"wait":"onehello","row":1,"col":1},
 {"signal":2},{"wait":"1,8 ","row":24,"any_col":true},
 {"send":":q!"},{"wait":":q!","row":24,"col":1},
 {"signal":2},{"wait":"1,8 ","row":24,"any_col":true},
 {"signal":2},{"wait":"Type  :qa!","row":24,"col":1},
 {"send":":wq\r"},{"exit":true}]' /editor tty doc)
printf '%s\n' "$result"
test "$(printf '%s\n' "$result" | head -1)" = 'status 0'
printf 'onehello\ntwo\n' | cmp - doc

# What Ctrl-C ends is the command, and not an expression of the status line that comes after it.
cat >rc <<'EOF'
function! Words()
  let l:sum = 0
  for l:line in getline(1, '$')
    let l:sum += len(split(l:line))
  endfor
  return l:sum
endfunction
set laststatus=2 statusline=%{Words()}\ words
EOF
result=$(TERM=xterm /pty 2000 '[{"wait":"2 words","row":23,"col":1},
 {"send":":sleep 200m | call writefile([\"\\e[9;1Hnow\"], \"/dev/tty\", \"ab\") | while 1 | endwhile\r"},
 {"wait":"now","row":9,"col":1},{"signal":2},{"wait":"Interrupted","row":24,"col":1},
 {"send":"ox y"},{"wait":"4 words","row":23,"col":1},
 {"send":"\u0003:qa!\r"},{"exit":true}]' /editor tty -u rc doc)
printf '%s\n' "$result"
test "$(printf '%s\n' "$result" | head -1)" = 'status 0'

# A script can catch the first Ctrl-C, but not the next one, and a program that system() waits for
# ends with it. What the script said last stays, and the ruler comes back.
cat >rc <<'EOF'
function! Stop()
  try
    call system('printf now >/dev/tty; sleep 60')
  catch /^Vim:Interrupt$/
    call writefile([v:exception], 'caught')
  finally
    call writefile(['finally'], 'finally')
  endtry
  while 1
    try
      echo 'again'
      while 1
      endwhile
    catch
    endtry
  endwhile
endfunction
EOF
result=$(TERM=xterm /pty 2000 '[{"wait":"onehello","row":1,"col":1},
 {"send":":call Stop()\r"},{"wait":"now","row":24,"any_col":true},
 {"signal":2},{"wait":"again","row":24,"col":1},{"signal":2},
 {"wait":"1,1 ","row":24,"any_col":true},
 {"send":"\u001b:qa!\r"},{"exit":true}]' /editor tty -u rc doc)
printf '%s\n' "$result"
test "$(printf '%s\n' "$result" | head -1)" = 'status 0'
echo 'Vim:Interrupt' | cmp - caught
echo 'finally' | cmp - finally
