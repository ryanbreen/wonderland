<!-- Written by `python3 scripts/command-pages.py` from userland/man/pages/man1/dig.1. Do not edit it by hand. -->

# dig

Ask name servers, and show their replies.

Compared with **BIND 9 9.20.30**, the version in Debian 13, in 109 of its [110 test cases](../../userland/dig/suite).

> [!NOTE]
> See [Limits](#limits) for what is missing or different.

**On this page:** [Examples](#examples) · [Usage](#usage) · [Options](#options) · [Plus options](#plus-options) · [International names](#international-names) · [Exit status](#exit-status) · [Files](#files) · [Limits](#limits) · [Related](#related)

## Examples

The mail servers of a domain.

```sh
dig +short example.com MX
```

How the name is found from the root.

```sh
dig +trace +nodnssec www.example.com
```

All of a zone, from a server that allows it.

```sh
dig @192.0.2.1 example.com AXFR
```

Ask over TLS, and make sure of the server.

```sh
dig @192.0.2.1 +tls-ca +tls-hostname=dns.example.com example.com
```

Ask over HTTPS, and show the reply for a program.

```sh
dig @dns.example.com +https +yaml example.com
```

## Usage

```
dig [@SERVER] [OPTION...] [NAME] [TYPE] [CLASS] [+OPTION...]
dig -f FILE [OPTION...]
```

Send a DNS query for each NAME, and show the whole reply: its header, its EDNS record, and its sections, then how long it took, who sent it, and its size. Without a NAME, ask for the root's name servers. TYPE is A by default. It can be any type's name, TYPE followed by a number, AXFR to copy a zone, or `IXFR=SERIAL` for the changes since that serial number. CLASS is IN by default.

A SERVER is an address or a name, and every address of a name is tried in turn. Without one, dig asks the servers in `/etc/resolv.conf`, or this host when it lists none.

Options before the first NAME hold for every query, and options after a NAME only for that one. The options `-4`, `-6`, `-b`, `-k`, `-p`, `-u`, `-y`, +cmd, +domain, +ndots, +search, +short, +split, and +timeout hold for the whole run wherever they stand.

## Options

- **`-4`**, **`-6`**\
  Use only IPv4, or only IPv6, also for the servers that +trace and +nssearch find, and for the addresses of every `@SERVER`. In a line of a batch file, it holds from there on.

- **`-b ADDRESS[#PORT]`**\
  Send queries from this address of this host, and only to addresses of its family.

- **`-c CLASS`**\
  Ask for this class: IN, CH, HS, or ANY.

- **`-f FILE`**\
  Read command lines from FILE, one a line, or from the standard input when it is `-`. Each starts with the options of the real command line.

- **`-h`**, **`--help`**\
  Show a summary of the options.

- **`-k FILE`**\
  Sign the queries, and check the replies, with the key in FILE (RFC 8945).

- **`-m`**\
  Accepted, and does nothing.

- **`-p PORT`**\
  Ask at this port instead of the usual one: 53, 853 for TLS, 443 for HTTPS, or 80 for HTTP.

- **`-q NAME`**\
  Ask for NAME, even if it looks like a type, a class, or an option.

- **`-r`**\
  Do not read `~/.digrc`.

- **`-t TYPE`**\
  Ask for this type. After it, a word on the command line is always a NAME.

- **`-u`**\
  Show times in microseconds.

- **`-v`**, **`--version`**\
  Show the version.

- **`-x ADDRESS`**\
  Ask for the name of an IPv4 or IPv6 address.

- **`-y [HMAC:]NAME:KEY`**\
  Sign as `-k` does, with this name and base64 key. HMAC is hmac-md5 (the default), hmac-sha1, hmac-sha224, hmac-sha256, hmac-sha384, or hmac-sha512, and a number of bits after it, as in hmac-sha256-128, shortens the signature. Other users can see a key on the command line, so `-k` is safer.

## Plus options

A plus option can be shortened while it stays clear. With no before its name, as in +nostats, it is off. Those marked (on) are on from the start.

### The query

- **`+aaflag`**, **`+aaonly`**, **`+cdflag`**, **`+raflag`**, **`+tcflag`**, **`+zflag`**\
  Set this bit of the header.

- **`+adflag (on)`**\
  Ask whether the server has validated the data.

- **`+rdflag`**, **`+recurse (on)`**\
  Ask the server to find the answer for us. +trace and +nssearch set it as they need.

- **`+header-only`**\
  Send no question.

- **`+opcode=CODE`**\
  Send this operation, by its name or its number.

- **`+qid=NUMBER`**\
  Send this query ID instead of a random one.

- **`+fuzztime[=SECONDS]`**\
  Sign with this time, for tests that need the same bytes each time.

### The EDNS record

- **`+edns[=VERSION] (on)`**\
  Send an EDNS record of this version, 0 by default.

- **`+bufsize[=BYTES]`**\
  Say that we take UDP replies of this size, 1232 by default.

- **`+cookie[=HEX] (on)`**\
  Send a cookie (RFC 7873), random by default.

- **`+coflag`**, **`+dnssec`**, **`+do`**, **`+ednsflags[=NUMBER]`**\
  Set the compact answers flag, ask for signatures, or set the other flags by number.

- **`+ednsnegotiation (on)`**\
  Ask again with the server's version when it does not know ours.

- **`+ednsopt=CODE[:HEX]`**\
  Add this option, by name or number. It can be repeated, and +noednsopt takes them all out.

- **`+expire`**, **`+keepalive`**, **`+nsid`**\
  Ask for the time before a secondary server drops the zone, for how long an idle TCP connection may stay open, or for the server's own name.

- **`+padding=BYTES`**\
  Fill the query up to a multiple of this size.

- **`+subnet=ADDRESS[/LENGTH]`**\
  Ask for the answer that this network would get. +subnet=0 says that we give none.

### The exchange

- **`+tcp`**, **`+vc`**\
  Use TCP. A zone transfer always does.

- **`+ignore`**\
  Show a truncated UDP reply instead of asking again over TCP.

- **`+timeout=SECONDS`**\
  Wait this long for a reply, 5 seconds by default, or as long as `/etc/resolv.conf` says.

- **`+tries=NUMBER`**, **`+retry=NUMBER`**\
  Send a UDP query this many times in all, 3 by default, or this many times after the first. Without one, the option attempts of `/etc/resolv.conf` says how many times in all.

- **`+fail (on)`**\
  Take a server's failure as the answer. With +nofail, try the next server.

- **`+badcookie (on)`**\
  Ask again with the server's cookie when it wants one.

- **`+besteffort (on)`**\
  Show what can be read of a broken reply. With +nobesteffort, show its bytes.

- **`+keepopen`**\
  Accepted. Each TCP query still has a connection of its own.

- **`+proxy[=FROM[#PORT]-TO[#PORT]]`**, **`+proxy-plain[=FROM[#PORT]-TO[#PORT]]`**\
  Start with a header of the PROXY protocol, version 2, as a load balancer does, to test a server that is behind one. It says that the query came from the address FROM to the address TO, or, without a value, that the proxy asks for itself. The port of FROM is 0 by default. That of TO is the one of FROM, or 53 when neither has one. Over TLS, +proxy sends the header encrypted, and +proxy-plain sends it ahead of the encryption. Elsewhere they are the same.

### Encryption

- **`+tls`**\
  Ask over TLS (RFC 7858). Anyone on the way could still pose as the server, unless one of the next options is there.

- **`+tls-ca[=FILE]`**\
  Go on only if an authority in FILE, in PEM format, or one that the system trusts, vouches for the server under the name or the address of `@SERVER`. When none does, dig says so and asks nothing. This and the next options use TLS by themselves, and they work with +https too.

- **`+tls-hostname=NAME`**\
  Expect this name, or this address, in the server's certificate. Without +tls-ca=FILE, the system's authorities have to vouch for it.

- **`+tls-certfile=FILE`**, **`+tls-keyfile=FILE`**\
  Show the server this certificate, with the ones that lead to its authority after it, and prove it with this key, both in PEM format. Each needs the other, and the server is checked as with +tls-ca. The terminal is asked for the password of a key that has one.

- **`+https[=PATH]`**, **`+https-get[=PATH]`**\
  Ask over HTTP/2 and TLS (RFC 8484), with POST or with GET, at this path of the server. It is /dns-query by default.

- **`+http-plain[=PATH]`**, **`+http-plain-get[=PATH]`**\
  The same without TLS, for tests, and for a server behind a proxy that has the certificate. A later +https, +tls, +tls-ca, or other option about certificates brings TLS back.

### The name

- **`+search`**, **`+defname`**\
  Try the domains that `/etc/resolv.conf` lists for a name with fewer dots than +ndots. The next one is tried only when a name does not exist, and not when it has no such record.

- **`+domain=NAME`**\
  Try only this domain, and search.

- **`+ndots=NUMBER`**\
  A name with this many dots stands alone. The default is 1, or the number that `/etc/resolv.conf` gives.

- **`+showsearch`**\
  Show the replies on the way too.

- **`+nssearch`**\
  Show the SOA record that each name server of the zone has. Each server is asked once. The exit status is 9 when none of them answers.

- **`+trace`**\
  Follow the delegations from the root down, up to 32 of them, and show each reply.

- **`+dns64prefix`**\
  Show the prefixes that the network of the server puts in front of an IPv4 address to make an IPv6 one, and nothing when it has none. They come from the IPv6 addresses of ipv4only.arpa (RFC 7050). This is a query of its own, ahead of those that follow, so no NAME is needed.

### The parts to show

- **`+all`**\
  Turn +additional, +answer, +authority, +cmd, +comments, +question, and +stats on or off.

- **`+additional`**, **`+answer`**, **`+authority`**, **`+question (on)`**\
  Show this section.

- **`+cmd (on)`**\
  Show the command line first.

- **`+comments (on)`**\
  Show the header, the EDNS record, and the names of the sections.

- **`+stats (on)`**\
  Show the time, the server, and the size.

- **`+qr`**\
  Show the query too.

- **`+short`**\
  Show only the data of the answers.

- **`+identify`**\
  With +short, show which server gave the answer, and how long it took.

- **`+onesoa`**\
  Show the SOA record of a zone transfer only once.

- **`+showbadcookie`**, **`+showbadvers`**\
  Show the replies that make dig ask again.

- **`+yaml`**\
  Show each message in YAML, with the times, the addresses, and the protocol, for another program to read. No remarks come between the messages. An entry of the type `DIG_ERROR` says why there is no message, or that the signature of the next one is not that of the key. With +short, the data of the answers follows each message on lines of its own, as in the original, and all of it together is not YAML. The options for the parts to show choose the sections, and those for the records, except +split, have no effect.

### The records

- **`+class`**, **`+ttlid (on)`**\
  Show the class, or the time to live.

- **`+ttlunits`**\
  Show the time to live in weeks, days, hours, minutes, and seconds.

- **`+crypto (on)`**\
  Show keys, signatures, and digests. With +nocrypto, a key is shown by its number.

- **`+expandaaaa`**\
  Write IPv6 addresses in full.

- **`+multiline`**\
  Write long records on several lines, with comments.

- **`+rrcomments`**\
  Write comments after keys. +multiline does so by itself.

- **`+split[=NUMBER] (on)`**\
  Break hex and base64 text into pieces of this length, a multiple of 4.

- **`+idnin (on)`**\
  Ask for international names in their xn-- form. After +noidnin, a name goes to the server in its own letters.

- **`+idnout`**\
  Show international names in their own letters, and not in the xn-- form. This is the default on a terminal.

- **`+idn`**\
  \+idnin and +idnout in one. They have no effect outside a UTF-8 locale.

- **`+unknownformat`**\
  Write the data of every record in hex (RFC 3597).

## International names

International names are for a UTF-8 locale, and not when `IDN_DISABLE` is in the environment, whatever its value, unless +idn, +idnin, or +idnout asks for them. A name with other letters than those of ASCII is then asked for in its xn-- form (UTS 46), and one that has no such form as it is. In a reply, a label whose xn-- form is wrong stays as it is. The original leaves it empty.

## Exit status

0 when a server replied, whatever its reply said, 1 for a mistake on the command line, 8 when the batch file cannot be read, 9 when no server replied or a transfer ended before the whole zone was there, and 10 for another error, such as output that cannot be written. The last query of several gives the status.

## Files

- **`~/.digrc`**\
  Options to start with, read before the command line.

- **`/etc/resolv.conf`**\
  The servers, the search list, and the options ndots, timeout, and attempts. A link-local server has its interface after it, as in fe80::1%eth0, and dig shows it with the number of the interface, as in fe80::1%2. As in the original, dig stops when a line names a server that is no address, an interface that this host does not have, or a number that is not one.

## Limits

As in the original, the exit status is 0 also when the server's certificate is refused, or when a file for TLS cannot be used. With +yaml, dig says so in place of the message, where the original says nothing. It also says there when a reply cannot be read, or has not the signature that the key asks for, and the original leaves out both.

In six places the original goes on without what was asked for, and dig here does not. It takes any certificate that a known authority signed when the server has an IPv6 address, where dig here wants that address in the certificate. After +notls-ca, or the same for another of these options, it asks without encryption while it shows TLS, where dig here stays with TLS and stops only the check, or leaves out only that file or name. After +http-plain, which can be in `~/.digrc`, it asks without encryption in spite of a later +https or +tls-ca, where dig here takes the last word, and its +nohttp-plain takes back +https too, where dig here keeps it. It checks a server only for the first lookup of a command, and takes a later one's +tls-ca and +tls-hostname without another look, where dig here checks for each. And when TLS cannot start, it can end with status 0 and no word, or wait forever, where dig here says why, and tries again. After +https-get or +http-plain-get in `~/.digrc`, it asks with GET whatever comes later, where +nohttps-get and +nohttp-plain-get end that here.

The time that +timeout gives is for all of the wait for a reply. The original begins again with each reply to another question, so a server can hold it for longer. A transfer has that time for each message.

A key file holds one key statement and no other. `-k` does not read the older pairs of key files, or SIG(0) keys.

\+trace and +nssearch ask one server after another, in the order of the reply. The original asks a zone's servers all at once, and the last of them to finish decides what it says: it can report that none could be reached after one that answered.

An address record of the class CH is read as the four bytes of one of the class IN. The original reads another form there, so it shows other text for such a reply, or calls it a bad packet.

When a zone transfer breaks off, the next try starts from the beginning, as with the original, so the output has the records of both, with a message between them. The exit status is then 9 however the next try ends, even if the zone was whole in the end, where the original's is 0. +tries=1 asks once. A transfer that the server refuses before it sends any record gives 0, as with the original.

When output is lost, for example on a full disk, the exit status is 10. The original's is not changed. For both, a reader that closes the pipe early is no error.

## Related

[host(1)](host.md), [nslookup(1)](nslookup.md), [getent(1)](getent.md)

[Manual page](../../userland/man/pages/man1/dig.1) · [All commands](README.md)
