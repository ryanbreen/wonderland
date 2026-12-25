<!-- Written by `python3 scripts/command-pages.py` from userland/man/pages/man1/write.1. Do not edit it by hand. -->

# write

Send input to a logged-in user.

Compared with **util-linux 2.38.1** in all of its [5 test cases](../../userland/write/suite).

> [!WARNING]
> This command has had no outside audit. Outside Breenix, do not install it set-user-ID or set-group-ID, and do not put it in place of the system's own.

## Examples

Write to a user on one terminal.

```sh
write recipient pts/2
```

## Usage

```
write USER [TTY]
```

Choose an active login for USER. Supply a terminal such as pts/2 to select a particular session, or omit TTY to use the permitted terminal with the most recent access time.

The recipient sees a heading naming the sender, the sending terminal, and the time. Input follows as it arrives. An interrupt or end of input ends the conversation with an EOF notice.

Except for root, the sender needs a terminal that accepts messages. The standalone program runs with group tty.

## Exit status

Zero on successful delivery. One on failure.

## Related

[mesg(1)](mesg.md), [wall(1)](wall.md), [who(1)](who.md)

[Manual page](../../userland/man/pages/man1/write.1) · [All commands](README.md)
