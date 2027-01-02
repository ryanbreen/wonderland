# The language of bash

Each `gnu` case comes from `bcapture --linux`, which runs Debian 13's bash as a black box.
`golden/ORACLE` has the version. Most cases read their script from `inputs/ID.in` on
standard input, and one case has many small commands about one part of the language.
The cases that type keys at a terminal compare the screen after each step, the settings
of the terminal, and the history file. The
options are those of
[bash(1)](https://manpages.debian.org/trixie/bash/bash.1.en.html), and the details come
from the published Bash Reference Manual and from runs. Nobody read bash's source, its
tests, or the scripts that it installs.

The `manual` cases are the help and the version, which are our own text, and
`subscript-commands`, `disown-status`, `child-in-trap`, `history-kept`, `paste-keys`,
`keys-inside`, and `loadable-ours`, where we differ on purpose. bcapture does not record a final status over 123, so
a script for such a status runs in another bash, whose status the case prints.

The cases whose names start with `loadable` are for the built-ins that `enable -f` turns on.
Their image is that of
[`bash-loadables.Dockerfile`](../../../tools/bcapture/bash-loadables.Dockerfile), where the
reference has the loadable built-ins of bash. Nobody read the source of those either.

psh has the same engine, and [its suite](../../psh/suite/README.md) covers what both share:
the POSIX language and job lines at a prompt. The cases here cover what is only there when
the program is bash, which has an editor, a history, and completion of its own.

bash differs from the reference on purpose, or in a detail, in these places, which the
cases leave out or avoid. bash(1) here lists the parts of the original that are not there.

- Text that names a subscript, as in `read 'a[$(date)]'` or `printf -v`, does not run
  commands. The reference runs them. This holds at any depth, as in `a[${b[$(date)]}]`,
  and for the subscript of a name reference. The case `subscript-commands` shows it.
- A function in the environment is imported only when its text is one function and nothing
  else. The message for other text has no line about the syntax.
- `${#r}` for a name reference to an element is the length of that element, and `[[ -v r ]]`
  is true when the element is set. The reference gives 0 and false.
- `RANDOM` gives other numbers after a seed. The sequence is not documented.
- An associative array lists its subscripts in the order in which they came. In the
  reference the order has no meaning.
- `declare -f` and `--pretty-print` show a command substitution as it was written. The
  reference writes it again in its own layout.
- What they write means the same as the original commands. The reference writes `1<> file` as
  `<> file`, which opens it as the standard input. After the here-document of a command
  with `&` it puts a semicolon or the `&` on a line of its own, which is an error when
  the text is read again. With `--pretty-print` it leaves out the first semicolon after a
  here-document that other commands follow, as in
  `while read -r x <<E && [ "$x" ]; do echo "$x"; break; done`, where `echo "$x" break`
  then loops forever. The test `printed` prints every script of this suite, prints that
  again, and runs both.
- The trap for EXIT also runs when the shell cannot read its commands, with and without
  `--pretty-print`. The reference leaves it out.
- `--pretty-print` that cannot write its output says so and gives 1. The reference gives 0.
- `set +B` counts from the next line, since a line is read before it runs.
- Several coprocesses can run at once without a warning. The variables and the unread
  output of one stay until `wait` or the next coprocess.
- `trap ... ERR` runs once for the last command of a pipeline. For `true | (exit 3)` the
  reference runs it twice.
- After `!`, the trap for ERR does not run for what fails inside a function, a group, or
  `eval`, as in a condition. The reference runs it there unless `set -e` is on.
- The message for a command that a signal ended names that command's own line.
- `getopts` gives 1 when its name is read-only, and so does `shopt -so` with a name that is
  not an option.
- The text of a job leaves out here-documents, and keeps the `!` of `! command &`.
- `printf '%('` does not show the character after an unfinished format, which the
  reference takes from memory that it did not write.
- An option that is wrong when bash starts gives one line, and a hint to `--help`. The
  reference lists its options. A usage line names only the options that are there.
- `hash -d` of a name that is not remembered always gives 1.
- A port over 65535 in `/dev/tcp/HOST/PORT` is an error. The reference connects to another
  port.
- `"${x:+$"text"}"` in a here-document has the text, which the reference drops.
- A name reference to its own name, as after `local -n x=x`, gives one warning for each use.
  What a command does to it, it does to the variable outside, also where that is a
  reference itself. There the original reads the name of the third variable in place of its
  value, loses the value of `read`, `printf -v`, `((...))`, and `${x:=word}`, and also of
  `x=word` if the third variable is not set, and for `x[1]=word` turns the outer reference
  into an array.
- A read-only variable with the name of a coprocess and `_PID` stays when the coprocess has
  ended. The reference unsets it. When the name is a reference to a read-only variable, the
  reference writes a second message at that end.
- `bash -p -l` that runs as another user than the real one runs no logout files. The
  reference runs them with the rights of that other user.
- With `extdebug` on, `PIPESTATUS` has a 0 for each command that the trap for DEBUG kept
  from a pipeline. The reference has no entry.
- `-D` also lists the strings inside `$( )` in a here-document, and keeps the `$` of a string
  inside another one. It leaves out a string in an arithmetic expression.
- `complete`, `compgen`, and `dirs` list in order, and in the reference the order of
  `complete -p` has no meaning. Commands that one `complete` names do not share what
  `compopt` changes later.
- `compgen -A binding` lists the commands that this editor has, and `compgen -A signal` the
  names that the C library gives to the real-time signals.
- `compgen -A hostname` also completes `user@name`.
- Mail that comes in the same second as the last look at the file is announced. The
  reference compares whole seconds, and says nothing.
- `shell-expand-line`, which is Alt with Ctrl-E, keeps the quotes that a word needs, so that the
  line still means the same. The reference takes them out, and makes `rm a b` of `rm "a b"`.
- A process that `disown` took off the list keeps its status for `wait`. The case
  `disown-status` shows it.
- `jobs -x` finds the jobs of the shell inside `$( )`, and without job control it gives the
  number of the last process. The reference gives the group of the shell itself.
- `%?text` is not ambiguous when two processes of one job have the text.
- At a prompt, a backslash at the very end of input from a pipe goes on with an empty line, and
  the shell then says `exit`. The reference leaves without a word. When `HISTFILE` is set and
  the history starts later than the shell, the file is read once, and in the reference twice.
- When `history -n` brings more lines than the list has room for, the exit adds the list to the
  history file. The reference writes the file anew, and the old lines in it are gone.
- No history file gets shorter while the shell starts, unless a startup file writes it with
  `history -w`. A limit from a startup file holds right before the first command, and only if
  `HISTFILE` still names the file that it named when the limit was set. So a script or `-c`
  leaves a file whole that a startup file names after `HISTFILESIZE`. A prompt shortens the file
  that it reads then in any case, and a shell the one that it saves to at the end. The
  reference shortens a file as soon as a startup file sets `HISTFILESIZE` or turns the history
  on, so that `HISTFILESIZE=0; HISTFILE=/dev/null` empties `~/.bash_history`. We differ on
  purpose, as that loses the old commands. The case `history-kept` shows it, and
  `history-starts` has the starts in which both do the same.
- Ctrl-Z does not stop a command substitution, in the reference too. But there `x=$(exec sleep 9)`,
  `x=$( (sleep 9; echo a) )`, or a process substitution inside `$( )` stops, and the prompt never
  comes back. Here they go on. Ctrl-C also ends what stopped itself there, as in
  `x=$(bash -c 'kill -STOP $$')`, for which the reference waits.
- Ctrl-C ends a program also in the moment in which the shell starts it. In the reference such a
  program can live on without the shell, and a prompt then waits for it when it is in `$( )`: 4 times
  out of 100 in our runs on Linux.
- Ctrl-Z right after the newline of a command stops each process of its job. The reference loses
  the key when it comes before the job has the terminal, 12 times out of 12 in our runs. The suite
  cannot show that, so `tests/children.rs` does. What the shell itself does before the job, such
  as a loop, a substitution, or `read`, does not stop, and neither does the job after it then.
- `words-hosts` and `words-of-files` have a limit of 20 seconds of their own. They have more than a
  hundred steps, and each waits for the screen. They take a second where nothing else runs.
- On a busy Mac, `prompt-stops` times out about once in 100 runs. A Ctrl-Z in the moment when
  `exec sleep 9` takes the place of the program is lost there, and the sleep runs on. The bash
  that comes with macOS shows the same.
- A trap for CHLD runs once for each child of the shell, also for one that ends while the action
  runs, but not for the children of the action. The reference can lose the first, and the
  second count there too, when the next command ends. The case `child-in-trap` shows it.
- `exec ./prog` runs the program of the directory where the shell is, also when that directory
  has another name by now. The reference uses the old name, which can be that of another one.
- `bash -c` gives 2 for a syntax error inside `$( )`, and with `--posix` 1 for an error of an
  expansion or an assignment, where the reference gives 127. `! { list; } > file` gives 0
  when the file cannot be opened, and there the reference gives 1.
- The line in a message about a redirection inside nested compound commands, and `LINENO`
  inside a command substitution or a here-document of several lines, can be another one. A
  message about an ambiguous redirect writes a command substitution as `$(...)`.
- After a here-document without its end whose last byte is a backslash, as in the text of
  `-c`, that byte is dropped. The reference writes it, and one more that is not in the text.
- `unset "m[$k]"` works for a key with a `]`.
- The message for a wrong `${ }` names the word that `declare` or a brace expansion made. The
  reference names the text after the `=`, or the word before the expansion.
- `set` lists `BASHPID`, `BASH_COMMAND`, and the other variables that the shell computes also
  before their first use, and the text of an exported function is one line in the environment.
- `test` compares integers of any size, and `mapfile` reports a folder as its input.
- `command prog > "$((n++))"` changes `n`, as a redirection of a built-in does.
- `x=5 f <<< $((x++))` changes the `x` from outside, and `f` has 5. In the reference `f` has
  the new value of the other one.
- In a function whose reference leads to a reference from outside, `local -a` of its name
  makes an array that can be read. In the reference it stays a reference too, and using it
  is an error. `-u`, `-i`, `-r`, and `-x` with a list there are for the array, and in the
  reference for the reference.
- At the compatibility levels up to 51, a subscript in an arithmetic expression expands once, as
  at 52. The reference expands it twice, so that a command in the text of a variable runs. The
  numbers of `RANDOM` stay as they are at 50 and below.
- At 44 and below, a subshell that `break` ends in a loop runs its action for EXIT. The
  reference skips it.
- The message for a `$(` that starts between two single quotes in `"${u:-word}"` and has no end
  there has another line number. A `$"text"` between two such quotes is the text, which the
  reference drops.
- An operation on nothing leaves its pattern, text, or numbers alone where the reference does,
  as the case `expansions-skipped` shows. For `#` and `%` on one element without text, that
  depends on the place, and in a few the two differ: in `"${w#${a[@]#pattern}}"`, in the
  unquoted `${a[*]#pattern}` with an empty `IFS`, and in an expression for a variable with
  text that is written `v[@]` the reference expands the pattern and this one does not, and
  in `$((b[${a[@]#pattern}]))` it is the other way round.
- `<(` inside a string is text, also in a string inside an expansion, as in `"${u:-"<("}"`,
  where the reference looks for its end. It also fails at a quote or bracket that `$'...'`
  makes inside such an expansion, as in `"${m[$'x]y']}"` and `"$(echo ${u:-$'a\'b'})"`. In
  POSIX mode, `"${u:-${v/b/'}'}}"` and `"$(echo ${u:-${m['{id}']#"b"}})"` work, which are
  errors there.
- `umask` accepts `u=g` and `u+s`, and `kill -SIGTERM` works with `--posix`.
- In `{a..C}`, the backslash between the letters of the two cases stands for itself, and in
  `{$,x}i` the `$` does. The reference drops the one, and expands `$i` for the other.
- A command that `hash` remembers and that is gone is looked for again. A file that cannot
  run is not remembered.
- In `{ prog </dev/fd/10; } <a`, the number is not open. The reference reads the standard
  input from before the group, which it keeps there.
- `unset BASH_XTRACEFD` after `BASH_XTRACEFD=2` leaves the standard error open, which the
  reference closes.
- `hash` and `hash -l` list the commands by name. In the reference the order has no meaning.
- `declare -in r=x` makes a reference to `x`. The reference fails, and makes no
  variable.
- `LINENO` in the action for RETURN is the line where the function was called, also for one
  whose body is `( )` or an `if`, where the reference has other numbers.
- `printf` writes the whole date of a `%(...)T` with many parts. The reference writes nothing
  for one of more than about 128 bytes.
- Without `PATH` in the environment, the path has no `.` at its end, so that a program in
  the current folder does not run by accident.
- A locale that does not exist gives no warning.
- `{ jobs; } | cat` and `jobs &` list the jobs of the shell, as `jobs | cat` does. The
  reference lists none for these two.
- In a script, the job that is left after a plain `wait` has the `+` of the current job.
- In `[[ x =~ <(a|b) ]]`, the `<` is text of the pattern. The reference reads a process
  substitution there.
- `caller x` outside a function is a usage error with 2. The reference gives 1 without a word.
- `cd -P ''` with `CDPATH` shows the folder without a slash at its end.
- A closed descriptor from `exec {fd}>&-` is closed also in `{ ...; } 2>/dev/null`. In the
  reference, the number can be that of its own copy of the standard error there.
- `wait` with the ID of a process that `disown` took off the list, and that a signal ended,
  gives the status of that signal.
- A program that a function runs never gets a variable whose local one is an array. In the
  reference this depends on what ran before: it can get the value from outside, and after
  `x=out f` with `local -a x` it gets the text `x=out`.
- In a function, `local -a x` of a read-only variable with a text keeps the text as the first
  element. The reference empties it without a word.
- `! prog &` ends with the opposite of the status of `prog`, as POSIX says, so that a `$( )`
  around it lasts until then. The reference drops the `!`.
- In `x=1 y=$(set) prog`, the `set` lists `x=1`. The reference leaves it out, though `$x` has
  the value there.
- The action for EXIT that a loop in the background sets runs at its end.
- `declare -g x=2` in `x=1 f` is for the global `x` also when that is an array. The reference
  then changes the one of the call.
- In POSIX mode, `x=1 eval '...'` inside a function that was itself called with `x=2` before
  it leaves `x` with the value 1, as POSIX says. The reference forgets it in some forms.
- After `set -e` ends the shell in a function that a file of `.` called, the action for EXIT
  sees that function. The reference sees its caller. After another error, `FUNCNAME` is
  empty in the action, and `main` in the reference.
- When `set -e` ends the shell in a built-in with redirections, inside a function with
  redirections, the action for EXIT runs after the function. The reference runs it inside,
  where its output goes to the function's file.
- Function calls that nest too deeply end with a message, after about 16,000 levels with the
  usual limit of the stack. The reference crashes, after fewer.

In the built-ins of `enable -f`:

- `enable -f FILE NAME` reads no file, and turns on our own built-in NAME whatever FILE is. For
  another name the message says that this shell has no such one. `BASH_LOADABLES_PATH` changes
  nothing. `mypid`, `necho`, `hello`, and `template` are not there: `BASHPID` has what the first
  gives. After `enable -d true`, the `true` that is always there is back.
- `compgen -c` lists a built-in that is turned on once.
- A write that fails gives a message and 1, also where the reference is silent, and `cat` and
  `tee` go on after a signal that has an action, which runs when they are complete. `tee -i` ignores the interrupt key also at a prompt
  and with a trap for INT.
- A built-in of `enable -s -f` counts before a function in POSIX mode, and `type` says so.
- A redirection of descriptor 0, 1, or 2 for one command puts its flags back too, as that of any
  other does.
- `rm` refuses `/`, and a folder named as `.` or `..` at the end of a path, before it removes
  anything there. The reason it gives for a folder that keeps something is that of what stays in
  it. The question of `rm -i` comes from `/bin/rm`, under that name.
- `ln -n` and `ln -h` work, and refuse a link where several files go. `ln -f` keeps a file that
  would be linked to itself, the only copy that a new symbolic link would lead to, and one whose
  new link would be on another device, and the message for a folder that is not there has a reason.
  The status is 1 when links could not be made, however many.
- `realpath -s` looks at no file, and with `-c` it tells of a path where nothing is.
- `id USER` lists the groups of the user and gives 0.
- `getconf NAME PATH` works. `getconf -a` has another order, and says `undefined` for a name
  without a value.
- `seq` counts in decimal, and the reference in binary, so that the last digit or the last number
  can differ. Whole numbers are exact at any size, and `%a` writes a number as `printf` does.
- `strftime` goes by `TZ` from its first use on, and the year of a time that is too far away is an
  error.
- `cut -c` with ranges that overlap writes each character once, also after one of several bytes.
- `asort -n` puts a text that is not a number, such as `nan`, first.
- `dsv` takes the first character of DELIMS, also one of several bytes.
- `finfo` shows a set-user-ID bit without the right to run as `S`, and `fdflags` without a number
  lists all that are open.
- `accept` checks its variables before it listens: the descriptor and the address need two, and
  neither can be an array, an element, a name reference, or read-only, or change its text as with
  `declare -i`. It closes the connection when it cannot give it to its variable. The end of a
  child ends the wait only with a trap for CHLD.
- `realpath -a`, `stat -A`, and `asort` take no reference to one element as the name of an array.
- `printenv` lists the variables in order.
- The copy that `push` starts in a file of `.` ends at once, as in a script.

At a terminal:

- Ctrl-C while the condition of an `if` runs ends the whole command. The reference then runs
  what comes after `else`.
- No part of a paste is a key. The reference runs the lines after a Ctrl-C in a paste, and
  takes a paste in vi command mode, or while it waits for a character, as keys. Here the
  text goes into the line, and the rest of a paste after Ctrl-C, Ctrl-\, or Ctrl-Z is
  dropped, for up to two seconds without a byte of it. The case `paste-keys` shows it, and
  `keys-inside` shows it for a key that stops or ends a command of the paste.
- A completion function, a command of `bind -x`, or a trap can use `read -e` while a line is
  edited, and that line comes back. In the reference the answer takes its place, so that the
  next Enter runs the answer as a command. The case `keys-inside` shows it.
- `M-C-e` keeps words in single quotes, and quotes the values that it puts in. `M-&` and
  `C-x s` quote the names that they put in. The reference does none of these, so a name
  or a value can become a command.
- Lists, prompts, and job lines also show the control characters U+0080 to U+009F, in
  octal.
- After an operator of vi mode, any key whose command moves by a character works, such as
  an arrow or Backspace.
- A keyboard macro keeps everything that was typed. The reference loses what comes while it
  reads other text.
- A search of the history that is not incremental, and a change to a line that was called up,
  leave the older entries as they were. In some orders of keys, the reference puts the
  changed text into another entry. After `history -d` of old entries, it can also leave new
  commands out of the file.
- In vi mode, a change whose motion fails does nothing. The reference erases a part.
- In vi mode, Ctrl-W always erases the word before the cursor. The reference erases only the
  blanks before a word when the cursor is at its start, and nothing after `cw` with a new word.
- The keys `=`, `*`, and `\` of vi mode also complete after a variable, as in `$HOME/a`.
- The mark of `C-x C-x` moves with the text that is typed before it.
- A trap that prints during `read -e` prints below the line, which is then drawn again. A
  notice of `set -b` also draws the prompt again.
- A line taller than the screen shows other rows of its start, and with
  `horizontal-scroll-mode` turned on after the start the reference has one more column.
- `output-meta off` shows every byte of a character in octal.
- The words of `M-*` keep their quotes, Ctrl-G at the question about many completions ends
  it, and a trailing blank does not follow a unique match inside `"$(`.
- The first word after `$(`, a backtick, or `(`, and after a word such as `if` or `!`, is a
  command, whose own specification counts.
- A completion function that prints does so on a line of its own, below what was typed.
- Without a rule of `complete`, the words after a command are its options and what its operands
  are, from the manual pages. The reference has files there until a file of rules is read. The
  `manual` cases whose names start with `words` show it. In them, scripts of the fixture stand
  for ssh, tar, and tmux, and names of files, hosts, targets, and members try to run a command.
  So do a `tar` and an `ssh` in the current folder, which is in `PATH` there.
- With `-o filenames`, a `$` in a name is always quoted. So it is after a variable, as in
  `$dir/`, as long as `complete_fullquote` is on. The reference then leaves the `$` alone at
  either setting, and the line names another file.
- When `menu-complete` comes back to what was typed, the quote after the cursor that a match
  took is there again. The reference leaves it out.
- A pattern inside a quote lists nothing. A quote that ended before the cursor stays when TAB
  goes on, as in `"my dir"/fi`, for which the reference writes backslashes.
- A completion function also runs on the later lines of a command, and inside backquotes.
- What the action for a key of QUIT or TSTP writes comes below the line, which is then drawn
  again with its prompt. In the reference it comes over the line, and no prompt follows.
- After `kill` of a stopped job, `jobs` and `wait` in the same line see the job that goes on
  and ends. The reference still calls it stopped there, and `wait` gives 148.
- `bind` refuses a line without a colon. The reference takes a part of it as a key.
- After Ctrl-C at a prompt with a trap for INT, the next `read` starts with an empty line.
- A line that comes right after Ctrl-C runs whole. The case `typed-after-interrupt` shows it.
- The action of a trap for HUP or TERM that `kill` sends to a shell at its prompt runs with the next
  line, as in dash. The reference ends at once, without the action.
- `exit` in the action of a trap at a prompt says `exit`, as elsewhere.
- Ctrl-C in an incremental search leaves the line as the search showed it.
- `C-x C-e` without an editor that runs keeps the line. A break in `${ }`, `[[ ]]`, or
  `(( ))` is kept in the history, and so is a comment after a backslash.
- A prompt with a command substitution that has no end stays as it is, with a message. The
  reference runs what is there.
- With `history-preserve-point`, a search that finds nothing leaves the cursor in its place.
- The colors of a list come from the value that `LS_COLORS` has when it is shown. When part
  of it is not a color, the list has none, and there is no message. Endings match as in our
  `ls`, and a dangling link with `ln=target` has no color.
- `autocd` and `cdspell` count for a command of the shell itself, and not in a pipeline or
  with `&`.
- `read -e -N` that ends in a backslash adds no byte, and an `~/.inputrc` that includes
  itself is read once.
- `${!x}` in a line is never an event of the history.
- A line that is refused in `~/.inputrc` gives a message with the name of the option and
  says that it is not supported.
