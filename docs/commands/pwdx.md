<!-- Written by `python3 scripts/command-pages.py` from userland/man/pages/man1/pwdx.1. Do not edit it by hand. -->

# pwdx

Show the working directories of running processes.

Compared with **procps 4.0.4**, the version in Debian 13, in all of its [3 test cases](../../userland/pwdx/suite).

## Examples

Print the working directory of process 1.

```sh
pwdx 1
```

## Usage

```
pwdx PID...
```

Supply one or more numeric process IDs. Each result pairs an ID with the path reached through its working directory link in `/proc`. Missing processes and unreadable links produce diagnostics.

## Related

[pwd(1)](pwd.md), [ps(1)](ps.md)

[Manual page](../../userland/man/pages/man1/pwdx.1) · [All commands](README.md)
