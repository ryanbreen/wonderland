<!-- Written by `python3 scripts/command-pages.py` from userland/man/pages/man8/reboot.8. Do not edit it by hand. -->

# reboot

Restart the system.

Compared with **sysvinit 3.14**, the version in Debian 13, in 2 of its [3 test cases](../../userland/reboot/suite).

**Where it works:** Linux: no · macOS: no · FreeBSD: no · Breenix: yes

> [!NOTE]
> **Limits:** The options `-h`, `-i`, `-k`, and `-m` are refused with the usage: network interfaces are not taken down first, and there is no restart through kexec and no message for the firmware.

## Usage

```
reboot [-fpwdn]
```

Ask PID 1 to restart. Use `-p` to turn a halt into power-off. Use `-f` to skip orderly service stops. PID 1 must still reap other processes before calling the kernel.

Use `-w` to append only the shutdown record to `/var/log/wtmp`. Use `-d` to omit the record or `-n` to omit both the user-space sync and the record. The kernel still enforces its storage barrier.

Only root may write the record or stop the system; other callers are refused before PID 1 is asked. `-w` with `-d` or `-n` records nothing and needs no privilege. An operand or another option prints the usage on standard error and exits 1.

## Systems

Only the init of Breenix is asked, through `/run/breenix/svc.sock`. On Linux, macOS, and FreeBSD another init runs the system, and reboot cannot ask it: the request is refused with a message, the system keeps running, and the exit status is 1. Use the reboot of that system there. This is so with `-f` too, which never calls the kernel itself. Only `-w` writes its record there as well.

## Related

init(8), [shutdown(8)](shutdown.md), and [last(1)](last.md)

[Manual page](../../userland/man/pages/man8/reboot.8) · [All commands](README.md)
