<!-- Written by `python3 scripts/command-pages.py` from userland/man/pages/man1/dircolors.1. Do not edit it by hand. -->

# dircolors

Translate file color rules into shell commands.

Compared with **GNU Coreutils 9.7**, the version in Debian 13, in 12 of its [13 test cases](../../userland/dircolors/suite).

## Examples

Print the shell commands that set the colors of a file.

```sh
dircolors -b colors
```

## Usage

```
dircolors [OPTION]... [FILE]
```

Read rules from FILE, from standard input for `-` or from the built-in database. The output is shell text. Printing it alone leaves `LS_COLORS` unchanged.

The built-in database has the terminals, the kinds of files, and the 139 endings of GNU dircolors, and the terminals of Breenix.

## Options

- **`-b`**, **`--sh`**, **`--bourne-shell`**\
  Write an assignment followed by an export.

- **`-c`**, **`--csh`**, **`--c-shell`**\
  Write a setenv command instead. Choose only one shell style.

- **`-p`**, **`--print-database`**\
  List the built-in rules for editing.

- **`--print-ls-colors`**\
  Preview the colors for the selected entries.

## Related

[ls(1)](ls.md)

[Manual page](../../userland/man/pages/man1/dircolors.1) · [All commands](README.md)
