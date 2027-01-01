<!-- Written by `python3 scripts/command-pages.py` from userland/man/pages/man8/lsof.8. Do not edit it by hand. -->

# lsof

List open files and sockets by process.

Compared with **lsof 4.99.4**, the version in Debian 13, in 17 of its [18 test cases](../../userland/lsof/suite).

[Where it works](#where-it-works) says how the systems differ.

> [!NOTE]
> See [Limits](#limits) for what is missing or different.

**On this page:** [Examples](#examples) · [Usage](#usage) · [What to list](#what-to-list) · [What to show](#what-to-show) · [Columns](#columns) · [Exit status](#exit-status) · [Limits](#limits) · [Where it works](#where-it-works) · [Related](#related)

## Examples

List the programs that wait for TCP connections, without looking up names.

```sh
lsof -nP -iTCP -sTCP:LISTEN
```

Print the working directories of sshd.

```sh
lsof -a -c sshd -d cwd
```

Find deleted files that still take space, because a program has them open.

```sh
lsof +L1
```

Show who is at the other end of a pipe.

```sh
lsof -a -E -c cat -d 0-2
```

## Usage

```
lsof [OPTION]... [FILE]...
```

Inspect open descriptors and other process references. With nothing to look for, every file of every process and thread is listed. Otherwise a process or file that any one of the options names is listed, or with `-a` only what all of them name. A ^ before an item leaves it out, and that always wins. Options end at the first FILE.

A FILE matches the object even through another name, and its NAME is then the one that was given, with symbolic links followed. The directory where a file system is mounted, or its device, stands for all of the files on it. A UNIX domain socket matches by the file that it is bound to, and not by a name that another socket has had, or has in another directory. The original goes by the name alone.

## What to list

- **`-a`**\
  Require every given selection to match instead of any one of them.

- **`-p LIST`**, **`-u LIST`**, **`-g [LIST]`**\
  Select process IDs, accounts by name or number, or process groups. `-g` also adds the PGID column. A list without an item is an error. For `-u`, `-g`, and `-d` the original lists every process then.

- **`-c NAME`**, **`-c /PATTERN/[bix]`**\
  Select commands that start with NAME, or that match an extended regular expression: b makes it a basic one, and i ignores case.

- **`-d LIST`**\
  Select descriptors: numbers, ranges such as 0-2, fd for all numbers, or cwd, rtd, txt, mem, and DEL. A list of ones to leave out, such as ^mem, selects all others, so that with `-p` it takes `-a` to leave them out of the listing of that process.

- **`-i [4|6][PROTOCOL][@HOST][:PORT,...]`**\
  Select Internet sockets: IPv4 or IPv6, TCP or UDP, a host by name or address, with an IPv6 address in brackets, and ports by name, number, or range.

- **`-s TCP:STATE,...`**\
  List only TCP sockets in these states, such as LISTEN or ESTABLISHED.

- **`-U`**, **`-N`**\
  Select UNIX domain sockets, or files on NFS.

- **`+L COUNT`**\
  Select files with fewer links than COUNT: +L1 finds deleted files that are still open. It also adds the NLINK column, as +L alone does.

- **`+d DIR`**, **`+D DIR`**\
  Select a directory with its entries, or with everything below it. `-x` f crosses into other file systems, `-x` l follows symbolic links, and `-x` does both.

- **`-K`**, **`-K i`**\
  Select processes with threads and list the threads too, or never list threads.

- **`-f`**, **`+f`**\
  Take each FILE as a plain file, even where a file system is mounted, or refuse one that is not a file system. Follow it with another option or with `--`.

- **`-e DIR`**, **`+e DIR`**\
  Never ask for the attributes of a file on the file system that is mounted on DIR, which may not answer, nor of anything else below DIR. DIR has to be its mount point as [mount(8)](mount.md) lists it. That holds for a FILE that a symbolic link leads there, and for the same file system where it is mounted again, as in a container. Such a file has a TYPE that starts with UNKN, no size, inode, or access mode, and the option after its NAME. It cannot be searched for, neither by itself nor in a directory. May be given for several file systems.

- **`-b`**\
  Do not wait for a file server. Files on a network or FUSE file system are listed as with `-e`, with (`-b`) after the NAME, and so are open files on a mount that neither the process nor lsof sees. A FILE, and the directory of +d or +D, is an error whatever it is on. Local file systems are still asked about open files.

- **`-S [SECONDS]`**\
  Wait at most this long for a network or FUSE file system to say what a file is, at least 2 seconds and 15 without `-S`. One that does not answer is named in a warning and not asked again. Its files are listed as with `-e`, with (`-S`) after the NAME.

- **`-O`**\
  Wait for a file system for as long as it takes.

## What to show

- **`-E`**, **`+E`**\
  After the NAME of a pipe, a socket whose other end is on this host, a pseudoterminal, a message queue, or an eventfd, show who else has it open: for each descriptor the process ID, the command, and the number with its access mode, as in 4021,cat,0r. A UNIX domain socket also shows the inode of its peer after ->`INO=`. Each instance of devpts, such as that of a container, has terminals of its own. +E lists the files at the other ends too, even with `-a`.

- **`-t`**\
  Print only distinct process IDs.

- **`-F [LETTERS]`**\
  Print fields for a program to read, each on a line that starts with its letter. 0 ends a field with a null instead. `-F` ? lists the letters.

- **`-n`**, **`-P`**, **`-l`**\
  Keep addresses, ports, or accounts numeric.

- **`-R`**\
  Add the PPID column.

- **`-s`**, **`-o`**, **`-o DIGITS`**\
  Show only sizes or only offsets, or show offsets of up to DIGITS digits in decimal, where 0 means all of them. Longer ones are in hexadecimal.

- **`-H`**\
  Show sizes with a unit, such as 12.5K. The fields of `-F` stay in bytes.

- **`+fg`**, **`+fG`**\
  Add the FILE-FLAG column, with the flags that open(2) or fcntl(2) gave the descriptor. g names them: W and RW for the access, AP (append), ND (do not wait), SYN (`O_SYNC` and `O_DSYNC`), ASYN, DIR (`O_DIRECT`), DTY (directory), NFLK (follow no link), NATM (keep the access time), CX (close on exec), PATH, and TMPF. Others are one hexadecimal number. G shows them all as such a number. `-fg` and `-fG` leave the column out again.

- **`+m`**\
  Print only a line for each mounted file system: its directory, and its device number in hexadecimal.

- **`-T [qs]`**\
  Show the queues of a socket (q), its state (s), both, or neither.

- **`+c WIDTH`**\
  Show up to WIDTH characters of the command, at least 7, instead of 9. 0 shows all.

- **`-r`**, **`+r [SECONDS][cCOUNT][mFORMAT]`**\
  List again every 15 or SECONDS seconds, COUNT times or until interrupted, with a line of equals signs or a strftime(3) FORMAT after each listing. +r stops once nothing is listed.

- **`-V`**, **`-Q`**\
  Say what was not found, or do not fail because of it. With `-Q` nothing is said of a FILE that does not exist either.

- **`-w`**, **`+w`**\
  Leave out warnings, or show them, as is the default.

- **`-X`**\
  Do not read the tables of Internet sockets.

## Columns

After its number a descriptor has r, w, or u for reading, writing, or both, and then a lock: R or W for a whole file, and r or w for a part. A lock counts for each row that the process has for the file, so a mapped one can be mem-W. DEVICE of an Internet socket is its inode, and of a UNIX domain socket the kernel's address.

## Exit status

0 if everything asked for was found, and 1 if not or after an error. A process, user, command, or file name that selects nothing was not found. Descriptors that nothing has open do not count, as in other versions.

## Limits

A name server has two seconds for each address, and ten in a minute for all of them. The other addresses are shown as numbers. `-n` asks for no names, and is faster. `-t` and a `-F` without the letter n show none, and ask for none. Whoever has an address chooses its name. One that has other characters than letters, digits, hyphens, underscores, and dots, or that is itself an address, is not shown.

The working directory, the root, or the program of a process can be on a file system that another one covers, or that was detached, as umount `-l` does. lsof knows it by the number of its mount then. A server that keeps that back too has up to 2 seconds for each of these files, and with `-O` as long as it takes. Where there can be such a server, a child process does the work, so that lsof itself ends when a question to a FUSE server stays without an answer. The child ends with that server.

Where the kernel does not tell the file that a UNIX domain socket is bound to, as on an older Breenix, a name finds every server that was bound to it.

The letters c, f, and n of `-f` and +f, for addresses and counts in the kernel that it does not tell, are refused. So are +M, as the port mapper is never asked, and a file after +m, as the system gives the device numbers. A descriptor of `O_PATH` has no access mode. With `-r` and a count every listing is printed. A name that a UNIX domain socket is bound to is shown whole, spaces included, and a byte outside ASCII as it is.

## Where it works

On macOS and FreeBSD the addresses of a socket are known for IPv4 only, and `-e` is refused. FILE-FLAG has the access alone there, and +m prints nothing. A file that was replaced since a process opened it is not taken for the new one of its path, and one that cannot be checked, as with the programs of other users, has no device or inode. There `-E` shows the other ends of IPv4 sockets, and on FreeBSD those of pipes. On an older Breenix it does not show those of UNIX domain sockets.

## Related

[fuser(1)](fuser.md), [ps(1)](ps.md), [ss(8)](ss.md)

[Manual page](../../userland/man/pages/man8/lsof.8) · [All commands](README.md)
