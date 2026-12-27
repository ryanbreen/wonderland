<!-- Written by `python3 scripts/command-pages.py` from userland/man/pages/man1/nslookup.1. Do not edit it by hand. -->

# nslookup

Ask name servers, one name at a time or in a conversation.

Compared with **BIND 9 9.20.30**, the version in Debian 13, in 53 of its [54 test cases](../../userland/nslookup/suite).

> [!NOTE]
> See [Limits](#limits) for what is missing or different.

**On this page:** [Examples](#examples) · [Usage](#usage) · [Options](#options) · [Commands](#commands) · [International names](#international-names) · [Exit status](#exit-status) · [Files](#files) · [Limits](#limits) · [Related](#related)

## Examples

The mail servers of a domain.

```sh
nslookup -type=MX example.com
```

A conversation with one server.

```sh
nslookup - 192.0.2.1
```

## Usage

```
nslookup [-OPTION...] [NAME [SERVER]]
nslookup [-OPTION...] - SERVER
```

Ask a name server for the IPv4 and IPv6 addresses of NAME, or for the name of an address.

SERVER is an address or a name. Without one, nslookup asks the servers in `/etc/resolv.conf`, or this host when it lists none. A server that fails is passed over for the next one, and so is one from that file that does not ask other servers for us, unless `-norecurse` is set. nslookup says so, and takes the last one's reply as it is.

Without NAME, or with `-` in its place, read names and commands from the standard input, one a line. On a terminal, nslookup shows a prompt, and an empty line ends the conversation.

## Options

An option can also be given to the command set, without its dash. Short forms are in parentheses. The words recurse, search, defname, debug, and fail, and those with no before them, can be cut short.

- **`-type=TYPE (ty, querytype, query, qu, q)`**\
  Ask for this type, by its name or as TYPE and a number. AXFR shows a whole zone. IXFR shows what changed in it since serial number 0, which is most often all of it. Over UDP that is one reply, which holds only the SOA record when the changes do not fit, and `-vc` asks for all of them. Without a type, ask for A and AAAA records, or for the PTR record of an address.

- **`-class=CLASS (cl)`**\
  Ask in this class: IN, CH, HS, or ANY.

- **`-domain=NAME (do)`**\
  Use this name as the whole search list, and search.

- **`-ndots=N`**\
  Try a name with fewer dots than this in the search list first. The default is 1, or the number that `/etc/resolv.conf` gives.

- **`-port=PORT (po)`**\
  Ask at this port instead of 53.

- **`-retry=N (ret)`**\
  Send a UDP question this often in all. The default is 3, or the option attempts of `/etc/resolv.conf`.

- **`-timeout=SECONDS (t)`**\
  Wait this long for a reply. The default is 5 seconds over UDP and 10 over TCP. A transfer has this time for each message.

- **`-search`**, **`-nosearch`**, **`-defname`**, **`-nodefname`**\
  Use the search list, or do not. The default is to use it.

- **`-recurse`**, **`-norecurse`**\
  Ask the server to ask other servers, or do not. The default is to ask.

- **`-vc`**, **`-novc`**\
  Ask over TCP, or over UDP. The default is UDP, except for a transfer and for the type ANY.

- **`-fail`**, **`-nofail`**\
  Take a server's failure (SERVFAIL) as the answer, or try the next server. The default is to try. As in the original, a failure from a server of `/etc/resolv.conf` that does not ask other servers for us is still passed over, unless `-norecurse` is set.

- **`-debug`**, **`-nodebug`**\
  Show every section of the replies, or do not. The default is not to.

- **`-all`**\
  Show the servers and the options.

- **`-d2`**, **`-nod2`**\
  Tell on the standard error about each step: the name, the server that is asked, how, with what limit and how many tries left, and what came back after how long. Or do not, which is the default.

- **`-sil`**\
  Accepted, and does nothing.

- **`-version`**, **`--version`**\
  Show the version.

- **`--help`**\
  Show a summary of the options.

## Commands

- **`NAME`**\
  Look up a name or an address. Other words on the line are ignored, as in the original.

- **`set OPTION`**\
  Change an option, as in “set `type=MX`”.

- **`server [NAME]`**, **`lserver [NAME]`**\
  Ask this server from now on, and show it. Without NAME, show the servers. Both words find NAME with this host's own resolver.

- **`exit`**\
  End the conversation. So does the end of the input.

## International names

International names are for a UTF-8 locale, and not when `IDN_DISABLE` is in the environment, whatever its value. A name with other letters than those of ASCII is then asked for in its xn-- form (UTS 46), and one that has no such form as it is. The names in replies are shown in their xn-- form.

## Exit status

0 when every question got an answer, 1 when one failed, when none was asked, or when some output could not be written, and 10 when a name cannot exist, such as one with a label of more than 63 bytes. For a name without a type, the reply about IPv4 addresses decides, also one that has none: when no server then says anything about IPv6 addresses, the status is 0, as in the original.\
A wrong option is reported and left out. It does not change the status, as in the original.

## Files

- **`/etc/resolv.conf`**\
  The servers, the search list, and the options ndots, timeout, and attempts. A link-local server has its interface after it, as in fe80::1%eth0, and nslookup shows it with the number of the interface, as in fe80::1%2. As in the original, nslookup stops when a line names a server that is no address, an interface that this host does not have, or a number that is not one. The search list is not for a name that ends in a dot.

## Limits

With d2, the original shows what its own functions do, by their names, and here are the steps in plain words.\
The commands finger, help, ls, root, view, and ? only say that they are missing, as in the original. There is no line editing and no history at the prompt.

A reply over UDP that ends in the middle of a record is an error, even when it says that it is cut short, as in the original. [dig(1)](dig.md) asks again over TCP then, and so does `-vc` from the start.

An address record of the class CH is read as the four bytes of one of the class IN. The original reads another form there, so it shows other text for such a reply, or calls it a bad packet.

The original exits with 0 also when its output is lost, for example on a full disk. For both, a reader that closes the pipe early is no error.

## Related

[dig(1)](dig.md), [host(1)](host.md), [getent(1)](getent.md)

[Manual page](../../userland/man/pages/man1/nslookup.1) · [All commands](README.md)
