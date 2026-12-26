<!-- Written by `python3 scripts/command-pages.py` from userland/man/pages/man1/rm.1. Do not edit it by hand. -->

# rm

Remove file names and directory trees.

Compared with **GNU Coreutils 9.7**, the version in Debian 13, in all of its [29 test cases](../../userland/rm/suite).

## Examples

Remove a file after a question.

```sh
rm -i draft.old
```

Remove a directory and all that is in it.

```sh
rm -r build
```

## Usage

```
rm [OPTION]... FILE...
```

Removing a symbolic link leaves its target in place. The names . and .. are refused. A slash after a link means the directory that it leads to: rm `-r` LINK/ removes everything in that directory. The link and the directory itself stay, with an error unless `-f` is given. rm `-d` LINK/ removes nothing.

## Options

- **`-r`**, **`-R`**, **`--recursive`**\
  Remove children before their directories. Use `-d` for empty directories only. An empty directory can be removed without permission to read it. With `-d`, and where rm would ask, it asks whether to attempt that.

- **`-i`**, **`-I`**, **`--interactive[=WHEN]`**\
  Ask for each removal or ask once for recursion or more than three files. WHEN is always, once, or never. A yes is an answer that matches the yesexpr of `LC_MESSAGES` in the locale: it starts with y in C, and with y, 1, or + in `en_US.UTF-8`. The end of the input is a no in every locale. A no for a file still leads to the question about its directory, and a yes there fails, because the directory is not empty. Without these options, and with a terminal as standard input, rm asks before it removes a file or enters a directory that you may not write to.

- **`-f`**, **`--force`**\
  Skip missing names without error and turn off prompts. A name below a file that is not a directory counts as missing.

- **`--one-file-system`**, **`--preserve-root[=all]`**\
  Stay on the starting device during recursion. Root protection covers / and with all also checks operand mount boundaries. `--no-preserve-root` disables that protection.

- **`-v`**, **`--verbose`**\
  Report removed names.

## Related

[rmdir(1)](rmdir.md), [unlink(1)](unlink.md)

[Manual page](../../userland/man/pages/man1/rm.1) · [All commands](README.md)
