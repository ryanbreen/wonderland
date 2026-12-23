# zip cases

The GNU rows come from `bcapture --linux --cross-decode unzip` with the image and
zip package in `golden/ORACLE`. The `help`, `more-help`, and `version` rows hold our
own text.

The interface follows
[zip(1)](https://manpages.debian.org/trixie/zip/zip.1.en.html), and the archives
[PKWARE APPNOTE 6.3.10](https://pkware.cachefly.net/webdocs/casestudies/APPNOTE.TXT).
Rows that list an archive in `tree` compare it byte for byte. They use `-X` and files
too small to compress, so that no time zone, owner, or encoder shows. `deflate`,
`stream`, and `fast` record our own bytes after the reference's unzip has read them.

zip writes its diagnostics in forms of its own, which the goldens keep: a warning is
a tab and `zip warning: `, and an error is an empty line and `zip error: `, both on
standard output.

`move-missing` proves that a failure with `-m` leaves the files whole.
`tests/command.rs` holds what a capture cannot:

- logs (`-lf`, `-la`, and `-li`), which hold the time;
- `-FI`, since a fixture cannot hold a named pipe;
- `-so`, `-L`, and `-sc`, which print our own text or end with status 9;
- a failed `-T` with `-m`, where the reference stops on a memory error of its own;
- `-m` with a file that cannot be read, which the capture's superuser can always read;
- the archive that `-FF` writes, which the reference leaves with mode 0600;
- splitting into several volumes, and joining them with `-s 0`, where the reference
  damages the data of an entry that crosses volumes.

The reference rejects `-AC`, `-AS`, and `-B` on Unix, and reads `-ic` as `-i c`.
We leave out `-e` and `-P`, whose old encryption is weak, and `-sp` and `-sb`, which
wait for someone to change a disk.
