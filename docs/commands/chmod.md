<!-- Written by `python3 scripts/command-pages.py` from userland/man/pages/man1/chmod.1. Do not edit it by hand. -->

# chmod

Change permission bits.

Compared with **GNU Coreutils 9.7**, the version in Debian 13, in all of its [16 test cases](../../userland/chmod/suite).

> [!NOTE]
> **Limits:** With `-P` and without `-R`, chmod changes the file that a symbolic link leads to, and a MODE in letters starts from the mode of that file. The original starts from the mode of the link itself, which is 777 on Linux, so there chmod `-P` g+s makes any file 2777.

## Examples

Let the owner run a script, and let nobody else change it.

```sh
chmod u+x,go-w build.sh
```

Let only the owner read and write a file.

```sh
chmod 600 secrets
```

## Usage

```
chmod [OPTION]... MODE FILE...
```

Give an octal mode such as 640 or comma-separated edits. Select owner, group, others or all with u, g, o or a. Add, remove or assign permissions with +, `-` or = and letters such as r, w and x.

## Options

- **`--reference=FILE`**\
  Take the new value from FILE instead of supplying it separately.

- **`-R`**, **`-H`**, **`-L`**, **`-P`**\
  Recurse with `-R`. When walking follow operand links only with `-H`, all links with `-L` or none with `-P`.

- **`-h`**, **`--no-dereference`**, **`--dereference`**\
  Use `-h` to leave both a symbolic link and its target unchanged. Use `--dereference` for the target. With `-R`, explicit `--dereference` conflicts with `-P`.

- **`--preserve-root`**, **`--no-preserve-root`**\
  Forbid or allow a recursive operation on /.

- **`-v`**, **`-c`**, **`-f`**, **`--quiet`**\
  Report every decision, report changes only or silence file errors.

## Notes

With `-R`, chmod looks each file up in its open directory, and enters a directory only if it is still the one that it looked at. So when somebody puts a link in the place of a directory meanwhile, chmod says that it cannot read the directory, and changes nothing behind the link. That does not hold for `-L`, which follows every link. Do not use `-L` on directories that others can change.

## Related

[chown(1)](chown.md), [stat(1)](stat.md)

[Manual page](../../userland/man/pages/man1/chmod.1) · [All commands](README.md)
