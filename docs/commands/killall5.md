<!-- Written by `python3 scripts/command-pages.py` from userland/man/pages/man8/killall5.8. Do not edit it by hand. -->

# killall5

Signal processes outside this session.

Compared with **sysvinit 3.14**, the version in Debian 13, in all of its [1 test case](../../userland/killall5/suite).

[Where it works](#where-it-works) says how the systems differ.

## Usage

```
killall5 [-SIGNAL] [-o PID[,PID...]]...
```

Specify a signal number, for example `-15` for TERM. The default is KILL. Each `-o` adds omissions. The command excludes PID 1, kernel threads, zombies, and its own session. It visits one process at a time.

## Exit status

Return zero if a signal was delivered, two if none was delivered, and one for invalid arguments or a process table error.

## Where it works

macOS and FreeBSD have no `/proc`, so killall5 signals nothing there and returns 1.

[Manual page](../../userland/man/pages/man8/killall5.8) · [All commands](README.md)
