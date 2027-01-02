# journalctl cases

The reference is Debian's journalctl of systemd 257.13. The fixture has the same sixteen messages
twice: in `logs/system.journal`, which systemd-journal-remote wrote for the reference, and in the
logs that syslogd, blogd, and init write on Breenix (`journal/messages-...`, `web.log`,
`kernel.log`, and two that were rotated). Each program reads its own. The messages are of two
starts, and one of them has bytes that would steer a terminal.

The second fixture, `back`, is made in the same way. In it somebody sets the clock back two hours,
a user sends a message with the name `sshd` and the number of process 1, and one sender has another
number for itself than the kernel has. The order, `-n`, `-b`, and `-u` are the reference's there too.

The cases whose names begin with `sd-` read files of systemd's journal on every system. `odd` has
46 messages of three starts: with several lines, control characters, bytes that are no UTF-8, empty,
long, without a name, a host, or a text, and with a field that comes twice. `packed` has six messages
four times: packed with xz, lz4, and zstd in the regular form with the older hash, and with lz4 in the
compact form with the keyed hash. The writer in `crates/bu-sdjournal/src/tests.rs` made the files from
those that systemd-journal-remote wrote, because its own have tables of 4 MB. The reference reads
them, and `--verify` finds nothing wrong. Six of the cases with JSON are manual, because the order of the
names there is another one in each run of the reference; the contents were compared.

`fresh` has two files without a message: one as a rotation leaves it, whose header goes on from the number of the last
message before it, and one that is only a header, as a stop at the very beginning leaves it. Both are whole.

The manual cases are the fields that our logs do not have, the cursors of Breenix, which old logs
`--vacuum-files` removes, what is refused (`-x`, and `--rotate` with a folder), and three outputs
whose order the reference leaves open.

The diagnostics are the reference's words with no `journalctl:` before them, as the
[README of systemctl's suite](../../systemctl/suite/README.md) explains.

`-f` over a rotation, packed logs of services, damaged and missing entries, and the limits of the
journal have host tests (`cargo test -p bu-journal`).
