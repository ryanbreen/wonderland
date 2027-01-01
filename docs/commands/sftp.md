<!-- Written by `python3 scripts/command-pages.py` from userland/man/pages/man1/sftp.1. Do not edit it by hand. -->

# sftp

Copy and manage files on another computer.

Compared with **OpenSSH 10.0p1**, the version in Debian 13, in all of its [1 test case](../../userland/sftp/suite).

> [!NOTE]
> See [Limits](#limits) for what is missing or different.

> [!WARNING]
> This program has had no outside audit. It writes over files of the same name without a question. When a copy breaks off, a file that was there never gets shorter: it has the first part of the new one, and the rest of the old one behind that. An error says so. Copy all of the file again then. `-a` finds most such files, but it compares only some places. What another program adds to a longer file while a whole copy goes over it is lost with the old end.

**On this page:** [Examples](#examples) · [Usage](#usage) · [Options](#options) · [Commands](#commands) · [Exit status](#exit-status) · [Limits](#limits) · [Related](#related)

## Examples

Look around on a server, and fetch a file.

```sh
sftp una@web.example.com
sftp> ls -l photos
sftp> get "photos/a day at sea.jpg"
sftp> bye
```

Fetch one file or a folder, without a session.

```sh
sftp web.example.com:notes.txt
sftp -r web.example.com:photos backup
```

Send a report every night, and find out when that fails.

```sh
printf 'cd reports\nput today.csv\n' | sftp -b - web.example.com
```

Go on with a large file after the connection broke.

```sh
sftp -a web.example.com:disk.img
```

## Usage

```
sftp [-46AaCfNpqrv] [-B SIZE] [-b FILE] [-c CIPHER] [-D COMMAND]
[-F FILE] [-i FILE] [-J HOST] [-l LIMIT] [-o OPTION]
[-P PORT] [-R NUMBER] [-S PROGRAM] [-s NAME]
[-X NAME=VALUE] DESTINATION [TARGET]
```

sftp copies files to and from another computer over SSH, and lists, renames, and removes files there. It starts [ssh(1)](ssh.md), which reads its configuration, logs in, and asks for passwords and new host keys as it always does.

DESTINATION is \[USER@]HOST\[:PATH] or `sftp://[USER@]HOST[:PORT][/PATH]`. An IPv6 address stands in \[ ]. A PATH begins in the user's home folder, unless it begins with a slash. In an sftp:// address, that takes two slashes, and % with two digits stands for a byte.

- Without a PATH, sftp reads commands. At a terminal it shows a prompt for each one. There the keys of Emacs edit the line, the arrow keys and `^R` bring earlier lines of the session back, and Tab completes commands and the names of files, on the server or here, whichever the command takes. Each line that you paste runs at once, as if you had typed it, but a tab in it is a blank and completes nothing. What you paste after `^R` is text to look for, and only Enter runs the line that was found.
- With the PATH of a folder, it does the same, and begins there.
- With the PATH of a file, or a pattern for several, it copies them to TARGET or to the current folder, and ends.

## Options

- **`-b FILE`**\
  Read commands from FILE, or from standard input for `-`, and ask no questions. sftp ends when a command fails, unless a `-` is in front of it. An @ in front of a command keeps it from being shown.

- **`-r`**\
  Copy folders with all that is in them. Symbolic links in them are left out.

- **`-p`**\
  Keep times and rights. Without it, a file that is there keeps its own. A new file gets the rights of the source, less those that umask takes, and you can always write to one that comes here.

- **`-a`**\
  Go on with copies that broke off. Before that, sftp compares what is there with the source, also when both have the same size: the last 4 MiB, and 15 places of 4 KiB in front of that. If they differ, as after a copy over an older file that broke off, or where a write failed, it says so and copies all of the file. If they cannot be compared, as when you can only write to the file at the server, it says that, and copies all of the file too. A file that is longer than the source stays as it is, and that is an error. For the files of `/sys`, which have less in them than their size says, what is in them counts. The file also stays when the source cannot be read, when the server does not tell the size of an open file, and when one of the two files has another size right before the copy goes on than before they were compared. Copy all of the file without `-a` then, or try again. When the connection breaks again and again before a copy is past the end of the older file, each one begins anew. Remove the older file first then.

- **`-f`**\
  Have each copy on the disk before the next one begins. A server has to support that for copies that go there.

- **`-l LIMIT`**\
  Copy no faster than LIMIT kilobits a second.

- **`-q`**\
  Show no progress, and no messages of ssh.

- **`-N`**\
  Show progress and the messages of sftp with `-b` and `-q` too, whichever comes first. With `-q`, ssh stays silent all the same.

- **`-2`**\
  This changes nothing: SSH has only its second version now, and `-1` is an error.

- **`-P PORT`**\
  The port of the server.

- **`-i FILE`**\
  Log in with the private key in FILE.

- **`-J HOST`**\
  Go by way of HOST, or of several with commas between them.

- **`-o OPTION`**\
  An option of [ssh\_config(5)](ssh_config.5.md), such as `-oConnectTimeout=5`.

- **`-F FILE`**\
  Read FILE in place of the user's `ssh_config`.

- **`-c CIPHER`**\
  The cipher.

- **`-C`**\
  Compress what goes over the network.

- **`-4`**, **`-6`**\
  Use IPv4 only, or IPv6 only.

- **`-A`**\
  Lend the server the agent of [ssh-agent(1)](ssh-agent.md).

- **`-v`**\
  Say more of what ssh does. `-vv` and `-vvv` say still more.

- **`-B SIZE`**\
  Read and write SIZE bytes in one request, at most 524288, and never more than the server says that it takes. Without it, this is what the server says, up to 255 KiB, or else 32 KiB. A low `-l` makes it smaller.

- **`-R NUMBER`**\
  Have at most NUMBER requests on their way, up to 1024. Without it, there are 32 large ones or 128 small ones.

- **`-X NAME=VALUE`**\
  `buffer=SIZE` is the same as `-B`, and `nrequests=NUMBER` is the same as `-R`.

- **`-S PROGRAM`**\
  Run PROGRAM in place of ssh, with the same options.

- **`-s NAME`**\
  The subsystem to ask the server for, in place of sftp. A NAME with a slash is the path of a program there.

- **`-D COMMAND`**\
  Talk to a server that COMMAND starts on this computer, such as [sftp-server(8)](sftp-server.md), without a network.

- **`--help`**\
  Show a summary of the options.

- **`--version`**\
  Show the version.

## Commands

Blanks separate the words of a command. A word with blanks in it needs quotes, or a \\ in front of each. In the paths of chgrp, chmod, chown, get, ls, put, and rm, a \*, a ?, and \[ ] are a pattern, unless they are quoted. In ls, {a,b} means a and b too, and x{1} means x1. The other commands take braces as letters of the name. A # begins a comment. Remote paths begin in the folder that cd chose, and local ones in that of lcd.

- **`ls [-1afhlnrSt] [PATH]`**\
  List a folder, or the files that a pattern names. `-l` shows rights, owners, sizes, and times. `-n` shows the numbers of owners, `-h` short sizes, `-a` hidden files too, and `-1` one name on a line. `-t` sorts by time, `-S` by size, and `-f` not at all. `-r` turns the order around.

- **`get [-afpR] REMOTE [LOCAL]`**\
  Copy files here. When REMOTE is a pattern for several files, LOCAL has to be a folder. `-a`, `-f`, and `-p` mean the same as the options above, and `-R` and `-r` copy folders.

- **`put [-afpR] LOCAL [REMOTE]`**\
  Copy files there, in the same way.

- **`mget`**, **`mput`**\
  The same as get and put.

- **`reget`**, **`reput`**\
  The same as get `-a` and put `-a`. A reput of a file that is not there yet copies all of it.

- **`cd [PATH]`**, **`lcd [PATH]`**\
  Go to another folder there or here. Without PATH, that is the one where the session began, or your home folder.

- **`pwd`**, **`lpwd`**\
  Show the current folder there or here.

- **`mkdir PATH`**, **`lmkdir PATH`**, **`rmdir PATH`**\
  Make a folder there or here, or remove an empty one there.

- **`rm PATH`**\
  Remove files.

- **`rename OLD NEW`**\
  Give a file another name. Most servers replace a file that has it already.

- **`ln [-s] OLD NEW`**, **`symlink OLD NEW`**\
  Give a file a second name, or with `-s`, and with symlink, make a symbolic link.

- **`cp OLD NEW`**, **`copy OLD NEW`**\
  Copy a file at the server, if it supports that.

- **`chmod [-h] MODE PATH`**, **`chown [-h] NUMBER PATH`**, **`chgrp [-h] NUMBER PATH`**\
  Change the rights, in octal, or the owner or the group, by number. `-h` changes a symbolic link itself.

- **`df [-hi] [PATH]`**\
  Show the space of a file system. `-h` shows short sizes, and `-i` counts files.

- **`lls [PATH]`**, **`lumask MASK`**, **`![COMMAND]`**\
  Run ls here, set the rights that new files do not get here, and run COMMAND or a shell here.

- **`progress`**\
  Show progress, or stop it.

- **`version`**, **`help`**, **`?`**\
  Show the version of the protocol, or the list of commands.

- **`bye`**, **`exit`**, **`quit`**\
  End the session. The end of the input does the same.

`^C` ends the copy or the list that is going on, and what came of it stays. The session goes on. `^\` ends sftp, such as when a server answers no more.

## Exit status

0 when all went well. 1 when a file could not be copied, or with `-b` when a command failed. 255 when the server could not be reached or the connection broke, and for a wrong value of an option, but for `-l`. An unknown option and a wrong `-l` are 1. In a session without `-b`, a command that failed does not change the status.

## Limits

The file `.editrc` is not read, so the keys cannot be changed. A folder with more than about two million files is an error, so that a server without an end does not fill the memory. Tab leaves out a name that has a control character in it, such as a newline. ls shows a tab and a newline in a name as \\011 and \\012, so that each name stays on its line. `-a` cannot tell when a file differs only between the places that it compares, so when a copy over an older file broke off, copy all of it again without `-a`. It always finds the gap of a new file in which a write failed, if sftp or scp of this version made it. A put with `-a` fails where a link has the name of the target and leads to no file. When another program writes to a file while it is copied, and its size stays the same, the copy can have one part from before that and another from after it, with and without `-a`, as with the original. Copy a disk image while nothing uses it.

These differ from the original on purpose, because it can lose a file or a part of one:

- A put or a get of a file onto itself, as with a server on this computer, leaves it as it is, with what another program adds to its end in the meantime. The original leaves an empty file.
- When a copy breaks off, a file that was there keeps its length, with its old end behind the part that arrived, because it can be the source itself, or have something new from another program. The original cuts it.
- `-a`, reget, and reput compare what is there with the source first, and copy all of a file that differs. The original goes on at its end, which makes a file of two when an older one was there, and says nothing. It also goes on with a file at the server that cannot be read.
- A put of a file that another program makes shorter in the meantime is an error, and what arrived stays. The original says nothing.
- A file of a server that ends before the size that the server told is an error, and what arrived stays. The original says nothing. The files of `/sys` always have less in them than their size says, and are no error.

It differs from the original here too:

- A command with more paths than it takes is an error, and does nothing. The original ignores the rest: get and put write over the second path, and chmod, rm, mkdir, and cd act on the first. ls lists only its first path, as in the original.
- Tab shows the names in columns, and with ln, copy, rename, chmod, chown, and chgrp it completes each path of the server. After lls, it puts quotes where a shell needs them, some of which the original leaves out. A pattern in braces that fits nothing is left out. The original can wait forever then.
- A tab in a paste is a blank. So is one that you type before the prompt is there, or where TERM is dumb or has no value. The original completes a name then. On a terminal that does not mark a paste, sftp cannot tell, and a tab in one completes too.
- put refuses a pipe with a name at once. The original waits until someone writes to it.
- ls `-n` shows the numbers of owners. The original shows names when the server sends them.
- A copy that goes over a longer file, where the server cannot set the length of that file, is an error. The original does not look.
- Without `-p`, a folder that is there already keeps its rights, and a new one gets those of the source less umask, there as here. The original gives it the rights of the source in some cases, past umask, so that others could then get into a folder that was private.
- `-p` gives folders the exact rights too. The original leaves out those that umask takes, and changes no folder here that it can write to.
- A folder that a pattern has to go through and that cannot be read is an error, and what other folders have is copied all the same. The original shows it, and goes on as if nothing was missing.
- `-B` with more than the server takes is lowered to that. With a put, the original ends then, and leaves an empty file. `-B` above 524288 and `-R` above 1024 are errors. The original takes more for a get. A put has no more than 4 MiB on its way at once, whatever `-B` and `-R` say, so that `-a` finds what a failed write left.
- reput copies a file that is not there yet. The original fails.
- cd without a PATH goes to where the session began. `^C` ends a copy at once, where the original first waits for what is on its way.
- A server that names a file ../x, or with a slash in it, gets an error, and nothing is written.
- get `-r` x/.. and put `-r` x/.. copy what is in that folder into the target. The original writes into the folder above the target.
- Some errors have other words.

What [ssh(1)](ssh.md) lacks is missing here too.

## Related

[scp(1)](scp.md), [ssh(1)](ssh.md), [ssh\_config(5)](ssh_config.5.md), [sftp-server(8)](sftp-server.md), [sshd(8)](sshd.md)

The protocol is that of draft-ietf-secsh-filexfer-02.

[Manual page](../../userland/man/pages/man1/sftp.1) · [All commands](README.md)
