<!-- Written by `python3 scripts/command-pages.py` from userland/man/pages/man8/dump-utmp.8. Do not edit it by hand. -->

# dump-utmp

Print login records.

Compared with **GNU Accounting Utilities 6.6.4**, the version in Debian 13, in all of its [16 test cases](../../userland/dump-utmp/suite).

## Examples

Print the last five login records, the newest first.

```sh
dump-utmp -r -n 5 /var/log/wtmp
```

Pass records on in their own form.

```sh
dump-utmp --raw /var/log/wtmp | dump-utmp -
```

## Usage

```
dump-utmp [options] file...
```

Print the login records (utmp(5)) in each *file*, one per line, with the fields separated by a vertical bar: the user, the terminal, the record's type, its ID, the process ID, the host, and the time. A *file* of `-` is standard input. The system's files are `/var/log/wtmp` and `/run/utmp`.

A NUL in an ID shows as a space, and a byte that does not print as a question mark. A partial record at the end of a file is left out.

## Options

- **`-n`**, **`--num number`**\
  Stop after this many records in all.

- **`-r`**, **`--reverse`**\
  Print each file's records from the last to the first.

- **`-R`**, **`--raw`**\
  Copy the records as they are.

- **`-h`**, **`--help`**\
  Show the help and exit.

- **`--version`**\
  Show the version and exit.

## Exit status

0, or 1 when no file is named, the number is refused, or the output cannot be written. A file that cannot be read, and an option that dump-utmp does not know, are reported and passed over.

## Related

[ac(1)](ac.md), [last(1)](last.md), [who(1)](who.md), utmp(5)

[Manual page](../../userland/man/pages/man8/dump-utmp.8) · [All commands](README.md)
