<!-- Written by `python3 scripts/command-pages.py` from userland/man/pages/man1/dnsdomainname.1. Do not edit it by hand. -->

# dnsdomainname

Print the DNS domain.

Compared with **hostname 3.25**, the version in Debian 13, in 4 of its [5 test cases](../../userland/dnsdomainname/suite).

## Usage

```
dnsdomainname [-d|-f|-s|-I]
```

Print the suffix of the canonical node name. Select the full name with `-f`, the first label with `-s`, the domain with `-d`, or interface addresses with `-I` where enumeration is available. A canonical name with no domain prints nothing. Setting a name is refused, with the usage text and status 255.

[Manual page](../../userland/man/pages/man1/dnsdomainname.1) · [All commands](README.md)
