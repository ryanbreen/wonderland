<!-- Written by `python3 scripts/command-pages.py` from userland/man/pages/man1/whois.1. Do not edit it by hand. -->

# whois

Ask a registry about a domain, an address, or a handle.

Compared with **whois 5.6.3**, the version in Debian 13, in all of its [10 test cases](../../userland/whois/suite).

**On this page:** [Examples](#examples) · [Usage](#usage) · [Options](#options) · [Which server is asked](#which-server-is-asked) · [Options for the RIPE database](#options-for-the-ripe-database) · [The question](#the-question) · [The answer](#the-answer) · [Files](#files) · [Environment](#environment) · [Exit status](#exit-status) · [Related](#related)

## Examples

Ask who has a domain.

```sh
whois example.com
```

## Usage

```
whois [OPTION]... OBJECT...
```

Send one question over TCP to the server of the registry that knows the object, and copy its answer. Both travel in clear text. The words of the object are joined with spaces, and the last one is sent in small letters. In a UTF-8 locale, a name in other letters than those of ASCII is sent as DNS spells it. What is not UTF-8 in an object or an option is lost: U+FFFD is sent in its place.

## Options

- **`-h`**, **`--host HOST[:PORT]`**\
  Ask this server. Write an IPv6 address with a port as `[ADDRESS]:PORT`. When `-p` is given too, all of HOST is a name.

- **`-p`**, **`--port PORT`**\
  Connect to this port, or to this service in `/etc/services`. The default is 43. With `-I` it is the port of the server that IANA names.

- **`-I`**\
  Ask whois.iana.org about the object, show its answer, and then ask the server that it refers to. The status is 1 if it names none.

- **`-H`**\
  Leave out the legal notices of these registries and registrars: Verisign, Nominet, CIRA, Afilias, the Public Interest Registry, NeuStar, CentralNic, GoDaddy, Tucows, and Register.com. Other notices stay. A notice that stands last hides all that follows it.

- **`--verbose`**\
  Name each server before asking it, and show the question.

- **`--no-recursion`**\
  Do not go on to the server that an answer names.

- **`--help`**, **`--version`**\
  Show the usage or the version, and end.

## Which server is asked

These come first, in this order: the server that `-h` names, whois.iana.org with `-I`, whois.ripe.net with one of the options for it, and the server that `/etc/whois.conf` names for the object. Otherwise the object decides:

- **`example.com`**, **`example.net`**\
  The server of Verisign, which has these domains. Its answer names the server of the registrar, which is asked next and knows more.

- **`example.info`**, **`example.me`**\
  The server that IANA names, by the rule for other domains below, and then that of the registrar, which the answer names in a line that starts with Registrar WHOIS Server:. The original does this for the domains `.bz`, `.in`, with those of India in other scripts, `.info`, `.lc`, `.me`, `.mobi`, `.pr`, `.tv`, and `.vc`, and so does this program. For any other domain, the answer of the registry is the last one.

- **`example.dev`**\
  A generic domain that ICANN has added since 2013 has its server at `whois.nic.DOMAIN`, as its agreement with the registry says. If that host has no address, the next rule holds.

- **`example.org`**, **`example.co.uk`**\
  For any other top-level domain, whois.iana.org is asked for the server of the registry, and then that server for the object. IANA gets only the last part of the name. If it names no server, `whois.nic.DOMAIN` is asked if there is such a host.

- **`com`**\
  A top-level domain by itself is known to IANA. When the answer of IANA has a line that starts with refer:, the server of that line is asked next.

- **`192.0.2.1`**, **`192.0.2.0/24`**, **`2001:db8::1`**, **`AS64496`**\
  The regional registry that has the address, the network, or the number, by the registries that IANA publishes and by the report of the regional registries themselves on what each of them has allocated. IANA is asked about what it keeps for a special use. When ARIN's answer says that a network has gone to another registry, that one is asked next.

- **`2.0.192.in-addr.arpa`**, **`8.b.d.0.1.0.0.2.ip6.arpa`**\
  The registry of that network.

- **`2002:c000:201::1`**, **`2001:0:...`**\
  For 6to4 and Teredo, the registry of the IPv4 address inside the IPv6 address.

- **`AB1-RIPE`**, **`EXAMPLE-MNT`**, **`AS-EXAMPLE`**\
  RIPE, for these endings and for the names of sets of RFC 2622. The endings `-AP`, `-ARIN`, `-AFRINIC`, and `-LACNIC` choose those registries.

- **`NET-192-0-2-0-1`**\
  The server in `WHOIS_SERVER`, or whois.arin.net for a word with a hyphen.

The tables were made in December 2026. Networks move between registries, so an answer can say that another one has it. Name that one with `-h`.

Some zones below a top-level domain have a registry of their own, such as uk.com, eu.org, co.za, and priv.at, and a name below one of them goes to that registry. For a zone that is not in the tables, name the server with `-h` or in `/etc/whois.conf`.

## Options for the RIPE database

These are sent before the object, in the order given. whois.apnic.net and whois.afrinic.net know them too. Another server gets them as well, after a warning.

- **`-l`**, **`-L`**\
  The next larger network, or every larger one.

- **`-m`**, **`-M`**\
  The next smaller networks, or every smaller one.

- **`-x`**\
  Only a network that is the same.

- **`-c`**\
  The smallest network that names an incident response team.

- **`-b`**\
  Only the range of addresses and the contact for abuse.

- **`-B`**\
  Show every attribute, with email addresses.

- **`-d`**\
  Also show the domains for looking up names backwards.

- **`-G`**\
  Do not group objects that belong together.

- **`-K`**\
  Show only the primary keys.

- **`-r`**\
  Do not look up the contacts.

- **`-R`**\
  Show the domain that this database has, also if it refers to another one.

- **`-a`**\
  Search all databases that the server mirrors.

- **`-s SOURCE[,SOURCE]...`**\
  Search these databases.

- **`-i ATTRIBUTE[,ATTRIBUTE]...`**\
  Search for objects in which one of these attributes has the value.

- **`-T TYPE[,TYPE]...`**\
  Search only for objects of these types.

- **`-g SOURCE:FIRST-LAST`**\
  Show the changes of a database between two serial numbers. As with Debian's whois, an object is needed too, or one of the next three options.

- **`-t TYPE`**, **`-v TYPE`**\
  Show the template of a type, or the long one with explanations. No object is needed.

- **`-q version`**, **`-q types`**, **`-q sources`**\
  Show what the server says of itself. No object is needed.

## The question

Some servers want more than the object. ARIN gets `n +` before an address, `r + =` before a network, and `a` before the digits of an AS number, and an object with a space goes as it is. DENIC gets `-T dn,ace` before a domain, and Punktum dk `--show-handles`. JPRS and JPNIC get `/e` after the object, for an answer in English, unless the locale is Japanese. The databases of RIPE, APNIC, and AFRINIC are told the name and version of this program, as RIPE asks. Verisign gets `domain` before a name of two parts, so that it shows no hosts of similar names.

## The answer

Lines end as Unix ends them. In a UTF-8 locale, a line that is not UTF-8 is read as ISO 8859-1, and the answers of JPNIC and JPRS as ISO-2022-JP. In the C locale the bytes stay as they came. Each server has 60 seconds, from the connection to the end of its answer.

Anybody can put control characters into the record of a name, and a terminal would do what they say. On a terminal, all but tabs are shown as `cat -v` shows them, such as `^[` for ESC. A pipe or a file gets them as they came. The original sends them to the terminal too.

## Files

- **`/etc/whois.conf`**\
  Each line has an extended regular expression, white space, and the server for the objects that match it, with `:PORT` if it is not 43. Capitals make no difference. The first line that matches counts. Empty lines and those that start with # do not. For example:

  ```
  \.tv\.com$    whois.example.org
  ^as645[0-9]+$ whois.example.net:4343
  ```

## Environment

- **`WHOIS_OPTIONS`**\
  Options that come before those of the command line.

- **`WHOIS_SERVER`**\
  The server for an object that no rule knows.

- **`WHOIS_HIDE`**\
  If set, the same as `-H`.

- **`LC_ALL`**, **`LC_CTYPE`**, **`LANG`**\
  The characters of the terminal.

- **`LC_MESSAGES`**, **`LANG`**\
  The language of the answers of JPRS and JPNIC.

## Exit status

- **`0`**\
  The server has answered. An answer may say that it knows no such object.

- **`1`**\
  No server is known for the object, a server that should name another one named none, as that of the registry does for a name that is free, or the usage was wrong.

- **`2`**\
  A server could not be found or reached, or took too long, or the configuration has an error.

## Related

[host(1)](host.md), [dig(1)](dig.md)

[Manual page](../../userland/man/pages/man1/whois.1) · [All commands](README.md)
