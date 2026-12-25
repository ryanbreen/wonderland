<!-- Written by `python3 scripts/command-pages.py` from userland/man/pages/man1/setsid.1. Do not edit it by hand. -->

# setsid

Launch a command in a new session.

Compared with **util-linux 2.41.5**, the version in Debian 13, in all of its [4 test cases](../../userland/setsid/suite).

## Examples

Run a program in a new session, and wait for it.

```sh
setsid -w pwd
```

## Usage

```
setsid [-cfw] COMMAND [ARG]...
```

Create a session before starting COMMAND. A process group leader must fork to start a new session.

## Options

- **`-f`**, **`--fork`**\
  Always start a child, even when the caller could create the session directly.

- **`-c`**, **`--ctty`**\
  Claim standard input as the controlling terminal. A pipe cannot serve as one.

- **`-w`**, **`--wait`**\
  Wait for the command and return its status.

## Related

[nohup(1)](nohup.md)

[Manual page](../../userland/man/pages/man1/setsid.1) · [All commands](README.md)
