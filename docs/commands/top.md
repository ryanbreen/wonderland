<!-- Written by `python3 scripts/command-pages.py` from userland/man/pages/man1/top.1. Do not edit it by hand. -->

# top

Watch what processes use, and act on them.

Compared with **procps 4.0.4**, the version in Debian 13, in 50 of its [54 test cases](../../userland/top/suite).

**[Where it works](#where-it-works):** Linux: yes · macOS: with fewer fields · FreeBSD: with fewer fields · Breenix: yes

> [!NOTE]
> **Limits:** An answer cannot be typed over in place with Insert, and the settings file always has the name toprc, whatever name top has. The arguments and the environment of a process are read up to 128 KiB each.

**On this page:** [Examples](#examples) · [Usage](#usage) · [Options](#options) · [Keys](#keys) · [Field screen](#field-screen) · [Colors](#colors) · [Inspect](#inspect) · [Fields](#fields) · [Files](#files) · [Environment](#environment) · [Notes](#notes) · [Where it works](#where-it-works) · [Related](#related)

## Examples

Write one list, with the largest process first.

```sh
top -b -n 1 -o %MEM
```

Watch the threads of a process.

```sh
top -H -p 1234
```

## Usage

```
top [OPTION]...
```

Show how busy the system is, and below that the tasks that use it most. The screen is new every 3 seconds. Press Space for a new one now, h for the keys, and q to leave.

The summary has the load, the number of tasks in each state, the use of the processors, and the use of memory. The rows below it show one task each. A task is a process, or a thread after `-H`.

The shares in the summary are those of the time since the screen before. The first screen is of a short time, about 0.2 seconds, which top waits at its start.

## Options

A long option can be cut short while it stays the only one with its start. Its value follows an = or is the next word.

- **`-b`**, **`--batch-mode`**\
  Write plain text for a file or another program, without keys, until `-n` is reached or top is ended. Lines are as wide as `-w` says, or else COLUMNS, the terminal, or 512 columns.

- **`-n N`**, **`--iterations=N`**\
  End after N screens.

- **`-d SECONDS`**, **`--delay=SECONDS`**\
  Wait so long between screens. Parts of a second are fine, after a point or a comma. 0 is as fast as it goes.

- **`-w [COLUMNS]`**, **`--width[=COLUMNS]`**\
  Use so many columns, from 3 to 512, but no more than the terminal has. Without a number, use the values of COLUMNS and LINES.

- **`-p LIST`**, **`--pid=LIST`**\
  Show only these processes, up to 20, with commas between them or in more than one `-p`. 0 is top itself.

- **`-u USER`**, **`--filter-only-euser=USER`**\
  Show the processes that run as USER, a name or a number. With a ! before it, show all others.

- **`-U USER`**, **`--filter-any-user=USER`**\
  The same, for the real, effective, saved, or file system user.

- **`-o FIELD`**, **`--sort-override=FIELD`**\
  Sort by FIELD, in the spelling that `-O` shows. A `-` before it puts the smallest first, and a + the largest.

- **`-O`**, **`--list-fields`**\
  List the fields, and end.

- **`-H`**, **`--threads-show`**\
  Show threads, each in its own row.

- **`-c`**, **`--cmdline-toggle`**\
  Show command lines in place of names, or the other way round if the settings show them.

- **`-i`**, **`--idle-toggle`**\
  Leave out tasks that used no processor time since the last screen, or put them back.

- **`-S`**, **`--accum-time-toggle`**\
  Add to the time of a process that of its children that have ended, or do not.

- **`-1`**, **`--single-cpu-toggle`**\
  Show each processor in the summary, or all in one row.

- **`-E UNIT`**, **`--scale-summary-mem=UNIT`**\
  Show the memory in the summary in KiB, MiB, GiB, TiB, PiB, or EiB: k, m, g, t, p, or e.

- **`-e UNIT`**, **`--scale-task-mem=UNIT`**\
  Show the memory of tasks in one of these units, from k to p. A number that is too wide gets a larger one.

- **`-s`**, **`--secure-mode`**\
  Refuse the keys that change a task or the delay, and `-d`.

- **`-A`**, **`--apply-defaults`**\
  Start without the settings files. It must be the only option.

- **`-h`**, **`--help`**, **`-V`**, **`--version`**\
  Show the options, or the version, and end.

## Keys

The words in a row above the tasks are a question. Return answers it, Escape leaves it, and Up brings back earlier answers. A message in that row goes at the next key, or after 2 seconds.

### The summary

- **`l`**\
  Show or hide the row with the load.

- **`t`**, **`m`**\
  Show the processors, or the memory, as text, as bars, as solid bars, or not at all.

- **`1`**\
  Show each processor, or all in one row.

- **`2`**, **`3`**\
  Show each memory node below the row for all processors, or not. Ask for the number of a node, and show that node and its processors, until 1, 2, or 4. Linux tells which processors are in which node, and so does Breenix, which has one node with all of them. Where a system tells of no nodes, as an older Breenix, macOS, and FreeBSD do, both keys say so.

- **`4`**\
  Put two processors side by side, and up to eight as bars, as far as the screen is wide enough.

- **`!`**, **`5`**\
  Add up 2, 4, 8, or 16 processors in each row, or show only the cores with several threads or those with one, on a system that has both. Both keys need 1 first.

- **`E`**, **`I`**\
  Change the unit of the memory. Let 100% be one processor, or all of them.

### The tasks

- **`M`**, **`N`**, **`P`**, **`T`**\
  Sort by memory, PID, use of the processor, or its time.

- **`<`**, **`>`**, **`R`**\
  Sort by the field to the left or right of the current one, or turn the order round.

- **`c`**, **`S`**, **`H`**\
  Show command lines, the time of children that have ended, or threads, as `-c`, `-S`, and `-H` do.

- **`i`**, **`n`**, **`#`**\
  Leave out idle tasks, or show at most so many tasks.

- **`u`**, **`U`**\
  Show the tasks of a user, as `-u` and `-U` do. An empty answer shows all.

- **`o`**, **`O`**\
  Show the tasks for which a filter is true: a field, then =, \<, or >, and then a value. = finds the value anywhere in the text of the field, and \< and > compare. A ! before the field takes the others. More filters narrow it further. o takes capitals and small letters as the same in the value, and O does not. Examples are `COMMAND=ssh`, `!USER=root`, and %CPU>3.0.

- **`Ctrl-O`**, **`=`**\
  List the filters, or remove the filters, users, PIDs, and limits, and show all tasks from the first.

- **`V`**, **`v`**, **`F`**\
  Show children below their parents. In that tree, hide the children of the first task in view, or show only the first task and what is below it.

- **`L`**, **`&`**\
  Find text in the rows below the first one, and make its task the first. Find it again. Every match in view is marked.

- **`Arrows`**, **`Page Up`**, **`Page Down`**, **`Home`**, **`End`**\
  Move over the tasks and the fields. The last field scrolls sideways when it is the only one left.

- **`C`**\
  Show how far the window has moved.

- **`k`**\
  Send a signal, by name or number, to a process. The first task in view and SIGTERM are the defaults. Signal 0 sends nothing. There is no default for the process if the tasks of the window are hidden, or if the first has the PID 0.

- **`r`**, **`Ctrl-R`**\
  Change the nice value of a process, or that of its autogroup, which only Linux has.

- **`d`**, **`s`**\
  Change the delay.

- **`Y`**\
  Look at a process: see [Inspect](#inspect).

- **`Ctrl-K`**, **`Ctrl-N`**, **`Ctrl-G`**, **`Ctrl-U`**, **`Ctrl-P`**, **`Ctrl-L`**\
  Show, above the tasks, all of the command line, the environment, the control groups, the other groups, or the namespaces of the first task in view, or the last 10 messages. Tab and Shift-Tab go through the parts. The same key closes it.

### How it looks

- **`x`**, **`y`**, **`b`**\
  Mark the column by which tasks are sorted, or the tasks that run, with bold text or in reverse.

- **`z`**, **`Z`**, **`B`**\
  Use colors, choose them (see [Colors](#colors)), or use no bold text at all.

- **`J`**, **`j`**\
  Put numbers on the left, or text on the right, of their columns.

- **`e`**, **`Ctrl-E`**, **`0`**\
  Change the unit of the memory of tasks, or the form of times. Leave out zeros.

- **`X`**\
  Make the columns for users, groups, terminals, and the like wider by so much. `-1` makes them wider when a value needs it.

- **`W`**\
  Write the settings: see [Files](#files).

### Four windows

top has four windows, each with fields, an order, filters, colors, and a name of its own. The keys and the summary are for the current one.

- **`A`**\
  Show all four, or the current one alone.

- **`g`**, **`a`**, **`w`**, **`G`**\
  Go to a window by its number, to the next, or to the one before, or rename it.

- **`-`**, **`_`**\
  Hide the tasks of the current window, or hide the windows in view and show the others.

- **`=`**, **`+`**\
  Remove the filters and limits of the current window, or of all.

## Field screen

f shows all fields, with a star at those in view. Up and Down go to a field. d or Space shows or hides it, and s sorts by it. Right picks it up, so that Up and Down move it, and Left or Return puts it down. a and w go to another window, and q goes back.

## Colors

Z shows what the colors do. S, M, H, or T chooses the summary, the messages, the head of the columns, or the tasks. A number from 0 to 7 gives it a color, and Up and Down go through all that the terminal has. B, b, and z do what they do among the tasks. a and w go to another window. Return keeps the colors, and q leaves them as they were.

## Inspect

Y asks for a process, and then for one of the files or commands that the settings name. Its output is a text to move in. L finds a string, & finds it again, = shows the name of the file or the command, Return goes back to the choice, and q to the tasks.

Each is a line at the end of the settings file, with a Tab between its three parts: file or pipe, a name, and the path of a file or a command for the shell. The PID stands in for %d.

```
file	Limits	/proc/%d/limits
pipe	Open files	lsof -p %d 2>&1
```

Without such lines, Y offers the status, the mappings, and the I/O of the process. Secure mode runs no commands.

## Fields

Memory is in KiB, unless `-e` says otherwise. A hyphen, or `-1` for an ID, stands for what the system does not tell or you may not see.

- **`PID`**, **`PPID`**, **`PGRP`**, **`SID`**, **`TPGID`**, **`TGID`**, **`TTY`**\
  IDs of the task, its parent, its group, its session, the foreground group of its terminal, and the process of a thread, and the terminal.

- **`USER`**, **`UID`**, **`RUSER`**, **`RUID`**, **`SUSER`**, **`SUID`**, **`GROUP`**, **`GID`**, **`SUPGRPS`**, **`SUPGIDS`**, **`LOGID`**\
  The effective, real, and saved users, the group, the other groups, and the user who logged in.

- **`%CPU`**, **`%CUU`**, **`%CUC`**\
  Processor time since the last screen, since the start of the task, and that with children that have ended. A task with several threads can have more than 100%.

- **`TIME`**, **`TIME+`**, **`STARTED`**, **`ELAPSED`**, **`P`**, **`PR`**, **`NI`**, **`S`**, **`nTH`**\
  Processor time, to the second or to 1/100 of it, when it started after the system did, how long ago that is, the last processor, the priority (rt for real time), the nice value, the state, and the number of threads. The states are D for a sleep that nothing ends early, I for an idle kernel thread, R for running, S for asleep, T for stopped, t for stopped by a debugger, and Z for ended but not waited for.

- **`%MEM`**, **`RES`**, **`VIRT`**, **`SHR`**, **`CODE`**, **`DATA`**, **`SWAP`**, **`USED`**\
  Memory in use as a share and as a size, the address space, what of RES can be shared, the program, its data and stack, what is swapped out, and RES and SWAP together.

- **`RSan`**, **`RSfd`**, **`RSsh`**, **`RSlk`**\
  Parts of RES: private, from files, shared memory, and locked.

- **`RSS`**, **`PSS`**, **`USS`**, **`PSan`**, **`PSfd`**, **`PSsh`**\
  Exact sums over all mappings, which cost more to read: all, all with shared pages divided among those that share them, those of no other process, and the parts of PSS.

- **`nMaj`**, **`nMin`**, **`vMj`**, **`vMn`**, **`nDRT`**\
  Page faults with and without a read from the disk, since the start and since the last screen. nDRT is always 0.

- **`ioR`**, **`ioW`**, **`ioRop`**, **`ioWop`**\
  Bytes read and written, and calls to read and write.

- **`COMMAND`**, **`EXE`**, **`ENVIRON`**, **`WCHAN`**, **`Flags`**, **`OOMs`**, **`OOMa`**\
  The name or command line, the program, the environment, where the kernel sleeps, its flags, and how likely the task is to be ended when memory runs out, with what was added to that.

- **`CGROUPS`**, **`CGNAME`**, **`LXC`**, **`NU`**, **`AGID`**, **`AGNI`**\
  Control groups, the name of the last one, the container, the memory node, and the autogroup with its nice value.

- **`nsCGROUP`**, **`nsIPC`**, **`nsMNT`**, **`nsNET`**, **`nsPID`**, **`nsTIME`**, **`nsUSER`**, **`nsUTS`**\
  The inodes of the namespaces.

## Files

- **`~/.toprc`**\
  The settings, if it exists. W writes the file that was read.

- **`$XDG_CONFIG_HOME/procps/toprc`**, **`or ~/.config/procps/toprc`**\
  The settings otherwise. W makes the folders. A link stays a link, and W writes the file that it leads to. Root does not follow a link that belongs to another user.

- **`/etc/topdefaultrc`**\
  Settings for those who have none.

- **`/etc/toprc`**\
  Limits for everyone but root. An s in the first line starts secure mode, and the second line is the delay.

The form is that of the reference, so either program reads what the other wrote. A folder that a variable names must be absolute. If HOME is not, the home of the account counts.

## Environment

COLUMNS and LINES are the size for `-w` without a number, and COLUMNS is the width for `-b`. TERM names the terminal.

## Notes

These differ from the reference:

- The words of the help, the field screen, the color screen, and `-h` are ours. On a short screen the help leaves out rows in the middle.
- A key works at once, also while a message shows, and does not make a new screen of a shorter time.
- Processors side by side that do not fit are in rows of fewer. The reference cuts them off.
- Y without lines in the settings file offers three files of the process, where the reference explains how to write such lines.
- When a process has ended while the question of k, r, or `Ctrl-R` is open, a new process with the same number is left alone.
- A negative PID for k or r stands for the first task in view, as the reference's manual says. 0 stands for top itself.
- While the tasks of a window are hidden, the reference still offers the first of them for k, r, `Ctrl-R`, and Y. Here only a task in view is offered.
- A delay below 0.1 seconds is saved as it is.
- `-A` is there as in newer versions of the reference.
- Numbers in other bases, a negative user ID, and a PID with other text after it are errors.

## Where it works

On macOS and FreeBSD top reads the system without proc(5). Shared memory, code, data, swapped memory, the last processor, flags, I/O, control groups, namespaces, autogroups, and login users are not there and show a hyphen or `-1`. Unless top runs as root, neither do the sizes, times, threads, and faults of other users' processes. The time that is spent waiting for disks and in interrupts is 0 where the system does not count it. On FreeBSD, buffers are the buffer cache, the cache is the inactive pages, and the idle process of the kernel is listed with the time that no other process used. The threads of `-H` have numbers that are no PIDs there. k, r, and Y offer the PID of the process of the first thread, and refuse the number of a thread.

## Related

[ps(1)](ps.md), [free(1)](free.md), [pidstat(1)](pidstat.md), [uptime(1)](uptime.md), [watch(1)](watch.md)

[Manual page](../../userland/man/pages/man1/top.1) · [All commands](README.md)
