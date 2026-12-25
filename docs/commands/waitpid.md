<!-- Written by `python3 scripts/command-pages.py` from userland/man/pages/man1/waitpid.1. Do not edit it by hand. -->

# waitpid

Wait for arbitrary processes to exit.

Compared with **util-linux 2.41.5**, the version in Debian 13, in all of its [19 test cases](../../userland/waitpid/suite).

## Examples

Wait for a process to end, but for no more than 30 seconds.

```sh
waitpid -t 30 1234
```

## Usage

```
waitpid [OPTION]... PID...
```

Wait until each PID has exited. The processes need not be children of waitpid, so their exit statuses are not reported.

## Options

- **`-v`**, **`--verbose`**\
  Say when each process finishes, or that the time ran out.

- **`-t`**, **`--timeout SECONDS`**\
  Wait at most this long. Zero waits without a limit.

- **`-e`**, **`--exited`**\
  Skip a PID that has already exited instead of failing.

- **`-c`**, **`--count COUNT`**\
  Stop once this many of the processes have exited.

## Exit status

0 when the processes exited, 1 on an error, 2 when the system cannot watch processes, and 3 when the time ran out.

## Related

[kill(1)](kill.md), wait(1)

[Manual page](../../userland/man/pages/man1/waitpid.1) · [All commands](README.md)
