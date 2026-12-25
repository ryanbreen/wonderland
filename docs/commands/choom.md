<!-- Written by `python3 scripts/command-pages.py` from userland/man/pages/man1/choom.1. Do not edit it by hand. -->

# choom

Show or change a process's out-of-memory adjustment.

Compared with **util-linux 2.41.5**, the version in Debian 13, in all of its [17 test cases](../../userland/choom/suite).

> [!NOTE]
> **Limits:** Breenix keeps the adjustment in `/proc/PID/oom_score_adj` but has no out-of-memory killer and no `/proc/PID/oom_score`, so showing a process with `-p` alone reports that the score cannot be read.

## Examples

Run a build that the system ends sooner than other programs when memory runs out.

```sh
choom -n 500 -- make
```

## Usage

```
choom -p PID
choom -n NUMBER -p PID
choom -n NUMBER [--] COMMAND [ARGUMENT]...
```

The adjustment, from `-1000` to 1000, tells the out-of-memory killer how to weigh a process: `-1000` exempts it and 1000 makes it the first choice. Lowering an adjustment below the process's floor needs privilege.

## Options

- **`-n`**, **`--adjust NUMBER`**\
  The new adjustment. With a command, choom sets its own adjustment and then runs the command, which inherits it.

- **`-p`**, **`--pid PID`**\
  The process to show or change. Alone, it prints the process's score and adjustment.

## Related

proc(5)

[Manual page](../../userland/man/pages/man1/choom.1) · [All commands](README.md)
