<!-- Written by `python3 scripts/command-pages.py` from userland/man/pages/man1/fuser.1. Do not edit it by hand. -->

# fuser

Find processes using a file or socket.

Compared with **psmisc 23.7**, the version in Debian 13, in all of its [9 test cases](../../userland/fuser/suite).

## Examples

Show who has a file open.

```sh
fuser -v report
```

End all that use a mounted file system, and do nothing if it is not mounted.

```sh
fuser -Mkm -TERM /mnt/backup
```

Show who uses a TCP port.

```sh
fuser 8080/tcp
```

## Usage

```
fuser [-aIMsuvw] [-4|-6] [-k [-i] [-SIGNAL]] [-c|-m|-n SPACE] NAME...
fuser -l
```

Write the IDs of the processes that use each NAME to standard output. Names and access details go to standard error, so a pipe receives just the IDs. A file is shown by its full name, with symbolic links followed.

A program can be a link to a file that holds many commands, as `bu` does. Of the processes that run that file, only those of the command that NAME names are listed then, and get the signal of `-k`. The path of `bu` itself stands for all of them. The original lists them all for each link too.

Letters after an ID say how the process uses the file: `c`, its current directory; `e`, the program it runs; `f`, an open file, or `F` for one that is open to write, both with `-v` only; `m`, a mapped file or library; and `r`, its root directory.

## Options

- **`-a`**, **`--all`**\
  Show every NAME, those that nothing uses too. This conflicts with `-s`.

- **`-m`**, **`-c`**, **`--mount`**\
  Select every user of the file system that each later NAME is on. For a block device, that is the file system on it, also where another one is mounted over it. This conflicts with socket selection. A NAME before the option stays a single file.

- **`-M`**, **`--ismountpoint`**\
  Pass over every NAME that nothing is mounted on. With `-km` this keeps a file system that is not mounted from standing for the one below it. A mount that cannot be reached, because another one was mounted over a directory above it, does not count. For the original it does, and `-Mkm` signals the users of the file system that is there now.

- **`-n`**, **`--namespace file|tcp|udp`**\
  Choose files or a socket protocol. Supply a port and optionally a peer and peer port separated by commas. A /tcp or /udp suffix also selects the protocol, unless a file has that name. After `-n` file it does not: every NAME is a file then, so that `-k` with the name of a missing file signals nobody. The original takes it for a port there too.

- **`-4`**, **`--ipv4`**, **`-6`**, **`--ipv6`**\
  Look for ports only among IPv4 or only among IPv6 sockets.

- **`-k`**, **`--kill`**\
  Send KILL, or another signal, to matching processes. Check the selection first, especially with `-m`. Each process gets one signal, however many names it uses. A process of which it is not certain that it uses NAME is listed, but gets no signal. A message names it, and the exit status is 1. See [Notes](#notes).

- **`-SIGNAL`**\
  The signal that `-k` sends, by name or number, such as `-TERM`, `-SIGTERM`, or `-15`. It is a word of its own. A number that starts with 4 or 6 is read as the option of that name.

- **`-i`**, **`--interactive`**\
  With `-k`, ask before each process. Only an answer that starts with y or Y is yes; an empty one, one that starts with n or N, and the end of the input are no.

- **`-w`**\
  With `-k`, signal only processes that have the file open to write, and still have it so when the signal is sent.

- **`-l`**, **`--list-signals`**\
  List the names of the signals.

- **`-u`**, **`--user`**\
  Add the owner of each process in parentheses.

- **`-v`**, **`--verbose`**\
  Show owner, access, and command, one process a line. A mounted directory, or with `-m` a file system, has a line for its mount as well, with `kernel` in place of an ID.

- **`-s`**, **`--silent`**\
  Suppress the report.

- **`-I`**, **`--inode`**, **`-f`**\
  Accepted without effect: files are always compared by device and inode.

- **`-`**\
  Accepted without effect. The original's manual page says that it resets the options, but there too they stay as they are.

- **`-h`**, **`--help`**, **`-V`**, **`--version`**\
  Show the help or the version and exit.

## Notes

Words that no option or signal explains, and numbers that are no signals, are refused. The original ignores such numbers without `-k`.

A UNIX domain socket is known by the file that it is bound to, so a server whose socket was removed is not listed for the one that another server has bound to the same name since. The original goes by the name alone, and `-k` kills both there. The kernel tells the device and the inode number of the file, and `-k` signals a server if its name leads to that file too, as the server sees it. Where the kernel does not tell the file, as on Breenix, every server that was bound to the name is listed, and none gets a signal.

A working directory, a root, or a program that another file system was mounted over since has the name of what is there now. It is known by the number of its mount, which the kernel gives without a question to a FUSE server. Where the kernel does not give it, as on macOS and FreeBSD, or a server keeps the answer back, such a process is listed by the name alone and gets no signal.

The working directory of fuser itself can be covered in the same way. A NAME that is not absolute, such as `.`, then starts from the directory where fuser is, and `-m` and `-M` go by what is mounted there. The original goes by its path, and `-km .` signals the users of the file system that covers it.

A network or FUSE file system may not answer. fuser asks it nothing unless NAME is on it, and with `-m` NAME can be its mount point even then. For another NAME on it, the answer has 15 seconds to come. If none comes, `-m` takes NAME for a file of that server, and `-k` signals nobody for it, as it could be a link to somewhere else. fuser goes on after that, and names what did not answer.

On an overlay file system the original misses some open files under `-m`. This program lists them.

On macOS a process's memory-mapped files are not examined, apart from its executable, and the socket tables for `-n tcp` and `-n udp` are unavailable. FreeBSD has all of these. On both, a socket's addresses are known for IPv4 only.

macOS and FreeBSD give the path of a program or an open file. When another file has that path by now, the process is not listed for it. Where the file behind the path cannot be checked, as with the programs of other users, the process is not listed either.

A closed standard output, or a reader that has gone away while SIGPIPE is ignored, loses the process IDs but keeps the report and the exit status. Any other failure to write them, such as a full disk, is reported after the report and makes the exit status 1.

## Exit status

0 when a name is in use, 1 when none is or an error occurred. With `-k`, 1 also when no process was signaled.

## Related

[lsof(8)](lsof.md), [ps(1)](ps.md)

[Manual page](../../userland/man/pages/man1/fuser.1) · [All commands](README.md)
