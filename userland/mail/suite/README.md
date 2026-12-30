# mail cases

The reference is Debian 13's bsd-mailx in the pinned image (`tools/bcapture/linux.Dockerfile`).
Most cases read a file of messages, `box`, with commands from standard input. The ones that send
name a script of the fixture in place of sendmail, so the golden has its arguments and the message as they would go out. The `terminal`
cases type at a terminal.

## Exceptions

mail's messages carry no program name, as the reference's do, and the goldens record them.

These differ from the reference on purpose:

- Control characters of a message are shown as text on a terminal (`control`).
- A list of messages takes commas and a range that goes backward, `unalias` works, and `set noNAME` turns
  NAME off (`ranges`).
- `-e` and `-H` are the options of POSIX, which the reference lacks (`exists`, `exists-not`, and
  `only-headers`).
- `--help`, `--version`, the usage, and the first line for a reader are our own.

`cargo test -p mail` covers what a case cannot show: a message that arrives while mail reads, the
locks, a mailbox that is a link, and names that would be commands.
