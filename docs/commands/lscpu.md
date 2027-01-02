<!-- Written by `python3 scripts/command-pages.py` from userland/man/pages/man1/lscpu.1. Do not edit it by hand. -->

# lscpu

Show the processors and how they are arranged.

Compared with **util-linux 2.41.5**, the version in Debian 13, in 38 of its [46 test cases](../../userland/lscpu/suite).

**[Where it works](#where-it-works):** Linux: yes · macOS: no · FreeBSD: with fewer fields · Breenix: yes

> [!NOTE]
> **Limits:** The fields that the kernel has for s390 alone, such as the dispatching mode and the machine's type, and the names of processors other than x86 and Arm are not in the summary. The columns for books, drawers, polarization, addresses, and configuration are there.

**On this page:** [Examples](#examples) · [Usage](#usage) · [Options](#options) · [Files](#files) · [Notes](#notes) · [Where it works](#where-it-works) · [Related](#related)

## Examples

Show which core and socket each processor belongs to.

```sh
lscpu -e=CPU,CORE,SOCKET
```

Describe the caches in JSON.

```sh
lscpu -J -C
```

## Usage

```
lscpu [OPTION]...
```

Without `-e`, `-p`, or `-C`, print a summary: the architecture, the processors that are on line, their maker and model, how many threads share a core and cores share a socket, their speed and features, the caches, the NUMA nodes, and what the kernel says of each known vulnerability. A machine that mixes processors has a block for each model.

## Options

- **`-e`**, **`--extended[=LIST]`**\
  Print a table with a line for each processor. LIST names its columns, separated by commas. With a plus sign before it, it adds to the usual ones, which are the columns the machine has something to say in.

- **`-p`**, **`--parse[=LIST]`**\
  Print the same for programs, separated by commas, below lines that start with a number sign. Without LIST the columns are the processor, core, socket, and node, an empty one, and one for each cache.

- **`-C`**, **`--caches[=LIST]`**\
  Print a table of the caches: the size of one, the size of all, the ways, type, level, sets, partitions, and line size.

- **`-H`**, **`--list-columns`**\
  List the columns that LIST can name.

- **`--output-all`**\
  Print every column.

- **`-a`**, **`--all`**, **`-b`**, **`--online`**, **`-c`**, **`--offline`**\
  Print all processors, those on line, or those off line. The table shows all, and `-p` those on line, unless told otherwise.

- **`-B`**, **`--bytes`**\
  Print sizes in bytes.

- **`-J`**, **`--json`**\
  Print the summary or a table as JSON. `-p` is not changed by it.

- **`-r`**, **`--raw`**\
  Print a table without alignment, with a space in a cell as \\x20.

- **`-s`**, **`--sysroot DIR`**\
  Read the files of another machine, copied to DIR/proc and DIR/sys.

- **`-x`**, **`--hex`**\
  Print sets of processors as hexadecimal masks.

- **`-y`**, **`--physical`**\
  Print the numbers the hardware gives cores, sockets, books, and drawers, in place of numbers that count from zero.

- **`--hierarchic[=WHEN]`**\
  Indent the summary by subject. WHEN is `auto`, for a terminal alone and the default, `always`, the default of the bare option, or `never`.

- **`-h`**, **`--help`**, **`-V`**, **`--version`**\
  Print the options or the version.

## Files

- **`/proc/cpuinfo`**\
  The model, speed, and features of each processor.

- **`/sys/devices/system/cpu`**\
  The processors on line, their cores, sockets, caches, and frequencies, and the vulnerabilities.

- **`/sys/devices/system/node`**\
  The NUMA nodes.

- **`/sys/firmware/dmi/tables/DMI`**\
  The firmware's names for the processors, and on Arm the number of sockets. Only the administrator can read it. lscpu does not read it with `-s`.

## Notes

On an Arm machine whose firmware has no table of the topology, the kernel counts each cluster as a socket. The summary then says clusters, and gives the sockets that the firmware lists, or a hyphen.

The hypervisor is known on x86 by the name it gives through CPUID, for KVM, Microsoft, VMware, and Xen, and elsewhere for VirtualBox alone.

## Where it works

On a system without `/sys/devices/system/cpu` lscpu reads `/proc/cpuinfo` alone. It then has no caches, frequencies, NUMA nodes, or vulnerabilities to show, takes every processor that is listed to be on line, and shows a hyphen for the sockets when the system does not say which one a processor is in. Breenix has the directory, with its processors, their cores, sockets, and caches, and its one NUMA node, but no frequencies or vulnerabilities. It leaves out a cache that the processor does not describe. On x86-64 lscpu takes the cores, sockets, and caches from CPUID. An older Breenix lists no node.

On FreeBSD the model and the number of processors and threads come from sysctl(3), which has no vendor, flags, or caches in that form, so lscpu leaves those out. FreeBSD says which processors share a cache, not which socket they are in. When all of them share one, they are in one socket. macOS has no list of processors that lscpu can read, so there it fails unless `-s` names a directory.

## Related

[chcpu(8)](chcpu.md), [nproc(1)](nproc.md), [taskset(1)](taskset.md)

[Manual page](../../userland/man/pages/man1/lscpu.1) · [All commands](README.md)
