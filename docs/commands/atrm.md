<!-- Written by `python3 scripts/command-pages.py` from userland/man/pages/man1/atrm.1. Do not edit it by hand. -->

# atrm

Remove jobs that wait for their time.

Compared with **at 3.2.5**, the version in Debian 13, in 5 of its [8 test cases](../../userland/atrm/suite).

**Where it works:** Linux: yes · macOS: only a folder of your own (`--spool`) · FreeBSD: only a folder of your own (`--spool`) · Breenix: yes

> [!WARNING]
> This command has had no outside audit. Outside Breenix, do not install it set-user-ID or set-group-ID, and do not put it in place of the system's own.
>
> On Breenix it is set-group-ID for the group daemon, which serves only to enter the folder of the jobs. The kernel keeps each job there for its owner and root.

## Examples

Remove the jobs 3 and 4.

```sh
atrm 3 4
```

## Usage

```
atrm JOB...
```

Remove the jobs of [at(1)](at.md) and [batch(1)](batch.md) with these numbers, which [atq(1)](atq.md) shows. A user can remove only jobs of that user, and root can remove all. A number without a job is told, and the others are still removed.

A job that runs already goes on to its end, with a warning.

## Options

- **`--spool DIR`**\
  Use DIR in place of the system's jobs, without any right. See [at(1)](at.md).

- **`-h`**, **`--help`**\
  Show the usage.

- **`-V`**, **`--version`**\
  Show the version.

## Exit status

0 when each job is removed, and 1 when one is not.

## Related

[at(1)](at.md), [atq(1)](atq.md), [at.allow(5)](at.allow.5.md)

[Manual page](../../userland/man/pages/man1/atrm.1) · [All commands](README.md)
