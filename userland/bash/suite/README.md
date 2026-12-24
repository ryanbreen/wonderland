# The language of bash

Each `gnu` case comes from `bcapture --linux`, which runs Debian 13's bash as a black box.
`golden/ORACLE` has the version. Most cases read their script from `inputs/ID.in` on
standard input, and one case has many small commands about one part of the language. The
options are those of
[bash(1)](https://manpages.debian.org/trixie/bash/bash.1.en.html), and the details come
from the published Bash Reference Manual and from runs. Nobody read bash's source, its
tests, or the scripts that it installs.

The `manual` cases are the help and the version, which are our own text, and
`subscript-commands`, where we differ on purpose. bcapture does not
record a final status over 123, so a script for such a status runs in another bash, whose
status the case prints.

psh has the same engine, and [its suite](../../psh/suite/README.md) covers what both share:
the POSIX language, job lines at a prompt, and vi mode. The cases here cover what is only
there when the program is bash.

bash differs from the reference on purpose, or in a detail, in these places, which the
cases leave out or avoid. bash(1) here lists the parts of the original that are not there.

- Text that names a subscript, as in `read 'a[$(date)]'` or `printf -v`, does not run
  commands. The reference runs them. This holds at any depth, as in `a[${b[$(date)]}]`,
  and for the subscript of a name reference. The case `subscript-commands` shows it.
- A function in the environment is imported only when its text is one function and nothing
  else. The message for other text has no line about the syntax.
- `${#r}` for a name reference to an element is the length of that element, and `[[ -v r ]]`
  is true when the element is set. The reference gives 0 and false.
- A division by zero in a subscript or in the value of an integer ends its line. In the
  reference it ends all of the text after `-c`.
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
- After `set -m` without a terminal, jobs still have their own process groups. The
  reference turns job control off when it starts so.
