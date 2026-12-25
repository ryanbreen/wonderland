<!-- Written by `python3 scripts/command-pages.py` from userland/man/pages/man1/lsfd.1. Do not edit it by hand. -->

# lsfd

List the files that processes have open or mapped.

Compared with **util-linux 2.41.5**, the version in Debian 13, in 20 of its [22 test cases](../../userland/lsfd/suite).

[Where it works](#where-it-works) says how the systems differ.

> [!NOTE]
> See [Limits](#limits) and [Differences](#differences) for what is missing or different.

**On this page:** [Examples](#examples) · [Usage](#usage) · [Options](#options) · [Filters](#filters) · [Columns](#columns) · [Exit status](#exit-status) · [Limits](#limits) · [Differences](#differences) · [Where it works](#where-it-works) · [Related](#related)

## Examples

What a process has open, and the files that are deleted but still take room:

```sh
lsfd -p 1
lsfd -Q 'DELETED and TYPE == "REG"' -o PID,COMMAND,SIZE,NAME
```

Who listens for TCP, and who is at the other end of a pipe:

```sh
lsfd -i -Q 'SOCK.LISTENING' -o COMMAND,PID,TCP.LADDR
lsfd -Q 'TYPE == "FIFO"' -o COMMAND,PID,FD,ENDPOINTS
```

Count the sockets of root's processes:

```sh
lsfd --summary -C 'sockets of root:STTYPE == "SOCK" and UID == 0'
```

## Usage

```
lsfd [-l] [-p PIDS] [-i[4|6]] [-Q EXPR] [-o LIST] [-J|-r] [-nu]
     [--hyperlink[=WHEN]] [--summary[=WHEN]] [-C NAME:EXPR]...
lsfd --debug-filter -Q EXPR
lsfd --dump-counters [-C NAME:EXPR]...
lsfd -H [-J|-r]
```

lsfd shows a row for each file descriptor of each process, and for what else ties a process to a file: its program, its working and root directories, its namespaces, and the files and shared memory that it has mapped.

Without rights over a process, lsfd shows what the system tells: a row for the process has the type ERROR, and its source is the call that failed and why. Run it as root to see every process.

## Options

- **`-l`**, **`--threads`**\
  List the files of each thread, and the kernel's own threads, and add the column TID.

- **`-p`**, **`--pid PIDS`**\
  List only these processes, with commas or blanks between them. One that is not there is left out silently.

- **`-i[4|6]`**, **`--inet[=4|6]`**\
  List only sockets of IPv4, of IPv6, or of both: TCP, UDP, UDP-Lite, raw, and ping sockets.

- **`-Q`**, **`--filter EXPR`**\
  List only the files that match an expression. A second `-Q` narrows the first. See [Filters](#filters).

- **`--debug-filter`**\
  Print the expression of `-Q` as JSON, and stop. Without `-Q` it does nothing.

- **`-o`**, **`--output LIST`**\
  Show these columns, with commas between them. With +*LIST*, show them after the usual ones.

- **`-J`**, **`--json`**\
  Print JSON.

- **`-r`**, **`--raw`**\
  Print the values without alignment, with a blank inside a value as \\x20.

- **`-n`**, **`--noheadings`**\
  Leave out the headings.

- **`-u`**, **`--notruncate`**\
  Never cut a value short. Without `-u`, a table for a terminal that is too narrow is cut.

- **`--hyperlink[=WHEN]`**\
  Make each path of a regular file or a directory in the columns NAME and KNAME a link that a terminal can open. *WHEN* is always, never, or auto. auto, also without *WHEN*, makes links only when the output is a terminal.

- **`--summary[=WHEN]`**\
  Print counters. *WHEN* is only, which prints nothing else and holds without *WHEN*; append, which prints them after the list; or never.

- **`-C`**, **`--counter NAME:EXPR`**\
  Count the files that match an expression in the summary, in place of the usual counters. `-C` can be given again, and does nothing without `--summary`. Files that `-Q` leaves out are not counted.

- **`--dump-counters`**\
  Print the counters with their expressions, in the form that `-C` takes, and stop.

- **`-H`**, **`--list-columns`**\
  List the columns with their types.

- **`-h`**, **`--help`**\
  Show a summary of the options, and exit.

- **`-V`**, **`--version`**\
  Show the version and exit.

## Filters

An expression compares columns with numbers, with strings in quotes, or with each other, whether the columns are shown or not. The comparisons are == or eq, != or ne, \<, \<=, >, and >=, or lt, le, gt, and ge, and =\~ and !\~ for an extended regular expression. Join them with and or &&, or or ||, not or !, and parentheses. A column of the type boolean is true or false, and needs no comparison. A row without a value in a column does not match a comparison of the column with a number.

## Columns

### Process

- **`COMMAND`**, **`PID`**, **`TID`**\
  The command name, the process ID, and the thread ID.

- **`USER`**, **`UID`**\
  The user of the process, as a name and as a number.

- **`KTHREAD`**\
  Whether this is a thread of the kernel.

### File

- **`ASSOC`**, **`FD`**\
  What the file is to the process. ASSOC is the number of a descriptor, exe, cwd, rtd for the root directory, mem for a mapped file, shm for shared memory, or cgroup, ipc, mnt, net, pid, pid4c, time, time4c, user, or uts for a namespace. FD is the number of a descriptor alone.

- **`MODE`**, **`XMODE`**\
  The access: r, w, and x for a mapping. XMODE adds D for a file that is deleted, l or L for a lock for reading or writing, and m for a descriptor that the process watches with epoll(7), or waits for in poll(2) or select(2). Without `-l` only the calls of its first thread count.

- **`FLAGS`**, **`POS`**, **`MNTID`**\
  The flags of open(2), the offset, and the mount of a descriptor.

- **`MAPLEN`**\
  The length of a mapping in pages.

- **`NAME`**, **`KNAME`**\
  KNAME is the name that the kernel gives. NAME is the path, or for an object without one, what is known of it: the addresses and the state of a socket, the clock and the times of a timerfd, the descriptors that an epoll descriptor watches, and the like.

- **`TYPE`**, **`STTYPE`**, **`AINODECLASS`**\
  STTYPE is REG, DIR, LNK, FIFO, SOCK, CHR, BLK, or UNKN. TYPE is the same, but names the protocol of a socket and the class of an anonymous inode, which is in AINODECLASS too.

- **`INODE`**, **`NLINK`**, **`SIZE`**, **`FUID`**, **`OWNER`**, **`DELETED`**\
  The inode number, the count of links, the size, the owner's ID and name, and whether no name is left.

- **`SOURCE`**, **`PARTITION`**, **`DEV`**, **`RDEV`**, **`MAJ:MIN`**, **`DEVTYPE`**\
  The file system or the device behind the file, the partition that holds it, its device number, the number of a device itself, and the two in one column. DEVTYPE is blk, char, or nodev.

- **`BLKDRV`**, **`CHRDRV`**, **`MISCDEV`**\
  The driver of a block or a character device, and the name of a misc device.

- **`ENDPOINTS`**\
  The other ends of a pipe, a Unix socket, a POSIX message queue, a pseudoterminal, or an eventfd that lsfd lists: process, command, descriptor, and access, one on a line.

### Sockets

- **`SOCK.PROTONAME`**, **`SOCK.TYPE`**, **`SOCK.STATE`**, **`SOCK.LISTENING`**\
  The protocol, the type, the state, and whether the socket listens.

- **`SOCK.SHUTDOWN`**, **`SOCK.NETNS`**\
  Which directions are open, as rw with a dash for one that is shut and ?? where it is not known, and the inode of the network namespace.

- **`INET.LADDR`**, **`INET.RADDR`**, **`INET6.LADDR`**, **`INET6.RADDR`**\
  The local and the remote address.

- **`TCP.LADDR`**, **`TCP.RADDR`**, **`TCP.LPORT`**, **`TCP.RPORT`**\
  The addresses with the ports, and the ports. UDP and UDPLITE have the same columns.

- **`RAW.PROTOCOL`**, **`PING.ID`**\
  The protocol number of a raw socket, and the ID of a ping socket.

- **`UNIX.PATH`**\
  The path of a Unix socket, with @ before an abstract one.

- **`NETLINK.PROTOCOL`**, **`NETLINK.LPORT`**, **`NETLINK.GROUPS`**\
  The protocol, the port ID, and the multicast groups of a netlink socket.

- **`PACKET.PROTOCOL`**, **`PACKET.IFACE`**\
  The Ethernet protocol and the interface of a packet socket.

- **`VSOCK.LADDR`**, **`VSOCK.RADDR`**, **`VSOCK.LCID`**, **`VSOCK.RCID`**, **`VSOCK.LPORT`**, **`VSOCK.RPORT`**\
  The addresses of a vsock(7) socket, and their context IDs and ports.

### Other descriptors

- **`EVENTFD.ID`**, **`EVENTPOLL.TFDS`**\
  The ID of an eventfd, and the descriptors that an epoll descriptor watches.

- **`TIMERFD.CLOCKID`**, **`TIMERFD.REMAINING`**, **`TIMERFD.INTERVAL`**\
  The clock of a timerfd, and its times in seconds.

- **`SIGNALFD.MASK`**\
  The signals that a signalfd takes.

- **`INOTIFY.INODES`**, **`INOTIFY.INODES.RAW`**\
  The inodes that are watched, each with its file system or its device number.

- **`PIDFD.PID`**, **`PIDFD.COMM`**, **`PIDFD.NSPID`**\
  The process of a pidfd, its command, and its IDs in the PID namespaces.

- **`BPF-MAP.ID`**, **`BPF-MAP.TYPE`**, **`BPF-MAP.TYPE.RAW`**\
  The ID and the type of a BPF map.

- **`BPF-PROG.ID`**, **`BPF-PROG.TYPE`**, **`BPF-PROG.TYPE.RAW`**, **`BPF-PROG.TAG`**\
  The ID, the type, and the tag of a BPF program.

- **`NS.NAME`**, **`NS.TYPE`**\
  The name and the type of a namespace.

- **`PTMX.TTY-INDEX`**, **`TUN.IFACE`**\
  The number of the terminal of a `/dev/ptmx`, and the interface of a `/dev/net/tun`.

## Exit status

0 on success, also when no file matches, and 1 on an error.

## Limits

The column BPF.NAME of util-linux is not supported, and NAME does not have the name of a BPF object. Of its options, --\_drop-privilege, which is for its own tests, is not supported.

A process can open and close files while lsfd reads them. The list is not a picture of one moment.

Only root sees the memory of other users' processes, and the state of descriptors in them. SOCK.SHUTDOWN and other details of sockets in another network namespace need the right to enter it.

To see what a process waits for in poll(2) or select(2), lsfd reads the process's memory, which may belong to a file system that does not answer. A helper process does this. After a second lsfd goes on without the m for that call, and after three such calls without it for the rest. The helper ends when the file system answers.

## Differences

These differ from util-linux on purpose:

- OWNER is the name of the owner. util-linux leaves it empty.
- INODE of a pidfd is its own. util-linux shows the first one's for each.
- PIDFD.COMM is the command of any process that is there. util-linux leaves it empty for one that `-p` leaves out.
- What is shown of a mapped file is true of that file. util-linux looks for its name in its own mount namespace, and so can show another file. Without the right to open the mapping, lsfd looks in the namespace of the process, and shows an error if the file is no longer there.
- With `-l`, XMODE has m also for a descriptor that another thread waits for in the table that the threads share.
- A signalfd that takes no signal has an empty mask. util-linux ends there with an error.
- A link is made only for a file or a directory that is still there, and what a URL cannot hold is written with a percent sign. util-linux also makes links of names that are no paths, and writes control characters as they are.
- With `-l`, what a thread shares with its process is listed once, also where kcmp(2) is not allowed. util-linux repeats it there.
- A newline in a command is \\x0a in ENDPOINTS. util-linux starts another line there, which can look like another end.
- The SOURCE of shared memory without a file is tmpfs for every user. util-linux shows a device number to a user without rights.
- The descriptors that lsfd itself was started with are in the list. util-linux closes them first.
- A wrong expression is reported in other words.
- In a terminal of about 60 columns or fewer, and with both NAME and KNAME, values are cut at other places.

## Where it works

A pipe on FreeBSD is open for reading and writing at both ends, so XMODE is rw. macOS and FreeBSD have no namespaces and none of the descriptors that only Linux has, and there lsfd leaves a column empty when the system does not tell its value, such as the owner of a pipe or a socket. On macOS lsfd does not list mapped files.

## Related

[lsof(8)](lsof.md), [lsns(8)](lsns.md), proc\_pid\_fd(5), proc\_pid\_fdinfo(5), scols-filter(5)

[Manual page](../../userland/man/pages/man1/lsfd.1) · [All commands](README.md)
