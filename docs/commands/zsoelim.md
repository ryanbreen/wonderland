<!-- Written by `python3 scripts/command-pages.py` from userland/man/pages/man1/zsoelim.1. Do not edit it by hand. -->

# zsoelim

Satisfy the include requests of a manual page.

Compared with **man-db 2.13.1**, the version in Debian 13, in all of its [17 test cases](../../userland/zsoelim/suite).

> [!NOTE]
> **Limits:** A compressed file may expand to 64 MiB at most, and so may a file with the files that it includes. A larger one is an error, so that a small file cannot use up the memory.

## Examples

Read a page that includes others.

```sh
zsoelim man1/foo.1 | nroff -man
```

## Usage

```
zsoelim [-Cd] [FILE]...
```

Copy each FILE, or standard input, to standard output, with the contents of the named file in place of each line of the form

```
.so name
```

An included file may include others. A FILE of `-` is standard input. All of the files may be compressed, and an included one is also found by its name without the compression suffix.

A name is looked for in the current directory first, and then in the hierarchies of MANPATH, or those that [manpath(1)](manpath.md) finds. There, a name such as man1/other.1 is one from the top of a hierarchy, and one such as other.1 is in the directory of its section.

Requests with `.lf` tell the formatter each file's name and line number, so that its messages are about the original files. A request whose file is missing, or is not a regular file, is reported and copied as it is. Requests in macro definitions are copied as they are.

## Options

- **`-C`**, **`--compatible`**\
  Accepted for compatibility.

- **`-d`**, **`--debug`**\
  Name each file that is read on standard error.

- **`-?`**, **`-h`**, **`--help`**\
  Show the help and exit.

- **`--usage`**\
  Show the synopsis and exit.

- **`-V`**, **`--version`**\
  Show the version and exit.

## Exit status

0 on success, even when an include request failed, 1 for a usage error, and 2 when files include each other without an end or hold too much text.

## Related

[man(1)](man.md), [manpath(1)](manpath.md), [nroff(1)](nroff.md)

[Manual page](../../userland/man/pages/man1/zsoelim.1) · [All commands](README.md)
