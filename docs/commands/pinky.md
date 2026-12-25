<!-- Written by `python3 scripts/command-pages.py` from userland/man/pages/man1/pinky.1. Do not edit it by hand. -->

# pinky

Display login and account details.

Compared with **GNU Coreutils 9.7**, the version in Debian 13, in all of its [5 test cases](../../userland/pinky/suite).

## Examples

List who is logged in.

```sh
pinky -s
```

## Usage

```
pinky [-sfwiq] [--lookup] [USER]... | -l [-bhp] USER...
```

With no names, list every active session. Otherwise select the named accounts. The sessions come from the same source as those of [who(1)](who.md).

## Options

- **`-s`**\
  List terminals, idle times, login times, and remote systems.

- **`-l`**\
  Show account details for each named user, including `.project` and `.plan` if readable.

- **`-b`**, **`-h`**, **`-p`**\
  Suppress the home and shell, project, or plan, respectively.

- **`-f`**\
  Suppress headings.

- **`-w`**, **`-i`**, **`-q`**\
  Hide full names. The second option also hides remote hosts. The third hides both fields and the idle time.

- **`--lookup`**\
  Show the full names of remote hosts, as [who(1)](who.md) does.

## Related

[who(1)](who.md), [users(1)](users.md)

[Manual page](../../userland/man/pages/man1/pinky.1) · [All commands](README.md)
