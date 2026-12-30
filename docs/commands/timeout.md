<!-- Written by `python3 scripts/command-pages.py` from userland/man/pages/man1/timeout.1. Do not edit it by hand. -->

# timeout

Limit how long a command runs.

Compared with **GNU Coreutils 9.7**, the version in Debian 13, in 6 of its [10 test cases](../../userland/timeout/suite).

## Examples

End a command after 30 seconds, and by force 2 seconds later.

```sh
timeout -k 2s 30s sort data
```

## Usage

```
timeout [OPTION]... TIME COMMAND [ARG]...
```

Start the command and send TERM when TIME expires. Use seconds by default or add s, m, h, or d. TIME can have a fraction, an exponent, or a hexadecimal value, or be inf. Zero disables the timer. Expiry normally returns 124. When a signal ends the command within the time, timeout ends by the same signal. When it sends KILL to the group of the command, it ends by KILL too, at once, which a shell shows as 137.

A command that runs as another user, as with [sudo(8)](sudo.md), may refuse the signal. Then it still runs, nothing is said, and timeout waits until it ends. It does not wait after KILL without `-f`, so such a command can outlive it.

## Options

- **`-s SIGNAL`**, **`-k GRACE`**\
  Choose the initial signal and optionally send KILL if the child still runs after GRACE. SIGNAL is a name, a number, or 128 plus a number. A real-time signal is RTMIN, RTMIN+N, RTMAX-N, or RTMAX. On Linux, RTMIN is 34, as in Debian. macOS has none, and the names are refused there and on FreeBSD.

- **`-f`**, **`--foreground`**\
  Signal only the command itself instead of its process group.

- **`-p`**, **`--preserve-status`**, **`-v`**\
  Keep the command's status with `-p`. Report signals on standard error with `-v`.

## Environment

- **`LC_ALL`**, **`LC_NUMERIC`**, **`LANG`**\
  The first one that is not empty names the locale. A time can have its decimal mark or a point. [locale(1)](locale.md) says where the files of a locale are. If they are not installed, numbers are those of the C locale.

## Related

[time(1)](time.md), [kill(1)](kill.md)

[Manual page](../../userland/man/pages/man1/timeout.1) · [All commands](README.md)
