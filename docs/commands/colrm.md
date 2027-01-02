<!-- Written by `python3 scripts/command-pages.py` from userland/man/pages/man1/colrm.1. Do not edit it by hand. -->

# colrm

Remove a range of text columns.

Compared with **util-linux 2.41.5**, the version in Debian 13, in all of its [3 test cases](../../userland/colrm/suite).

## Usage

```
colrm [FIRST [LAST]]
```

Copy standard input, omitting columns FIRST through LAST inclusive. Number columns from one. With FIRST alone discard the rest of each line. Without arguments copy the entire input. Tabs advance to eight-column stops. In the C locale, each byte that is not ASCII takes one column and is copied.

[Manual page](../../userland/man/pages/man1/colrm.1) · [All commands](README.md)
