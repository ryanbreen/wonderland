# fuser(1)

The daily and full sets are `-v -k -m -n -w`. As in [fuser(1)](https://man7.org/linux/man-pages/man1/fuser.1.html),
`-n tcp` and `-n udp` select a local port with optional peer address
and peer port. The shorthand is `PORT/tcp` or `PORT/udp`. Names come
from hosts(5) and services(5). Breenix has only the IPv4 tables. macOS has none, so
there the addresses come from the descriptors of the processes fuser can
read. The `tcp` and `udp` cases need port 80 free, which a Mac in use cannot
promise, so they do not run there.

The Linux captures cover unused ports and an unknown service. Host
fixtures join readable socket links to those tables, including the
case where multiple operands select the same process.

`-k` goes with `-w` and a file in the case's folder that one worker alone has open for
writing. Anything else on the machine can have the file open to read, as a virtual machine
does with a folder that it shares, and must not be killed. Silent mode
leaves the worker's termination signal and its peer's normal exit as
the checks. Host tests record signal requests without sending them.
