<!-- Written by `python3 scripts/command-pages.py` from userland/man/pages/man1/bsh.1. Do not edit it by hand. -->

# bsh

A shell whose language is JavaScript.

A command of our own, with no original. It has [93 test cases](../../userland/bsh/suite).

> [!NOTE]
> See [Limits](#limits) for what is missing or different.

**On this page:** [Examples](#examples) · [Usage](#usage) · [Options](#options) · [Command lines](#command-lines) · [Values on command lines](#values-on-command-lines) · [Command lines for sh](#command-lines-for-sh) · [Programs](#programs) · [Files and directories](#files-and-directories) · [Values and the session](#values-and-the-session) · [Traps](#traps) · [The prompt](#the-prompt) · [Completion](#completion) · [Jobs](#jobs) · [Aliases](#aliases) · [Startup files](#startup-files) · [Errors](#errors) · [Exit status](#exit-status) · [Limits](#limits) · [Files](#files) · [Related](#related)

## Examples

See the three largest files of a directory, as values.

```
const files = exec("du", "-a", "/var/log").stdout.trim().split("\n");
const rows = files.map(line => line.split("\t"));
rows.sort((a, b) => b[0] - a[0]).slice(0, 3)
```

Run three programs at the same time, and wait for all.

```
const make = name => exec("make", name);
const done = await Promise.all(["a", "b", "c"].map(make));
print(done.map(result => result.exitCode));
```

Use values of JavaScript in commands.

```
const old = glob("*.log").filter(name => name < "2026");
const pkg = JSON.parse(readFile("package.json"))
ls -l $old
tar -cf ${pkg.name}-${pkg.version}.tar $old && rm $old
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

Work in a directory of its own, and remove it however the script ends.

```
const place = exec("mktemp", "-d").stdout.trim();
trap("EXIT", () => run("rm", "-r", place));
run("tar", "-xf", args[0], "-C", place);
```

Keep a copy, and look at the difference after an edit.

```sh
cp config.json{,.bak}
vi config.json
diff config.json{.bak,}
```

Define an alias, a variable, a function, a rule for Tab, and a key in `~/.bshrc`.

```
alias("ls", "ls -F --color=auto");
env("EDITOR", "vi");
function today() { return exec("date").stdout.trim(); }
complete("ssh", ["alpha.example.com", "beta.example.com"]);
bind('"\\C-g": "git status\\C-m"');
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
  A variable of the environment, and the status of the last command, also in a line that goes to sh. The value stays one word, also if it has blanks.

- **`*`**, **`?`**, **`[...]`**, **`~`**\
  Names of files, and the home directory of you or, with a name after it, of someone else. \~+ is the directory here, \~- the one before, and \~1 a directory of `pushd`.

- **`{a,b}`**, **`{1..5}`**, **`{a..e..2}`**\
  One word for each part, as in [bash(1)](bash.md): `cp notes.txt{,.bak}` or `mkdir -p src/{lib,bin}`. A `$NAME` right before a brace ends there. Braces that would make more than 1048576 words stay as they are. Those in a line that goes to sh are for that shell.

- **`|`**, **`&&`**, **`||`**, **`;`**, **`&`**\
  Pipelines, lists, and commands in the background.

- **`<`**, **`>`**, **`>>`**, **`2>`**, **`2>&1`**, **`&>`**\
  Redirections. A number before the sign is the descriptor.

`$name` and `${name}` give the variable of JavaScript with that name, or that of the environment if there is none. [Values on command lines](#values-on-command-lines) below says what each value gives.

A line with more of the language of sh, such as `$(date)` or a `NAME=value` before a command, as in `n=7 env`, goes to another shell as it is, and changes nothing in bsh. That shell is [bash(1)](bash.md) if it is in `PATH`, and `/bin/sh` only if not. This page calls it sh. bash can read all that it knows there, such as arrays, `$'...'`, `${NAME:0:2}`, `[[`, and `<<<`. It reads no startup file, except the one that `BASH_ENV` names, as for a script. A line with `$(...)`, \`...\`, or `${...}` stays here if one of its commands is one of the shell that can change it, as in `cd "$(git rev-parse --show-toplevel)"` and `export NOW=$(date)`. Then sh gives only the text of these parts. Without quotes it is taken apart at blanks, except in a value for `export`, and it is no pattern. A part that gives a variable a value, as `${NAME:=text}` does, is an error in such a line, because each part has an sh of its own, and the rest of the line would not see the value. If a line for sh is not finished, as with a here-document (`<<`), an open quote, or a `for` without its `done`, the next lines belong to it, and all of it goes to sh as one text. Nothing runs if its end never comes. The line that ends a here-document has nothing else in it, not even a blank at its end. A line that starts with // is a comment, also if it goes on with a command.

`for`, `while`, `if`, and the like are JavaScript if that can read them, or if ( follows and the line does not end in `do` or `then`. All others go to sh, also in one line, and so does `for ((i = 0; i < 3; i++))`. A line that starts with `function` is JavaScript too. If it was meant for sh, it gives an error, and nothing of it runs, also if it has several lines.

A line that starts with ( or { goes to sh if JavaScript cannot read it, sh can, and its first word is a command, as in `(cd src && ls)` or `{ date; who; } > log`. In parentheses this is so too if JavaScript can read the line, but could do nothing with it, because it has no variable of the name of the command, or would divide or subtract from a function of the shell, as in `(cd /tmp && ls)`. `(head / 2) * 3` is JavaScript once `head` is a variable, and so is a line with an arrow (=>). A command in a second pair of parentheses at the start, as in ((, is JavaScript if that can read it. The line `[[ -f notes ]] && cat notes` does so too, and so does one with ! before a command, as in `! grep -q x notes && echo none`, if JavaScript cannot read it, and so do lines that start with `$(...)`, with an array, or with `.` and a file, such as `$(echo ls) -d /`, `a=(1 2); echo ${a[1]}`, and `. ./settings`. What that file sets is gone after the line. `eval '. ./settings'` keeps it.

The commands of the shell are `alias`, `bg`, `bind`, `cd`, `command`, `compgen`, `complete`, `compopt`, `dirs`, `disown`, `eval`, `exit`, `export`, `fg`, `history`, `jobs`, `kill`, `logout`, `popd`, `pushd`, `pwd`, `read`, `set`, `source`, `trap`, `type`, `ulimit`, `umask`, `unalias`, `unset`, and `wait`. They refuse options that they do not have. If you give one of these names a value in JavaScript, a line that JavaScript can read, such as `type` alone, is about that value. These commands have more to them:

- **`bind`**, **`complete`**, **`compgen`**, **`compopt`**\
  Change the keys, and the words that Tab makes. [Completion](#completion) below says how.

- **`command name [argument]...`**\
  Run a command, and no alias, as `\name` does.

- **`command -v name...`**, **`command -V name...`**\
  Say what a name stands for: the path of a program, the command that defines an alias, or the name itself for a command of the shell and a function. With `-V`, say it in words.

- **`dirs [-clpv] [+n] [-n]`**, **`pushd [-n] [directory | +n | -n]`**, **`popd [-n] [+n | -n]`**\
  Show the directories that `pushd` keeps, go to one and keep this one, and go back. `dirs -v` numbers them, `-p` writes each on a line, `-l` writes the home directory in full, and `-c` forgets them. A number counts from the start with +, and from the end with `-`. With it, pushd turns the list until that directory is the first, and popd takes that one away. Without anything, pushd changes places with the one before. `-n` changes only the list.

- **`disown [-ahr] [job | process]...`**\
  Forget the newest job, those named, all with `-a`, or all that run with `-r`. They go on. `-h` changes nothing, because bsh sends no job a signal when it ends.

- **`eval text...`**\
  Run a text as a line. If it has several lines, each is a command, and comments between them count for nothing. If the text is for sh, or starts with NAME=, all of it runs there, and bsh takes over the variables that it sets and the directory that it goes to, so that `eval "$(ssh-agent -s)"` works. A text that ends sh with `exit` changes nothing.

- **`read [-rs] [-d end] [-n | -N count] [-p text] [-t seconds] [name]...`**\
  Read a line from standard input into variables of the environment: a word into each, and what is left into the last. Without a name, all of it goes to `REPLY`. A name that is a variable of JavaScript gets its words there, as text. `-r` keeps backslashes, `-s` shows nothing of what is typed, `-d` ends at another character, `-n` and `-N` after so many characters, `-p` asks with a text, and `-t` gives up after a time, with the status 142. The status is 1 at the end of the input. The variable `IFS` says where words end.

- **`set`**, **`set -o`**, **`set -o name`**, **`set +o name`**\
  Show the variables of the environment, or the settings, or turn one on or off: `emacs` and `vi` for the keys, `noglob` (`-f`) to leave patterns as they are, also in a line that goes to sh, and `xtrace` (`-x`) to show each command before it runs, with ? for each control character but a tab or a newline. The trace of a line that sh runs is that shell's own, and can have such characters as they are.

- **`type [-afptP] name...`**\
  Say what a name is. `-a` shows all that it could be, `-t` only the kind, `-p` only a path, and `-P` the path of the program also if something else has the name. `-f` leaves functions out.

- **`history -c`**, **`history number`**\
  Empty the history, or show the newest lines.

- **`jobs -l`**, **`jobs -p`**, **`jobs %1`**\
  Show the jobs with their process IDs, only the ID that names the group of each, or one job.

- **`kill -s signal`**, **`kill -n number`**, **`kill -signal`**\
  Choose the signal for a job. Without a job in the line, [kill(1)](kill.md) runs, with all of its options.

- **`umask -p`**, **`umask -S`**, **`umask mode`**\
  Show the mask of new files as a command, or as what it allows, such as `u=rwx,g=rx,o=rx`, or set it. `umask -S` with a mode sets the mask and shows it. A mode is octal, or symbolic as for [chmod(1)](chmod.md).

- **`ulimit -a`**, **`ulimit [-HS] [-letter] [limit]`**\
  Show or set the limits of the shell and of what it starts. `-a` shows all of them, each with its letter and its unit. `-S` and `-H` choose the soft and the hard limit. A new limit is for both without one of them. A limit is a number, unlimited, soft, or hard. Without a letter it is `-f`, the size of files.

- **`trap action signal...`**, **`trap - signal...`**, **`trap -p`**, **`trap -l`**\
  Run a command line when a signal comes, let the signal do its usual again, show the traps, and list the signals. [Traps](#traps) says more.

## Values on command lines

After `const pkg = { name: "bsh", files: ["a b", "c"] }, n = 3`, the line `echo $n ${pkg.name}` writes 3 and bsh, and `ls ${pkg.files}` gets the two names of files.

A variable of JavaScript is one that a line, a script, or a startup file made, or `args`. It comes before one of the environment with the same name, and commands such as `export` change only the latter. What the language and the shell have themselves, such as `Map` and `history`, is none for `$name`.

`${...}` is an expression of JavaScript if it starts with a name that JavaScript knows and then has a dot, ?., \[, (, or a blank, as in `${args[0]}`, `${Math.max(1,2)}`, and `${n + 1}`. It can start with `await`, `new`, or `typeof` too. An operator of sh right after the name stays one of sh, as in `${file%.txt}`, `${file/a/b}`, `${n:-none}`, `${n+1}`, and `$((n * 2))`. These get the value of the variable, and sh does with the result what it always does: without quotes it is taken apart at blanks, and can be a pattern.

- **Text, a number, true, or false**\
  One word, whatever is in it. An empty text is an empty word.

- **An array**\
  One word for each element, and none if it is empty. In double quotes, or as a part of a word, as in `--only=$list`, it is one text, with a blank between two elements. The elements cannot be arrays.

- **An object**\
  Its text, if it has one, as a Date does.

- **undefined, null, a function, a promise, bytes, or an object without a text**\
  An error, and nothing more of the line runs. The same is true if the expression throws.

A value is data. No blank, quote, sign, or `$(...)` in it means anything, and no \* or \~ is a pattern or a directory. Single quotes and a backslash keep the \$ as it is. A value can be the first word, and is then the name of a program or of a command of the shell. An array there has the arguments too.

A line for sh gets its values in the same way, also in a here-document whose mark has no quotes. They are in variables of that sh, whose names start with `_bsh`, and the programs that the line starts do not get them. That sh reads them from a pipe, with `/bin/cat`, so [ps(1)](ps.md) does not show them. Only a program that gets one as an argument knows it, and shows it there, as in `sh -c 'echo $1' sh $n`. To give a variable to programs, use `env` or `export`. Where sh would compute a value, as in `$((...))`, in `${name:$n}`, in an index, for `let`, in a line with `declare -i`, and next to `-eq` and the like in \[\[, it has to be a whole number, because sh would run a command that it finds there. This is so for the variable itself too if an operator follows, as in \[\[ `${size%K}` `-gt` 9 ]]. Where sh takes a value for the name of a variable, as in `${!name}`, `unset $name`, and `[[ -v $name ]]`, it cannot have a \[, (, \$, or \`.

All values of a line for sh are taken before it starts. So an expression that calls a function, waits, or changes a variable can be only in the first command of the line, and not in the body of a loop or after &&, where it is an error. If a line has no more of sh than parts such as `$(date)`, the shell runs its commands itself, one after the other, and each expression has its turn, as in `test -f f && echo $(date) ${readFile("f")}`.

A name that the line for sh gives a value itself, as `for f in *; do echo $f; done`, `f=1`, `read f`, and `${f:=a}` do, is a variable of sh in all of that line, which sh takes apart at blanks without quotes. It starts with the text, the number, or the array that JavaScript has, and JavaScript does not see it change. If that is a value that sh cannot have there, such as an object, or a text that is no number where sh computes the variable, the line is an error, and needs another name. An argument such as `f=1` in `echo f=1` gives nothing a value, and neither does `f=1` before a command. If the environment has a variable of a name that an operator of sh or such a line uses, the programs of that line get the value of JavaScript.

In exec\`...\`, run\`...\`, and `pipe`, `$name` is only the environment, because `${name}` has its meaning in JavaScript there.

## Command lines for sh

With `-c`, which is how [sshd(8)](sshd.md) and [su(1)](su.md) run a command, bsh keeps to what callers expect of a shell. It runs a plain command itself. The line goes to sh, which is bash here too if that is in `PATH`, unchanged, if it has any of these outside of quotes: a semicolon, a newline, &, |, \<, >, a parenthesis, \$, a backquote, \*, ?, or \[. It also goes there if it starts with #, \~, or NAME=, has a \$ or a backquote in double quotes, has braces that bsh would make words of, or has a command of sh itself as its first word, such as `exec`, `cd`, or `umask`.

Two kinds of line are JavaScript although they have parentheses: a call that starts the line, such as print(1) or `print()`, and the argument of `exit`.

## Programs

In JavaScript, a program gets its words as they are. No text of a value is ever taken apart, so a name with blanks, quotes, or a \$ is safe.

- **`exec(program, argument..., options)`**\
  Start a program, and take its output. The result is a promise, which gives an object with `exitCode`, `stdout`, `stderr`, and `pid`, and `signal` if one ended the program. An array stands for its elements.

  You need no `await` to use the result: `exec("date").stdout` waits for the program and gives its output. Without a use of the result the program runs on beside the script, except that a line that is only a call of exec waits for it. A script waits for its programs before it ends, unless an error or `exit` ends it. Then those that still run get TERM. One in the background goes on.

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

`import` and `import()` load modules by a name that starts with ./, ../, or /, from the place of the script that asks. At the prompt, with `-e`, on standard input, and in a file for source, the names that the statement `import` brings are constants with the values that the module has at that time, and `export` is a syntax error.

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

- **`umask(mode)`**\
  Set the mask of new files with a mode as for the command, or with a number, such as 0o27. Without one, give it as text, such as "0022".

- **`ulimit(option, limit)`**\
  Set a limit, such as `ulimit("-n", 1024)`, with a number, Infinity, or a text. Without one, give the limit: a number, or Infinity.

- **`trap(signal, action)`**\
  Run a function, or a text as a command line, when a signal comes. [Traps](#traps) says more.

- **`complete(name, words, options)`**, **`compgen(argument...)`**, **`compopt(argument...)`**, **`bind(argument...)`**\
  The commands of these names, whose words are the arguments. [Completion](#completion) says more.

- **`jobs()`**, **`fg(job)`**, **`bg(job)`**\
  The jobs as objects, and one of them in front or in the background.

- **`history`**\
  `history.length`, `history.get(number)`, where `-1` is the newest, `history.entries()`, `history.search(text)`, newest first, and `history.clear()`, which empties the file too. A line does not see itself.

- **`args`**\
  The arguments of the script.

## Traps

A trap is what to do when a signal comes, or at the end of the shell, whose name is EXIT. Signals have their names in any case, with or without SIG, or their numbers.

A function gets the name of the signal, such as "SIGINT", and one for EXIT gets the exit status. A text is a line, as you would type it. An empty text ignores the signal, also in the programs that start later. A null as the action, or `-` for the command, takes the trap away. With only a signal, `trap()` gives its action, and without that an object with all of them.

A trap runs between two lines or commands, when the script waits for a program or a timer, and while you type. JavaScript that computes for long is not interrupted. A signal that comes while `wait` waits ends the wait, with 128 and the number of the signal, and the program goes on. For `exec`, `run`, and a command in front, the trap runs once the program is over. `$?` is the same after a trap as before.

While a trap runs, its own signal waits until it is over. A trap for CHLD runs when a program that the shell started ends or stops. The programs that end while that trap runs bring it no second time. If its function gives a promise, as `() => exec("make")` does, it runs until that settles. A program that it leaves in the background brings it again.

The trap for EXIT runs once: at the end, after `exit`, after an error, and if HUP, TERM, or `Ctrl-C` ends the shell. The status is then 128 and the number of that signal. The timers, the promises of exec, and the callbacks that the script left are gone by then. An `exit` in it changes the status, except that a signal still ends the shell as that signal. A trap for INT in a script lets it go on after `Ctrl-C`.

Nothing can catch KILL and STOP. ILL, BUS, FPE, and SEGV are refused, because they tell of an error in the shell, and at the prompt so are TSTP, TTIN, and TTOU, which it needs for jobs. A signal that a script was started to ignore, as [nohup(1)](nohup.md) does with HUP, stays ignored. There is no ERR, DEBUG, or RETURN, and no real-time signal, such as RTMIN, SIGRTMIN+1, or 34. bash takes all of these.

## The prompt

The prompt is `bsh` and the last name of the directory. A global variable `prompt` replaces it, with a text or with a function that gives one.

A line that is not finished goes on in the next one. `Ctrl-C` drops it. The value of a line is shown, unless it is undefined. A promise is waited for, and its result shown. If you paste lines and one is JavaScript with a wrong syntax, those after it do not run. After a command that fails they do, as in [bash(1)](bash.md). An iterator shows what it would give, and keeps it. You can declare a name again with `let`, `const`, or `class` in a later line.

The keys are those of Emacs that [bash(1)](bash.md) has under EDITING THE LINE, or those of vi, and `/etc/inputrc` and the file that `INPUTRC` names, or `~/.inputrc`, can change them. The most useful are:

- **Up, Down**\
  The lines before, and back to the one that you were typing.

- **`Ctrl-R`**\
  Search the lines before, while you type a part of one.

- **`Tab`**\
  Complete a command, a file, a `$variable`, a \~user, or a name of JavaScript, such as a property after a dot, or an argument by a rule of `complete`. If a Tab adds nothing, the next one shows what fits.

- **`Ctrl-A`, `Ctrl-E`, `Ctrl-W`, `Ctrl-U`, `Ctrl-K`, `Ctrl-Y`**\
  The start and the end of the line; delete a word, all before the cursor, and all after it; and put back what was deleted.

- **`Ctrl-D`**\
  End the shell, in an empty line.

The first line of a command can bring back lines of the history, as in [bash(1)](bash.md) under HISTORY EXPANSION: `!!` is the last line, `!make` the last that starts with make, `!12` and `!-2` are by number, `!$` is the last word of the last line, and `^old^new` changes the last line. The new line is shown before it runs. With `:p` at its end it is only shown. Single quotes and a backslash keep a ! as it is. In JavaScript a ! stays too: a line such as !done, or one with != in it, is a value if JavaScript can read all of it and `done` is one of its names. But !cd, and ! with the name of any other function that the shell itself gives JavaScript, brings back a line.

The newest 1000 lines are kept in `~/.bsh_history`. Each is added when you enter it, so two sessions do not lose each other's. If that name is there and is not a regular file, such as a link to `/dev/null`, no history is read or kept.

## Completion

`complete` makes a rule for the arguments of a command, and Tab then offers its words:

```
complete -W "start stop status" service
complete -d rmdir
```

The options, and those of `compgen`, which shows the words that fit, of `compopt`, which changes a rule, and of `bind`, which changes the keys, are those of [bash(1)](bash.md). `complete -p` shows the rules, and `complete -r` removes them. `-D` is for commands without a rule, `-E` for an empty line, and `-I` for the first word. An alias has the rule of its command, and the one of `-D` only if that has none.

`-F` takes the name of a JavaScript function of the session, as in `complete -F words2 cmd`. Only Tab looks for it, so a name that does not exist gives an error there, and not before. `complete -p` shows a rule with a function as `-F` and its name, or as `-F function` if it has none, which cannot be read back.

In JavaScript the words are an array, or a function that gives one or a promise of one:

```
complete("deploy", ["staging", "production"]);
complete("make", async () =>
  (await exec("make", "-qp")).stdout.match(/^\w+(?=:)/gm), ["nosort"]);
```

The function gets the name of the command, the word at the cursor and the word before it, both without their quotes, and an object with all of the `words`, the index `current` of this one, the `line`, the `point` of the cursor in it, and `key` and `type`. Tab offers the words that begin like the one at the cursor, and puts each into the line with the quotes that it needs to stay one word, unless the rule has the option `noquote`. The words of `-W` and `-C` go in as they are, as in bash, unless the rule has the option `filenames`. A `compopt` in the function changes the options for this time, and the result 124 has bsh look for the rule again, which the function can have made. An error is shown below the line. `Ctrl-C` ends a function that takes too long. null in place of the words removes the rule, and a name can be an array of names, or `"-D"`.

`bind -x` gives a key a command line. It finds the line in the variables `READLINE_LINE` and `READLINE_POINT`, and changes it if it sets them, in JavaScript with `env`.

## Jobs

Each command at the prompt is a job. `Ctrl-C` ends the one in front, and `Ctrl-Z` stops it. `fg` goes on with it, and `bg` does so in the background. Name a job by %1, by %+ for the newest, or by %text for how its command starts. The next prompt tells what became of one. If a job is stopped, `exit` says so, and works the second time.

When the terminal closes, as when a connection is cut, bsh ends, and the jobs in the background go on. In [bash(1)](bash.md) and [psh(1)](psh.md) they end too.

In scripts and in the lines of standard input, programs in the background are jobs too, and `jobs`, `wait`, and `kill` know them by the same names. No line tells of them there, and `fg` and `bg` need a prompt.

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

`-c` gives a line with a \$ to another shell, which knows no variable of JavaScript.

In a line for sh, what `eval`, `.`, and `source` do there is not seen before it runs. A variable that they set is still the one of JavaScript for `$name`, if there is one, and a value in the text for `eval` or `trap` is read by sh again. If the environment has a variable of the same name, and a text for `eval` has a command that would set it but does not run, the variable gets the value of JavaScript.

In a line for sh, a getter or a Proxy of your own runs before the line starts, also after &&: bsh does not see that reading a property calls a function.

The commands of the shell cannot run in the background. In a pipeline, only `alias`, `export`, `history`, `jobs`, `pwd`, and `type` can be the first command, and `bind`, `command`, `complete`, `compgen`, `compopt`, `dirs`, `set`, `trap`, `ulimit`, and `umask` if they only show something. Any other gives an error, and nothing of the pipeline runs, not even its `$(...)`. An argument of `bind`, `complete`, `dirs`, `set`, `trap`, `ulimit`, or `umask` that has a part such as `$(...)` gives an error there too, because bsh cannot know before what it says. If `$(...)` gives the name of a command there, it is that of a program.

A redirection of a command of the shell from or to a FIFO, such as `pwd > fifo`, makes the shell itself wait until another program opens it.

A file for the output of a program is emptied only if every redirection before it worked. The file that the option `stderr` names for a whole pipeline is an exception: the shell empties it first.

JavaScript comes first, also where nobody means it: `$(date)` alone is a call of a function, and an error, `n=7` gives the variable of JavaScript a value if there is one, and `! false` is a value, which sets no status.

`command` has no `-p`, and `read` has no `-a`, `-e`, `-i`, and `-u`. It does not read from a pipeline. While it waits, no timer runs. `Ctrl-C` does not end it while its input never makes it wait, as with `/dev/zero`. `set` has no other settings, such as `-e` and `-u`, and gives a script no arguments: those are in `args`. `complete` and `compgen` have no words of the kinds arrayvar, disabled, helptopic, setopt, and shopt, because bsh has no such things, and a rule has no function of sh. `exec` with a command gives an error of JavaScript.

If there is no bash, a line that starts with `[[` gives an error and does not run. Anything else that bash has beyond sh goes to `/bin/sh` then. There arrays, `${NAME/a/b}`, `${NAME:0:2}`, `${NAME^^}`, `<<<`, `<(...)`, and `for (( ))` can give an error, `$'...'` and `{1..3}` can give something else without one, and the > of a later `[[` can be a redirection. The bash of macOS is an old one, without `${NAME^^}`.

There is no key that opens the line in an editor, and no rule for Tab comes with bsh. A ! brings nothing back in the later lines of a command, or in several lines that you paste.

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
