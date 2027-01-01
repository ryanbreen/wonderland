<!-- Written by `python3 scripts/command-pages.py` from userland/man/pages/man1/ps.1. Do not edit it by hand. -->

# ps

Show a snapshot of processes and threads.

Compared with **procps 4.0.4**, the version in Debian 13, in all of its [86 test cases](../../userland/ps/suite).

**[Where it works](#where-it-works):** Linux: yes · macOS: with fewer fields · FreeBSD: with fewer fields · Breenix: yes

> [!NOTE]
> See [Limits](#limits) for what is missing or different.

**On this page:** [Examples](#examples) · [Usage](#usage) · [Options](#options) · [Fields](#fields) · [AIX formats](#aix-formats) · [Personalities](#personalities) · [Environment](#environment) · [Limits](#limits) · [Where it works](#where-it-works) · [Related](#related)

## Examples

List all processes with their parents, the newest numbers first.

```sh
ps -eo pid,ppid,comm --sort=-pid
```

List the processes that use the most memory.

```sh
ps -eo pid,rss,comm --sort=-rss | head
```

## Usage

```
ps [OPTION]...
```

Choose processes and output columns independently. For a broad view use aux or `-ef`. Use a comma list for multiple IDs, fields, or sort keys.

Letters after one dash are the options of System V, letters without a dash are those of BSD, and words after two dashes are long options. They go together, but the same letter can mean two things: `-e` is every process, and e is the environment. A command line that makes no sense with the options of System V is read once more as BSD options with dashes, so ps `-aux` does what ps aux does, unless there is a user x, and ps `-ef` `-o` pid,args lists the processes of this terminal as a tree with their environment. Write ps `-eo` pid,args for every process.

## Options

- **`a`**, **`x`**, **`T`**, **`t`**, **`r`**, **`g`**\
  Of BSD: the processes with a terminal, whoever has them; those without one too; those of this terminal, for T and for a t without a list; and only those that run now. An own process with a terminal is selected without any of them. The g is only for the personality of SunOS.

- **`-a`**, **`-d`**, **`-A`**, **`-N`**\
  Of System V: the processes with a terminal, but no leaders of sessions; all but those leaders; all; and those that the other options leave out.

- **`LIST`**, **`-NUMBER`**, **`+NUMBER`**\
  Numbers without a letter are process IDs. After a dash the number is that of a process group, and after a plus that of a session. They come last, and nothing but more of them follows.

- **`-e`**, **`-p LIST`**, **`-q LIST`**, **`--ppid LIST`**\
  Select all processes, named PIDs or children of given parents. Quick selection with `-q` reads just the requested PIDs in order.

- **`-u LIST`**, **`-U LIST`**, **`-C LIST`**, **`-t LIST`**, **`-s LIST`**\
  Select by effective user, real user, command name, terminal, or session. The name of a terminal can leave out pts/ or tty, so `-t` 0 is pts/0. The BSD option U is as `-u`.

- **`-o FIELDS`**, **`-O FIELDS`**, **`--no-headers`**\
  Set columns or add to the defaults. Fields include pid, ppid, user, %cpu, %mem, etime, and comm. Append =TEXT to rename a column, and `:WIDTH` to a field for another width. Between two fields stands one comma or one blank, so "pid, comm" is an error, and TEXT ends at either. The BSD option O takes fields too, or else the letters below.

- **`O [+|-]LETTER...`**\
  Sort by c (command), C (share of the processor), f (flags), g (process group), G (group of the terminal), j and J (user and system time of children), k (user time), m and M (minor and major faults), n and N (those of children), o (session), p (process), P (parent), r or R (resident size), s (size), S (share), t (terminal), T (start), U or u (user), v (virtual size), or y (priority). A minus before a letter turns its order around.

- **`--sort KEYS`**, **`k KEYS`**, **`--forest`**, **`f`**, **`-H`**\
  Prefix a sort key with `-` for descending order. Use `--forest` to show parent and child relationships, which `-H` does by indentation alone. The last of the processes without a parent in the list comes first. Where a sort key puts a child before its parent, the original can leave the child out, and this one does not.

- **`-L`**, **`-T`**, **`H`**, **`m`**, **`-m`**\
  Show individual tasks. The m forms include a line for the process too, with a hyphen for what only a task has: its state, scheduling, blocked signals, I/O, and the function it waits in. Only one of these goes in a command, but for `-L` or `-T` with one of the others.

- **`-f`**, **`-F`**, **`-l`**, **`l`**, **`u`**, **`j`**, **`s`**, **`v`**, **`X`**\
  Choose full, extra, long, user, job, signal, memory, or register views. Bare e appends the environment, and bare c has the name of the command in place of its line. `-D` sets the start date format. The BSD forms go with no other view and with no `-o`.

- **`-j`**, **`-c`**, **`-P`**, **`-y`**\
  Add the process group and session, the scheduling class, or the processor to a view. With `-l`, `-y` shows the resident size in place of the flags and address.

- **`--group LIST`**, **`--Group LIST`**, **`--deselect`**\
  Match effective or real group IDs. `--deselect` inverts the selection.

- **`--width N`**, **`--rows N`**, **`--headers`**, **`--delimiter BYTE`**\
  Set display dimensions, repeat headings, or choose a single byte to separate fields. Without `--rows` the height is that of LINES or of the terminal, or 24.

- **`--signames`**, **`--cumulative`**, **`S`**\
  Show named signals or include the CPU time of completed children.

- **`-w`**, **`w`**, **`n`**, **`h`**\
  Let a line be 132 columns wide, or as long as it is when given twice. Show users and groups by number. Leave out the headings.

- **`L`**, **`V`**, **`-V`**\
  List the names of the fields, or tell the version. Each goes alone.

- **`-Z`**, **`-M`**, **`Z`**, **`--context`**\
  Add the security label. A system that gives processes no label shows a hyphen.

- **`--help [SECTION]`**\
  Say how to ask for help, or explain the options of a section: simple, list, output, threads, misc, or all, or the first letter of one.

- **`--info`**\
  Tell the version, the size of the screen, the effective user ID, the numbers of the terminal, and the size of a page. A `screen_cols` of 0 means no limit. This is for the report of a problem, and goes with no other option.

## Fields

ps L lists the field names with their headings. Beyond the usual ones they include:

- **`wchan`**, **`f`**\
  The kernel function that the task sleeps in, and its flags: 1 for one that has not run another program since it was forked, plus 4 for one that has used the rights of root.

- **`cgroup`**, **`cgname`**, **`unit`**, **`uunit`**, **`slice`**, **`lsession`**, **`ouid`**, **`lxc`**\
  The control groups, the group of the service manager, and what its path tells: the system or user unit, the slice, the login session with its owner, and the container.

- **`%cpu`**, **`c`**, **`cp`**, **`cuc`**, **`cuu`**\
  The share of a processor since the start. A process with several threads can use more than one, and %cpu then goes past 100, without its decimal. The others stop at 99, 999, and 99.999.

- **`cgroupns`**, **`ipcns`**, **`mntns`**, **`netns`**, **`pidns`**, **`timens`**, **`userns`**, **`utsns`**\
  The inode number of each namespace. Those of another account's process show as a hyphen unless root asks.

- **`oom`**, **`oomadj`**, **`luid`**, **`ag_id`**, **`ag_nice`**, **`numa`**\
  The score and adjustment for running out of memory, the login user, the autogroup with its nice value, and the memory node of the processor last used.

The line of a thread shows what the thread itself has, such as its IDs, signals, namespaces, and memory node.

rss is the exact resident size, and start and lstart are to the second. A value wider than its column pushes the next ones to the right only as far as their padding does not take it up. A user or group that does not fit ends in a +, and in the last column it has the rest of the line. Lines that the columns do not fit run over: they are as long as the least multiple of the screen's width that holds them.

A mask of signals has 16 digits, or 9 places where the line has no room for more. With `--signames` the real-time signals are RTMIN, RTMIN+01, and so on.

Control characters in a name or a command line are shown as a question mark, or as a dot in the C locale. A newline in a command line is shown as a space. Bytes that are no text in the locale, which under C are all that are not ASCII, are question marks.

## AIX formats

A list for `-o` or `PS_FORMAT` that no other form fits can have letters after percent signs, with nothing but spaces around them: %C (pcpu), %G (group), %P (ppid), %U (user), %a (args), %c (comm), %g (rgroup), %n (nice), %p (pid), %r (pgid), %t (etime), %u (ruser), %x (time), %y (tname), and %z (vsz). The spaces are shown as they are, and every column has its full width.

## Personalities

`PS_PERSONALITY` can name another system, whose formats ps then shows, in capital or small letters:

- **`bsd`**, **`old`**\
  Options with a dash are those of BSD. In bsd, l, u, j, and v have the columns of BSD, and h does not hide the headings. In old, m shows pages of memory.

- **`aix`**, **`sunos4`**\
  The BSD formats l, u, j, and v. In sunos4, BSD options also leave out the leaders of sessions unless there is a g, and `-l` shows whole command lines.

- **`390 (os390, s390)`**, **`compaq (digital, tru64)`**, **`debian (gnu)`**\
  Formats of their own for `-f`, `-l`, and `-j`. The latter two list and select as BSD does when no other option says so.

- **`irix (sgi)`**, **`linux`**\
  The processor in place of the address in `-l`, with the resident size in irix. In linux, `-f` has the heading USER.

- **`hp (hpux)`**\
  The option `-x`, which shows whole command lines.

Any other name stands for the usual formats.

## Environment

- **`PS_FORMAT`**\
  The fields to show when no option asks for a format, as for `-o`. DefSysV and DefBSD stand for those that are usual with the options of System V and of BSD. A list with a mistake is ignored, with a warning.

- **`PS_PERSONALITY`**, **`CMD_ENV`**\
  The first one that is not empty names a personality. `I_WANT_A_BROKEN_PS` stands for old before both, and `_XPG` for the usual formats.

- **`COLUMNS`**, **`LINES`**\
  The size of the screen, before that of the terminal.

- **`LC_ALL`**, **`LC_TIME`**, **`LANG`**\
  The first one that is not empty names the locale, and its language is that of the names in the start time of a process. Under C, POSIX, or a locale that is not installed, they are in English. [locale(1)](locale.md) says where the files of a locale are.

## Limits

With m or `-m`, a list in an order of its own still shows the threads below each process. The arguments and the environment of a process are read up to 128 KiB each, as in the original. The variable `LIBPROC_HIDE_KERNEL` is not read: `--ppid` 2 `-p` 2 `--deselect` leaves out the threads of the kernel. The macros of the AIX personality, such as THREAD, are not known. The headings and columns of a personality are here, but not what its system did with other options. Unit and session names come from the control group's path alone, without asking the service manager. machine and seat, which only it could tell, always show a hyphen. So do alarm and tmout, as they do in the original. The field environ shows the environment, where the original shows a hyphen. The fields that start with an underscore, which print a fixed sample, are not known. On macOS another account's process is listed without its CPU time, memory, or arguments, which only its owner and root may read: those fields show as zero, and its command as its bracketed name.

## Where it works

On FreeBSD ps reads the process table with sysctl(3). Fields that FreeBSD does not keep, such as signals, the wait channel, the processor, and I/O counts, show as zero or a hyphen. The kernel's idle process has the state I. Names are cut to 15 bytes, as on Linux. The kernel is process 0, and with `--forest` its children stand alone, as those of init do.

## Related

[top(1)](top.md), [pgrep(1)](pgrep.md), [pstree(1)](pstree.md)

[Manual page](../../userland/man/pages/man1/ps.1) · [All commands](README.md)
