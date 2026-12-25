<!-- Written by `python3 scripts/command-pages.py` from userland/man/pages/man8/telinit.8. Do not edit it by hand. -->

# telinit

Ask the service supervisor to change level.

Compared with **sysvinit 3.14**, the version in Debian 13, in all of its [6 test cases](../../userland/telinit/suite).

**Where it works:** Linux: no · macOS: no · FreeBSD: no · Breenix: yes

> [!NOTE]
> **Limits:** The levels A, B, C, and U, and the options `-t` and `-e`, are not accepted.

## Usage

```
telinit LEVEL
```

The init client sends one request over the supervisor control socket and checks the reply. Use Q to reload service definitions, 1 or S for maintenance, and 2 through 5 for multi-user levels. Level 0 halts the system, and 6 restarts it. Only root can use it, and the supervisor checks the caller's credentials too.

## Systems

Only the init of Breenix is asked, through `/run/breenix/svc.sock`. On Linux, macOS, and FreeBSD another init runs the system, and telinit cannot ask it: every request is refused with a message, and the exit status is 1.

## Related

[runlevel(8)](runlevel.md), [shutdown(8)](shutdown.md), and [halt(8)](halt.md)

[Manual page](../../userland/man/pages/man8/telinit.8) · [All commands](README.md)
