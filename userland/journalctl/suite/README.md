# journalctl cases

The reference is Debian's journalctl of systemd 257.13. The fixture has the same sixteen messages
twice: in `logs/system.journal`, which systemd-journal-remote wrote for the reference, and in the
logs that syslogd, blogd, and init write on Breenix (`journal/messages-...`, `web.log`,
`kernel.log`, and two that were rotated). Each program reads its own. The messages are of two
starts, and one of them has bytes that would steer a terminal.

The second fixture, `back`, is made in the same way. In it somebody sets the clock back two hours,
a user sends a message with the name `sshd` and the number of process 1, and one sender has another
number for itself than the kernel has. The order, `-n`, `-b`, and `-u` are the reference's there too.

The manual cases are the fields that our logs do not have, the refused options (`-x` and
`--rotate`), and three outputs whose order the reference leaves open.

The diagnostics are the reference's words with no `journalctl:` before them, as the
[README of systemctl's suite](../../systemctl/suite/README.md) explains.

`-f` over a rotation, packed logs of services, damaged and missing entries, and the limits of the
journal have host tests (`cargo test -p bu-journal`).
