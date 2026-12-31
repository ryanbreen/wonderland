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
- An empty line comes before a message that is added to a file (`save-short`).
- An editor can have arguments (`shell-edit`).
- A command that failed marks no message, and the exit status is 1 (`shell-failures`).
- `inc` leaves text that is no message in the file and tells of it (`shell-unknown-mail`).
- Names after `-c` and `-b` are split at commas before the aliases are looked up (`send-cut`).
- With `-d` nothing is written and no command runs (`send-debug`).
- A letter that is given up at the fields of `~h` is kept in dead.letter (`fields-given-up`).
- `~.` asks for copies as a period does (`end-asks`).
- The parts of a MIME message are decoded, listed, and saved, a reply has a subject that is decoded, and what
  is more than ASCII is encoded in a header that is sent (`read-mime`, `shell-files`, `reply-mime`).
- Files can be attached, with `-A` and with `~@` (`send-files`, `send-typed-files`, `send-no-file`). The boundary is new for
  each message, so the script in place of sendmail writes another text for it.
- `--help`, `--version`, the usage, and the first line for a reader are our own.

`cargo test -p mail` covers what a case cannot show: a message that arrives while mail reads, the
locks, a mailbox that is a link, names that would be commands, and a change of the mailbox that is cut off at
every step. It also gives the MIME code damaged messages, and ones with more parts than it takes.

`userland/mail/tests/steps.sh` ends mail at every system call from the first write of the mailbox to the last, and
lets calls fail as on a full disk. No message may be lost. It changes the system that it runs on, so it asks for
a container of its own, and it needs strace(1).
