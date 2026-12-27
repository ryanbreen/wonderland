<!-- Written by `python3 scripts/command-pages.py` from userland/man/pages/man1/bsh.1. Do not edit it by hand. -->

# bsh

A shell whose language is JavaScript.

A command of our own, with no original. It has [67 test cases](../../userland/bsh/suite).

> [!NOTE]
> See [Limits](#limits) for what is missing or different.

**On this page:** [Examples](#examples) · [Usage](#usage) · [Options](#options) · [Command lines](#command-lines) · [Command lines for sh](#command-lines-for-sh) · [Programs](#programs) · [Files and directories](#files-and-directories) · [Values and the session](#values-and-the-session) · [The prompt](#the-prompt) · [Jobs](#jobs) · [Aliases](#aliases) · [Startup files](#startup-files) · [Errors](#errors) · [Exit status](#exit-status) · [Limits](#limits) · [Files](#files) · [Related](#related)

## Examples

See the three largest files of a directory, as values.

```
const files = exec("du", "-a", "/var/log").stdout.trim().split("\n");
files.map(line => line.split("\t")).sort((a, b) => b[0] - a[0]).slice(0, 3)
```

Run three programs at the same time, and wait for all.

```
const done = await Promise.all(["a", "b", "c"].map(name => exec("make", name)));
print(done.map(result => result.exitCode));
```

Copy files whose names have blanks. Nothing has to be quoted.

```
for (const name of glob("*.txt")) run("cp", name, `/backup/${name}`);
```

Start a script of your own like any other program.

```
#!/usr/bin/env bsh
const [name = "world"] = args;
print(`Hello, ${name}!`);
```

Define an alias, a variable, and a function in `~/.bshrc`.

```
alias("ls", "ls -F --color=auto");
env("EDITOR", "vi");
function today() { return exec("date").stdout.trim(); }
```

## Usage

```
bsh [-il] [file [argument]...]
bsh [-il] -e text [argument]...
bsh [-il] -c command [name [argument]...]
```

A shell to work in and to write scripts for. A line is either a command, such as `ls -l | wc -l`, or JavaScript, such as `[1, 2].map(x => x * 2)`. bsh tells them apart, and you can mix them from one line to the next. The language is ECMAScript 2026, without what [Limits](#limits) names.

Without *file*, `-e`, and `-c`, bsh reads lines from standard input. If standard input and standard error are terminals, it shows a prompt, and what each line of JavaScript gives.

bsh is a program of Wonderland's own, and stands in for no other.

## Options

- **`-c command`**\
  Run one command line. [Command lines for sh](#command-lines-for-sh) below says when sh runs it.

- **`-e text`**\
  Run a text of JavaScript.

- **`-i`**\
  Read lines from standard input with a prompt, also if it is no terminal.

- **`-l`**, **`--login`**\
  Be a login shell. That starts like any other bsh.

- **`--help`**\
  Show the options.

- **`--version`**\
  Show the version.

A *file* is a text of JavaScript. Its first line can start with #!, and an `await` can be outside of functions. It is a module if its name ends in `.mjs`, or if it has an `import` or an `export` that only a module can have. The arguments are in the array `args`.

## Command lines

A line is a command if its first word is a program in `PATH`, a command of the shell, an alias, or a path such as ./run, and the line does not call or assign that name. A name that you gave to a variable is JavaScript, unless only a command could have the words after it. Write `\name` for the program all the same.

These have the meaning that they have in sh:

- **`'...'`**, **`"..."`**, **`\`**\
  Quotes, and a backslash before one character.

- **`$NAME`**, **`${NAME}`**, **`$?`**\
  A variable of the environment, and the status of the last command. The value stays one word, also if it has blanks.

- **`*`**, **`?`**, **`[...]`**, **`~`**\
  Names of files, and the home directory of you or, with a name after it, of someone else.

- **`|`**, **`&&`**, **`||`**, **`;`**, **`&`**\
  Pipelines, lists, and commands in the background.

- **`<`**, **`>`**, **`>>`**, **`2>`**, **`2>&1`**, **`&>`**\
  Redirections. A number before the sign is the descriptor.

A line with more of the language of sh, such as `$(date)` or a `NAME=value` before a command, goes to `/bin/sh` as it is, and changes nothing in bsh. If it is not finished, as with a here-document (`<<`), an open quote, or a `for` without its `done`, the next lines belong to it, and all of it goes to sh as one text. Nothing runs if its end never comes. The line that ends a here-document has nothing else in it, not even a blank at its end. A line that starts with // is a comment, also if it goes on with a command.

`for`, `while`, `if`, and the like are JavaScript if that can read them, or if ( follows and the line does not end in `do` or `then`. All others go to sh, also in one line. A line that starts with `function` is JavaScript too, and so is one that starts with ( or { and has no here-document. If it was meant for sh, it gives an error, and nothing of it runs, also if it has several lines.

The commands of the shell are `alias`, `bg`, `cd`, `exit`, `export`, `fg`, `history`, `jobs`, `kill`, `logout`, `pwd`, `source`, `unalias`, `unset`, and `wait`.

## Command lines for sh

With `-c`, which is how [sshd(8)](sshd.md) and [su(1)](su.md) run a command, bsh keeps to what callers expect of a shell. It runs a plain command itself. The line goes to `/bin/sh`, unchanged, if it has any of these outside of quotes: a semicolon, a newline, &, |, \<, >, a parenthesis, \$, a backquote, \*, ?, or \[. It also goes there if it starts with #, \~, or NAME=, has a \$ or a backquote in double quotes, or has a command of sh itself as its first word, such as `exec`, `cd`, or `umask`.

Two kinds of line are JavaScript although they have parentheses: a call that starts the line, such as print(1) or `print()`, and the argument of `exit`.

## Programs

In JavaScript, a program gets its words as they are. No text of a value is ever taken apart, so a name with blanks, quotes, or a \$ is safe.

- **`exec(program, argument..., options)`**\
  Start a program, and take its output. The result is a promise, which gives an object with `exitCode`, `stdout`, `stderr`, and `pid`, and `signal` if one ended the program. An array stands for its elements.

  You need no `await` to use the result: `exec("date").stdout` waits for the program and gives its output. Without a use of the result the program runs on beside the script, except that a line that is only a call of exec waits for it. A script waits for its programs before it ends, unless an error or `exit` ends it.

  A program that does not exist gives the exitCode 127, and no error.

- **`` exec`line` ``**\
  A command line, in which `${value}` is one word, and an array one word for each element.

- **`pipe(stage, stage..., options)`**\
  The same for a pipeline. A stage is a command line, or an array of words. The exitCode is that of the last one.

- **`run(program, argument..., options)`**\
  Run a program with the terminal, and give its exit status. Its output is not taken.

- **`spawn(program, argument..., options)`**\
  Start a program in the background, and give its process ID, or 0 if it could not start. The script does not end before the program has read all of its `input` or closed it.

- **`kill(program, signal)`**\
  Send a signal, such as "INT", or TERM without one, to a promise of exec, a process ID, or a job such as "%1". A promise of exec also has `kill(`signal`)`, which says whether it still ran. A program that ended gets no signal, and the process ID 0 is an error.

- **`wait(program)`**\
  Wait for it, or without one for all in the background, and give the exit status, also if the program ended before. For a job that is stopped, that is 128 and the number of the signal, and the job stays. The process ID 0 is an error here too.

- **`which(name)`**\
  The path of a program, or null.

The last argument can be an object with these options. Any other name in it is an error.

- **`input`**\
  Text or bytes for standard input.

- **`stdin`**\
  The name of a file to read, "inherit", or "ignore".

- **`stdout`**, **`stderr`**\
  "pipe" to take the output, "inherit" to pass it on, "ignore", or the name of a file to write. `{file: "log", append: true}` adds to a file. stderr can be "stdout" too.

- **`cwd`**\
  The directory to start in.

- **`env`**\
  An object with variables to change for this program. null takes one away. A `PATH` in it also says where the program is looked for. A directory in it without a / at its start is one in `cwd`.

- **`encoding`**\
  "bytes" to get the output as a Uint8Array. Without it, output is text in UTF-8, and bytes that are none come back unchanged when you write the text or pass it on.

## Files and directories

- **`readFile(name, encoding)`**\
  The text of a file, or its bytes with "bytes".

- **`writeFile(name, content)`**, **`appendFile(name, content)`**\
  Write a file, or add to it. The content is text or bytes.

- **`glob(pattern)`**\
  An array of the files that a pattern names, in order. It is empty if there are none.

- **`cd(directory)`**, **`pwd()`**\
  Go to a directory, or home without one, and say which it is. "`-`" is the one before.

- **`source(file)`**\
  Run a file of JavaScript here, so that its names stay.

`import` and `import()` load modules by a name that starts with ./, ../, or /, from the place of the script that asks. The statement `import` works only in a file. At the prompt, with `-e`, and on standard input it is a syntax error, and only `import()` works.

## Values and the session

- **`env(name, value)`**\
  The value of a variable, or undefined. With a value, set the variable, for all programs that start later; with null, remove it. Without a name, an object with all of them.

- **`alias(name, command)`**, **`unalias(name)`**\
  Define, show, and remove an alias. [Aliases](#aliases) says what one does.

- **`print(value...)`**\
  Write values with a blank between them, and a newline. Text appears as it is.

- **`console`**\
  `log`, `info`, and `debug` write to standard output, and `error`, `warn`, and `trace` to standard error. The first text can have %s, %d, %i, %f, %o, and %%. There are also `dir`, `assert`, `group`, `groupEnd`, `count`, `countReset`, `time`, `timeLog`, and `timeEnd`.

- **`setTimeout`**, **`setInterval`**, **`clearTimeout`**, **`clearInterval`**\
  Timers, in milliseconds. At the prompt they run while you type.

- **`exit(status)`**\
  End the shell. Without a status it is that of the last command line, so 0 in a script.

- **`jobs()`**, **`fg(job)`**, **`bg(job)`**\
  The jobs as objects, and one of them in front or in the background.

- **`history`**\
  `history.length`, `history.get(number)`, where `-1` is the newest, `history.entries()`, `history.search(text)`, newest first, and `history.clear()`, which empties the file too. A line does not see itself.

- **`args`**\
  The arguments of the script.

## The prompt

The prompt is `bsh` and the last name of the directory. A global variable `prompt` replaces it, with a text or with a function that gives one.

A line that is not finished goes on in the next one. `Ctrl-C` drops it. The value of a line is shown, unless it is undefined. A promise is waited for, and its result shown. If you paste lines and one is JavaScript with a wrong syntax, those after it do not run. After a command that fails they do, as in [bash(1)](bash.md). An iterator shows what it would give, and keeps it. You can declare a name again with `let`, `const`, or `class` in a later line.

The keys are those of Emacs that [bash(1)](bash.md) has under EDITING THE LINE, or those of vi, and `/etc/inputrc` and the file that `INPUTRC` names, or `~/.inputrc`, can change them. The most useful are:

- **Up, Down**\
  The lines before, and back to the one that you were typing.

- **`Ctrl-R`**\
  Search the lines before, while you type a part of one.

- **`Tab`**\
  Complete a command, a file, a `$variable`, a \~user, or a name of JavaScript, such as a property after a dot. A second Tab shows what fits.

- **`Ctrl-A`, `Ctrl-E`, `Ctrl-W`, `Ctrl-U`, `Ctrl-K`, `Ctrl-Y`**\
  The start and the end of the line; delete a word, all before the cursor, and all after it; and put back what was deleted.

- **`Ctrl-D`**\
  End the shell, in an empty line.

The newest 1000 lines are kept in `~/.bsh_history`. Each is added when you enter it, so two sessions do not lose each other's. If that name is there and is not a regular file, such as a link to `/dev/null`, no history is read or kept.

## Jobs

Each command at the prompt is a job. `Ctrl-C` ends the one in front, and `Ctrl-Z` stops it. `fg` goes on with it, and `bg` does so in the background. Name a job by %1, by %+ for the newest, or by %text for how its command starts. The next prompt tells what became of one. If a job is stopped, `exit` says so, and works the second time.

A program that exec started and that you wait for is a job too. If it ended and left one behind that still holds its output, `Ctrl-C` ends the wait.

## Aliases

An alias is a command line for the first word of a command. After `alias ll='ls -l'`, `ll /tmp` runs `ls -l /tmp`. The first word of the new line is looked at again, but no alias is used twice.

Aliases work in command lines that you type at the prompt, and in the stages of `pipe()` there. They do not work in scripts, startup files, and the lines of standard input, nor for exec and run. A name has letters, digits, `_`, `-`, and +, and starts with a letter.

## Startup files

- **`/etc/bshrc`**\
  JavaScript that runs first in a session at the prompt, and before the lines of standard input.

- **`~/.bshrc`**\
  Your own, for sessions at the prompt. It always comes from the home directory of your account, whatever `HOME` says. If the file belongs to someone else than you or root, or if its group or others can write it, bsh says so and does not run it. The same is true if bsh runs with the rights of another user.

An error in one of them shows its file and line, and the session still starts. After them, `~/bin` comes at the end of `PATH` if you have that directory. `~/bin` and the history are in the directory that `HOME` names. If that directory belongs to another user, they are in the home directory of your account.

A script, `-e`, and `-c` read neither.

## Errors

An error that nothing caught shows its file, line, and column, and the calls that led to it. A script ends there. At the prompt, and in lines of standard input that are commands, the next line runs.

Standard input that starts with JavaScript is read to its end first, and runs as one script if it is one. Otherwise its lines run one after another, as they come.

## Exit status

That of `exit`, or else:

- **`0`**\
  A script ran to its end.

- **`1`**\
  An error that nothing caught.

- **`2`**\
  A wrong option.

- **126, 127**\
  The file or the command could not run, or does not exist.

- **128 + n**\
  Signal n ended it.

With `-c` and for lines of standard input it is the status of the last command.

## Limits

`Map` and the like need `new`, as the standard has it. The error says what to write.

A file and `-e` have JavaScript only, and no command lines. Write exec, run, or pipe there.

There is no umask, ulimit, or trap. Run those in sh, or start bsh from it. A script cannot catch SIGINT.

The commands of the shell cannot run in the background. In a pipeline, only `alias`, `export`, `history`, `jobs`, and `pwd` can be the first command. Any other gives an error, and nothing of the pipeline runs.

A redirection to or from a FIFO makes the shell itself wait until another program opens it.

The commands `bind` and `complete` of bash are not there, and neither is the key that opens the line in an editor. Tab completes no options and no arguments that only one command knows. Braces make no words, so `echo a{1,2}` prints a{1,2}, and ! brings back no line of the history: `!!` is the start of JavaScript, and the prompt asks for more.

`/etc/profile` and `~/.profile` are not read, because they are written for sh.

With `-i` and no terminal there is a prompt, and no editing.

Of ECMAScript, the parts for other languages and countries (ECMA-402), shared memory, and properties of whole strings in regular expressions are missing. There are no modules with names such as "fs", and no network functions: start programs for that. A script can use 1 GiB of memory.

## Files

- **`~/.bshrc`**, **`/etc/bshrc`**\
  Startup files.

- **`~/.bsh_history`**\
  The lines that you entered. Only you can read it. Each command is one line of the file, in which \\n is a line break, \\r is a carriage return, and \\\\ is a backslash.

- **`~/.inputrc`**, **`/etc/inputrc`**\
  Keys of the editor.

## Related

[psh(1)](psh.md), [bash(1)](bash.md)

[Manual page](../../userland/man/pages/man1/bsh.1) · [All commands](README.md)
