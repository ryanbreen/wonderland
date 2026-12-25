<!-- Written by `python3 scripts/command-pages.py` from userland/man/pages/man1/domainname.1. Do not edit it by hand. -->

# domainname

Read or set the NIS domain.

Compared with **hostname 3.25**, the version in Debian 13, in 4 of its [6 test cases](../../userland/domainname/suite).

> [!NOTE]
> **Limits:** The other options of hostname are not here: use [hostname(1)](hostname.md) and [dnsdomainname(1)](dnsdomainname.md). The original has no `-v` and no `--verbose`.

## Usage

```
domainname [-vy] [-F FILE | NAME]
```

Print the current NIS domain followed by a newline. A privileged caller can supply a new value. The NIS name is independent of the DNS search suffix and the node name. A name that is not set is shown as the system has it, which is (none) on Linux.

## Options

- **`-F`**, **`--file FILE`**\
  Read the first nonempty name, discarding comments introduced by a number sign.

- **`-v`**, **`--verbose`**\
  Describe the operation on standard error, and name FILE when it cannot be read.

- **`-y`**, **`--nis`**\
  Say so and exit with status 1 if the name is not set, as nisdomainname does.

[Manual page](../../userland/man/pages/man1/domainname.1) · [All commands](README.md)
