<!-- Written by `python3 scripts/command-pages.py` from userland/man/pages/man1/fixtured.1. Do not edit it by hand. -->

# fixtured

Serve canned network replies for tests.

## Usage

```
fixtured [OPTION]... DIRECTORY
```

Read DIRECTORY/fixture.tsv and every file it names into memory, bind each service it lists, and answer clients the same way on every run until killed. The services are HTTP/1.1 (RFC 9112), FTP (RFC 959 with RFC 2428 and RFC 3659 extensions), TFTP (RFC 1350), telnet banners, DNS over UDP (RFC 1035), whois (RFC 3912), and a raw TCP reply for nc. Once every socket is bound, fixtured prints one line per socket, naming the service and its address, and then the word ready.

fixtured listens only on the address it is given, the loopback address by default. The one connection it opens is active-mode FTP data, and only to the address the FTP control connection came from: a PORT or EPRT command naming any other address gets reply 501. FTP and TFTP uploads stay in memory for the server's lifetime and are visible to later sessions. Passive FTP data uses the control port plus one.

## Options

- **`-l`**, **`--listen ADDRESS`**\
  Bind every service on ADDRESS instead of the loopback address.

- **`-c`**, **`--check`**\
  Read the fixture, list its services, and exit without binding anything.

- **`--help`**\
  Display a summary of the options and exit.

- **`--version`**\
  Output version information and exit.

## Fixture rows

Each line of fixture.tsv is a row of tab-separated fields. Empty lines and lines starting with # are ignored. Files are named relative to DIRECTORY.

- **`http PORT METHOD TARGET STATUS TYPE FILE [HEADER]`**\
  Answer METHOD TARGET with STATUS and FILE as the body. A FILE of `-` sends no body and a TYPE of `-` sends no Content-Type. HEADER adds one field line. HEAD falls back to the GET row, and a TARGET of \* matches any request.

- **`ftp PORT DIR`**\
  Serve the tree under DIR to any user and password.

- **`tftp PORT DIR`**\
  Serve the files under DIR over UDP.

- **`telnet PORT FILE`**\
  Send FILE and close.

- **`dns PORT NAME TYPE TTL VALUE`**\
  Answer one record: A, AAAA, NS, CNAME, PTR, MX (written PREF HOST), or TXT.

- **`whois PORT QUERY FILE`**\
  Send FILE for the query line QUERY.

- **`nc PORT FILE`**\
  Send FILE once the client has closed its sending side.

## Exit status

fixtured runs until it is killed. It exits with status two for a usage error and one when the fixture cannot be read or a socket cannot be bound.

## Related

[battery(1)](battery.md), [curl(1)](curl.md), [ftp(1)](ftp.md), [tftp(1)](tftp.md), [dig(1)](dig.md), [whois(1)](whois.md), [nc(1)](nc.md)

[Manual page](../../userland/man/pages/man1/fixtured.1) · [All commands](README.md)
