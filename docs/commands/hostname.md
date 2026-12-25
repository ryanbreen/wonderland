<!-- Written by `python3 scripts/command-pages.py` from userland/man/pages/man1/hostname.1. Do not edit it by hand. -->

# hostname

Show or change the system node name.

Compared with **hostname 3.25**, the version in Debian 13, in 2 of its [13 test cases](../../userland/hostname/suite).

> [!NOTE]
> See [Limits](#limits) for what is missing or different.

## Examples

Print the name of this host up to the first dot.

```sh
hostname -s
```

Print its addresses.

```sh
hostname -I
```

## Usage

```
hostname [-v] [-s | -f | -d | -a | -i | -I | -A]
hostname [-bv] [NAME | -F FILE]
```

With no options, print the same node name as uname `-n`. If several queries are given, the last one selects the output. Root may supply a new NAME for this boot. This changes the kernel value and leaves the resolver configuration alone.

## Options

- **`-s`**, **`--short`**\
  Print the part before the first dot without consulting the resolver.

- **`-f`**, **`--fqdn`**, **`--long`**\
  Print the canonical name. Lookup checks `/etc/hosts` before asking the configured IPv4 DNS server for address records.

- **`-d`**, **`--domain`**\
  Print the canonical name after its first dot, or nothing for a single label.

- **`-a`**, **`--alias`**\
  List aliases for the node name.

- **`-i`**, **`--ip-address`**\
  Print the addresses obtained by looking up the name.

- **`-I`**, **`--all-ip-addresses`**\
  Print the addresses of the interfaces that are up, without a name lookup. Loopback interfaces and IPv6 link-local addresses are left out.

- **`-A`**, **`--all-fqdns`**\
  Print the name of each address that `-I` prints. An address without a name is skipped, and one name is printed again for each address that has it. A name comes from `/etc/hosts`, or from the name servers in `/etc/resolv.conf`, each asked once for at most five seconds.

- **`-F FILE`**, **`--file=FILE`**\
  Set the name from the first nonempty line after removing # comments.

- **`-b`**, **`--boot`**\
  Allow an absent or empty file. If no replacement is supplied, keep an existing name or set the local default when unset.

- **`-v`**, **`--verbose`**\
  Describe the operation on standard error.

- **`-V`**, **`--version`**\
  Print the release.

- **`-h`**, **`--help`**\
  Print usage.

## Limits

A new name may contain up to 64 bytes. Each dot-separated label must start and end with an ASCII letter or digit. Interior hyphens are allowed. The addresses that `-i` prints can differ from those of the interfaces, which `-I` prints. No other source of names is asked for `-A`: on macOS, a name known only to the local network's multicast DNS is not found. On Breenix, `-I` and `-A` list IPv4 addresses only. The `-y`, `--yp`, and `--nis` options are missing; use [nisdomainname(1)](nisdomainname.md).

## Related

[uname(1)](uname.md), hosts(5)

[Manual page](../../userland/man/pages/man1/hostname.1) · [All commands](README.md)
