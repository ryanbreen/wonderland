<!-- Written by `python3 scripts/command-pages.py` from userland/man/pages/man5/at.allow.5. Do not edit it by hand. -->

# at.allow

Who may use at and batch.

## Examples

Let everybody use at.

```sh
touch /etc/at.deny
```

Let only ann and ben use it.

```sh
printf 'ann\nben\n' > /etc/at.allow
```

## Description

The files `/etc/at.allow` and `/etc/at.deny` say who may use [at(1)](at.md), [batch(1)](batch.md), [atq(1)](atq.md), and [atrm(1)](atrm.md). Each line has the name of one account. Blanks around it do not count.

When `/etc/at.allow` exists, only the accounts in it may, and `/etc/at.deny` is not read. Otherwise, when `/etc/at.deny` exists, every account that is not in it may. An empty `/etc/at.deny` lets everybody. Without both files, only root may.

Root always may. A list that cannot be read lets nobody but root.

## Related

[at(1)](at.md), [atd(8)](atd.md)

[Manual page](../../userland/man/pages/man5/at.allow.5) · [All commands](README.md)
