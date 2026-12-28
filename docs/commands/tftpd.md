<!-- Written by `python3 scripts/command-pages.py` from userland/man/pages/man8/tftpd.8. Do not edit it by hand. -->

# tftpd

Serve files over TFTP.

Compared with **tftp-hpa 5.2+20240610**, the version in Debian 13, in all of its [6 test cases](../../userland/tftpd/suite).

> [!NOTE]
> See [Limits](#limits) for what is missing or different.

**On this page:** [Usage](#usage) · [Options](#options) · [Limits](#limits) · [Rewriting names](#rewriting-names) · [Protocol](#protocol) · [Exit status](#exit-status) · [Related](#related)

## Usage

```
tftpd [OPTIONS] DIRECTORY ...
tftpd [OPTIONS] -s DIRECTORY
```

By default, accept up to 64 concurrent requests from the UDP socket on standard input and exit after the transfers finish and the listener has been idle for at least the time of `-t`. Use a datagram wait entry in inetd.conf.

Both modes allow 48 transfers per source address. Where the limit of open files leaves room for fewer than 64, a fourth of them stays free for other addresses too. At either limit, a new request can replace the oldest request still waiting for its first valid reply, or else a transfer whose client left two packets without an answer, from the same address when that address reached its limit. If there is neither, leave the new request unanswered so the client can retry. The service has no automatic startup and provides no authentication. Choose a directory containing only files intended for public transfer.

Relative paths are resolved under the export directories in order. Absolute paths must begin with an export directory. Without `-s`, a request may not name a parent directory. Symbolic links are followed, to a depth of 40, as long as they stay in the export directories. A link that leads out of them is answered with "Forbidden directory". With `-s`, the directory is the root of the file system, so that a link to `/boot/kernel` names boot/kernel in it, and a parent directory never leads out.

Downloads require a publicly readable regular file. Uploads require a publicly writable regular file unless creating a new file with `-c`. A failed upload can leave a partial file.

## Options

- **`-l`**, **`--listen`**\
  Bind UDP port 69 and detach.

- **`-L`**, **`--foreground`**\
  Run the standalone listener in the foreground.

- **`-a`**, **`--address=ADDRESS`**\
  Where a standalone listener listens: an address or the name of a host, with a colon and a port after it if it is not port 69, or just a colon and a port. The port is a number or the name of a service. Enclose an IPv6 address with a port in brackets.

- **`-4`**, **`--ipv4`**\
  Listen on an IPv4 address, which is what the server does without an address.

- **`-6`**, **`--ipv6`**\
  Listen on an IPv6 address. Without an address, that is every one. Another server can serve IPv4 at the same port.

- **`-P`**, **`--pidfile=FILE`**\
  Write the process ID of a standalone listener to *FILE* before giving up the rights of root. A file that cannot be written is reported in the system log, and the server goes on. The file stays when the server ends. Choose a folder that only root can write, such as `/run`.

- **`-t`**, **`--timeout=SECONDS`**\
  From inetd, exit when no request came for so long and no transfer is left. The default is 2 seconds.

- **`-s`**, **`--secure`**\
  Use chroot to make the one export directory the filesystem root. This requires privilege.

- **`-u`**, **`--user=USER`**\
  A server that root started takes the user ID, the group ID, and the other groups of *USER* before it opens the exported directories. The default is nobody. A server that another user started keeps its own identity.

- **`-c`**, **`--create`**\
  Allow uploads to create new files in directories that the user of the server may write. The mode is 0666, unless `-U` or `-p` says otherwise.

- **`-U`**, **`--umask=MASK`**\
  Take the bits of the octal *MASK* off the mode of a new file.

- **`-p`**, **`--permissive`**\
  Serve whatever the system allows the user of the server to read or to write, public or not. New files take the umask that the server was started with.

- **`-m`**, **`--map-file=FILE`**\
  Rewrite the names of requests by the rules in *FILE*, which is read once, before the root changes. See [Rewriting names](#rewriting-names).

- **`-r`**, **`--refuse=OPTION`**\
  Leave *OPTION* out of every answer: `blksize`, `blksize2`, `tsize`, `timeout`, `utimeout`, or `rollover`. Repeat it for more than one.

- **`-B`**, **`--blocksize=SIZE`**\
  Agree to no blocks above *SIZE* bytes, from 512 to 65464. A block that fits one packet of the network needs no reassembly: 1468 bytes on Ethernet.

- **`-R`**, **`--port-range=LOW:HIGH`**\
  Send each transfer from the first free port of this range.

- **`-T`**, **`--retransmit=MICROSECONDS`**\
  Send a packet again when no answer came for this time, from 10000 to 255000000. The default is a second.

- **`-v`**, **`--verbose`**\
  Write each request to the system log, with the facility `daemon` and the level `notice`. A second `-v` adds each error that a client gets, and a third one what each rule of `-m` did.

- **`--verbosity=LEVEL`**\
  The same as *LEVEL* times `-v`.

## Limits

The original also serves these, and this one does not:

- A link that leads out of the export directories without `-s`.
- The whole file system, when the command line names no directory. This server refuses to start.
- A timeout above 5 seconds, because it would hold a place for minutes.

The original takes relative names only with `-s`, waits 15 minutes for the next request from inetd without `-t`, sends from any free port of the range of `-R`, listens on IPv6 as well without `-a`, and removes the file of `-P` when it ends. With `gg` and a group in the replacement, the original takes the group from the wrong place after the first match.

## Rewriting names

Each line of the file of `-m` holds a rule: letters that say what to do, an extended regular expression (regex(7)), and a replacement, separated by white space. White space or `#` in the last two follows a backslash. A line, or the rest of one, after `#` is a comment. Each rule is tried once, from the first to the last, on what the rules before it left.

- **`r`**\
  Replace what the expression matched.

- **`g`**\
  With `r`, replace again while the expression matches the new name. `gg` goes on after what it replaced.

- **`i`**\
  Take capitals and small letters as the same.

- **`e`**\
  If the rule matched, the name is ready.

- **`s`**\
  If the rule matched, start over with the first one. This does nothing beside `r`.

- **`a`**\
  If the rule matched, refuse the request. A replacement is the text of the error.

- **`G`**, **`P`**\
  Only for downloads, or only for uploads.

- **`4`**, **`6`**\
  Only for clients with an IPv4 address, or with an IPv6 address.

- **`~`**\
  The rule applies if the expression does not match. This does not go with `r`.

- **`E`**\
  As `e`, but only if a file that can be downloaded has the name that the rule leaves. Without one, the name stays as it was, and the next rule gets it. This does not go with one `g`.

In a replacement, `\0` is what matched, `\1` to `\9` are the groups, `\i` is the address of the client, `\x` is that address in hexadecimal, and `\U`, `\L`, and `\E` turn what follows into capitals, into small letters, and back. A name longer than 4096 bytes, or a rule tried 4096 times, ends the request with "Remap table failure".

## Protocol

Requests are limited to 512 bytes. Transfers stream octet or netascii data in blocks of 512 bytes by default. Negotiated block sizes range from 8 to 65464 bytes, and a larger one is answered with the largest; `blksize2` is rounded down to a power of two. The initial timeout defaults to one second and accepts up to 5 seconds, from `timeout` in seconds or `utimeout` in microseconds. Longer valid timeout options are declined. A packet without an answer is sent six times in all, with the wait doubled after each one. The tsize option applies to octet transfers. `rollover` says whether block 0 or block 1 follows block 65535. Without it, block 0 does. An option that is not known, or whose value is not a number, is left out of the answer. An option that is given twice or that is out of its range ends the request with an error.

Only a request gets an answer from the port of the server. An error, or another packet that belongs to a transfer, gets none there, and an error from a stranger to a transfer gets none either, so that two programs cannot answer each other without end.

## Exit status

0 on success, 64 for a bad value of an option, 66 for an address or a file that cannot be used, 67 for an unknown user, 74 for an unknown option, 78 for a bad rule, and 1 for anything else. Failures but the last two kinds go to the system log. With `-s`, the server keeps the folder of the log's socket open, so that it also reaches a log daemon that starts again.

## Related

[tftp(1)](tftp.md), [inetd(8)](inetd.md), RFC 1350, RFC 2347, RFC 2348, and RFC 2349.

[Manual page](../../userland/man/pages/man8/tftpd.8) · [All commands](README.md)
