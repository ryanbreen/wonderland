<!-- Written by `python3 scripts/command-pages.py` from userland/man/pages/man1/pidof.1. Do not edit it by hand. -->

# pidof

Look up process IDs by program name.

Compared with **sysvinit 3.14**, the version in Debian 13, in 10 of its [11 test cases](../../userland/pidof/suite).

## Examples

Print the number of one process with this name.

```sh
pidof -s screen
```

Find the server that this link leads to, whatever its processes are called.

```sh
pidof /usr/sbin/cron
```

## Usage

```
pidof [OPTION]... NAME...
```

Look up each program in turn. By default write the matching IDs separated by spaces.

A *NAME* is what the program was started as, with or without its folder. One that starts with a slash means the file at that path instead, and a link leads to its file. Where one file holds many of Wonderland's commands, only processes of the command that the path names are found. A process stays with its path, and with each link to it, when an upgrade replaces the file. The original then finds by a link only what was started by the path of that link.

## Options

- **`-s`**, **`-q`**, **`-o LIST`**\
  Keep one result per name, return only status or omit comma-separated IDs. %PPID stands for the parent ID. An ID is read from its leading digits, so a value without any omits no process.

- **`-c`**, **`-t`**, **`-w`**, **`-x`**\
  With `-c` a privileged caller sees only processes with the same root. Other callers get the usual search. Use `-t` to include threads, `-w` to allow empty command lines or `-x` to look for interpreted scripts. With `-x` a path finds only what was started by that path, and no other script of its name.

- **`-n`**, **`-z`**\
  With `-z`, zombies are found too, by the name that ps shows for them. `-n`, which keeps the original from asking for the status of programs on a network, changes nothing.

- **`-S SEP`**, **`-d SEP`**\
  Set the separator. An empty separator requests NUL.

## Related

[pgrep(1)](pgrep.md), [ps(1)](ps.md)

[Manual page](../../userland/man/pages/man1/pidof.1) · [All commands](README.md)
