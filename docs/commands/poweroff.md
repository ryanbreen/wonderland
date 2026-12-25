<!-- Written by `python3 scripts/command-pages.py` from userland/man/pages/man8/poweroff.8. Do not edit it by hand. -->

# poweroff

Turn off the system.

Compared with **sysvinit 3.14**, the version in Debian 13, in 1 of its [2 test cases](../../userland/poweroff/suite).

**Where it works:** Linux: yes · macOS: no · FreeBSD: no · Breenix: yes

> [!NOTE]
> **Limits:** On Breenix, macOS, and FreeBSD, the options `-h`, `-i`, `-k`, and `-m` are refused with the usage.

## Examples

Turn the machine off in an orderly way:

```sh
poweroff
```

Add the record of a shutdown, and leave the machine running:

```sh
poweroff -w
```

## Usage

```
poweroff [-fpwdn] [-hik] [-m TEXT]
```

End the services, and then turn the machine off.

Only root may write a record or stop the system. `-w` with `-d` or `-n` does neither, and needs no privilege. An operand or another option prints the usage on standard error and exits 1.

## Options

- **`-f`**\
  Do it now, without an orderly end of the services.

- **`-p`**\
  It is for halt, and changes nothing here.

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

On Linux, poweroff looks at the run level. In the levels 0 and 6 init is at the end of a shutdown, and poweroff is the command that stops the machine. In every other level, or in none, it runs `shutdown -h -P now` instead, which asks init. With `-f` or `-m` it asks nobody. In a container with processes of its own, only the container ends. Many containers may not do even that. There the command is refused before it does anything, and the network, the disks, and `/var/log/wtmp` stay as they are. The original does its preparations all the same.

On Breenix, poweroff asks init, through `/run/breenix/svc.sock`, and init writes the record. With `-f`, init skips the orderly end of the services, and still waits for the processes to end.

The init of macOS and of FreeBSD takes no such requests, so poweroff is refused there with a message, `-f` included, and exits 1. Use the poweroff of that system. Only `-w` works there.

## Related

init(8), [shutdown(8)](shutdown.md), and [last(1)](last.md)

[Manual page](../../userland/man/pages/man8/poweroff.8) · [All commands](README.md)
