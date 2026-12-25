<!-- Written by `python3 scripts/command-pages.py` from userland/man/pages/man8/reboot.8. Do not edit it by hand. -->

# reboot

Restart the system.

Compared with **sysvinit 3.14**, the version in Debian 13, in 2 of its [3 test cases](../../userland/reboot/suite).

**Where it works:** Linux: yes · macOS: no · FreeBSD: no · Breenix: yes

> [!NOTE]
> **Limits:** On Breenix, macOS, and FreeBSD, the options `-h`, `-i`, `-k`, and `-m` are refused with the usage.

## Examples

Restart in an orderly way:

```sh
reboot
```

Restart a machine whose services no longer end:

```sh
reboot -f
```

## Usage

```
reboot [-fpwdn] [-hik] [-m TEXT]
```

End the services, and then restart the machine.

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
  It is for halt and poweroff, and changes nothing here.

- **`-k`**\
  Start the kernel that kexec has loaded, without the firmware. If none is loaded, restart as usual.

- **`-m TEXT`**\
  Give TEXT to the firmware, up to 255 bytes. Some boards take the name of a boot mode, such as bootloader. This does what `-f` does too.

## Systems

On Linux, reboot looks at the run level. In the levels 0 and 6 init is at the end of a shutdown, and reboot is the command that stops the machine. In every other level, or in none, it runs `shutdown -r now` instead, which asks init. With `-f` or `-m` it asks nobody. In a container with processes of its own, only the container ends. Many containers may not do even that. There the command is refused before it does anything, and the network, the disks, and `/var/log/wtmp` stay as they are. The original does its preparations all the same.

On Breenix, reboot asks init, through `/run/breenix/svc.sock`, and init writes the record. With `-f`, init skips the orderly end of the services, and still waits for the processes to end.

The init of macOS and of FreeBSD takes no such requests, so reboot is refused there with a message, `-f` included, and exits 1. Use the reboot of that system. Only `-w` works there.

## Related

init(8), [shutdown(8)](shutdown.md), and [last(1)](last.md)

[Manual page](../../userland/man/pages/man8/reboot.8) · [All commands](README.md)
