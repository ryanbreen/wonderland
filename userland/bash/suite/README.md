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
`subscript-commands`, `disown-status`, `paste-keys`, and `keys-inside`, where we differ on
purpose. bcapture does not record a final status over 123, so a script for such a status
runs in another bash, whose status the case prints.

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
- `declare -f` shows a command substitution as it was written. The reference writes it
  again in its own layout.
- `set +B` counts from the next line, since a line is read before it runs.
- Several coprocesses can run at once without a warning. The variables and the unread
  output of one stay until `wait` or the next coprocess.
- `trap ... ERR` runs once for the last command of a pipeline. For `true | (exit 3)` the
  reference runs it twice.
- The message for a command that a signal ended names that command's own line.
- `getopts` gives 1 when its name is read-only, and so does `shopt -so` with a name that is
  not an option.
- The text of a job leaves out here-documents, and keeps the `!` of `! command &`.
- A value of `SHLVL` that is too high starts over without a warning.
- `printf '%('` does not show the character after an unfinished format, which the
  reference takes from memory that it did not write.
- An option that is wrong when bash starts gives one line, and a hint to `--help`. The
  reference lists its options. A usage line names only the options that are there.
- `hash -d` of a name that is not remembered always gives 1.
- `wait %N` for a job whose end was already shown gives 127.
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
  ended. The reference unsets it.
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
- A process that `disown` took off the list keeps its status for `wait`. The case
  `disown-status` shows it.
- `jobs -x` finds the jobs of the shell inside `$( )`, and without job control it gives the
  number of the last process. The reference gives the group of the shell itself.
- `%?text` is not ambiguous when two processes of one job have the text.
- After `set -m` without a terminal, jobs still have their own process groups. The
  reference turns job control off when it starts so.

At a terminal:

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
- In vi mode, a find with a count that has too few matches does nothing, and neither does a
  change whose motion fails. The reference moves or erases part of the way.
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
- With `-o filenames`, a `$` in a name is always quoted.
- A directory that is completed inside a quote leaves the quote open, and a pattern inside a
  quote lists nothing.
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
