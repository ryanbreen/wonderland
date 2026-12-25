<!-- Written by `python3 scripts/command-pages.py` from userland/man/pages/man8/klogd.8. Do not edit it by hand. -->

# klogd

Forward kernel messages.

Compared with **sysklogd 1.5.1** in 2 of its [3 test cases](../../userland/klogd/suite).

## Usage

```
klogd [-n] [-c LEVEL] [-f FILE] [--state CURSOR]
```

Read `/dev/kmsg` and forward records with their kernel priority to the local log socket. `-n` leaves the reader attached. `-c` LEVEL sets the console threshold from 1 to 8.

`-f` FILE appends records to a file. A dash selects standard output. `--input` `-` reads saved device records one per line.

A level other than 1 through 8 is refused before anything else happens, and the message repeats the value byte for byte.

`--state` CURSOR, with `-f` FILE, follows the kernel's sequenced snapshots in `/proc/kmsg-sequence` instead, four times a second. Each complete line is appended to FILE as `[kernel]` and the line, after a header naming the boot. FILE stays under 256 KiB: it rotates to FILE.1 through FILE.4, and a file from another boot is archived rather than continued. CURSOR records the input offset, the partial line, and the identity and length of each file together, and hard links in the directory .NAME-cursor beside FILE keep those files until a newer cursor is written. On restart, anything appended after the last cursor is truncated and an interrupted rotation is rolled back, so no line is lost or repeated. Lost ring data, long lines, and files changed by others are reported in FILE as `[log]` lines. Run as root, the files belong to group adm with mode 0640. With `--input` SNAPSHOT (a dash for standard input), klogd applies that one snapshot and exits.

[Manual page](../../userland/man/pages/man8/klogd.8) · [All commands](README.md)
