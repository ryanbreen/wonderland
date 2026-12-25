<!-- Written by `python3 scripts/command-pages.py` from userland/man/pages/man1/utmpdump.1. Do not edit it by hand. -->

# utmpdump

Convert binary login records to and from text.

Compared with **util-linux 2.38.1** in 6 of its [5 test cases](../../userland/utmpdump/suite).

## Examples

```sh
utmpdump /var/log/wtmp
```

## Usage

```
utmpdump [-r] [-o OUTPUT] [FILE]
```

Read FILE or standard input. Each line describes a record's type, process ID, identifier, login name, terminal, remote host, address, and UTC timestamp. The text does not represent every binary field.

## Options

- **`-r`**, **`--reverse`**\
  Read bracketed text and write native binary records.

- **`-o`**, **`--output`**\
  Write to OUTPUT in place of standard output.

## Related

[who(1)](who.md), [last(1)](last.md)

[Manual page](../../userland/man/pages/man1/utmpdump.1) · [All commands](README.md)
