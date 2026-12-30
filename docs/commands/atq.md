<!-- Written by `python3 scripts/command-pages.py` from userland/man/pages/man1/atq.1. Do not edit it by hand. -->

# atq

List the jobs that wait for their time.

Compared with **at 3.2.5**, the version in Debian 13, in 8 of its [11 test cases](../../userland/atq/suite).

**Where it works:** Linux: yes · macOS: only a folder of your own (`--spool`) · FreeBSD: only a folder of your own (`--spool`) · Breenix: yes

> [!NOTE]
> **Limits:** The original lists the jobs in the order in which their folder has them.

> [!WARNING]
> This command has had no outside audit. Outside Breenix, do not install it set-user-ID or set-group-ID, and do not put it in place of the system's own.
>
> On Breenix it is set-group-ID for the group daemon, which serves only to list the folder of the jobs. A user learns nothing about the jobs of others.

## Examples

List the jobs, with short times.

```sh
atq -o '%F %R'
```

See which jobs run now.

```sh
atq -q =
```

## Usage

```
atq [-q QUEUE] [-o FORMAT] [JOB...]
```

List your jobs of [at(1)](at.md) and [batch(1)](batch.md), or only those with the numbers JOB. Root sees the jobs of everybody. Each line has the number, the time, the queue, and the owner. A job in the queue = runs right now.

The jobs are in the order of their times.

## Options

- **`-q QUEUE`**\
  List only the jobs in this queue.

- **`-o FORMAT`**\
  Show the time in this form, with the letters that [date(1)](date.md) has after a percent sign.

- **`--spool DIR`**\
  Use DIR in place of the system's jobs, without any right. See [at(1)](at.md).

- **`-h`**, **`--help`**\
  Show the usage.

- **`-V`**, **`--version`**\
  Show the version.

## Exit status

0 when the list is printed, also when it is empty, and 1 for an error.

## Related

[at(1)](at.md), [atrm(1)](atrm.md), [at.allow(5)](at.allow.5.md)

[Manual page](../../userland/man/pages/man1/atq.1) · [All commands](README.md)
