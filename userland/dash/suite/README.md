# The cases of dash

The `gnu` rows come from `bcapture --linux`, which runs Debian's dash (the package
version is in `golden/ORACLE`) as a black box.

Most rows hold many small scripts, each in a folder of its own. `inputs/ID.in` has
them, with a line `%%` between two, and the fixture `run` gives them to the shell one
after another: as the operand of `-c`, as a file, or on its standard input. Its output
has `#N` before the output of script N, on both streams, and `=STATUS` after it. To see
one of them alone:

```sh
dash -c 'SCRIPT N' dash one 'two three'
```

The rows `option-...` give one option each, and the rows `terminal-...` are typed on a
terminal: job control with Control-Z and `fg`, Control-C, the prompts, and Control-D. They
begin with `exec 2>/dev/tty`, because standard error is a separate stream in these records.
A case that needs bash, psh, or another program of Wonderland's own is not here.

The `manual` rows are help and the version, which the reference does not have.

dash differs from the reference on purpose in these places, which the cases leave out.

- `alias` and `hash` without operands sort their lists.
- The lines of `jobs` show the redirections of a command and every pattern of a `case`,
  and a job that is only an assignment or a redirection has that text.
- Built-ins that share their code with `bash` and `psh` here (`kill`, `getopts`, `printf`)
  have their usage lines.
- A `.` that reads itself without end, and arithmetic or functions that go too deep, end
  with an error.
- `umask` refuses a wrong word after its mask, and `local` outside a function is refused in a
  here-document too.
- In `{ (cmd) >a; } >b` the command writes to `a`, and an error names the first line.
- A shell with raised rights gives them up before it reads anything, unless it has `-p`, and
  ends if it cannot. With `-p` it runs neither `~/.profile` nor the file of `ENV`.
- An action for a signal runs before the shell ends, also if an error or `exit` ends it.
- An error of reading, in the script, on the standard input, or in a file for `.`, has a
  message and the status 2.
- An `open` that waits, as for a FIFO, goes on after the action of a signal. A redirection of
  a subshell opens its file before the subshell starts, so one that fails is no end of a child.
- A few forms of `"$@"` that is joined to other text differ in empty words: `"$@"$x` where
  `$x` begins with white space, and `"${@#PATTERN}"` where a parameter begins with `-` or `*`.
- An interactive shell prompts only for lines that it reads from the standard input, and
  not for those of a script after `set -i`.
- A line that comes right after Ctrl-C runs whole. The case `typed-after-interrupt` shows it.
- An unset `PS1` gives no prompt, and `PS4` is expanded once for each line of `set -x`.
