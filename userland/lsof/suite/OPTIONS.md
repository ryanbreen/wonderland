# lsof(8)

The options used most are `-p -u -n -P +D -t -i`.
The [lsof(8)](https://man7.org/linux/man-pages/man8/lsof.8.html) Internet
selector matches either endpoint in the IPv4 TCP and UDP tables.
It accepts `[4][TCP|UDP][@HOST][:PORT,...]`, including numeric ranges.
`-n` and `-P` suppress display names from hosts(5) and services(5).

macOS has no such tables. There lsof takes the addresses of IPv4 TCP and
UDP sockets from the descriptors of the processes it can read. It names the
TCP states LISTEN, ESTABLISHED, and CLOSE_WAIT, and shows any other as UNKNOWN.

Three cases have host rows for sockets:

- `internet` and `datagram` do not run on macOS. They need a host where no
  process uses port 80 at either end, which a Mac in use cannot promise.
- `bound`, `internet`, and `datagram` do not run on FreeBSD. It has no
  proc(5) tables, and `bu-proc` has no native reader for it.

Only readable descriptor links identify a process. Ordinary listings
also resolve Unix socket names. Breenix gives a slot number for Unix
sockets, so the unavailable kernel address in DEVICE is shown as a dash.
The Linux captures cover empty selections. Host fixtures exercise socket
rows, byte names, partial matches and process exclusions.

What `-e`, `+e`, `-E`, and `+E` show holds the numbers of processes and inodes,
and the reference prints its whole usage after an error of `-e` and `+D`, so the
unit tests cover them. Two things differ from the reference on purpose:

- `-e DIR` covers the files below DIR. The reference compares the first
  characters, so `-e /mnt/t` also covers `/mnt/two`. It shows the offsets of
  earlier files for later ones, and it ends with a segmentation fault when a FILE
  is given too.
- `-b` prints no warning for each mounted file system. The reference looks at all
  of them before it lists anything, and lsof here does not.
