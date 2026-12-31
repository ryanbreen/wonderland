<!-- Written by `python3 scripts/command-pages.py` from userland/man/pages/man1/strace.1. Do not edit it by hand. -->

# strace

Show the system calls and the signals of a program.

Compared with **strace 6.13**, the version in Debian 13, in 106 of its [114 test cases](../../userland/strace/suite).

**[Where it works](#where-it-works):** Linux: yes · macOS: no · FreeBSD: no · Breenix: yes

> [!NOTE]
> See [Limits](#limits) for what is missing or different.

**On this page:** [Examples](#examples) · [Usage](#usage) · [What to show](#what-to-show) · [Programs](#programs) · [How it looks](#how-it-looks) · [Counting](#counting) · [Changing calls](#changing-calls) · [Other options](#other-options) · [Exit status](#exit-status) · [Notes](#notes) · [Limits](#limits) · [Where it works](#where-it-works) · [Related](#related)

## Examples

See which files a program looks for, and which it does not find.

```sh
strace -f -e trace=%file nginx -t
```

Find out what a process that hangs is waiting for, and end with `Ctrl-C`.

```sh
strace -f -yy -p 4711
```

Keep the trace of a program and its children, with times, for later.

```sh
strace -f -tt -T -o trace.txt make
```

Count the calls of a program, by the time that they take.

```sh
strace -c -f -w sort big.txt
```

Show only what fails.

```sh
strace -Z ls /tmp
```

Show all that a program writes to its standard output.

```sh
strace -e trace=write -e write=1 -s 200 date
```

See how a program copes with a full disk, from its third write on.

```sh
strace -e inject=write:error=ENOSPC:when=3+ cp big.txt copy.txt
```

Find out which part of a program opens a file.

```sh
strace -k -P /etc/passwd id
```

## Usage

```
strace [OPTION]... PROGRAM [ARGUMENT]...
strace [OPTION]... -p PID...
```

Run a program, or follow one that runs already, and write a line for each system call that it makes, with its arguments and its result, and for each signal that it gets. This tells which files a program looks for, what it sends, what it waits for, and which call fails and why. It takes no source and no debugging information.

Lines go to standard error, or to a file with `-o`. A line has the name of the call, its arguments in parentheses, an equals sign, and the result. A call that fails has `-1`, the name of the error, and what it means. Flags and constants have the names that C programs use, a string is in quotation marks and is cut after 32 characters, and a structure is in braces, with ... for the fields that `-v` adds. What the kernel fills in is shown as it is after the call.

A signal is a line between --- marks, with what the kernel says about it, and the end of a program a line between +++ marks. With several programs or threads, each line starts with the process ID. When another one has something to show before a call ends, its line ends with \<unfinished ...>, and a line with \<... NAME resumed> has the rest.

Tracing makes a program slower, because it stops twice at every call. `--seccomp-bpf` avoids that for the calls that are not shown.

## What to show

- **`-e trace=SET`**, **`--trace=SET`**, **`-e SET`**\
  Show only the calls of SET, a list with commas. ! before it means all calls but those. An item is the name of a call, its number, a class, or /EXPRESSION, a regular expression for names. ? before an item accepts a name that this system does not have. `@64` or `@32` after it means only the calls of programs of that size, and without one it means both.

- **`CLASSES`**\
  %file has the calls that take the name of a file, %desc those that take a descriptor, %process those that start, end, or wait for programs, %network, %signal, %ipc, %memory, and %creds what their names say, %clock those that read or set clocks, and %pure those without arguments that cannot fail. %stat, %lstat, %fstat, %statfs, and %fstatfs have the variants of these calls, and %%stat and %%statfs all of a family.

- **`-e signal=SET`**, **`--signal=SET`**\
  Show only these signals.

- **`-e status=SET`**, **`--status=SET`**\
  Show only calls that end in a way of SET: successful, failed, unfinished, unavailable, or detached.

- **`-z`**, **`--successful-only`**, **`-Z`**, **`--failed-only`**\
  Show only calls that succeed, or only those that fail.

- **`-P PATH`**, **`--trace-path=PATH`**\
  Show only calls that name PATH or use a descriptor of it. It can be repeated.

- **`-e fd=SET`**, **`--trace-fds=SET`**\
  Show only calls that use one of these descriptors.

- **`--seccomp-bpf`**\
  Let the kernel run the other calls without a stop. This needs `-f` and a program to start, and with it the programs end if strace is killed. Without the capability `SYS_ADMIN`, set-user-ID programs get no privileges under it, and with `-u` strace leaves the filter out and says so.

- **`--syscall-limit=NUMBER`**\
  Let the programs go after this many calls were shown.

## Programs

- **`-f`**, **`--follow-forks`**\
  Trace the children and threads that a program starts too.

- **`-ff`**, **`--output-separately`**\
  With `-o` FILE, write each process to a file of its own, FILE.PID. `-ff` has `-f` in it. When a later process gets the ID of one that ended, its trace goes to the end of the same file.

- **`-p LIST`**, **`--attach=LIST`**\
  Trace processes that run already. With `-f` that is all of their threads and the children that they start, and without it one thread of each. LIST has process IDs with commas or spaces between them, as [pidof(1)](pidof.md) prints them. `Ctrl-C` ends the trace, and the processes go on.

- **`-b execve`**, **`--detach-on=execve`**\
  Let a process go when it runs another program.

- **`-D`**, **`-DD`**, **`-DDD`**, **`--daemonize[=grandchild|pgroup|session]`**\
  Trace from a grandchild, so that the program is the direct child of who called strace. `-DD` puts strace into a process group of its own, and `-DDD` into a session of its own.

- **`-E NAME=VALUE`**, **`-E NAME`**, **`--env=NAME[=VALUE]`**\
  Set a variable in the environment of the program, or remove it.

- **`-u USER`**, **`--user=USER`**\
  Run the program as USER, with its groups, or as UID:GID. Only root can do this. Set-user-ID programs work as they should then.

- **`--argv0=NAME`**\
  Give the program NAME as its own name.

- **`-I NUMBER`**, **`--interruptible=anywhere|waiting|never|never_tstp`**\
  When signals such as `Ctrl-C` end strace: 1 always, 2 while no call is being written, which is the default, 3 never, which is the default for a program with `-o` FILE, and 4 never, and `Ctrl-Z` does not stop it either.

- **`--kill-on-exit`**\
  End the programs if strace ends.

## How it looks

- **`-o FILE`**, **`--output=FILE`**\
  Write to FILE. With | or ! at its start, the rest is a command that reads the trace.

- **`-A`**, **`--output-append-mode`**\
  Add to the end of FILE.

- **`-s SIZE`**, **`--string-limit=SIZE`**\
  Show up to SIZE characters of a string. Names of files are always whole.

- **`-v`**, **`--no-abbrev`**\
  Show whole structures, and all of the arguments and the environment of a program.

- **`-a COLUMN`**, **`--columns=COLUMN`**\
  Put the results at this column.

- **`-x`**, **`-xx`**, **`--strings-in-hex[=all|none|non-ascii|non-ascii-chars]`**\
  Write strings that have bytes outside ASCII in hexadecimal, or with `-xx` all strings.

- **`-X raw|abbrev|verbose`**, **`--const-print-style=...`**\
  Show constants as numbers, by name, or both.

- **`-y`**, **`-yy`**, **`--decode-fds[=SET]`**\
  Show after each descriptor what it is: the path of a file, or with `-yy` also the addresses of a socket and the numbers of a device. SET has path, socket, dev, eventfd, pidfd, and signalfd.

- **`-Y`**, **`--decode-pids=comm`**\
  Show after each process ID the name of its program.

- **`--pidns-translation`**, **`--decode-pids=pidns`**\
  Show after each process ID that a program in another PID namespace sees the one that strace itself sees.

- **`-e abbrev=SET`**, **`-e verbose=SET`**, **`-e raw=SET`**\
  Shorten the structures of these calls, show the structures of these calls instead of their addresses, or show all arguments of these calls as numbers. `--abbrev`, `--verbose`, and `--raw` are the same.

- **`-e read=SET`**, **`-e write=SET`**\
  Show all data that is read from or written to these descriptors, in hexadecimal and as text, after the line of the call.

- **`-t`**, **`-tt`**, **`-ttt`**, **`--absolute-timestamps[=[time|unix|none][,s|ms|us|ns]]`**\
  Start each line with the time of day, with microseconds too, or as seconds since 1970.

- **`-r`**, **`--relative-timestamps[=s|ms|us|ns]`**\
  Start each line with the time since the line before it.

- **`-T`**, **`--syscall-times[=s|ms|us|ns]`**\
  Show at the end of a line how long the call took.

- **`-i`**, **`--instruction-pointer`**, **`-n`**, **`--syscall-number`**\
  Show where in the program a call is, or the number of the call.

- **`-k`**, **`--stack-trace`**\
  Show after each call the functions that lead to it, the last one first. A line has the file, the function and the distance from its start, and the address in the file, which [addr2line(1)](addr2line.md) turns into a line of the source when the file has debugging information. Names come from the symbols of the file, and the callers from its call frame records. A function without a name has only its address. A program without such records is followed by its frame pointers. Names come only from the very file that is mapped, and not from another one that has its name now. For all files that one call needs, strace waits for no more than ten seconds. Then it says once which file system took the most of that time, and from then on the functions of the files there have no names.

- **`--stack-trace-frame-limit=NUMBER`**\
  Show at most NUMBER functions for a call, 256 without this option.

- **`--always-show-pid`**\
  Show the process ID in each line, even of a single process.

- **`-q`**, **`-qq`**, **`-qqq`**, **`-e quiet=SET`**, **`--quiet=SET`**\
  Leave out messages: `-q` those about attaching, detaching, and the kind of program, `-qq` also the exit status, and `-qqq` all. SET has attach, exit, path-resolution, personality, superseded, and thread-execve.

## Counting

- **`-c`**, **`--summary-only`**\
  Write only a table at the end, with the number of times that each call was made and failed, and the processor time that the system took for it.

- **`-C`**, **`--summary`**\
  Write the trace, and then the table.

- **`-w`**, **`--summary-wall-clock`**\
  Count the time from the start of a call to its end instead, waiting included.

- **`-S COLUMN`**, **`--summary-sort-by=COLUMN`**\
  Sort by time, min-time, max-time, avg-time, calls, errors, name, or nothing.

- **`-U LIST`**, **`--summary-columns=LIST`**\
  Choose the columns: time-percent, total-time, min-time, max-time, avg-time, calls, errors, and name.

- **`-O TIME`**, **`--summary-syscall-overhead=TIME`**\
  Take TIME off each call for what tracing adds. A number has us, ms, s, or ns after it, and means microseconds without one.

## Changing calls

- **`-e inject=SET[:CHANGE]...`**, **`--inject=SET[:CHANGE]...`**\
  Change what happens to the calls of SET, to test how a program copes. A program can lose data by this, as when it is told that a write worked that was never made.

- **`-e fault=SET[:error=ERROR][:when=...]`**, **`--fault=...`**\
  Let the calls fail with ERROR, or with ENOSYS.

- **`CHANGES`**\
  `error=ERROR` leaves the call out and lets it fail, by the name or the number of the error, and `retval=VALUE` lets it return VALUE. `syscall=CALL` makes one of the class %pure in its place. `signal=SIGNAL` sends the program a signal when the call begins. `delay_enter=TIME` and `delay_exit=TIME` wait before and after it. `poke_enter=@argN=HEX` and `poke_exit=@argN=HEX` write these bytes where argument N points, and take several with commas. `when=FIRST[..LAST][+STEP]` says which of the calls are changed, counted from 1 in each process: 3 is the third, 3+ is the third and all after it, and 1+2 is every other one.

## Other options

- **`-d`**, **`--debug`**\
  Say on standard error what strace hears from the kernel.

- **`--tips[=[NUMBER|random][,compact|full|none]]`**\
  End with a tip about strace, one of twelve. full adds a command to try. Without a program, only the tip is shown.

- **`-h`**, **`--help`**, **`-V`**, **`--version`**\
  Show a summary of the options, or the version, and exit.

## Exit status

That of the program. If a signal ends the program, strace ends by the same signal. With `-p`, with `-D`, and when `-b` let the program go it is 0, and 1 after an error of strace itself, as when the program cannot be found, a process cannot be traced, or the trace cannot be written.

## Notes

A user can trace only processes of the same account that are no set-user-ID programs, and one tracer at a time can follow a process. Many systems allow only the direct children of a tracer besides: then `-p` needs root, and `/proc/sys/kernel/yama/ptrace_scope` is not 0. In a container it takes the capability `SYS_PTRACE` for the processes of others.

A set-user-ID program gets no privileges under strace, except as root with `-u`.

A trace can hold passwords and other secrets that the program read or wrote. Look at it before you send it to anybody.

Write a trace into a folder where only you can make files. `-o` and `-ff` follow a symbolic link that has the name of the file, and in a folder such as `/tmp` somebody else can put one there, because FILE.PID is easy to guess.

## Limits

These are refused with a message: `--secontext`, which needs a system that labels files for SELinux, `--stack-trace=source`, which shows the lines of the source, and `-e` `kvm=vcpu`, which says why a virtual processor stopped.

A 32-bit program on a 64-bit system is followed, and its calls have their names, but their arguments are shown as six hexadecimal numbers. In the tables of `-c` and `-C` their names end with `@32`. `-P`, `--trace-fds`, `-e` read, and `-e` write leave these calls out, and `-e` inject and `-e` fault don't change them: `@32` is refused there. The calls of x32 programs on x86-64 cannot be chosen: `@x32` is refused. `-k` shows no functions for programs of either kind.

A call that strace does not know in detail has its arguments as hexadecimal numbers, and so has an argument of ioctl(2) or prctl(2) that depends on a request that it does not know. The time and the signals that io\_uring\_enter(2) takes together are shown as an address.

Netlink messages have their headers by name, and what follows by name for links, addresses, routes, neighbors, rules, queues, next hops, network namespaces, the questions and answers of sock\_diag(7), and nlctrl, which tells about the families of generic netlink. Of a message to another family or to the firewall, the header is shown by name, and of its attributes the numbers, with their bytes in hexadecimal. The entries of a bridge and its virtual networks, the counters of `RTM_GETSTATS`, and the messages of IPsec and of the audit system are hexadecimal after the first header, and so are the options of a queue and what TCP keeps about a connection.

What the kernel fills in for `BPF_PROG_TEST_RUN` of bpf(2) is shown behind =>, after what was there. A ring of `io_uring` that is named by its index among the registered ones is a number, also with `-y`, and `-P` and `--trace-fds` don't count it.

With `-yy`, the addresses of a socket are those of the network where strace itself runs. A program in another network namespace has the number of the socket, and the interfaces that it names are shown as numbers.

A list in a call ends with ... after 1048576 elements, and in a line of more than 64 MB, also with `-v`. Netlink errors inside of errors are shown to a depth of 32, and then in hexadecimal.

`-e` read and `-e` write show no more than the call had room for, and all parts of a vector, also those after an empty one. A UDP socket is shown with the peer that it has now, and not with its first one, and so is a TCP socket that was disconnected and connected again. `-c` counts calls whose numbers have no names, as `syscall_0x1f4`. After 4096 different ones the others are counted together, as `syscall_0xffffffff`. With `--seccomp-bpf`, the signals of `-e` inject reach the program at the end of the call. With `-D`, a command that `-o` names is a child of strace and not of the program, which would wait for it.

strace says once that the trace cannot be written, and then lets the program run on. Its status is 1.

When a signal ends strace, it waits up to a second for programs that cannot stop, because they wait for a disk or a server, and then leaves them as they are.

## Where it works

strace works on Linux and Breenix, for x86-64 and ARM64. It needs ptrace(2) in the form that Linux has. On macOS, FreeBSD, and a Breenix older than its ptrace(2), it reads its options, says that the system cannot trace programs, and exits with status 1.

## Related

[lsof(8)](lsof.md), [addr2line(1)](addr2line.md), [enosys(1)](enosys.md), [htop(1)](htop.md), [time(1)](time.md), [kill(1)](kill.md), ptrace(2), syscalls(2), signal(7)

[Manual page](../../userland/man/pages/man1/strace.1) · [All commands](README.md)
