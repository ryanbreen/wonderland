<!-- Written by `python3 scripts/command-pages.py` from userland/man/pages/man8/dump-acct.8. Do not edit it by hand. -->

# dump-acct

Print process accounting records field by field.

Compared with **GNU Accounting Utilities 6.6.4**, the version in Debian 13, in all of its [25 test cases](../../userland/dump-acct/suite).

[Where it works](#where-it-works) says how the systems differ.

## Examples

Print the last five records of the process accounts.

```sh
dump-acct -n 5 /var/log/account/pacct
```

## Usage

```
dump-acct [OPTION]... FILE...
```

Print each version 3 record in each FILE (`-` for standard input) on one line, with fields separated by |: the command, the version, user, system, and elapsed ticks, the user and group IDs, average memory in kilobytes, characters transferred, the process and parent IDs, the flags, the exit status, the terminal, and the start time. Each record is read in the byte order its version byte names (`ACCT_BYTEORDER` in acct(5)). Without `-r`, records are read as they arrive, so a pipe or FIFO is printed as it is written.

## Options

- **`-r`**, **`--reverse`**\
  Print each file's records last first.

- **`-R`**, **`--raw`**\
  Copy the records in this host's byte order, whichever order each was stored in.

- **`-n`**, **`--num NUMBER`**\
  Stop after NUMBER records in all, reading no further.

- **`--byteswap`**\
  With `--raw`, write the records in the byte order this host does not use.

- **`--format 3`**\
  With `--raw`, the record version to write. Only 3 is written.

- **`--ahz HZ`**\
  Accepted. Version 3 records always count 100 ticks a second.

## Where it works

On macOS a file that Apple's accton(8) made is read too. Such a record has no process ID or exit status, and its times are in units of 1/64 second. Those fields show as zero, and the times are converted to ticks of 1/100 second.

On FreeBSD the kernel writes to `/var/account/acct`, and a file that it wrote is read. Its records have times to the microsecond and no process ID, exit status, or count of page faults. Those fields show as zero, and the times are converted to ticks of 1/100 second.

## Related

[accton(8)](accton.md), [sa(8)](sa.md), [lastcomm(1)](lastcomm.md), acct(5)

[Manual page](../../userland/man/pages/man8/dump-acct.8) · [All commands](README.md)
