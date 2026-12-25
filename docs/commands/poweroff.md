<!-- Written by `python3 scripts/command-pages.py` from userland/man/pages/man8/poweroff.8. Do not edit it by hand. -->

# poweroff

Turn off the system.

Compared with **sysvinit 3.14**, the version in Debian 13, in 1 of its [2 test cases](../../userland/poweroff/suite).

**Where it works:** Linux: no · macOS: no · FreeBSD: no · Breenix: yes

> [!NOTE]
> **Limits:** The options `-h` and `-i` are refused with the usage: disks are not put in stand-by, and network interfaces are not taken down first.

## Usage

```
poweroff [-fpwdn]
```

Ask PID 1 to power off. Use `-p` to turn a halt into power-off. Use `-f` to skip orderly service stops. PID 1 must still reap other processes before calling the kernel.

Use `-w` to append only the shutdown record to `/var/log/wtmp`. Use `-d` to omit the record or `-n` to omit both the user-space sync and the record. The kernel still enforces its storage barrier.

Only root may write the record or stop the system; other callers are refused before PID 1 is asked. `-w` with `-d` or `-n` records nothing and needs no privilege. An operand or another option prints the usage on standard error and exits 1.

## Systems

Only the init of Breenix is asked, through `/run/breenix/svc.sock`. On Linux, macOS, and FreeBSD another init runs the system, and poweroff cannot ask it: the request is refused with a message, the system keeps running, and the exit status is 1. Use the poweroff of that system there. This is so with `-f` too, which never calls the kernel itself. Only `-w` writes its record there as well.

## Related

init(8), [shutdown(8)](shutdown.md), and [last(1)](last.md)

[Manual page](../../userland/man/pages/man8/poweroff.8) · [All commands](README.md)
