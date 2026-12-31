<!-- Written by `python3 scripts/command-pages.py` from userland/man/pages/man1/gpg-connect-agent.1. Do not edit it by hand. -->

# gpg-connect-agent

Send commands to the agent of gpg, and print its answers.

Compared with **GnuPG 2.4.7**, the version in Debian 13, in 22 of its [29 test cases](../../userland/gpg-connect-agent/suite).

> [!NOTE]
> **Limits:** These differ from the original on purpose:
>
> - Each /if and /while ends at its own /end, also with other blocks inside.
> - A program of /definqprog gets the words of the question as its arguments.
> - Remarks of a server are shown for HELP alone, and with `-v`.

**On this page:** [Examples](#examples) · [Usage](#usage) · [Options](#options) · [Environment](#environment) · [Files](#files) · [Exit status](#exit-status) · [Related](#related)

## Examples

Start the agent if none runs.

```sh
gpg-connect-agent /bye
```

See which keys the agent has, and whether it remembers their passphrases (a 1 in the seventh field).

```sh
gpg-connect-agent 'keyinfo --list' /bye
```

Forget all passphrases.

```sh
gpg-connect-agent reloadagent /bye
```

Print the process number of the agent alone.

```sh
gpg-connect-agent '/datafile -' 'getinfo pid' /bye
```

## Usage

```
gpg-connect-agent [option]... [command]...
gpg-connect-agent [option]... --exec program [word]...
```

gpg-connect-agent is a line to [gpg-agent(1)](gpg-agent.md), for scripts, for a look at what it does, and for a search for faults. It speaks to other servers with the same protocol as well. It starts the agent if none runs.

Each *command* is one line, so one with spaces needs quotes. When all are done, the lines of standard input follow, until its end or `/bye`. On a terminal it shows a prompt, and the lines that you typed before can be called back.

A line without a slash in front goes to the server. HELP there lists its commands, and HELP with the name of one explains it. Each answer ends with a line that begins with OK, or with ERR, a number, and the reason. Lines with D have data, lines with S tell what goes on, and INQUIRE is a question.

### Lines for this program

- **`/bye`**\
  End.

- **`/echo text`**\
  Print *text*.

- **`/subst`**, **`/nosubst`**\
  Replace variables in the lines that follow, or no longer.

- **`/let name value`**\
  Set a variable. It is replaced where `$name` or `${name}` stands. `$$` is a dollar sign.

- **`/showvar`**\
  Print all variables.

- **`/if text`**\
  Do the lines up to /end if *text* is true, yes, or a number other than 0.

- **`/while text`**\
  Do them again and again as long as it is.

- **`/end`**\
  End such a block. There can be blocks in blocks.

- **`/run file`**\
  Do the lines of *file*.

- **`/sleep`**\
  Wait for a second.

- **`/hex`**, **`/nohex`**\
  Print data as numbers with the text beside them, or not.

- **`/decode`**, **`/nodecode`**\
  Print data without its escapes, and without the D in front, or not.

- **`/datafile file`**\
  Write data to *file*, or for a hyphen to standard output, without its escapes. Then nothing else is written there, and a line with ERR goes to standard error. Without a name, everything is printed again.

- **`/definq name variable`**\
  Answer the question *name* of the server with a variable. An asterisk stands for every question.

- **`/definqfile name file`**\
  Answer it with the content of a file.

- **`/definqprog name program`**\
  Answer it with what a program prints. The shell runs it.

- **`/showdef`**, **`/cleardef`**\
  Print these answers, or forget them. A question without one is answered with nothing.

- **`/open variable file [mode]`**\
  Open a file, and set the variable to its number. The mode is r, w, a, or one of them with a plus sign.

- **`/close number`**, **`/showopen`**\
  Close it, or print the numbers of all open files.

- **`/sendfd file [mode]`**\
  Open a file, and pass it to the server.

- **`/serverpid`**\
  Ask for the process of the server, which \${get serverpid} then is.

- **`/history --clear`**\
  Forget the lines that were typed.

- **`/help`**\
  List these lines.

### Functions

With /subst, \${*function text*} is replaced too. In *text* there can be others.

- **`${get what}`**\
  cwd, homedir, bindir, libdir, libexecdir, sysconfdir, datadir, or serverpid.

- **`${unescape text}`**\
  Escapes such as \\t, \\x41, and \\101 replaced.

- **`${percent text}`**, **`${percent+ text}`**\
  Special characters as a percent sign with two digits. With the plus sign, a space becomes one.

- **`${unpercent text}`**, **`${unpercent+ text}`**\
  The way back.

- **`${errcode n}`**, **`${errsource n}`**, **`${errstring n}`**\
  The parts of the number behind ERR, and what it means.

- **`${+ a b...}`**\
  A sum. The other signs are `-`, \*, /, %, ! for not, | for or, and & for and.

## Options

- **`--homedir folder`**\
  The folder with the keys, in place of `~/.gnupg`.

- **`-S`**, **`--raw-socket file`**\
  Speak to the server at this socket.

- **`-T`**, **`--tcp-socket host:port`**\
  Speak to one at this port.

- **`-E`**, **`--exec`**\
  Start the *program*, and speak to it over a socket.

- **`--no-ext-connect`**\
  Speak to it over its standard input and output.

- **`--dirmngr`**, **`--keyboxd`**\
  Speak to these servers, which are in packages of others.

- **`--no-autostart`**\
  Start no server.

- **`--agent-program file`**, **`--dirmngr-program file`**, **`--keyboxd-program file`**\
  Start this one.

- **`--chuid user`**\
  Be this user first, which only root can.

- **`-r`**, **`--run file`**\
  Begin with the lines of a file.

- **`-s`**, **`--subst`**, **`--hex`**, **`--decode`**\
  The same as these lines at the start.

- **`--no-history`**\
  Write the lines that were typed to no file.

- **`-v`**, **`--verbose`**, **`-q`**, **`--quiet`**\
  Tell more, or less.

- **`--help`**, **`--version`**\
  Show a summary, or the version.

## Environment

- **`GNUPGHOME`**\
  The folder with the keys.

## Files

- **`~/.gnupg/.gpg-connect_history`**\
  The lines that were typed at a terminal. Only you can read it.

## Exit status

0 when the lines were done, also if the server answered some of them with ERR, and when `--no-autostart` finds no server, 1 when no server can be reached or a file cannot be read, 2 for a wrong option, and 130 after an interrupt.

## Related

[gpg-agent(1)](gpg-agent.md), [gpgconf(1)](gpgconf.md), [gpg(1)](gpg.md)

[Manual page](../../userland/man/pages/man1/gpg-connect-agent.1) · [All commands](README.md)
