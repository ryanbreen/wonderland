<!-- Written by `python3 scripts/command-pages.py` from userland/man/pages/man1/nohup.1. Do not edit it by hand. -->

# nohup

Start a command that ignores hangups.

Compared with **GNU Coreutils 9.7**, the version in Debian 13, in all of its [7 test cases](../../userland/nohup/suite).

## Examples

Sort in the background, and go on when the terminal closes.

```sh
nohup sort data > sorted &
```

## Usage

```
nohup COMMAND [ARG]...
```

Ignore the hangup signal before starting COMMAND. Terminal input becomes unreadable. If standard output is a terminal append to nohup.out here or, if that fails, under HOME. Terminal error output follows standard output.

Redirected output already going to a file stays there. Use the shell's & operator to run in the background.

## Related

[setsid(1)](setsid.md)

[Manual page](../../userland/man/pages/man1/nohup.1) · [All commands](README.md)
