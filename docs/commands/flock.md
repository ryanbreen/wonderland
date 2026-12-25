<!-- Written by `python3 scripts/command-pages.py` from userland/man/pages/man1/flock.1. Do not edit it by hand. -->

# flock

Run a command while holding a file lock.

Compared with **util-linux 2.41.5**, the version in Debian 13, in all of its [9 test cases](../../userland/flock/suite).

## Examples

Read a file while no other command holds the lock, or fail at once.

```sh
flock -n report.lock cat report
```

## Usage

```
flock [OPTION]... FILE COMMAND [ARG]...
```

Wait for an exclusive lock before launching the command. After FILE use `-c` SCRIPT for a shell command. A lone numeric operand acts on an open descriptor. Use `--fd` FD with a command to lock an existing descriptor.

## Options

- **`-x`**, **`-e`**, **`-s`**, **`-u`**\
  Request exclusive access with `-x` or `-e`, shared access with `-s` or unlock with `-u`.

- **`-n`**, **`--nb`**, **`-w SECONDS`**, **`--wait SECONDS`**, **`-E CODE`**\
  Fail immediately on contention, bound the wait or set the conflict status (default one).

- **`-o`**, **`-F`**\
  Close the descriptor in the child or replace the locker with the command. These options conflict.

- **`--verbose`**\
  Report how long acquisition took.

## Related

[setsid(1)](setsid.md)

[Manual page](../../userland/man/pages/man1/flock.1) · [All commands](README.md)
