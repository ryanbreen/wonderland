<!-- Written by `python3 scripts/command-pages.py` from userland/man/pages/man1/psh.1. Do not edit it by hand. -->

# psh

Run shell commands from a script, a string, or a terminal.

Compared with **GNU Bash 5.2.37** in 175 and with **util-linux 2.41.5** in 1 of its [243 test cases](../../userland/psh/suite).

**On this page:** [Examples](#examples) · [Usage](#usage) · [Options](#options) · [Settings](#settings) · [Built-in commands](#built-in-commands) · [Conditions](#conditions) · [Editing the line](#editing-the-line) · [History](#history) · [Jobs and traps](#jobs-and-traps) · [Environment](#environment) · [Exit status](#exit-status) · [Related](#related)

## Examples

Count the lines that three files have together.

```sh
psh -c 'cat "$@" | {
    n=0; while read -r line; do n=$((n+1)); done; echo $n
}' psh a b c
```

## Usage

```
psh [option]... [script [argument]...]
psh [option]... -c commands [name [argument]...]
psh [option]... -s [argument]...
```

The shell language of POSIX.1-2024: quoting, parameter, command, and arithmetic expansion, here-documents, pipelines, lists, compound commands, functions, and aliases. The names sh and ash start the same shell.

With no script and no `-c`, read commands from standard input. Prompt for them when standard input and standard error are terminals. On a terminal, edit command lines with the arrow keys and those of [Editing the line](#editing-the-line), or with `-o vi` with the commands of [vi(1)](vi.md).

## Options

- **`-c`**\
  Run the commands in the first operand. The next operand becomes `$0`, and the rest become `$1`, `$2`, and so on.

- **`-i`**\
  Prompt, and go on after an error in a command.

- **`-l`**\
  Start as a login shell. Run `/etc/profile` and then `.profile` in the home directory, when they exist, before any other command. A name that begins with a hyphen, as [login(1)](login.md) gives it, does the same.

- **`-s`**\
  Read commands from standard input, and use the operands as `$1`, `$2`, and so on.

## Settings

Give these when psh starts, or later with `set`. A plus sign in place of the hyphen turns one off.

- **`-a`**, **`-o allexport`**\
  Export each variable that is assigned.

- **`-b`**, **`-o notify`**\
  Report a background job as soon as it stops or ends, and not only before the next prompt.

- **`-C`**, **`-o noclobber`**\
  Refuse to replace a regular file with >. Use >| to replace one anyway.

- **`-e`**, **`-o errexit`**\
  Exit when a command fails, except in a condition, before && or ||, or after !.

- **`-f`**, **`-o noglob`**\
  Keep \*, ?, and \[ as they are.

- **`-h`**, **`-o hashall`**\
  Remember where commands are, except those that a relative entry of `PATH` leads to. This is on from the start. While it is off, psh searches `PATH` each time, and `hash` fails.

- **`-m`**, **`-o monitor`**\
  Give each job its own process group, and let `fg` and `bg` move it. This is on from the start in an interactive shell that has a terminal.

- **`-n`**, **`-o noexec`**\
  Check the syntax only.

- **`-u`**, **`-o nounset`**\
  Treat an unset parameter as an error.

- **`-v`**, **`-o verbose`**\
  Write the input to standard error as it is read.

- **`-x`**, **`-o xtrace`**\
  Write each command to standard error before it runs, after the value of `PS4`.

- **`-o ignoreeof`**\
  Do not leave an interactive shell at the end of a file.

- **`-o nolog`**\
  Keep function definitions out of the command history.

- **`-o pipefail`**\
  Give a pipeline the status of its last command that failed.

- **`-o emacs`**\
  Edit command lines with the keys of [Editing the line](#editing-the-line). An interactive shell starts with this, unless `-o vi` or `+o emacs` turns it off. Without either editor, or on a terminal that cannot move its cursor, the terminal edits the line.

- **`-o vi`**\
  Edit command lines as POSIX describes for sh. A line starts in insert mode, and Escape goes to command mode. This needs a terminal that can move its cursor.

- **`-o`**\
  Alone, list the settings. `+o` lists them as commands that restore them.

## Built-in commands

Special: `.`, `:`, `break`, `continue`, `eval`, `exec`, `exit`, `export`, `readonly`, `return`, `set`, `shift`, `source`, `times`, `trap`, and `unset`. An error in one of these ends a script. Run it through `command` to go on. `source` is another name for `.`.

Regular: `[`, `alias`, `bg`, `cd`, `command`, `echo`, `false`, `fc`, `fg`, `getopts`, `hash`, `jobs`, `kill`, `local`, `printf`, `pwd`, `read`, `test`, `true`, `type`, `ulimit`, `umask`, `unalias`, and `wait`.

An assignment before the call of a function is for that call. When the function exports the variable or makes it read-only, the value stays after the call. In a function, `local NAME=VALUE` keeps a variable to the function, and `local -` keeps the settings of `set` to it.

`printf` is as in [printf(1)](printf.md), but %q puts a backslash before each character that needs one, and \\c ends the output only in the text of %b, not in the format. A number with a point is a double, and one that is out of range gives a message, the nearest number, and the status 0.

`$(<FILE)` is the text of the file, like `$(cat FILE)`, without another program.

`read` takes a backslash as it is with `-r`, and ends at another character than a newline with `-d` CHARACTER. With `-n` COUNT it reads at most that many characters, and with `-t` SECONDS it gives up after that time, with a status above 128. `-t` 0 only says whether there is input. `-u` NUMBER reads another descriptor. On a terminal, `-p` TEXT shows a prompt, and `-s` does not show what is typed. If `-n` or `-s` cannot change the modes of the terminal, it reads nothing and the status is 1. With `-s`, that is also so for a device that is not a terminal, such as `/dev/null`.

## Conditions

`[[ CONDITION ]]` gives 0 when the condition is true, 1 when it is false, and 2 for an error. Its words are not split, and file names are not expanded in them.

- **`TEXT = PATTERN`**, **`TEXT == PATTERN`**, **`TEXT != PATTERN`**\
  Compare with a pattern. Quoted parts stand for themselves. A pattern can also have ?(A|B) for at most one of the choices, \*(A|B) for any number of them, +(A|B) for one or more, @(A|B) for exactly one, and !(A|B) for anything else.

- **`TEXT =~ EXPRESSION`**\
  Search for an extended regular expression. `${BASH_REMATCH[0]}` is then the text that matched, and `${BASH_REMATCH[1]}` that of the first group. An expression that is not valid gives 2.

- **`A < B`**, **`A > B`**\
  Compare text in the order of the locale, or in that of its bytes in C and POSIX.

- **`A -eq B`**, **`-ne`**, **`-lt`**, **`-le`**, **`-gt`**, **`-ge`**\
  Compare two arithmetic expressions.

- **`-v NAME`**, **`-o SETTING`**\
  True when a variable is set, or a setting is on.

The file and text operators of [test(1)](test.md) work here too. Join conditions with ! for not, && for and, || for or, and parentheses.

## Editing the line

```
Left Right, C-b C-f   back or forward one character
M-b M-f               back or forward one word
Home End, C-a C-e     the start or the end of the line
Up Down, C-p C-n      the command before or after in the history
C-r                   search back in the history while you type
Backspace, C-d        delete the character before or at the cursor
C-w M-d               cut the word before or after the cursor
C-u C-k               cut to the start or to the end of the line
C-y                   put back what was cut last
C-_                   undo
Tab                   complete a command, option, operand, or variable
Tab Tab               list what fits
C-x C-e               edit the line with VISUAL, EDITOR, or emacs
```

C- is the control key, and M- is Alt, or Escape before the key. C-d on an empty line ends the shell, or only the command that the lines before it began, with an error if a part of that is missing. The editor is that of [bash(1)](bash.md), which describes its other keys, and the file that INPUTRC names, or `.inputrc` in the home directory, or `/etc/inputrc`, can change them. A line of that file after `$if psh` is for psh alone. psh has no `bind`, no `complete`, and no ! for commands of the history.

## History

An interactive shell numbers its commands and remembers them.

- **`fc -l [-nr] [FIRST [LAST]]`**\
  List commands, the last 16 unless an operand says otherwise. FIRST and LAST are numbers, negative numbers that count back, or the start of a command. `-n` leaves the numbers out, and `-r` reverses the order.

- **`fc [-r] [-e EDITOR] [FIRST [LAST]]`**\
  Edit commands and run the result, the last command without operands. The editor is EDITOR, or `FCEDIT`, or `ed`.

- **`fc -s [OLD=NEW] [FIRST]`**\
  Run a command again, with the first OLD in it changed to NEW.

## Jobs and traps

A psh whose effective user or group is not the real one goes back to the real ones before it reads anything, and ends if it cannot.

`bg`, `fg`, `jobs`, `kill`, and `wait` take a job as %N, %% for the current one, %- for the one before it, %TEXT for the start of its command, or %?TEXT for any part of it. `Ctrl-Z` does not stop \$( ), and `Ctrl-C` ends it.

`trap ACTION CONDITION...` runs ACTION when the shell gets a signal, or for `EXIT` when it ends, inside the functions that call exit. An empty action ignores the signal, and `-` restores the default. Alone, `trap` lists the actions as commands that restore them. With a condition and no action, it restores the default. Real-time signals are RTMIN, RTMIN+N, RTMAX-N, and RTMAX. A signal that was ignored when a script started stays ignored.

## Environment

- **`ENV`**\
  An interactive shell first runs the file that this names, after parameter expansion.

- **`LC_ALL`**, **`LC_CTYPE`**, **`LANG`**\
  The first one that is not empty sets what a character is. In `C` and `POSIX` each byte is one. Otherwise text is UTF-8, and a byte that is not valid in it counts as one character and stays as it is.

- **`FCEDIT`**\
  The editor for `fc`.

- **`HISTFILE`**\
  The file that keeps the command history, `.sh_history` in `HOME` unless it is set. The shell adds to it and does not shorten it. At the start it reads at most the last MiB.

- **`HISTSIZE`**\
  How many previous commands the history keeps, 500 unless it is set.

- **`HOME`**, **`IFS`**, **`PATH`**, **`CDPATH`**, **`PS1`**, **`PS2`**, **`PS4`**\
  As POSIX describes them. In PS1, ! stands for the number of the next command, and !! for an exclamation mark. A shell that root runs does not take PS4 from the environment.

- **`LC_ALL`**, **`LC_COLLATE`**, **`LANG`**\
  The first one that is not empty names the locale whose order the names from a pathname pattern have. In that of a language, such as `en_US.UTF-8`, they come as a, B, c, and in C, POSIX, and C.UTF-8 by their bytes, as B, a, c. A range in a pattern, such as \[a-c], goes by the numbers of the characters in every locale. [sort(1)](sort.md) says which systems have the files for the order of a language.

- **`LC_ALL`**, **`LC_NUMERIC`**, **`LANG`**\
  The first one that is not empty names the locale. The built-in printf reads and writes its decimal mark, and takes no point in its place. The flag ', as in %'d, puts the marks of the locale between groups of digits. times writes its decimal mark. [locale(1)](locale.md) says where the files of a locale are. If the one that `LC_NUMERIC` names is not installed, the one of LANG counts, and after that the C locale. [bash(1)](bash.md) has the details.

## Exit status

The status of the last command, or of `exit`. A syntax error or a wrong option gives 2. A command that was not found gives 127, with a message such as *psh: line 1: git: not found*, and one that cannot run gives 126. A command that a signal ended gives 128 plus the number of the signal. 128 itself means that psh could not read its commands.

## Related

[bash(1)](bash.md), [env(1)](env.md), [kill(1)](kill.md), [printf(1)](printf.md), [test(1)](test.md), [vi(1)](vi.md)

[Manual page](../../userland/man/pages/man1/psh.1) · [All commands](README.md)
