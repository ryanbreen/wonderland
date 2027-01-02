<!-- Written by `python3 scripts/command-pages.py` from userland/man/pages/man8/sysctl.8. Do not edit it by hand. -->

# sysctl

Read or change kernel parameters.

Compared with **procps 4.0.4**, the version in Debian 13, in 24 of its [28 test cases](../../userland/sysctl/suite).

**Where it works:** Linux: yes · macOS: no · FreeBSD: no · Breenix: yes

> [!NOTE]
> See [Differences](#differences) for what is missing or different.
>
> **Limits:** The keys are files of `/proc/sys`, which Linux and Breenix have. macOS and FreeBSD don't, and every request there fails. Their own sysctl reads other names.
>
> vm.stat\_refresh is never listed, because reading it makes the kernel gather its counters. Name it to read it.

**On this page:** [Examples](#examples) · [Usage](#usage) · [Options](#options) · [Differences](#differences) · [File format](#file-format) · [Exit status](#exit-status) · [Related](#related)

## Examples

Print the names of all settings.

```sh
sysctl -a -N
```

Show what the system's files would set, and set nothing.

```sh
sysctl --dry-run --system
```

## Usage

```
sysctl [OPTION]... KEY[=VALUE]...
sysctl -p [FILE]...
sysctl --system
```

Read named values under `/proc/sys`, or write them, which needs permission. A KEY is a path below `/proc/sys` with dots or slashes between its parts. The first of them in the name says which. In a name with dots, a slash stands for a dot inside a part, as in net.ipv4.conf.eth0/1.forwarding for the interface eth0.1. A KEY that is a directory shows what is below it.

A value of more than one line has every line shown under the name. A key that is only written, such as net.ipv4.route.flush, shows nothing.

## Options

- **`-a`**, **`-A`**, **`-X`**, **`--all`**\
  Show every key. What can't be read is reported and leaves the exit status at 0.

- **`--deprecated`**\
  Show `base_reachable_time` and `retrans_time` in listings too. Names that end in `_ms` replaced them. Without this option they show only when asked for by name.

- **`-r`**, **`--pattern ERE`**\
  Take only names that match an extended regular expression.

- **`-n`**, **`--values`**\
  Show values without names.

- **`-N`**, **`--names`**\
  Show names without values.

- **`-b`**, **`--binary`**\
  Show values without names, and without their newlines.

- **`-e`**, **`--ignore`**\
  Skip unknown names.

- **`-w`**, **`--write`**\
  Take every operand as an assignment.

- **`-q`**, **`--quiet`**\
  Don't show what was written.

- **`--dry-run`**\
  Show what would be written, also with `-q`, and write nothing.

- **`-p`**, **`-f`**, **`--load[=FILE]`**\
  Make the settings in each FILE, by default `/etc/sysctl.conf`. A FILE of `-` is standard input. A FILE that doesn't exist is taken as a pattern.

- **`--system`**\
  Make the settings in the files that end in `.conf` in `/etc/sysctl.d`, `/run/sysctl.d`, `/usr/local/lib/sysctl.d`, `/usr/lib/sysctl.d`, and `/lib/sysctl.d`, and then in `/etc/sysctl.conf`. Of files with the same name, only the one in the first of these directories counts. They are read in the order of their names. Unknown keys are skipped, but a missing or empty `/proc/sys`, where no key is known, is an error.

- **`-o`**, **`-x`**\
  No effect, as in the original.

- **`-d`**, **`-h`**, **`--help`**\
  Show a summary of the options.

- **`-V`**, **`--version`**\
  Show the version.

## Differences

The original counts some failures of lines that start with `-` in the exit status, and shows others as if the value had been set. It applies `-r` to the files of `-p` but not to those of `--system`, and exits with 1 when `-r` takes no assignment. Here `-r` applies to both, and taking none is no error. With `--system` it says nothing about a missing or empty `/proc/sys`, or about a directory in the place of a file.

## File format

A line is KEY = VALUE. Blank lines and lines that start with # or ; are comments. A line that starts with `-` may fail: the reason is reported, and doesn't change the exit status. Every file is read before the first setting is made.

The parts of a KEY may be patterns as in glob(7), but a pattern never stands for more than one part. The line sets each key that matches, except those that another line of any of the files names without a pattern, before or after it. `-KEY` without a value sets nothing, and only keeps patterns away from that KEY. A pattern that matches no key is no error:

```
net.ipv4.conf.*.rp_filter = 1
net.ipv4.conf.eth0.rp_filter = 2
-net.ipv4.conf.lo.rp_filter
```

## Exit status

0 for success, and 1 when a key is unknown, can't be read, or can't be written, or a file can't be read. A key that the kernel offers only for reading is reported, and leaves the status at 0, as in the original. So is an option that there is not, and the help follows on the standard output.

## Related

[dmesg(1)](dmesg.md)

[Manual page](../../userland/man/pages/man8/sysctl.8) · [All commands](README.md)
