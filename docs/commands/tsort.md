<!-- Written by `python3 scripts/command-pages.py` from userland/man/pages/man1/tsort.1. Do not edit it by hand. -->

# tsort

Order items by their dependencies.

Compared with **GNU Coreutils 9.7**, the version in Debian 13, in all of its [4 test cases](../../userland/tsort/suite).

## Examples

Print things in an order where each comes after what it needs.

```sh
printf '%s\n' 'socks shoes' 'trousers shoes' | tsort
```

## Usage

```
tsort [FILE]
```

Read pairs of words from FILE or standard input. Print each word once, before its successors. A repeated word in a pair declares a single item. Report each loop on standard error, leave out the pair that closes it, and go on.

[Manual page](../../userland/man/pages/man1/tsort.1) · [All commands](README.md)
