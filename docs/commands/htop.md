<!-- Written by `python3 scripts/command-pages.py` from userland/man/pages/man1/htop.1. Do not edit it by hand. -->

# htop

Watch and manage processes on one screen.

Compared with **htop 3.4.1**, the version in Debian 13, in all of its [66 test cases](../../userland/htop/suite).

**[Where it works](#where-it-works):** Linux: yes · macOS: with fewer fields · FreeBSD: with fewer fields · Breenix: yes

> [!NOTE]
> See [Limits](#limits) for what is missing or different.

**On this page:** [Examples](#examples) · [Usage](#usage) · [Options](#options) · [Limits](#limits) · [Keys](#keys) · [Mouse](#mouse) · [Setup](#setup) · [Colors](#colors) · [Columns](#columns) · [Files](#files) · [Environment](#environment) · [Exit status](#exit-status) · [Notes](#notes) · [Where it works](#where-it-works) · [Related](#related)

## Examples

Watch the processes of alice as a tree.

```sh
htop -u alice -t
```

See first what uses the most memory.

```sh
htop -s PERCENT_MEM
```

Watch two processes, twice a second.

```sh
htop -p 1234,5678 -d 5
```

## Usage

```
htop [OPTION]...
```

Show how busy the system is, and below that all its processes, in a list to move through with the arrow keys or the mouse. Keys search, sort, and fold the list, and send signals to processes without typing their IDs. Press F1 for the keys, F2 for the setup, and q to leave.

The header has meters, such as a bar for each processor, memory, and swap. A row of the list is a process, or one of its threads, which are green. The last row names the function keys and can be clicked.

CPU% is the time since the refresh before, as a share of one processor. The first screen has no refresh before it and shows N/A.

## Options

An option overrides the setup. It alone does not have the setup written, but when a setting is changed too, the file gets the options with it, as with the original. A long option can be cut short while it stays the only one with its start.

- **`-d TENTHS`**, **`--delay=TENTHS`**\
  Refresh every TENTHS of a second, from 1 to 255.

- **`-C`**, **`--no-color`**, **`--no-colour`**\
  Show no colors.

- **`-F TEXT`**, **`--filter=TEXT`**\
  Show only processes whose command contains TEXT, in either case. A | between texts means one or the other.

- **`-h`**, **`--help`**\
  Print a summary of the options.

- **`-H [SECONDS]`**, **`--highlight-changes[=SECONDS]`**\
  Mark new processes in green and ended ones in red, for so long. Without a value, for 5 seconds or what the setup says.

- **`-M`**, **`--no-mouse`**\
  Leave the mouse to the terminal, for instance to select text.

- **`-n COUNT`**, **`--max-iterations=COUNT`**\
  End after COUNT refreshes. The first screen is one.

- **`-p LIST`**, **`--pid=LIST`**\
  Show only the processes of LIST, with commas between their IDs.

- **`--readonly`**\
  Turn off every key that changes a process or runs a program: signals, priorities, processors, policies, strace, and lsof.

- **`-s COLUMN`**, **`--sort-key=COLUMN`**\
  Sort by COLUMN, in a list and no tree unless `-t` is there too. `-s` help shows the names.

- **`-t`**, **`--tree`**\
  Show the processes as a tree.

- **`-u [USER]`**, **`--user[=USER]`**\
  Show the processes of USER, a name or a number, or your own.

- **`-U`**, **`--no-unicode`**\
  Draw with ASCII characters alone.

- **`-V`**, **`--version`**\
  Print the version.

## Limits

A terminal without a way to move the cursor, such as `TERM=dumb`, is refused. The last 100,000 lines of a trace are kept, and lines that come faster than the terminal takes them are left out and counted, so that the process never waits for htop. A trace ends when htop is suspended. An environment of more than 6 MiB, which no program can get but a process can claim, is not shown. lsof is given up after 10 seconds, and systemctl after 2. Below some 100 to 200 levels, the branches of the tree stay at one depth.

The meter for graphics processors and their columns show what drivers write to `/proc/PID/fdinfo`, which the one of NVIDIA does not. There is no pcp-htop, which shows the measures of Performance Co-Pilot, and no option `--drop-capabilities`, which the original has where it is built with it.

## Keys

### Move

- **`Up`**, **`Down`**, **`PgUp`**, **`PgDn`**, **`Home`**, **`End`**\
  Move the bar. `Ctrl-P` and `Ctrl-N`, and Alt with k and j, move it by a row too.

- **`Left`**, **`Right`**\
  Move to the side, for long command lines. ^ and `Ctrl-A` go to the start of the line, and \$ and `Ctrl-E` to its end.

- **`Tab`**, **`Shift-Tab`**\
  Go to the next or the previous screen. The screens are the tabs above the list, first Main and I/O.

- **`Digits`**\
  Go to the process with this ID.

- **`F`**\
  Follow: keep the bar on this process when the order changes, until a key moves the bar.

### Choose

- **`F3`**, **`/`**\
  Search in the command lines while you type. F3 goes to the next match, Shift-F3 to the one before, and Enter ends the search.

- **`F4`**, **`\`**\
  Show only what contains the text, as `-F` does. Enter keeps the filter, and Esc takes it away.

- **`u`**\
  Show the processes of one user, from a menu.

- **`F5`**, **`t`**\
  Show the tree, or the list. + and `-` fold a branch or open it, and \* all of them.

- **`F6`**, **`<`**, **`>`**\
  Choose the column to sort by. N, P, M, and T sort by ID, processor, memory, and time. I turns the order round.

- **`H`**, **`K`**, **`O`**\
  Hide or show threads, threads of the kernel, or processes in containers.

- **`p`**, **`m`**\
  Show the paths of programs, or merge the program, its name, and its command line into one.

- **`Z`**, **`Ctrl-L`**\
  Pause, or go on. Refresh now.

- **`#`**\
  Hide or show the header.

### Act

These keys act on all tagged processes, or on the one under the bar when none is tagged. A menu is for those that it was opened for, whatever the list does behind it. After a command the bar stays on its process until a key moves it. The bell rings when the system refuses a command, and when a process has ended. If the process that the bar stays on ends or leaves the list, these keys do nothing until you move the bar, so they do not reach the next one in the list.

- **`Space`**, **`c`**, **`U`**\
  Tag a process and go to the next, tag it with all its children, or untag all.

- **`F9`**, **`k`**\
  Choose a signal and send it. SIGTERM is under the bar at first, and later the one sent last. Digits go to a signal by its number.

- **`F7`**, **`]`**, **`F8`**, **`[`**\
  Raise the priority by one, for which one has to be root, or lower it.

- **`Shift-F7`**, **`}`**, **`Shift-F8`**, **`{`**\
  The same for the autogroup, all that was started from one terminal.

- **`a`**\
  Choose the processors that may run it.

- **`i`**, **`Y`**\
  Choose its priority for disks, or its scheduling policy.

### Look

- **`w`**, **`e`**\
  Show the whole command line, or the environment.

- **`l`**\
  Show the open files, for which [lsof(8)](lsof.md) runs.

- **`x`**\
  Show the locks it has on files.

- **`s`**\
  Show its system calls, for which [strace(1)](strace.md) runs. The page says so if strace is not installed.

On these pages F3 searches, F4 filters, F5 reads again, and Esc goes back.

- **`F2`**, **`S`**, **`C`**\
  Open the setup.

- **`F1`**, **`h`**, **`?`**\
  Show the keys.

- **`F10`**, **`q`**, **`Ctrl-C`**\
  Leave.

## Mouse

A click on a row goes there, one on a column title sorts by it, and a second one turns the order round. In the tree, a click on the row under the bar folds its branch or opens it. The wheel moves the list. Tabs, menus, and function keys can be clicked.

## Setup

F2 opens it. What is changed there is seen at once, and written when htop ends.

- **`Display options`**\
  What the list and the header show. Space or Enter changes one.

- **`Header layout`**\
  One to four columns of meters, and their widths.

- **`Meters`**\
  The meters of each column, with all there are on the right. Enter picks one up to move it with the arrows, Space changes its style between a bar, text, a graph, and large digits, and Del takes it away.

- **`Screens`**\
  The tabs, and the columns of each. F2 renames a tab, F5 makes a new one, F9 takes it away, and F7 and F8 move it.

- **`Colors`**\
  One of seven color schemes.

## Colors

A bar for a processor is blue for processes of low priority, green for normal ones, red for the kernel, and cyan for guests. With the detailed time it tells the kernel apart from waiting for disks, interrupts, and time stolen by a host. The bar for memory is green for what programs use, magenta for shared memory, blue for buffers, and yellow for the cache.

The state of a process is one letter: R runs, S sleeps, D waits for a disk, I is an idle thread of the kernel, T is stopped, t is traced, and Z is a zombie.

The name of a program that was replaced while it runs is red, and yellow when one of its libraries was, as after an upgrade: such a process needs a restart. Both are looked up when a process is first seen, and again at every 16th refresh.

## Columns

Main shows these columns. The setup offers more, and htop `-s` help lists them all with a line for each.

- **`PID`**, **`USER`**, **`S`**, **`Command`**\
  The ID of the process, its user, its state, and its command line.

- **`PRI`**, **`NI`**\
  The priority as the kernel sees it, where RT is the highest one of real time, and the nice value.

- **`VIRT`**, **`RES`**, **`SHR`**\
  The address space, the memory in use now, and the part of it that other processes can share. A number without a letter is in KiB.

- **`CPU%`**, **`MEM%`**\
  The share of one processor since the last refresh, and of the memory of the system.

- **`TIME+`**\
  The time on a processor in all: minutes, seconds, and hundredths, or hours and days when it is long.

The screen I/O shows what a process reads from disks and writes to them in a second, and its priority there. Only root sees these figures for the processes of others.

The columns `PERCENT_CPU_DELAY`, `PERCENT_IO_DELAY`, and `PERCENT_SWAP_DELAY` (CPUD%, IOD%, and SWPD%) show the share of the time since the last refresh that a process waited for a processor, for a disk, and for memory to come back from swap. They are those of its first thread, and each other thread has its own. Linux gives them to root, or to a program with `CAP_NET_ADMIN` outside of user namespaces. To anybody else they are N/A. It counts the time for disks and swap only for processes that begin while the setting kernel.task\_delayacct is 1. Until then they are 0.0.

## Files

- **`~/.config/htop/htoprc`**\
  The setup. It has the form of the original, so each reads the file of the other. Lines that htop does not know stay in it. The new file takes the place of the old one only when it is whole, so a crash or a full disk leaves the old one. A file for a newer version than 3 of the form is read as far as it is known and never written. One that cannot be read stays as it is, and so does one that something else, such as an editor or another htop, has changed since htop began: htop says at its end that the setup was not saved.

  Root writes only where each folder and link on the way is root's own and closed to others. So after sudo the setup is that of root, also where HOME is still that of the user.

- **`~/.htoprc`**, **`/etc/htoprc`**\
  Read when there is no such file, in this order.

## Environment

- **`HTOPRC`**\
  The file to use in place of `~/.config/htop/htoprc`. Its folder has to exist.

- **`XDG_CONFIG_HOME`**\
  The folder in place of `~/.config`. For root it counts only if it is root's own, as HOME does.

- **`HTOP_ROOT`**\
  A folder with a saved proc and sys, whose processes to show in place of those of the system. What acts on a process is off then, and htop says so.

- **`PATH`**\
  Where lsof, strace, and systemctl are. For root, a folder that anybody else can write is left out.

- **`LC_ALL`**, **`LC_CTYPE`**, **`LANG`**\
  Whether the terminal shows UTF-8.

- **`TERM`**\
  The kind of terminal.

## Exit status

1 for a wrong option or a terminal that htop cannot use, and 0 otherwise. A setup that cannot be written is reported.

## Notes

Other than the original, htop shows a new order, tree, or set of rows at once and not at the next refresh, follows a process until a key moves the bar, reports a setup file that it cannot write also in a folder that it may not write to, and leaves `~/.htoprc` where it is. CPU% and the average count only processors that are online. `-n` counts refreshes and not keys. The menu for users also lists those without a name. An empty HTOPRC counts as none.

The name of a process and its command line can hold anything. Control characters, and those that turn the direction of a text round, are shown as a sign, so they do nothing to the terminal.

## Where it works

On macOS and FreeBSD htop reads the system without proc(5). A column or a meter that has no source there is not offered: shared memory, disks, control groups, pressure, and systemd, for instance. Unless htop runs as root, the sizes and times of other users' processes are N/A. a, i, Y, and the keys for autogroups ring the bell, and x says that it cannot tell. The kernel is process 0 there and takes no command, and one for a thread goes to its process.

On Breenix, a meter without a file in `/proc` or `/sys` shows N/A or no figure, and the one for the pressure of interrupts 0.00%. The columns for time spent waiting show root what they show on Linux, and need no setting there. On an older Breenix, macOS, and FreeBSD they are N/A, because the kernel does not tell it.

## Related

[top(1)](top.md), [ps(1)](ps.md), [kill(1)](kill.md), [nice(1)](nice.md), [lsof(8)](lsof.md), [pstree(1)](pstree.md), [vmstat(1)](vmstat.md)

[Manual page](../../userland/man/pages/man1/htop.1) · [All commands](README.md)
