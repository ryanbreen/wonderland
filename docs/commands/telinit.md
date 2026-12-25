<!-- Written by `python3 scripts/command-pages.py` from userland/man/pages/man8/telinit.8. Do not edit it by hand. -->

# telinit

Ask init for another run level.

Compared with **sysvinit 3.14**, the version in Debian 13, in all of its [6 test cases](../../userland/telinit/suite).

**Where it works:** Linux: yes · macOS: no · FreeBSD: no · Breenix: yes

> [!NOTE]
> See [Limits](#limits) for what is missing or different.

## Examples

Have init read an edited `/etc/inittab`:

```sh
telinit q
```

Go to maintenance, and give the services ten seconds to end:

```sh
telinit -t 10 1
```

## Usage

```
telinit [-t SECONDS] LEVEL
telinit -e VARIABLE[=VALUE]...
```

Send one request to init, which starts and stops services to match the run level. Only root can use it. LEVEL is one of these:

- **`0`**\
  Halt the system, or turn the power off.

- **`1`**, **`s`**, **`or S`**\
  Go to maintenance: one shell for root, and no services.

- **`2 to 5`**\
  Go to a level with services and more than one user. Linux has the levels 7 to 9 too, for a site's own use.

- **`6`**\
  Restart the system.

- **`q or Q`**\
  Read the table of services again, and stay in this level.

- **`a`**, **`b`**, **`or c`**\
  Start the entries of `/etc/inittab` that name this letter, and stay in this level. Only on Linux.

- **`u or U`**\
  Have init start itself again, and keep its state, as after an update. Only on Linux.

## Options

Both are only for Linux.

- **`-t SECONDS`**\
  Give processes this long to end, between the signal that asks them to and the one that ends them. Init waits for 3 seconds otherwise.

- **`-e VARIABLE=VALUE`**\
  Set a variable in the environment of the commands that init starts from now on. Without =VALUE, remove it. Give `-e` again for more variables, up to 366 bytes in all.

## Limits

On Breenix, the levels 7 to 9, A, B, C, and U, and the options `-t` and `-e`, are refused. SECONDS must be a whole number: the original takes any text, and reads what it can. A plain file at `/run/initctl` is refused with "not a FIFO" and status 1. The original writes its request to that file, where no init reads it.

## Systems

On Linux, telinit writes its request to the FIFO `/run/initctl`, which the init of sysvinit reads. On Debian, systemd reads it too, but it does nothing for `-e`, `-t`, and the letters a, b, and c. Where nothing reads that FIFO, as in most containers, telinit says so and exits 1.

On Breenix, init is asked through `/run/breenix/svc.sock`, and telinit waits for its reply. The init of macOS and of FreeBSD takes no such requests, so telinit refuses each one there with status 1.

## Related

[runlevel(8)](runlevel.md), [shutdown(8)](shutdown.md), and [halt(8)](halt.md)

[Manual page](../../userland/man/pages/man8/telinit.8) · [All commands](README.md)
