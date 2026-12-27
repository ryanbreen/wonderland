## Pieces older than the clean-room rule

Breenix's rule against reading other projects' source was written on 2026-11-27, in
commit `fb61cbc87d5d` (#3246). Before that, from 2025-11-25, Breenix's guidance to its
agents said to look at how Linux and FreeBSD do things, and named their source as a
resource (`db7c1f973a81`). A rule for the C library alone, from 2026-10-07, said never to
read another C library (`bcd51faa`). So where a record from before the rule is silent,
that silence does not show that nothing was read.

Most of Wonderland was begun after the rule. This table has the pieces that were not. It
was made on 2026-12-25 from Wonderland's commit `3a51563e106d`. An older line is a line
of today's file that `git blame`, following moves and copies, gives to a Breenix commit
from before the rule. Blank lines and lone braces count.

What the record says of each piece's sources is one of three things:

- **None outside**: the record names what the code was written from, and it is
  specifications, papers, manuals, or our own code.
- **Another project's**: the record names another project's implementation.
- **The record does not say.**

| Piece | Older lines today | First commit | Sources |
|---|---|---|---|
| Terminal library, November work: `libs/libvt` | about 865 of 1,059 in `src/lib.rs`, and 381 of 469 in its tests | `a2d0d78b4889` 2026-11-09 (#2832) | None outside |
| Terminal library, the first grid and parser | none: written again on 2026-12-25 | `acf1f022a0d4` 2026-02-13 (#211) | The record does not say |
| Terminal library, the first color palette | none: replaced on 2026-12-20 | `acf1f022a0d4` 2026-02-13 (#211) | The record does not say. Eight colors matched the VS Code terminal's |
| SSH server: `userland/sshd/src/server.rs` | 88 of 533, of which 62 are blank or braces, counted before the calls of the address check were written again on 2026-12-25 | `30b054f059cb` 2026-03-15 (#270) | None outside |
| SSH server's address check and one test: `userland/sshd/src/peer.rs` and `suite/consecutive_exec.py` | none: written again on 2026-12-25 | `42df32747fa1` 2026-11-21 (#3101), and `ec37313710cf` 2026-11-27 (#3231) | The record does not say |
| SFTP server: `userland/sshd/src/sftp.rs`, `sftp/codec.rs`, `sftp/host_tests.rs`, and `userland/crates/bu-sys/src/server.rs`. The first three moved to `userland/sftp-server/src` on 2026-12-26 | 362 of 663, 317 of 417, 378 of 526, and 38 of 139 | `c2d156c789c3` 2026-11-26 (#3190) | None outside |
| SFTP server, OpenSSH's order for SYMLINK's operands | none: written again on 2026-12-25 | `c2d156c789c3` 2026-11-26 (#3190) | The record does not say |
| Accounts and login sessions: `userland/crates/bu-accounts`, `bu-login/src/session.rs`, and parts of `bu-sys` | 356 of 866 in `store.rs`, 173 of 442 in `session.rs`, 124 of 301 in `parse.rs`, and 119 in two smaller files | `b5be44d583c6` 2026-10-21 (#2247) | None outside |
| getty: `userland/crates/bu-login/src/getty.rs` | none: written again on 2026-12-25 | `427362742503` 2026-10-17 (#1752) | The record does not say |
| Regular expressions: `userland/crates/bu-regex/src/compile.rs` | 310 of 783 | `460f2a208ff8` 2026-10-13 (#1554) | None outside |
| AES, ChaCha20, and Poly1305: `userland/crates/bu-cipher/src` | 314 of 518, 70 of 218, and 7 of 254 | `85024554da21` 2026-02-14 (#214) | None outside |
| MD5, SHA-256, SHA-512, SHA-3, and BLAKE2b: `userland/crates/bu-hash/src` | 70 of 124, 52 of 97, 44 of 176, 15 of 170, and 13 of 108 | `85024554da21` 2026-02-14 (#214) | None outside |
| X25519, the first version | none: written again on 2026-12-24 | `85024554da21` 2026-02-14 (#214) | Another project's |
| Service-log cursor, November work: `userland/klogd/src/cursor.rs` | about 105 of 791 | `1ae8e8865506` 2026-11-10 (#2839) | None outside |
| Service-log cursor, October work, in the same file | none: written again on 2026-12-25 | `f0601b12d35f` 2026-10-21 (#2258) | The record does not say |
| Test-suite format and its JSON reader: `userland/crates/bu-case` | none: written again on 2026-12-25 | `3f03474d512f` 2026-11-27 (#3225) | The record does not say |
| `yes`, the workspace, and the start of `bu-sys` | none: written again on 2026-12-25 | `091e761557c8` 2026-11-27 (#3221) | The record does not say |
| System-call structures and constants: `types.rs`, `terminal.rs`, and `shell.rs` in `userland/crates/bu-sys/src` | none: written again on 2026-12-25 | `4da5a2cb113b` 2025-11-27 | The record does not say |
| Test data of `diff`: 2 functions with their comments, in 4 of the 600 pairs in `userland/crates/bu-diff/tests/data/history.tar.xz` | none: the archive was made again on 2026-12-25 from files that began here | `75dfa337531c` 2026-10-06 (#1151) | Another project's |
| Test data of `diff`: the rest of the 600 pairs | none: the archive was made again on 2026-12-25 from files that began here | from 2025 | The record does not say, for the archive as a whole |
| Day number to date: `userland/ntpd/src/rtc.rs` | none: written again on 2026-12-25 | `39ac41ac9e1f` 2026-10-09 (#1259) | The record does not say |

The pieces whose sources the record does not say were taken out on 2026-12-25 and written
again, and so were the six lines of `userland/crates/bu-http/src/auth.rs` that read base64.
The agents that wrote them had not seen the old text. They worked from the callers, the
tests, a description of what each piece has to do, and public documents, which the messages
of these commits name: `328770f485a0`, `26db568a5348`, `4cd797477196`, `d3459abcef4e`,
`4190132d09ae`, `a86abd8b265d`, and `427a56945b82`. A run of Debian's sftp and sftp-server
showed OpenSSH's order for SYMLINK's operands. Of the old lines in those places, only blank
lines, braces, imports, and declarations that callers or manual pages dictate are left. The
old text is still in the history of this repository and of Breenix.

What the records name of the old text:

- **Terminal library.** The November commits name xterm's control-sequence documentation
  and say that no implementation was copied. The February and March commits name no
  source for the grid, the parser, or the palette.
  [Breenix's own reading](https://github.com/ryanbreen/breenix/blob/main/docs/provenance/libvt.md)
  found that eight colors had the values of the VS Code terminal's default dark theme.
- **SSH server.** The commits and #2202 name RFCs. No statement of the March server is
  left in today's file. The commits of the address check and of the test name no source.
- **SFTP server.** #3190 names RFC 4254 and version 3 of the protocol draft. That draft
  has the other order for SYMLINK's operands, and neither the commit nor the pull request
  says how OpenSSH's was learned. Neither did the next version, from `66eef5f8`. The
  comment in today's code gives the bytes that were seen.
- **Accounts and login sessions.** The design of the day before (`52d928ae909f`) names
  POSIX.1-2024, FHS 3.0, the SHA-crypt specification, two RFCs, and manual pages, and says
  that no other system's source is read.
- **getty.** #1752 says that no donor implementation was consulted for its password hash.
  It does not say so of getty.
- **Regular expressions.** #1554 names ISO C17, POSIX.1-2024, and the Linux ABI, and says
  that no other C library's source was read.
- **Ciphers and hashes.** The files name FIPS 180-4, 197, and 202, RFCs 1321, 7539, and
  8439, and a published circuit for AES. The commit that first held AES, SHA-256, and the
  random-number code that part of ChaCha20 came from also first held X25519.
- **X25519.** Comments in the first version named "ref10" and "donna", which are other
  implementations. It was in this repository from the first commit until 2026-12-24.
  `46254c9bfdc4` removed it. `e906574ea7f0` wrote it again from RFC 7748, and says that
  the old text was not opened for it. The old text is still in the history.
- **Service-log cursor.** #2839 names POSIX and first principles.
- **Test data of `diff`.** The old pairs were files of Breenix as they were before and after a
  commit. Nothing here compiled or ran them. In pairs 439, 442, 443, and 509, one comment
  described `nice()` "as glibc implements it", and another {ARG_MAX} as "musl's
  sysconf(_SC_ARG_MAX)". The commit does not say whether that was read in source, read in
  documentation, or measured, and nothing shows that code was copied. Filler took the place of
  the two comments and the functions under them, and then the new archive took the place of
  the old one. The old lines are still in the history. A search of the other old pairs'
  comments and messages found no other implementation named as a source. Most of their commits say nothing.
- **The other pieces.** Their commits and pull requests describe the work, and name no
  source for the code.

Breenix is under GPL-2.0-only. The author of these pieces gives the copies in this
repository under MIT OR Apache-2.0, as the rest of Wonderland.

This rests on commits, pull requests, and comments. It cannot show a source that left no
trace in them, and `git blame` does not find code that was written again from the same
idea.
