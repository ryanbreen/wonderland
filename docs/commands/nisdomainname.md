<!-- Written by `python3 scripts/command-pages.py` from userland/man/pages/man1/nisdomainname.1. Do not edit it by hand. -->

# nisdomainname

Read or set the NIS domain.

Compared with **hostname 3.25**, the version in Debian 13, in 4 of its [6 test cases](../../userland/nisdomainname/suite).

> [!NOTE]
> **Limits:** The other options of hostname are not here: use [hostname(1)](hostname.md) and [dnsdomainname(1)](dnsdomainname.md). The original has no `-v` and no `--verbose`.

## Usage

```
nisdomainname [-vy] [-F FILE | NAME]
```

Print the current NIS domain followed by a newline. A privileged caller can supply a new value. The NIS name is independent of the DNS search suffix and the node name. If the name is not set, say so and exit with status 1.

## Options

- **`-F`**, **`--file FILE`**\
  Read the first nonempty name, discarding comments introduced by a number sign.

- **`-v`**, **`--verbose`**\
  Describe the operation on standard error, and name FILE when it cannot be read.

- **`-y`**, **`--nis`**\
  Accepted. It is what this command does.

[Manual page](../../userland/man/pages/man1/nisdomainname.1) · [All commands](README.md)
