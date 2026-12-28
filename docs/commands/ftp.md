<!-- Written by `python3 scripts/command-pages.py` from userland/man/pages/man1/ftp.1. Do not edit it by hand. -->

# ftp

Transfer files over FTP.

Compared with **GNU Inetutils 2.6**, the version in Debian 13, in all of its [22 test cases](../../userland/ftp/suite).

> [!NOTE]
> **What's missing:** Line editing, history, and completion at the prompt. [Differences](#differences) has more.
>
> **Limits:** A reply can have 64 KiB, and the list of names for a pattern 64 MiB.

## Usage

```
ftp [-46Adeginptv] [-N FILE] [--prompt[=TEXT]] [[USER@]HOST [PORT]]
```

Move files to and from an FTP server. Commands come from standard input, at a terminal after a prompt. With HOST, connect to it first, at PORT, which is a number or the name of a service, or else at port 21. With the name pftp, the command starts as with `-p`. FTP sends passwords and files in clear text. Use it only on a network you trust.

The exit status is 0 at the end of the session, whatever its commands did, 64 after a wrong option, and 1 when standard output or input fails.

## Options

- **`-4`**, **`--ipv4`**\
  Connect to IPv4 addresses only.

- **`-6`**, **`--ipv6`**\
  Connect to IPv6 addresses only.

- **`-A`**, **`--active`**\
  Let the server connect to this side for each transfer, as it does without an option.

- **`-d`**, **`--debug`**\
  Show each command for the server, without passwords.

- **`-e`**, **`--no-edit`**\
  Read plain lines, without editing or a history.

- **`-g`**, **`--no-glob`**\
  Take the names of files as they are, without patterns.

- **`-i`**, **`--no-prompt`**\
  Do not ask before each file of mget, mput, and mdelete.

- **`-n`**, **`--no-login`**\
  Do not log in after connecting. The user command does.

- **`-N FILE`**, **`--netrc=FILE`**\
  Read FILE. Otherwise the file is the one that the variable NETRC names, or `.netrc` in the home directory.

- **`--prompt[=TEXT]`**\
  Show a prompt, TEXT or "ftp> ", also when standard input is not a terminal.

- **`-p`**, **`--passive`**\
  Connect to the server for each transfer.

- **`-t`**, **`--trace`**\
  Set the debugging flag of each connection, so that the system can record its packets. Not every user can, and one message says so.

- **`-v`**, **`--verbose`**\
  Show all replies of the server, and the size and the speed of each transfer. This is on at a terminal.

- **`-?`**, **`--help`**; **`--usage`**; **`-V`**, **`--version`**\
  Show the options, show them in short, or show the version.

## Commands

A name can be cut short as long as only one command begins with it. Quotation marks hold a word with spaces together. A command that needs more words asks for them.

### Connections

- **`open HOST [PORT]`**\
  Connect. Without HOST, it is the last one.

- **`user NAME [PASSWORD[ACCOUNT]]`**\
  Log in.

- **`account [TEXT]`**\
  Send the name of an account, which some servers want.

- **`close`**, **`disconnect`**\
  End the connection and forget the macros.

- **`bye`**, **`quit`**, **`exit`**\
  End the connection and the program, as the end of the input does.

- **`ipv4`**, **`ipv6`**, **`ipany`**\
  Choose the kind of address for the next open.

- **`proxy COMMAND`**\
  Run a command with a second server. After proxy open, get and mget send files from the first server to the second, and put, mput, and append from the second to the first. The files go directly from one to the other, so the first server has to accept a PORT command with the address of the second one. "proxy ?" lists the commands.

### Transfers

- **`get REMOTE [LOCAL]`**\
  Bring a file here. recv is the same command. LOCAL can be `-` for standard output, and "|COMMAND" sends the file to a command.

- **`put LOCAL [REMOTE]`**\
  Take a file to the server. send is the same command. LOCAL can be `-` for standard input, and "|COMMAND" sends what a command prints.

- **`append LOCAL [REMOTE]`**\
  Add to the end of a file.

- **`reget REMOTE [LOCAL]`**\
  Go on with a get at the end of the local file.

- **`newer REMOTE [LOCAL]`**\
  Get a file only if it changed after the local one.

- **`restart OFFSET`**\
  Start the next get, put, or append at this byte of the file, which is there already. A get writes from there on. If the transfer is complete, the local file ends with the new bytes. Otherwise the old bytes that nothing replaced stay. An offset after the end of the local file is an error.

- **`mget NAMES`**, **`mput NAMES`**, **`mdelete NAMES`**\
  Get, put, or delete each file that the names and patterns stand for. A directory of the server stands for the files in it, and a pattern only for the names that it fits. mget does not tell capital letters from small ones there, because some servers do not, and mdelete does. \~ and \~NAME stand for a home on the server: ftp goes there and back to learn its path, and ends the connection if it cannot go back, before it gets or deletes a file. mget puts the files below the current directory, as if they had been named from the home. A question comes before each file, and n skips it. After the interrupt key, ftp asks whether to go on with the other files.

### Kinds of transfer

- **`ascii`**\
  Transfer lines of text, with the ends of lines that each side uses.

- **`binary`**, **`image`**\
  Transfer bytes as they are. ftp chooses this itself if the server says that it has bytes of eight bits.

- **`ebcdic`**, **`tenex`**\
  Ask the server for these types. The bytes stay as they come.

- **`type [NAME]`**\
  Show the type, or choose one.

- **`passive`**\
  Change who connects for a transfer.

- **`epsv4`**\
  Try EPSV or EPRT before PASV or PORT over IPv4 too. A server that has neither turns this off. Over IPv6 they always come first. LPSV and LPRT come last.

- **`sendport`**\
  Whether to tell the server a port. Otherwise the data comes to the port of the control connection.

- **`form`**, **`mode`**, **`struct`**\
  Only the usual ones exist: non-print, stream, and file.

### The files on the server

- **`cd DIRECTORY`**, **`cdup`**, **`pwd`**\
  Change the directory, go to the one above, or show it.

- **`ls [DIRECTORY [LOCAL]]`**\
  List files, as dir does. nlist lists only their names. The list can go to a file or a "|COMMAND".

- **`mdir DIRECTORIES LOCAL`**, **`mls DIRECTORIES LOCAL`**\
  Put the lists of several directories in one file.

- **`delete FILE`**, **`rename FROM TO`**, **`mkdir DIRECTORY`**, **`rmdir DIRECTORY`**\
  Change what is there.

- **`chmod MODE FILE`**, **`umask [MODE]`**, **`idle [SECONDS]`**\
  Set the mode of a file or of new files, or how long the server waits.

- **`modtime FILE`**, **`size FILE`**\
  Show the time of the last change in UTC, or the size.

- **`quote TEXT`**, **`site TEXT`**\
  Send a command as it is, or one that only this server has.

- **`rhelp [COMMAND]`**, **`rstatus [FILE]`**, **`system`**\
  Show the help, the state, or the kind of the server.

- **`reset`**\
  Read replies that are still to come.

### Names

- **`case`**\
  With mget and get, make a remote name of only capitals small.

- **`ntrans [FROM [TO]]`**\
  Replace each character of FROM in a name by the one at its place in TO, or take it away.

- **`nmap [IN OUT]`**\
  Change names. `$1` to `$9` in IN stand for parts of a name, and OUT puts them together. `$0` is the whole name, and \[A,B] is A, or B if A is empty.

- **`runique`**\
  Put .1, .2, and so on after each local name, so that no file is replaced.

- **`sunique`**\
  Let the server find a name that is free.

These change only names that you did not type for the other side.

### Macros

- **`macdef NAME`**\
  Take the lines until an empty one as a macro.

- **`$ NAME [WORDS]`**\
  Run a macro. `$1` to `$9` in its lines are the words, `$0` is the name, and `$i` repeats the macro for each word. A backslash takes away what the next character means. The first of two macros with one name counts. A command that is unknown, or that needs a connection when there is none, ends the macro.

### The program

- **`! [COMMAND]`**\
  Run a command with the shell in SHELL, or run the shell itself.

- **`lcd [DIRECTORY]`**, **`lpwd`**\
  Change the directory here, by default to the home directory, or show it.

- **`hash [SIZE]`**\
  Show # for each SIZE bytes. SIZE is 1024 or a number, which k, m, or g can follow.

- **`help [NAMES]`**, **`?`**\
  List the commands, or say what some do.

- **`status`**\
  Show what is on.

- **`bell`**, **`cr`**, **`debug [NUMBER]`**, **`glob`**, **`prompt`**, **`trace`**, **`verbose`**\
  Turn on or off the bell after a transfer, the removal of carriage returns from text, the commands on the screen, patterns, questions, the debugging flag of connections, or replies.

## The netrc file

The file has an entry for each server. Spaces, commas, or ends of lines separate its words, and quotation marks hold a word with spaces together.

- **`machine HOST`**, **`default`**\
  Begin an entry, for this host or for each one that has none before.

- **`login NAME`**, **`password TEXT`**, **`account TEXT`**\
  What to send to the server. A password or an account in a file that others can read is an error, and no login follows. The password of the user anonymous is no secret.

- **`macdef NAME`**\
  Begin a macro. The next lines are its text, and an empty line ends it. The macro init runs after the login.

A # in the place of one of these words begins a comment, which goes to the end of the line.

## Safety

With mget and mdelete the server chooses the names. ftp skips each one that the pattern does not stand for, and hidden files unless the pattern has the dot. If the server does not finish the list, ftp takes no name from it.

Some servers leave the directory out of the names. ftp puts it back only if it is certain which one it is: for a pattern such as `dir/*.txt` or dir/{a,b}, whose only directory has no wildcards, and for one name without a pattern, if the list has other names than that one. For `{old,new}/*.txt` it skips names without the directory. A word that ends with a slash, also one in braces, stands for a directory and never for a file of that name. If the only name is yours with other capital letters, mget takes yours, and mdelete deletes nothing, because the name can be that of a file in a directory.

mget writes only to regular files below the current directory. It refuses names that begin with / or have .. in them, symbolic links, also for a directory in the name, devices, and files with several hard links.

Only a word that you type for the local file can be `-` or a "|COMMAND". What a pattern finds here or on the server is a file, whatever its name is, and so is a name that ftp makes of the remote one, also with case, ntrans, nmap, or runique.

A data connection counts only if it comes from the server. In passive mode, and for a proxy transfer, only the port of the reply counts, and the address is that of the server.

The interrupt key stops a transfer or a wait for a connection, and the prompt comes back.

At a terminal, a command can be edited with the keys of readline(3), which `.inputrc` can change, unless TERM is not set or is dumb. The Up key brings earlier commands back, and Tab completes the name of a local file.

## Differences

The ftp of GNU Inetutils differs here:

- A refusal by the server (4xx) and the end of a connection show without `--verbose` too.
- ebcdic and "restart" before "get FILE `-`" work. There the first one gives an empty file, and the second one an error.
- With ascii, restart counts the bytes of the local file as the server does its own, and not with two bytes for the end of each line.
- "restart" before get leaves nothing of the old file after the new end if the transfer is complete. It counts for the next put or append also if the local file is not there. The original keeps the old bytes, and the offset for a later file.
- A name that a pattern finds here, or that comes from the remote one, is never a command, standard input, or standard output. There a name that begins with | runs, and `-` is one of the other two.
- mget and mdelete skip what the pattern does not stand for, and add the directory that some servers leave out of the names.
- size sets the type of the transfers first. There the answer can be the size as text after a list.
- `.netrc` can have comments. There the words after a # count, and so do those in the macros of another machine.
- There is no limit to the number of macros, which is 16 there.
- The interrupt key at the question for a password ends the login, and does not become a part of the password.
- exit is a command.
- Tab puts a backslash before a blank in a name, so that it stays one word. There the name falls apart. The answers to questions of ftp are plain lines here.

[Manual page](../../userland/man/pages/man1/ftp.1) · [All commands](README.md)
