<!-- Written by `python3 scripts/command-pages.py` from userland/man/pages/man8/ctrlaltdel.8. Do not edit it by hand. -->

# ctrlaltdel

Show or set what Ctrl-Alt-Del does.

Compared with **util-linux 2.41.5**, the version in Debian 13, in all of its [4 test cases](../../userland/ctrlaltdel/suite).

**Where it works:** Linux: yes · macOS: no · FreeBSD: no · Breenix: yes

## Examples

Let init decide what the three keys do.

```sh
ctrlaltdel soft
```

## Usage

```
ctrlaltdel [hard|soft]
```

With no argument, print the current setting from `/proc/sys/kernel/ctrl-alt-del`. With hard, the combination restarts the machine at once without syncing the disks. With soft, it sends SIGINT to init (PID 1), which decides what to do. Setting it needs privilege. Breenix starts with soft.

## Related

reboot(2), init(8)

[Manual page](../../userland/man/pages/man8/ctrlaltdel.8) · [All commands](README.md)
