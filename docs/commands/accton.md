<!-- Written by `python3 scripts/command-pages.py` from userland/man/pages/man8/accton.8. Do not edit it by hand. -->

# accton

Turn process accounting on or off.

Compared with **GNU Accounting Utilities 6.6.4**, the version in Debian 13, in all of its [7 test cases](../../userland/accton/suite).

[Where it works](#where-it-works) says how the systems differ.

## Examples

Start to record each process that ends.

```sh
accton on
```

## Usage

```
accton on|off|ACCOUNTING_FILE
```

With on, start writing a version 3 record for each process that exits to `/var/log/account/pacct`. With a file name, write to that file, which must already exist. With off, stop. Changing accounting needs privilege.

## Exit status

0 on success, otherwise the system error number the kernel returned.

## Where it works

On FreeBSD on writes to `/var/account/acct`, in the form of that system. `accounting_enable` in rc.conf(5) starts it with the system.

## Related

[lastcomm(1)](lastcomm.md), [sa(8)](sa.md), [dump-acct(8)](dump-acct.md), acct(2), acct(5)

[Manual page](../../userland/man/pages/man8/accton.8) · [All commands](README.md)
