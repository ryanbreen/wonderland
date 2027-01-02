<!-- Written by `python3 scripts/command-pages.py` from userland/man/pages/man1/bash.1. Do not edit it by hand. -->

# bash

Run shell commands in the language of bash.

Compared with **GNU Bash 5.2.37**, the version in Debian 13, in 339 of its [349 test cases](../../userland/bash/suite).

> [!NOTE]
> See [Limits](#limits) for what is missing or different.

**On this page:** [Examples](#examples) · [Usage](#usage) · [Options](#options) · [Variables](#variables) · [Expansions](#expansions) · [Commands](#commands) · [Redirections](#redirections) · [Built-in commands](#built-in-commands) · [More built-ins](#more-built-ins) · [Compatibility levels](#compatibility-levels) · [Restricted shell](#restricted-shell) · [Startup files](#startup-files) · [Prompt](#prompt) · [Editing the line](#editing-the-line) · [Keys and inputrc](#keys-and-inputrc) · [History](#history) · [Completion](#completion) · [Limits](#limits) · [Exit status](#exit-status) · [Related](#related)

## Examples

Count the words of a file.

```sh
bash -c 'declare -A n
while read -ra words; do
    for w in "${words[@],,}"; do ((++n[$w])); done
done
for w in "${!n[@]}"; do echo "${n[$w]} $w"; done' <README.md | sort -n
```

## Usage

```
bash [option]... [script [argument]...]
bash [option]... -c commands [name [argument]...]
bash [option]... -s [argument]...
```

A shell with the language of GNU Bash 5.2.37, for scripts, for the string of `-c`, for standard input, and for work at a terminal. It has all of [psh(1)](psh.md), the POSIX shell that it shares its engine with, and what is described here.

At a terminal, it edits the line with the keys of Emacs or vi, keeps a history in a file, and completes words. [Limits](#limits) says what is not there.

## Options

Long options come before the others.

- **`-c`**\
  Run the commands in the first operand. The next operand becomes `$0`, and the rest become `$1`, `$2`, and so on.

- **`-i`**\
  Prompt, and go on after an error in a command.

- **`-l`**, **`--login`**\
  Start as a login shell. Run `/etc/profile`, and then the first of `.bash_profile`, `.bash_login`, and `.profile` in the home directory. A name that begins with a hyphen does the same. See [Startup files](#startup-files).

- **`-r`**, **`--restricted`**\
  Start a restricted shell, as the name rbash also does. See [Restricted shell](#restricted-shell).

- **`-s`**\
  Read commands from standard input, and use the operands as `$1`, `$2`, and so on.

- **`-D`**, **`--dump-strings`**\
  List each string of the form \$"..." in double quotes, except those in arithmetic, and run nothing. `--dump-po-strings` writes them as a catalog for [gettext(1)](gettext.md).

- **`--debugger`**\
  Before the first command, run `/usr/share/bashdb/bashdb-main.inc`, the debugger that the Debian package bashdb installs, with `extdebug` on. `-O extdebug` does the same. Without the file there is a warning. A shell that takes its commands from a prompt only has `extdebug` on.

- **`-O NAME`**\
  Turn on an option of `shopt`. `+O` turns it off. Without a name, list the options.

- **`-o NAME`**\
  Turn on an option of `set`. `+o` turns it off.

- **`--rcfile FILE`**, **`--init-file FILE`**\
  Read FILE in place of `.bashrc`.

- **`--noediting`**\
  Read lines at a terminal without the editor. The terminal's own keys erase.

- **`--noprofile`**\
  Do not read the files of a login shell.

- **`--norc`**\
  Do not read `/etc/bash.bashrc` and `.bashrc`.

- **`--posix`**\
  Follow POSIX where bash differs from it. The environment variable `POSIXLY_CORRECT` and the name sh do the same.

- **`-v`**, **`--verbose`**\
  Show the input as it is read.

- **`--help`**\
  Show a guide to the options.

- **`--pretty-print`**\
  Print the commands of the script or of standard input in the layout of `declare -f` and run none of them. Lines without a command make one empty line. An interactive shell ignores it, with a warning, and so does `-c`, without one.

- **`--version`**\
  Show the version of this program, and the version of bash whose language it has. The variables `BASH_VERSION` and `BASH_VERSINFO` have the second one, for scripts that ask.

The letters of `set` work here too. Besides those of [psh(1)](psh.md), they are `-B` for brace expansion, which is on from the start, `-E` (`errtrace`) and `-T` (`functrace`) to give functions and subshells the traps for ERR, and for DEBUG and RETURN, `-P` (`physical`) to resolve symbolic links in `cd` and `pwd`, `-t` (`onecmd`) to end after one command, and an empty line is one, `-k` (`keyword`) to take every `NAME=VALUE` among the arguments of a command as an assignment in front of it, and `-p` (`privileged`).

With `-p`, the shell takes no functions, no `SHELLOPTS`, and no `BASHOPTS` from its environment, runs no file that `BASH_ENV` or `ENV` names, and does not use `CDPATH` or a new value of `GLOBIGNORE`. A shell whose effective user is not its real one does the same, runs none of its startup files, and goes on as the real user. With `-p` it stays the other user, until `set +p`, and a login shell that is still the other user when it ends runs no logout files. The original runs those with the rights of the other user.

With `-m` but no terminal, the shell says so and starts without job control. There, `set -m` still turns it on. At a prompt, `+m` has no effect as an option of the shell.

## Variables

- **`NAME=(...)`**, **`NAME[SUBSCRIPT]=VALUE`**\
  An indexed array, whose subscripts are arithmetic. With `declare -A`, the subscripts are text. `${NAME[@]}` is all values, `${!NAME[@]}` all subscripts, and `${#NAME[@]}` their number. A negative subscript counts from the end.

- **`NAME+=VALUE`**\
  Add to the end of the text or array, or to the number of an integer.

- **`declare -aAcgiIlnrtux`**, **`typeset`**, **`local`**, **`readonly`**, **`export`**\
  Set attributes: array, associative array, capitalized, integer, lowercase, reference to another name, read only, trace, uppercase, and exported. A plus sign takes one off. `-g` is for the global variable, `-I` takes the value of an outer function, `-p` shows, and `-f` and `-F` show functions.

A local variable hides the one of the same name from the function, and from the functions that it calls. `NAME=VALUE` before a function belongs to that call in the same way, and `local` without a value keeps the value there. After `local -n NAME=OTHER` in the same function, `local NAME` makes a local variable OTHER, and the one of the caller stays as it is. `export`, `readonly`, and `declare -x` in the function give such a variable to its caller at the end, with the value that it has then. `unset` takes away the innermost variable of the name, and the next one comes back. A local variable of the function itself stays, without a value, and with `localvar_unset` one of its callers does too.

The shell sets `BASH`, `BASHOPTS`, `BASHPID`, `BASH_ALIASES`, `BASH_ARGC`, `BASH_ARGV`, `BASH_ARGV0`, `BASH_CMDS`, `BASH_COMMAND`, `BASH_EXECUTION_STRING`, `BASH_LINENO`, `BASH_REMATCH`, `BASH_SOURCE`, `BASH_SUBSHELL`, `BASH_VERSINFO`, `BASH_VERSION`, `COLUMNS`, `COPROC`, `EPOCHREALTIME`, `EPOCHSECONDS`, `EUID`, `FUNCNAME`, `GROUPS`, `HISTCMD`, `HOSTNAME`, `HOSTTYPE`, `LINENO`, `LINES`, `MACHTYPE`, `MAPFILE`, `OLDPWD`, `OPTARG`, `OPTIND`, `OSTYPE`, `PIPESTATUS`, `PPID`, `PWD`, `RANDOM`, `REPLY`, `SECONDS`, `SHELLOPTS`, `SHLVL`, `SRANDOM`, and `UID`. It uses `BASH_COMPAT`, `BASH_ENV`, `BASH_XTRACEFD`, `CDPATH`, `COMP_WORDBREAKS`, `DIRSTACK`, `EDITOR`, `EXECIGNORE`, `FCEDIT`, `FIGNORE`, `FUNCNEST`, `GLOBIGNORE`, `HISTCONTROL`, `HISTFILE`, `HISTFILESIZE`, `HISTIGNORE`, `HISTSIZE`, `HISTTIMEFORMAT`, `HOME`, `HOSTFILE`, `IFS`, `IGNOREEOF`, `INPUTRC`, `LS_COLORS`, `MAIL`, `MAILCHECK`, `MAILPATH`, `OPTERR`, `PATH`, `POSIXLY_CORRECT`, `PROMPT_COMMAND`, `PROMPT_DIRTRIM`, `PS0`, `PS1`, `PS2`, `PS3`, `PS4`, `TERM`, `TIMEFORMAT`, `TMOUT`, and `VISUAL`. Without `HOME`, the home directory is the one of the user's account.

- **`BASH_ARGC`**, **`BASH_ARGV`**\
  The number of arguments of each function call and each file of `source`, the innermost first, and all of the arguments, the last one first. The calls are there only while `extdebug` is on. The parameters of the script are the last ones, as they are when a command outside every function first uses one of the two, or turns `extdebug` on.

- **`BASH_XTRACEFD`**\
  The number of an open file for the trace of `set -x`, in place of the standard error. Another number leaves the file before it open, and the end of the variable closes the file, unless that is the standard error. When a redirection closes it, the trace goes to the standard error again. One of a program or of a list in ( ) closes it only for that.

- **`GLOBIGNORE`**\
  Patterns, with colons between them, for names that no pathname pattern finds. A new value also turns on `dotglob`, and without the variable that is off. A value from the environment does not count.

- **`IGNOREEOF`**\
  How many times `Ctrl-D` at the start of a line does not end the shell. A value that is not a number means 10. `set -o ignoreeof` sets it.

- **`MAILCHECK`**\
  The shell looks at the file `MAIL` or at the files in `MAILPATH` before a prompt, if this many seconds have passed, 60 unless it is set. In `MAILPATH`, colons separate the files, and FILE?TEXT gives a message of its own.

- **`PATH`**\
  The folders of the commands. Without it in the environment, it is `/usr/local/bin:/usr/local/sbin:/usr/bin:/usr/sbin:/bin:/sbin`. The original adds the current folder at the end, where a command could come from anyone.

`LC_ALL`, `LC_NUMERIC`, `LC_TIME`, and `LANG` name the locale whose decimal mark printf reads and writes, and time, times, and EPOCHREALTIME write, and whose names and formats of dates `%(FORMAT)T` of printf and \\D, \\d, and \\@ of a prompt have. The flag ' of printf, as in %'d, puts the marks of the locale between groups of digits. [locale(1)](locale.md) says where the files of a locale are. If the one that `LC_NUMERIC` or `LC_TIME` names is not installed, the one of LANG counts, and after that the C locale. Each category counts by itself. But when the shell starts without a locale in LANG, one category that is not installed leaves the C locale in all of them, until the script sets a variable of theirs. The original also warns of a locale that is not installed, and after an assignment of one keeps the locale before it.

`LC_COLLATE` names the locale whose order the names from a pathname pattern have, and which \< and > in \[\[ ]] go by, in the same way. The built-in test goes by bytes. The locale also says what is in a range such as \[a-c] in the expression after =\~, as in [expr(1)](expr.md). [sort(1)](sort.md) says what that order is, and which systems have the files for it.

## Expansions

- **`a{b,c}d`**, **`{1..9..2}`**, **`{a..e}`**\
  Make a word for each choice or each step. A range of 2147483646 steps or more stays as it is.

- **`${NAME:OFFSET:LENGTH}`**\
  A part of the text, or of an array or the parameters.

- **`${NAME/PATTERN/TEXT}`**, **`${NAME//PATTERN/TEXT}`**\
  Replace the first match, or each one. # and % before the pattern bind it to the start and the end. An & in the text is what matched.

- **`${NAME^}`**, **`${NAME^^}`**, **`${NAME,}`**, **`${NAME,,}`**\
  Change the first letter or all letters to uppercase or lowercase, where a pattern after the operator matches.

- **`${!NAME}`**, **`${!PREFIX*}`**, **`${!PREFIX@}`**\
  The variable whose name is the value of NAME, and all names that start with PREFIX.

- **`${NAME@OPERATOR}`**\
  Q quotes the value, E expands backslashes, P expands it as a prompt, A gives a command that sets it, a its attributes, K and k its subscripts and values, U uppercase, u an uppercase first letter, and L lowercase.

- **`$'TEXT'`**, **`$"TEXT"`**\
  Text with backslash escapes such as \\n, \\x41, and \\u00e9, and text for translation, which is as it is here.

- **`<(COMMANDS)`**, **`>(COMMANDS)`**\
  The name of a file that reads from the commands or writes to them. Where `/dev/fd` does not name open files, it is a named pipe in `TMPDIR`, which only one command can open. There the shell waits for the command to remove the name, so a signal to `$!` of such a command with & ends the shell that waits, and leaves the command and the name.

- **`~+`**, **`~-`**\
  `PWD` and `OLDPWD`.

- **`~N`**, **`~+N`**, **`~-N`**\
  An entry of the directory stack, as `dirs +N` or `dirs -N` shows it. A colon also ends the word after a tilde, so `~:/usr` has the home directory in it.

Pathname patterns are those of [psh(1)](psh.md). Between two of the first 256 characters, a range such as \[a-c] goes by the numbers of the characters, and it has any other character that `LC_COLLATE` puts there. In the order of a language, that is á in no case, but a with a macron. After `shopt -u globasciiranges`, and with a name as in \[\[.a.]-c], `LC_COLLATE` decides for all of them, so \[a-c] also has á and B there. After `shopt -s extglob`, the forms ?(A|B), \*(A|B), +(A|B), @(A|B), and !(A|B) work everywhere, not only in \[\[ ]]. After `shopt -s globstar`, \*\* matches folders at any depth.

## Commands

- **`(( EXPRESSION ))`**\
  Gives 0 if the arithmetic is not zero. Arithmetic has every operator of C, assignments, \*\* for powers, and numbers such as 16#ff.

- **`for (( START; CONDITION; STEP )); do ...; done`**\
  Count.

- **`select NAME in WORDS; do ...; done`**\
  Show a menu, and run the commands for each choice that is read.

- **`[[ CONDITION ]]`**\
  As in [psh(1)](psh.md). `-v` also takes NAME\[SUBSCRIPT], `-R` asks for a reference, and `BASH_REMATCH` is an array.

- **`function NAME { ...; }`**\
  The same as `NAME()` { ...; }.

- **`coproc [NAME] COMMAND`**\
  Run a command whose input and output are pipes, in NAME\[1] and NAME\[0].

- **`time [-p] PIPELINE`**\
  Show how long it took, in the form of `TIMEFORMAT`. In POSIX mode, time alone shows the processor time of the shell and its commands so far.

In a `case`, ;& goes on with the next commands, and ;;& with the next pattern.

## Redirections

- **`<<< WORD`**\
  The word as input, with a newline.

- **`&> FILE`**, **`&>> FILE`**, **`|&`**\
  Standard output and standard error together, to a file or a pipe.

- **`{NAME}>FILE`**\
  A free descriptor, whose number NAME gets. {NAME}>&- closes it, and NAME can be an element of an array. It stays open after the command, except with `shopt -s varredir_close`.

- **`<>/dev/tcp/HOST/PORT`**, **`<>/dev/udp/HOST/PORT`**\
  A connection to a server, where PORT is a number or the name of a service. \< and > open one too.

- **`N>&M-`**\
  Move a descriptor.

## Built-in commands

Those of [psh(1)](psh.md), and `bind`, `builtin`, `caller`, `compgen`, `complete`, `compopt`, `declare`, `dirs`, `disown`, `enable`, `help`, `history`, `let`, `logout`, `mapfile`, `popd`, `pushd`, `readarray`, `shopt`, `suspend`, and `typeset`. Each of them shows what it does after `--help`, except for a few such as `echo` whose words mean nothing more. An error in a special one does not end a script, except with `--posix`.

- **`bind [-lpsvPSVX] [-m KEYMAP] [-f FILE] [-q NAME] [-u NAME] [-r KEYS]`**, **`bind [-m KEYMAP] -x 'KEYS: COMMAND'`**, **`bind [-m KEYMAP] 'KEYS: FUNCTION or "TEXT"'`**, **`bind 'set VARIABLE VALUE'`**\
  Show or change what the keys do, with the syntax of [Keys and inputrc](#keys-and-inputrc). `-l` lists the functions, `-p` and `-P` show the functions with their keys, `-s` and `-S` the keys that stand for text, `-v` and `-V` the variables, and `-X` the keys that run commands. The small letters give lines that bind and inputrc can read. `-m` is for one keymap: emacs, emacs-standard, emacs-meta, emacs-ctlx, vi, vi-move, vi-command, or vi-insert. `-f` reads a file, `-q` says which keys have a function, `-u` frees them, and `-r` frees one sequence.

  `-x` runs a shell command at a key. The command can read and change the line in `READLINE_LINE`, the place of the cursor in `READLINE_POINT`, and that of the mark in `READLINE_MARK`. A numeric argument is in `READLINE_ARGUMENT`.

- **`cd [-L | -P [-e]] [DIRECTORY]`**\
  As in [psh(1)](psh.md). An empty name leaves the shell where it is. At a prompt, `shopt -s cdspell` corrects one wrong, missing, or extra letter, or two that changed places, and shows the name that it took.

- **`compgen [OPTIONS] [WORD]`**, **`complete [OPTIONS] [NAME]...`**, **`compopt [-o OPTION | +o OPTION] [-DEI] [NAME]...`**\
  Say what TAB makes of the words after a command, and show it. See [Completion](#completion).

- **`dirs [-clpv] [+N] [-N]`**\
  Show the directory stack, whose first entry is the working directory. `-c` clears the rest, `-l` writes the home directory out, `-p` puts each entry on a line of its own, and `-v` does that with its number. +N is one entry, counted from the left, and `-N` from the right, both from 0. The array `DIRSTACK` has the entries too, and a script can change all but the first one there.

- **`disown [-h] [-ar] [JOB | PROCESS]...`**\
  Forget jobs, or the current one. With `-h`, the shell keeps them, and only leaves them out when it sends SIGHUP. `-a` is for all jobs, and `-r` for the running ones.

- **`enable [-a] [-nps] [NAME]...`**\
  `-n` turns a built-in off, so that a file of that name runs, and a name alone turns it on again. Without names, show the built-ins that are on, with `-n` those that are off, with `-a` both, and with `-s` only the special ones.

- **`enable -f FILE NAME...`**\
  Turn on a built-in that is not on at the start, as the part [More built-ins](#more-built-ins) below has them. FILE can be any name, and nothing reads it. With `-s` too, they count as special built-ins in POSIX mode. `enable -d` turns them off again, and a restricted shell refuses both.

- **`fc [-e EDITOR] [-lnr] [FIRST] [LAST]`**, **`fc -s [OLD=NEW] [COMMAND]`**\
  As in [psh(1)](psh.md), over the history of this shell. Without `-e`, the editor is that of the variable `FCEDIT` or `EDITOR`, or else the command `editor` or `vi`.

- **`help [-dms] [PATTERN]...`**\
  Tell what a built-in or a part of the language does. A pattern shows every subject that it matches. Without one, list them all. `-d` gives one line for each, `-m` the form of a manual page, and `-s` only how to write it.

- **`history [N]`**\
  Show the history, or its last N lines, each after its number. A star follows the number of a line that was changed. `HISTTIMEFORMAT` puts the time before the command, in a format of strftime(3).

- **`history [-c] [-d N] [-d N-M] [-anrw [FILE]] [-p WORD...] [-s WORD...]`**\
  `-c` clears the history. `-d` removes a command, or those from N to M. A negative number counts back from the end. `-a` adds the commands of this session to the file, `-n` reads the lines of the file that are new, `-r` reads all of it, and `-w` writes the history to it. `-p` shows what ! expansion makes of the words, and `-s` puts the words into the history as one command.

- **`jobs -x COMMAND [ARGUMENT]...`**\
  Run a command, with the process number of a job in place of each argument that names one.

- **`logout [N]`**\
  Leave a login shell.

- **`mapfile [-d D] [-n N] [-O N] [-s N] [-t] [-u N] [-C COMMAND] [-c N] [ARRAY]`**\
  Read lines into an array. `readarray` is the same.

- **`pushd [-n] [+N | -N | DIRECTORY]`**, **`popd [-n] [+N | -N]`**\
  `pushd` goes to a directory and puts it on the stack, or, without one, changes the places of the first two. +N and `-N` turn the stack until that entry is the first. `popd` takes the first entry off, or the one with that number, and goes to the one that is first then. With `-n`, only the stack changes.

- **`printf [-v NAME] FORMAT [ARGUMENT]...`**\
  `-v` puts the text into a variable. %(FORMAT)T is a time as [date(1)](date.md) writes it: `-1` is now, and `-2` the start of the shell. A number with a point is a long double, as in [printf(1)](printf.md), and a double in POSIX mode.

- **`read [-ers] [-a ARRAY] [-d D] [-i TEXT] [-n N] [-N N] [-p TEXT] [-t TIME] [-u N]`**\
  `-a` reads the words into an array, and `-N` reads exactly that many characters. `-e` edits the line at a terminal, with the keys of the prompt and the completion of file names, and `-i` starts it with TEXT. The others are as in [psh(1)](psh.md).

- **`shopt [-pqsu] [-o] [NAME]...`**\
  Show the options, or turn them on or off. These have an effect: `assoc_expand_once`, `autocd`, `cdable_vars`, `cdspell`, `checkhash`, `checkjobs`, `checkwinsize`, `cmdhist`, `complete_fullquote`, `direxpand`, `dirspell`, `dotglob`, `execfail`, `expand_aliases`, `extdebug`, `extglob`, `extquote`, `failglob`, `force_fignore`, `globskipdots`, `globstar`, `gnu_errfmt`, `histappend`, `histreedit`, `histverify`, `hostcomplete`, `huponexit`, `inherit_errexit`, `interactive_comments`, `lastpipe`, `lithist`, `localvar_inherit`, `localvar_unset`, `mailwarn`, `no_empty_cmd_completion`, `nocaseglob`, `nocasematch`, `noexpand_translation`, `nullglob`, `patsub_replacement`, `progcomp`, `progcomp_alias`, `promptvars`, `shift_verbose`, `sourcepath`, `varredir_close`, and `xpg_echo`. The names from `compat31` to `compat44` are described in [Compatibility levels](#compatibility-levels).

  `extdebug` is for debuggers. It turns on `errtrace` and `functrace`, fills `BASH_ARGC` and `BASH_ARGV`, and lets `declare -F NAME` show the line and the file of a function. When the trap for DEBUG ends with a status other than 0, the command does not run, and with 2 the function or the file returns.

  `assoc_expand_once` leaves the subscript of an associative array as it is in the arguments of `let`, `printf`, `read`, `test`, and `unset`. Without `globskipdots`, a pattern that begins with a period finds . and .. too. `gnu_errfmt` writes FILE:LINE: in front of the messages of the shell itself. `noexpand_translation` takes \$"..." as it stands, like single quotes. There are no translations of such strings.

  Without `complete_fullquote`, completion after a variable such as `$dir/` leaves a \$ in the name of a file as it is.

  At a prompt, `autocd` goes to a directory whose name is the whole command, `checkjobs` makes `exit` list the running jobs too, and leave only when it is given again, and `huponexit` makes a login shell send SIGHUP to its jobs when it ends. Without it, they go on.

- **`suspend [-f]`**\
  Stop the shell until SIGCONT comes. A login shell, and one without job control, needs `-f`.

- **`trap ACTION CONDITION...`**\
  The action for `EXIT` runs inside the functions that call `exit`, with their variables. After `set -e` it still has their names and parameters, and no longer their variables. Besides signals and `EXIT`, `DEBUG` comes before each command, `ERR` after one that fails where `set -e` would end the shell, and `RETURN` after a function or a file of `source`. A function has the actions for DEBUG, ERR, and RETURN only as the options `set -ET` say, and a file of `source` has the one for DEBUG only with `set -T`.

  Without job control, a program started with & alone ignores SIGINT and SIGQUIT, so `Ctrl-C` does not reach it. The programs of a list, a function, or a pipeline in the background do not ignore them, as in `(cd web && serve) &`.

- **`type [-afptP] NAME...`**\
  Say what a name is.

- **`wait [-fn] [-p NAME] [JOB | PROCESS]...`**\
  `-n` waits for the first of the jobs that ends, or of all, and gives its status, or 127 if there is none. The commands of \<( ) and >( ) are no jobs, so they need their number and no `-n`. A job whose end `jobs` has shown can still be waited for once, until the shell starts another process. Without an operand, `wait` waits for them too, unless a redirection of a program or of a subshell started them. `-p` puts the number of the process that the status is of into a variable, and leaves it unset if there is no such process or a signal ended the wait. An element of an array keeps its value then. With job control, `-f` waits until a job ends, and not until it stops.

`export -f` gives a function to the bash commands that the shell starts. A shell takes a function from its environment only if the text is that one function.

## More built-ins

`enable -f` turns these on. They do in the shell what a program would do, so a loop over them starts no program. Their options are those of the loadable built-ins of Bash 5.2, which are fewer than those of the commands with the same names. `help` and the name shows them. The action of a trap waits until the built-in is complete. `sleep` and `accept` end early for it, but `sleep` not for CHLD.

- **`basename`**, **`dirname`**, **`pathchk`**, **`realpath`**\
  Work with paths.

- **`cat`**, **`head`**, **`tee`**, **`cut`**\
  Copy text, or parts of it. `cut -a` puts them in an array.

- **`ln`**, **`mkdir`**, **`mkfifo`**, **`mktemp`**, **`rm`**, **`rmdir`**, **`unlink`**\
  Make and remove files. `mktemp -v` gives the name to a variable. With `-i`, `rm` leaves the work to `/bin/rm`, and it never removes the root directory, or a folder that is named as . or .. at the end of a path. `ln -f` replaces the file that it is told to replace, unless that is the last name of the file that the link is to.

- **`stat`**, **`finfo`**, **`fdflags`**\
  `stat` puts what the system knows of a file in the associative array `STAT`. `finfo` prints it, and `fdflags` shows and sets the flags of open files, which stay after a redirection of one command.

- **`asort`**, **`csv`**, **`dsv`**\
  Sort an array, and take a line apart at commas or at another character.

- **`print`**, **`printenv`**, **`seq`**, **`strftime`**\
  Print words, variables, numbers, and times.

- **`getconf`**, **`id`**, **`logname`**, **`tty`**, **`uname`**, **`whoami`**\
  Tell about the system and the user.

- **`accept`**, **`push`**, **`setpgid`**, **`sleep`**, **`sync`**, **`true`**, **`false`**\
  `accept` waits for a connection and gives its descriptor to a variable, which has to be one without attributes such as `-i`, `-n`, or `-a`. `push` starts a copy of the shell.

```
enable -f csv csv; enable -f basename basename
while IFS= read -r line; do
    csv "$line"; basename "${CSV[1]}"
done <list.csv
```

## Compatibility levels

A script for an older version of bash can ask for what that version did. The variable `BASH_COMPAT` has the level, as 42 or 4.2, from 31 to 52, which is the level without it. The options `compat31`, `compat32`, `compat40`, `compat41`, `compat42`, `compat43`, and `compat44` of `shopt` set it too, and one of them at most is on. The lines that come after the change follow it. At each level the points of the higher ones hold as well.

- **`51`**\
  `unset 'NAME[@]'` removes the whole variable, `[[ -v NAME[@] ]]` is true for an associative array that has any element, and not only for one with the subscript @, and `${NAME:=WORD}` gives WORD as it was before the attributes of the variable changed it.

- **`50`**\
  `hash -l` says that the table is empty.

- **`44`**\
  `BASH_ARGV` and `BASH_ARGC` have the arguments of the shell also without `extdebug`. `break` and `continue` in ( ) end that subshell when a loop is around it. An assignment before `export` or `readonly` also changes the variable outside the function.

- **`43`**\
  `break` and `continue` in a function count for the loop that called it. An error in an expansion ends only the line, also in POSIX mode.

- **`42`**\
  The replacement in `"${NAME/PATTERN/TEXT}"` keeps its quotes. In POSIX mode, single quotes in the word of `"${NAME:-WORD}"` can hide a }.

- **`41`**\
  In POSIX mode, `time` can have options, and the single quotes in such a word must come in pairs.

- **`40`**\
  `<` and `>` of \[\[ ]] compare bytes, whatever the locale is.

- **`32`**\
  After `Ctrl-C`, the next command of a list such as a; b runs.

- **`31`**\
  Quotes have no effect in the expression after =\~.

```
BASH_COMPAT=4.2
```

## Restricted shell

After its startup files, a restricted shell refuses

- `cd`, `pushd`, and `popd`;
- a change of `SHELL`, `PATH`, `HISTFILE`, `ENV`, or `BASH_ENV`;
- a name with a slash as a command, and for `source`, `history`, and `hash -p`; for `history` also when the name comes from `HISTFILE`;
- every redirection of output to a file;
- `exec` with a command, `command -p`, `enable` to turn on or remove a command, and `set +r`.

It takes no functions and options from the environment. A script that it runs by its name is not restricted, so `PATH` should hold only folders where the user cannot write, with only commands that start no other shell. `set -r` begins the restrictions at once.

## Startup files

- **A login shell**\
  runs `/etc/profile`, and then the first of `.bash_profile`, `.bash_login`, and `.profile` in the home directory. When exit, logout, or `Ctrl-D` ends it, it runs `.bash_logout` and `/etc/bash.bash_logout`.

- **Another interactive shell**\
  runs `/etc/bash.bashrc`, and then `.bashrc` or the file of `--rcfile`. So does a command that ssh runs on another machine, unless the name of the shell is sh.

- **A script or `-c`**\
  runs the file that `BASH_ENV` names.

- **With `--posix` or the name sh,**\
  an interactive shell runs the file that `ENV` names. A login shell reads no file with `--posix`, and `/etc/profile` and `.profile` with the name sh.

## Prompt

`PS1` is before a command, `PS2` before each further line of it, and `PS4` before each line of `set -x`. `PS0` is shown after Enter, before the command runs. The commands in `PROMPT_COMMAND`, which can be an array, run before each `PS1`. In a prompt, these stand for:

```
\u    user                 \t     time, as 15:04:05
\h    host, up to a dot    \T     time, as 03:04:05
\H    host                 \@     time, as 03:04 PM
\w    folder               \A     time, as 15:04
\W    its last part        \d     date, as Tue May 26
\s    name of the shell    \D{F}  time in a format F of strftime(3)
\v    version, as 5.2      \!     number in the history
\V    version, as 5.2.37   \#     number of the command
\j    how many jobs        \$     # for root, and $ for others
\l    terminal             \\     a backslash
\n \r newline and return   \NNN   a byte in octal
\a \e bell and escape      \[ \]  around text without width
```

After that, variables, arithmetic, and commands in the prompt are expanded, unless `shopt -u promptvars` turned that off. `PROMPT_DIRTRIM` is the number of folders that \\w and \\W keep at the end.

## Editing the line

`set -o emacs` is on from the start, and `set -o vi` changes to the keys of vi. C- is the Ctrl key, and M- is Alt, or Escape before the key.

```
C-b C-f, arrows       back or forward one character
M-b M-f, C-arrows     back or forward one word
C-a C-e, Home End     start or end of the line
C-p C-n, arrows       command before or after in the history
M-< M->              first command, and the new line
C-r C-s              search the history back or forward
M-p M-n              search for text that is typed first
PageUp PageDown      the next command that starts as the line does
M-. M-C-y            last or first argument of the command before
C-d DEL              erase the character here, or the one before
C-k C-u              cut to the end or to the start of the line
M-d M-DEL C-w        cut the word after, before, or back to a blank
C-y M-y              put back what was cut, and then an older cut
C-_ C-x C-u          undo
M-r                  undo every change to this line
C-t M-t              swap two characters or words
M-u M-l M-c          make the word uppercase, lowercase, or capitalized
C-v                  take the next key as it is
C-l M-C-l            clear the screen, or its older lines too
C-@ C-x C-x          set the mark, and go to it
M-0 to M-9 M--       a count for the next key
C-x ( C-x ) C-x e    start, end, and play a macro
C-x C-e              edit the command in VISUAL or EDITOR, and run it
C-o                  run this old command, and get the one after it
C-] M-C-]            go to a character that is typed next
M-# M-\              make the line a comment; erase blanks
M-^ M-C-e            expand ! or everything in the line
TAB M-? M-*          complete, show, or insert the possible words
C-x C-r              read the inputrc file again
C-x C-v              show the version
```

`bind -p` lists every key, and `bind -l` also the functions that have none, such as menu-complete and history-substring-search-backward. Text that the terminal pastes goes in as it is, also with newlines and from any key or mode of the editor, and does not run until Enter. When the text has the character of `Ctrl-C`, `Ctrl-\`, or `Ctrl-Z`, the shell acts on that, and drops the rest of the text.

In vi mode, the line starts for typing, and Escape goes to the commands:

```
h l w b e W B E 0 ^ $ |    move
f F t T ; ,                to a character
%  m `                     to the other bracket; marks
i a I A R                  type here, after, at the ends, or over
x X d c y D C Y s S r ~    erase, change, copy, replace, swap case
p P u U .                  put, undo, undo all, and repeat
j k + - G / ? n N          the history
_                          last argument of the command before
\ * = &                    complete, insert all, show, and expand ~
v #                        an editor; make the line a comment
```

## Keys and inputrc

The editor reads the file that `INPUTRC` names, or `.inputrc` in the home directory, or `/etc/inputrc`. Each line is one of:

- **`set VARIABLE VALUE`**\
  for a variable of the Readline library. `bind -v` lists them with their values.

- **`"KEYS": FUNCTION`**, **`"KEYS": "TEXT"`**\
  In quotes, \\C- and \\M- are the Ctrl and Alt keys, \\e is Escape, and \\a, \\b, \\d, \\f, \\n, \\r, \\t, \\v, \\NNN, and \\xNN are as in C, with \\d for DEL.

- **`KEY: FUNCTION`**\
  with the name of one key, such as Control-u, Meta-Rubout, or TAB.

- **`$if`**, **`$else`**, **`$endif`**\
  Read the lines between them only if the test holds: `mode=vi`, `mode=emacs`, `term=NAME`, version >= 8.0, `VARIABLE=VALUE`, or the name bash.

- **`$include FILE`**\
  Read another file.

## History

A shell at a prompt keeps its commands, and reads and writes them in the file `HISTFILE`, which is `.bash_history` in the home directory, or `.sh_history` in POSIX mode, unless the variable is set or unset. `set -o history` does the same for a script, and for a shell that starts with `+o history`, if the variable is set. A script that starts with `-o history` adds its commands to the file, and does not read it, unless `SHELLOPTS=history` is in the environment too. Then it reads the file first. A startup file that unsets `HISTFILE` keeps the commands out of any file.

The history has the lines of the script or of the prompt. Those of `-c`, of a startup file, of a file read with a period, and of `eval` come into it only after `set -o history` in the same text.

- **`HISTSIZE`**, **`HISTFILESIZE`**\
  How many commands to keep, and how many lines in the file: 500 and the same number, or 500 for both after `-o history`. A negative number is no limit. A new value of `HISTFILESIZE` shortens the file at once. A limit from a startup file holds right before the first command, and only if `HISTFILE` still names the file that it named when the limit was set. A prompt also shortens the file that it reads then, and a shell the file that it saves to at the end. That and `history -w` put a new file in its place, which only its owner can read. A file that the shell only adds to keeps its permissions, and so does one that it cannot replace, such as one with two hard links.

- **`HISTCONTROL`**\
  Words with colons between: `ignorespace` leaves out a line that starts with a space, `ignoredups` one that repeats the line before, `ignoreboth` is both, and `erasedups` removes older copies of the line.

- **`HISTIGNORE`**\
  Patterns with colons between, for lines to leave out. & is the line before.

- **`HISTTIMEFORMAT`**\
  If it is set, the file has the time of each command.

The shell writes over the file when it ends, or after `shopt -s histappend` adds to it. `shopt -s cmdhist` is on, and keeps the lines of one command together, joined with semicolons, or with newlines after `shopt -s lithist`.

At a prompt, ! names a command of the history, except before a blank, =, or (, and in single quotes. `set +H` turns this off.

```
!! !N !-N         the last command, number N, and the Nth from the end
!TEXT !?TEXT?     the last one that starts with TEXT, or has it
^OLD^NEW^         the last command with one change
!#                this line so far
:0 :N :^ :$       a word: the command, the Nth, the first, the last
:%                the word that !?TEXT? found
:X-Y :* :X* :X-   from X to Y, all but 0, from X, and from X but the last
:h :t             only the directory of a path, or what comes after it
:r :e             without the suffix, or only it
:s/OLD/NEW/ :&    change the first OLD, and do that again
:g :a :G          before s or &: everywhere, or once in each word
:p :q :x          only show it, quote it, or quote each word
```

The shell shows the new line before it runs it. After `shopt -s histverify`, the line comes back for editing, and after `shopt -s histreedit`, one that failed does. `histchars` has the characters for !, ^, and the comment.

## Completion

TAB completes the word before the cursor: a variable after \$, a user after \~, a host after @, a command at the start, and otherwise what the command takes there. A second TAB shows the possible words.

The shell knows the commands of this system from their manual pages. After a dash come the options, and after an option or in the place of an operand the names that fit: folders for `cd`, signals and processes for `kill`, pages for `man`, users and groups for `chown`, targets of the Makefile for `make`, services for `svc`, and the members of an archive for `tar`. `ssh`, `scp`, and `rsync` take the hosts of `.ssh/config` and `.ssh/known_hosts`. After HOST: the last two take the files of that host, if ssh gets there without a password and with your own settings: with an option such as `-F` or `-e`, which names a file of settings or a program, there are none. After `sudo`, `env`, `xargs`, and others like them, the words are those of the command that they run. Where nothing fits, a file does.

None of this runs text that comes from a file, a host, or a program, and a Makefile is only read. A program that finds words, such as `tar`, comes only from the folders of PATH that start with a slash. If a disk, a host, or a program has not answered after half a second, there are no words. The rules of `complete` come first, and `shopt -u progcomp` turns all of it off.

`FIGNORE` has the ends of file names to leave out, `HOSTFILE` the file with the hosts, which is `/etc/hosts` without it, and `COMP_WORDBREAKS` the characters that divide words. A pattern such as \*.c shows the files that it matches, and the only one takes its place.

With these variables of the editor, set as in [Keys and inputrc](#keys-and-inputrc), a list has the colors of `LS_COLORS`: `colored-stats` for the kinds of files, and `colored-completion-prefix` for the part that all names share, in the color for sockets or for `.readline-colored-completion-prefix` as an ending. `blink-matching-paren` shows the other parenthesis, bracket, or brace for half a second when one is closed.

`complete` says which words follow a command:

- **`-F FUNCTION`**\
  Those that a function puts into the array `COMPREPLY`. It gets the name of the command, the word, and the word before it. The words of the line are in `COMP_WORDS`, the number of this one in `COMP_CWORD`, and the line in `COMP_LINE`, with the place of the cursor in `COMP_POINT`. `COMP_KEY` is the key, and `COMP_TYPE` what it asked for: 9 for TAB, 63 for the list after more of them, 33 and 64 for a list at once, and 37 for a menu. If it gives 124, the completion starts again with the specification that it made.

- **`-C COMMAND`**\
  The lines that a command writes. It gets the same arguments and variables.

- **`-W WORDS`**\
  The words of a text, after its expansions, that begin as the word does.

- **`-G PATTERN`**\
  The files that match.

- **`-A ACTION`**\
  Names of one kind: alias (`-a`), arrayvar, binding, builtin (`-b`), command (`-c`), directory (`-d`), disabled, enabled, export (`-e`), file (`-f`), function, group (`-g`), helptopic, hostname, job (`-j`), keyword (`-k`), running, service (`-s`), setopt, shopt, signal, stopped, user (`-u`), or variable (`-v`).

- **`-X PATTERN`**\
  Leave out the words that match, where & is the word. After !, leave out the others.

- **`-P TEXT`**, **`-S TEXT`**\
  Text before and after each word.

- **`-o OPTION`**\
  `filenames` treats the words as files, with quotes and a slash, `noquote` leaves the quotes out, `nospace` the blank after the word, and `nosort` the order. Without a word that fits, `dirnames` tries directories, `default` files, and `bashdefault` what TAB does without a specification. `plusdirs` adds directories.

- **`-D`**, **`-E`**, **`-I`**\
  For commands without a specification, for an empty line, and for the first word.

- **`-p`**, **`-r`**\
  Show specifications in a form that the shell can read again, and remove them.

`compgen` takes the same options, and writes the words that begin with its operand. `compopt` changes the options of a specification, or, in a completion function, those of the one that runs. `shopt -u progcomp` turns all of this off, and `shopt -s progcomp_alias` goes by the command that an alias stands for.

```
greet() { COMPREPLY=($(compgen -W 'hello welcome' -- "$2")); }
complete -F greet say
```

## Limits

These parts of bash are not there. An option that is not there gives an error, and a command that is not there is not found.

The commands of Wonderland are static and load no compiled files, so `enable -f` does not read the file that it names, and turns on a built-in of this program in its place. For a name that is not in [More built-ins](#more-built-ins), such as that of a plug-in of your own, it gives an error, and the shell goes on. The status is 1 if none of the names was there. `BASH_LOADABLES_PATH` has its usual value, for scripts that look at it, and changes nothing.

Different from bash:

- A keyboard macro keeps everything that was typed, also when it came faster than the shell read it.
- In a pattern such as `${!NAME}`, the ! never begins an expansion of the history.
- The rest of a paste after `Ctrl-C`, `Ctrl-\`, or `Ctrl-Z` never runs.
- M-C-e keeps all quotes that a word needs, single and double ones. The original takes them out, and makes rm a b of rm "a b". The editor also quotes the names that it puts in the line, for M-& and for the correction of C-x s too.
- Lists of names, \\w, \\W, and the lines about jobs show the control characters of a name as `^X` or in octal, so that a name cannot send commands to the terminal.
- `complete`, `compgen`, and `dirs` list in order. Commands that complete together do not share what `compopt` changes later. Specifications also count for a command inside \$( ), and after a word such as if. The messages of a completion function are below the line, which is then drawn again.
- A completion function, a command of `bind -x`, or a trap can ask for a line with `read -e` while another one is edited, which comes back after that.
- The colors of a list come from the value that `LS_COLORS` has when the list is shown. If a part of it is no color, the list has none.
- A process that `disown` took off the list keeps its status for `wait`. The number of a job without job control, for `jobs -x`, is that of its last process.
- Commands in ( ) have no jobs of the shell around them, while those in \$( ) and in a pipeline can list them.
- In a function, `local -a NAME` of a read-only variable keeps its text as the first element. The original empties it.
- `Ctrl-C` while the condition of an `if` runs ends the whole command. The original then runs what comes after else.
- `RANDOM` gives other numbers for the same seed, at every compatibility level.
- At level 51 and below, the original expands a subscript in an arithmetic expression twice, so that a command in the text of a variable runs. Here it does not.
- An associative array lists its subscripts in the order in which they came.
- In the expression after =\~, an equivalence class such as \[\[=a=]] has more than its one character only where the locale is installed as a compiled file, as on Linux. After an empty last round of a repeated group, `BASH_REMATCH` has the text of the round before: \[\[ one,two,two =\~ ((\[^,]\*)\*,){2} ]] gives two for the second group, and the original gives an empty text.
- What `declare -f` and `--pretty-print` write does the same as the commands when it runs. The original writes 1\<>FILE as \<>FILE, and text that is not valid after the here-document of a command with &. Of the commands behind a here-document, `--pretty-print` there makes one command of two, without the semicolon.
- A trap for EXIT also runs when the shell cannot read its commands, as in bash \< DIRECTORY.
- A variable that the shell computes, such as `RANDOM`, has no value in `declare -p` without names until something has read it, as in the original.
- `set +B` counts from the next line.
- Function calls that nest too deeply end with a message, after about 16,000 levels on Linux. The original has no limit of its own, and crashes when its stack is full.
- A trap for CHLD does not run for the children of its own action. A child of the shell that ends while the action runs has its turn after it.
- What a trap for QUIT or TSTP writes when a key sends the signal at a prompt comes below the line, which is then drawn again.
- Several coprocesses can run at once without a warning.
- What a function does to NAME after `local -n NAME=NAME` reaches the variable outside, also where that is a reference to another one. The original then reads the name of the other one, and can lose a value that is assigned.
- A program that a function runs never gets a variable whose local one is an array. The original can still give it the value from outside, or text that starts with `NAME=`.
- In a call with `NAME=VALUE` before it, `declare -g NAME=VALUE` is for the global variable also when that is an array. The original then changes the one of the call.
- Text that names a subscript, as in `read 'a[$(date)]'` or in the value of a name reference, does not run commands. It is an error, or the key as it stands if the array is associative. `${NAME@P}` counts as a command there, even if its value has none. The other expansions work, as in `unset 'a[${#a[@]}-1]'`, but the tilde in `read 'm[~]'` stays one, where the original takes the home directory.
- After `BASH_XTRACEFD=2`, `unset BASH_XTRACEFD` leaves the standard error open. The original closes it.
- In { prog `</dev/fd/10`; } \<a, the number 10 is not open. The original keeps the input from before the group there, and prog reads that.
- `declare -in r=x` makes a reference to x. The original fails, and makes no variable.
- `LINENO` in the action of a trap for RETURN is the line of the call, also for a function whose body is ( ) or an `if`. The original has other numbers there.
- `hash -l` lists the commands by name. In the original, the order has no meaning.
- The last command of ( ), \$( ), or `bash -c` takes the place of the shell around it also when it has a redirection of its own. If a signal such as SEGV ends it, the line that tells of that names the whole ( ) or `bash -c`, and in \$( ) there can be none. The original names the command.
- After `kill` of a stopped job, `jobs` and `wait` on the same line see that the job goes on and ends. The original still takes it for a stopped one there, with 148 from wait.
- When `bind` turns horizontal-scroll-mode on at a prompt, a row shows one column less than the original's. In `~/.inputrc` there is no difference.
- With `-i` and commands from a pipe, the line that tells that a background job is done comes on the standard error before the next command. The original does not write it.
- `Ctrl-Z` that is typed in the moment when a job starts stops the job. The original loses such a key, and the job runs on. On a very busy Mac, a stop can still be lost while exec replaces a program.
- After `kill -9` of stopped jobs, the lines about them keep + and `-`, where the original can have others or none.
- With `set -b`, the news of a job starts on a new line at a prompt, and the prompt comes again. The original writes it behind the prompt.
- After C-x C-e, a syntax error leaves `$?` at 2, and the original leaves 0. An empty text adds no entry to the history.
- Tab completes the names of commands after do, if, then, and ! too.
- If the window changes its size during a long list, `--More--` stays on the screen until the next key.
- At a prompt, the action of a trap for HUP or TERM that `kill` sends to the shell runs when the next line has been typed. The original ends at once, without the action.
- The original has no words for the options and operands of a command until a file of rules adds them, such as those of a Linux system. Here the shell has its own, without such a file. One that `~/.bashrc` reads counts before them.
- A completion keeps the quotes that were typed: '/srv/a becomes '/srv/a b'/. The original can write /srv/a\\ b/ instead.
- The original shortens the history file as soon as a startup file sets `HISTFILESIZE` or turns the history on, so `HISTFILESIZE=0` before `HISTFILE=/dev/null` empties the default one. This shell deliberately shortens nothing until the startup is over, and leaves a file whole that `HISTFILE` no longer names, so that no old commands are lost.
- When `history -w` or a limit writes a history file that has two hard links, the text goes into the file itself, which keeps its links and its permissions. The original puts a new file in its place, which only its owner can read, and the other name keeps the old lines.
- `Ctrl-Z` does not stop \$( ), as in the original. There, a command after `exec` or in ( ) inside \$( ) still stops, and no prompt comes back. Here it goes on, and `Ctrl-C` also ends one that has stopped itself.
- Among the built-ins of `enable -f`, a failed write is always an error, `cat` and `tee` go on after a signal that has an action, `ln -n` and `ln -h` work, `tee -i` ignores `Ctrl-C` also at a prompt and with a trap for INT, `ln -f` keeps the last name of the file that the link is to, `rm -r` keeps ., .., and what is in them, `accept` needs two variables without attributes for the descriptor and the address, a list goes to a whole array and never to one element, `realpath -s` looks at no file, `strftime` goes by TZ from its first use on, and `seq` counts in decimal, so that no step is rounded.

## Exit status

As in [psh(1)](psh.md). An unset parameter after `set -u` ends the shell with 1, or with 127 for `-c`. In POSIX mode, an expression with an error and a readonly variable do the same.

## Related

[env(1)](env.md), [printf(1)](printf.md), [psh(1)](psh.md), [test(1)](test.md)

[Manual page](../../userland/man/pages/man1/bash.1) · [All commands](README.md)
