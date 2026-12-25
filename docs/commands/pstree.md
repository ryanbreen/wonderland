<!-- Written by `python3 scripts/command-pages.py` from userland/man/pages/man1/pstree.1. Do not edit it by hand. -->

# pstree

Display process families as a tree.

Compared with **psmisc 23.7**, the version in Debian 13, in all of its [8 test cases](../../userland/pstree/suite).

[Where it works](#where-it-works) says how the systems differ.

> [!NOTE]
> See [Limits](#limits) for what is missing or different.

## Examples

Show the tree below process 1, with the numbers of the processes.

```sh
pstree -p 1
```

Show the parents of a process, with their arguments and changes of user.

```sh
pstree -sau 4711
```

Sort by age, and leave threads out.

```sh
pstree -TC age
```

## Usage

```
pstree [OPTION]... [PID | USER]
```

Draw the tree of processes below init, below the process PID, or below each process of USER whose parent belongs to someone else. Branches connect parents with their children. Threads are children of their process, with their name in braces. Equal branches are drawn once, with their number, as in 3\*\[sleep]. A process whose parent cannot be seen stands under a question mark. Children are in the order of their names.

## Options

### What a label shows

- **`-a`**, **`--arguments`**\
  Show command lines. A process without one, such as one that was swapped out, stands in parentheses. Equal processes stay apart; equal threads do not.

- **`-p`**, **`--show-pids`**\
  Show PIDs in parentheses. Nothing is drawn as one any more.

- **`-g`**, **`--show-pgids`**\
  Show process group IDs in parentheses.

- **`-u`**, **`--uid-changes`**\
  Show the user of each process that runs as another user than its parent.

- **`-S`**, **`--ns-changes`**\
  Name the kinds of namespace in which a process differs from its parent.

- **`-Z`**, **`--security-context`**\
  Show the security label of each process, or empty quotes where it has none.

- **`-t`**, **`--thread-names`**\
  Show the names that threads gave themselves, not their process's.

### Which processes, and in which order

- **`-c`**, **`--compact-not`**\
  Draw equal branches one by one.

- **`-n`**, **`--numeric-sort`**\
  Order children by PID.

- **`-N TYPE`**, **`--ns-sort=TYPE`**\
  Draw the trees of each namespace of TYPE, under the number of the namespace. TYPE is cgroup, ipc, mnt, net, pid, time, user, or uts. PID and USER are not looked at.

- **`-s`**, **`--show-parents`**\
  Show the ancestors of PID above it.

- **`-T`**, **`--hide-threads`**\
  Leave threads out.

### How it is drawn

- **`-A`**, **`--ascii`**, **`-G`**, **`--vt100`**, **`-U`**, **`--unicode`**\
  Draw branches with ASCII, with the line set of a VT100, or with Unicode. Without one of these, a terminal whose locale is UTF-8 gets Unicode, and all else gets ASCII.

- **`-C age`**, **`--color=age`**\
  Color labels by the time since the process started: green below a minute, yellow below an hour, and red after that.

- **`-h`**, **`--highlight-all`**, **`-H PID`**, **`--highlight-pid=PID`**\
  Highlight pstree or PID, with its ancestors, in bold. `-H` is an error where TERM does not name a terminal that is known. Where that terminal has no bold text, such as dumb, nothing is highlighted.

- **`-l`**, **`--long`**\
  Do not cut lines. Without it a line ends with a + in the last column, which is that of COLUMNS, of the terminal, or 132.

- **`--help`**, **`-V`**, **`--version`**\
  Show the options or the version.

## Limits

These differ from the original on purpose.

- With `-g`, `-H`, or `-C`, branches that show different things stay apart. The original draws them as one, with the group or the color of the first.
- An argument that does not fit is cut with a +. The original leaves out the space before it, or ends with dots.
- Empty arguments are shown as a space.
- With `-N`, processes whose namespace may not be read are under \[0], for unknown.
- A cut never splits a character, and turns bold, colors, and the VT100's line set off.

## Where it works

Threads are shown on Linux and Breenix only. On FreeBSD and macOS there are no namespaces, so `-N` fails and `-S` shows nothing, and there are no labels for `-Z`.

On FreeBSD the kernel is process 0 and the parent of init, so `-s` starts there. Without an operand the tree still starts at init.

## Related

[ps(1)](ps.md), [pgrep(1)](pgrep.md), [lsns(8)](lsns.md)

[Manual page](../../userland/man/pages/man1/pstree.1) · [All commands](README.md)
