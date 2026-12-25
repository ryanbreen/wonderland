<!-- Written by `python3 scripts/command-pages.py` from userland/man/pages/man8/halt.8. Do not edit it by hand. -->

# halt

Stop the system with power on.

Compared with **sysvinit 3.14**, the version in Debian 13, in 2 of its [3 test cases](../../userland/halt/suite).

**Where it works:** Linux: yes · macOS: no · FreeBSD: no · Breenix: yes

> [!NOTE]
> **Limits:** On Breenix, macOS, and FreeBSD, the options `-h`, `-i`, `-k`, and `-m` are refused with the usage.

## Examples

Stop the machine, and leave the last messages on its screen:

```sh
halt
```

End a container at once, from inside it:

```sh
halt -f
```

## Usage

```
halt [-fpwdn] [-hik] [-m TEXT]
```

End the services, and then stop the machine. The power stays on, unless `-p` is given.

Only root may write a record or stop the system. `-w` with `-d` or `-n` does neither, and needs no privilege. An operand or another option prints the usage on standard error and exits 1.

## Options

- **`-f`**\
  Do it now, without an orderly end of the services.

- **`-p`**\
  Turn off the power instead of leaving it on.

- **`-w`**\
  Only add the shutdown record to `/var/log/wtmp`, and leave the system running.

- **`-d`**\
  Add no record.

- **`-n`**\
  Add no record, and do not write the changes in memory to the disks first. The kernel may do that all the same.

These are only for Linux. They count when this command stops the machine itself:

- **`-i`**\
  Take down each network interface that has an IPv4 address first, except the loopback interface.

- **`-h`**\
  Put each fixed ATA disk in stand-by first. The kernel does so by itself for most disks.

- **`-k`**\
  It is for reboot, and changes nothing here.

- **`-m TEXT`**\
  It is for reboot. Here it only does what `-f` does.

## Systems

On Linux, halt looks at the run level. In the levels 0 and 6 init is at the end of a shutdown, and halt is the command that stops the machine. In every other level, or in none, it runs `shutdown -h -H now` instead, which asks init. With `-f` or `-m` it asks nobody. In a container with processes of its own, only the container ends. Many containers may not do even that. There the command is refused before it does anything, and the network, the disks, and `/var/log/wtmp` stay as they are. The original does its preparations all the same.

On Breenix, halt asks init, through `/run/breenix/svc.sock`, and init writes the record. With `-f`, init skips the orderly end of the services, and still waits for the processes to end.

The init of macOS and of FreeBSD takes no such requests, so halt is refused there with a message, `-f` included, and exits 1. Use the halt of that system. Only `-w` works there.

## Related

init(8), [shutdown(8)](shutdown.md), and [last(1)](last.md)

[Manual page](../../userland/man/pages/man8/halt.8) · [All commands](README.md)
