<!-- Written by `python3 scripts/command-pages.py` from userland/man/pages/man1/pidof.1. Do not edit it by hand. -->

# pidof

Look up process IDs by program name.

Compared with **sysvinit 3.14**, the version in Debian 13, in 10 of its [11 test cases](../../userland/pidof/suite).

## Examples

Print the number of one process with this name.

```sh
pidof -s screen
```

## Usage

```
pidof [OPTION]... NAME...
```

Look up each program in turn. By default write the matching IDs separated by spaces.

## Options

- **`-s`**, **`-q`**, **`-o LIST`**\
  Keep one result per name, return only status or omit comma-separated IDs. %PPID stands for the parent ID. An ID is read from its leading digits, so a value without any omits no process.

- **`-c`**, **`-t`**, **`-w`**, **`-x`**\
  With `-c` a privileged caller sees only processes with the same root. Other callers get the usual search. Use `-t` to include threads, `-w` to allow empty command lines or `-x` to look for interpreted scripts.

- **`-n`**, **`-z`**\
  With `-z`, zombies are found too, by the name that ps shows for them. `-n`, which keeps the original from reading programs on a network, changes nothing: pidof never reads a program's file.

- **`-S SEP`**, **`-d SEP`**\
  Set the separator. An empty separator requests NUL.

## Related

[pgrep(1)](pgrep.md), [ps(1)](ps.md)

[Manual page](../../userland/man/pages/man1/pidof.1) · [All commands](README.md)
