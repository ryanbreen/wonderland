<!-- Written by `python3 scripts/command-pages.py` from userland/man/pages/man1/pmap.1. Do not edit it by hand. -->

# pmap

List the memory mappings of processes.

Compared with **procps 4.0.4**, the version in Debian 13, in all of its [5 test cases](../../userland/pmap/suite).

[Where it works](#where-it-works) says how the systems differ.

> [!NOTE]
> **Differences:** The pmap of procps has no `-k`. It ignores `-A` with `-X` and `-XX`, and with `-x`, its totals of resident and dirty memory are those of all mappings. A process of another user ends in status 1 without a message there. In a UTF-8 locale, it writes question marks for accented letters in the name of a file.

**On this page:** [Examples](#examples) · [Usage](#usage) · [Options](#options) · [Configuration](#configuration) · [Exit status](#exit-status) · [Where it works](#where-it-works) · [Related](#related)

## Examples

Show the memory of process 1, piece by piece.

```sh
pmap -x 1
```

## Usage

```
pmap [-x | -d | -X | -XX | -c | -C FILE] [-kpq] [-A LOW[,HIGH]] PID...
pmap -n | -N FILE
```

For each PID, print the command line, and then a line for each mapping with its address, size, access, and name, and the total size. PID can also be written as `/proc/PID`. The name of a mapping is the last part of the name of its file, \[ anon ] for memory without a file, \[ stack ], or \[ `shmid=ID` ] for a segment of shared memory. Memory counts are in units of 1024 bytes.

## Options

- **`-x`**, **`--extended`**\
  Show how much of each mapping is resident, and how much of that is dirty.

- **`-d`**, **`--device`**\
  Show the offset in the file, and the device number of the file system it is on.

- **`-X`**\
  Show the counters of each mapping in `/proc/PID/smaps`, except its page sizes, the shared and private memory, AnonHugePages, and the flags. The fields are those that the kernel has.

- **`-XX`**\
  Show every field.

- **`-c`**, **`--read-rc`**\
  Show the fields that `~/.pmaprc` names.

- **`-C FILE`**, **`--read-rc-from=FILE`**\
  Show the fields that FILE names. See [Configuration](#configuration).

- **`-n`**, **`--create-rc`**\
  Write a `~/.pmaprc` that names every field in a comment. A file that is there stays, and the exit status is 1.

- **`-N FILE`**, **`--create-rc-to=FILE`**\
  Write such a FILE.

- **`-A LOW[,HIGH]`**, **`--range=LOW[,HIGH]`**\
  Show only the mappings that have an address from LOW to HIGH, in hexadecimal. Without the comma, HIGH is LOW. Without LOW or HIGH beside a comma, that end is open.

- **`-p`**, **`--show-path`**\
  Show the whole path of each file.

- **`-q`**, **`--quiet`**\
  Print no headings and no totals.

- **`-k`**, **`--use-kernel-name`**\
  Show names such as \[heap] and \[vdso] as the kernel gives them. `-X` and `-XX` always do.

- **`-h`**, **`--help`**, **`-V`**, **`--version`**\
  Show the options or the version.

Only one of `-c`, `-C`, `-d`, `-n`, `-N`, `-x`, and `-X` can be given.

## Configuration

A file for `-c` and `-C` has two sections. Below \[Fields Display] is one field on each line, as Rss or VmFlags, by its name in `/proc/PID/smaps` or as Perm, Offset, Device, Inode, or Mapping. The address is always shown, and the order is that of `-XX`. Below \[Mapping] the word ShowPath asks for whole paths. A # starts a comment. A field that the kernel does not have is passed over. At a line with an error, pmap names it, and goes on with what came before it.

## Exit status

Zero is success. 1 is an error, among them a process of another user. 42 means that a process was not there.

## Where it works

On macOS and FreeBSD, `-x` is refused, because these systems do not tell how much of a mapping is resident. There `-X`, `-XX`, `-c`, and `-C` have only the address, access, offset, device, inode number, and name.

## Related

[ps(1)](ps.md), [top(1)](top.md)

[Manual page](../../userland/man/pages/man1/pmap.1) · [All commands](README.md)
