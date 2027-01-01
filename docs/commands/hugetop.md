<!-- Written by `python3 scripts/command-pages.py` from userland/man/pages/man1/hugetop.1. Do not edit it by hand. -->

# hugetop

Show the huge pages of the system and of each process.

Compared with **procps 4.0.7** in all of its [10 test cases](../../userland/hugetop/suite).

**On this page:** [Examples](#examples) · [Usage](#usage) · [Options](#options) · [Exit status](#exit-status) · [Files](#files) · [Notes](#notes) · [Related](#related)

## Examples

Show once how the huge pages are used, for each memory node, in readable sizes.

```sh
hugetop -o -n -H
```

## Usage

```
hugetop [-d secs] [-n] [-o] [-H]
```

hugetop shows the huge page pools and the processes that hold huge pages. The first line is the program name and the time. The summary follows: one line for all nodes together, or one per NUMA node with `-n`, each pool as its page size and its free and total pages, as in

node(s): 2.0Mi `-` 5/8, 1.0Gi `-` 1/2

Then come the processes that hold huge pages, each with its process ID, its shared and private huge pages in KiB, and its command name. A process can change its name, so a question mark stands for each control character in it.

Without `-o`, hugetop redraws the display on the terminal every few seconds until q is typed or it is interrupted. With `-o`, it writes the display once to the standard output; lines are cut to the terminal's width, or to 80 columns when the output is not a terminal.

## Options

- **`-d`**, **`--delay secs`**\
  Redraw every *secs* seconds, a positive whole number. The default is 3.

- **`-n`**, **`--numa`**\
  Show a summary line for each NUMA node.

- **`-o`**, **`--once`**\
  Write the display once and exit.

- **`-H`**, **`--human`**\
  Show the processes' huge pages in units (Ki, Mi, Gi, and so on) that keep the number to three characters, rounded down.

- **`-h`**, **`--help`**\
  Show the help and exit.

- **`-V`**, **`--version`**\
  Show the version and exit.

## Exit status

0 on success, and 1 when an argument is refused, the system has no per-node huge page attributes, or the terminal cannot be used.

## Files

- **`/sys/devices/system/node/node*/hugepages/hugepages-*kB/`**\
  Each node's pools, with `nr_hugepages` and `free_hugepages`.

- **`/proc/*/smaps_rollup`**\
  Each process's `Shared_Hugetlb` and `Private_Hugetlb` totals.

## Notes

A system that lists no NUMA nodes, or a node without the *hugepages* directory, has no per-node huge page attributes, and hugetop writes “Per NUMA node huge page attributes not supported” and exits 1. Breenix lists one node, whose pool of huge pages is empty. An older Breenix lists none, so hugetop answers so there.

Another user's processes are shown only to root, as the kernel keeps their totals to their owner.

The reference adds the nodes' pools by their place in each node's directory. That gives wrong sums when the nodes do not have the same page sizes; here the sizes are matched. It also draws for 80 columns until the terminal's size changes, and here the first display already has the terminal's width.

## Related

proc(5), [top(1)](top.md)

[Manual page](../../userland/man/pages/man1/hugetop.1) · [All commands](README.md)
