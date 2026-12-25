<!-- Written by `python3 scripts/command-pages.py` from userland/man/pages/man1/snice.1. Do not edit it by hand. -->

# snice

Set the nice value of selected processes.

Compared with **procps 4.0.4**, the version in Debian 13, in all of its [4 test cases](../../userland/snice/suite).

## Usage

```
snice [+N|-N] [-n] [-i] [-v] EXPRESSION ...
```

Set the nice value to +4 by default. Give a signed value to override it. A negative value such as `-9` normally requires privilege.

Select by effective user with `-u` USER, terminal with `-t` TTY, process number with `-p` PID, or command name with `-c` NAME. Repeated selectors of the same kind allow alternatives. A process must match every kind supplied.

Use `-n` to list matches without making changes, `-v` for details, and `-i` to confirm each change.

## Related

[kill(1)](kill.md), [ps(1)](ps.md), [renice(1)](renice.md)

[Manual page](../../userland/man/pages/man1/snice.1) · [All commands](README.md)
