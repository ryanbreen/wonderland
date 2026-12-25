<!-- Written by `python3 scripts/command-pages.py` from userland/man/pages/man1/setpgid.1. Do not edit it by hand. -->

# setpgid

Run a command in a new process group.

Not compared with an original yet. It has [2 test cases](../../userland/setpgid/suite).

## Usage

```
setpgid [-f] PROGRAM [ARG]...
```

Become a process group leader before executing PROGRAM. With `-f` or `--foreground`, also give the group control of the controlling terminal when present.

## Options

```
-f, --foreground
-h, --help
-V, --version
```

[Manual page](../../userland/man/pages/man1/setpgid.1) · [All commands](README.md)
