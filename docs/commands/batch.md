<!-- Written by `python3 scripts/command-pages.py` from userland/man/pages/man1/batch.1. Do not edit it by hand. -->

# batch

Run commands when the system has little to do.

Compared with **at 3.2.5**, the version in Debian 13, in 1 of its [4 test cases](../../userland/batch/suite).

**[Where it works](#where-it-works):** Linux: yes · macOS: only a folder of your own (`--spool`) · FreeBSD: only a folder of your own (`--spool`) · Breenix: yes

> [!NOTE]
> **Limits:** A time is an error, as with the original. Use [at(1)](at.md) with a queue in capitals, such as `-q` B, for a job that waits for a time and then for a low load.

> [!WARNING]
> This command has had no outside audit. Outside Breenix, do not install it set-user-ID or set-group-ID, and do not put it in place of the system's own.
>
> On Breenix it is set-group-ID for the group daemon, as [at(1)](at.md) is, and serves nothing else with that.

## Examples

Compress a large file when nothing else is going on.

```sh
echo 'xz big.log' | batch
```

## Usage

```
batch
```

Read commands from standard input until its end, and keep them as a job. [atd(8)](atd.md) runs the job with `/bin/sh` as soon as the load of the system is below 1.5, or below the number that [atd(8)](atd.md) was given. It starts such jobs one after another, at least a minute apart. While the load cannot be read, they wait.

The job is in the queue b, and gives up some of the processor to other programs. In all else it is as a job of [at(1)](at.md): it has the caller's environment, folder, and umask, and what it prints is mailed to its owner. [atq(1)](atq.md) lists it, and [atrm(1)](atrm.md) removes it.

## Options

- **`--spool DIR`**\
  Use DIR in place of the system's jobs, without any right. See [at(1)](at.md).

- **`-h`**, **`--help`**\
  Show the usage.

- **`-V`**, **`--version`**\
  Show the version.

## Exit status

0 when the job is kept, and 1 for an error.

## Where it works

On macOS and FreeBSD, use `--spool` here and with [atd(8)](atd.md), because their own batch has another folder.

## Related

[at(1)](at.md), [atq(1)](atq.md), [atrm(1)](atrm.md), [at.allow(5)](at.allow.5.md), [atd(8)](atd.md)

[Manual page](../../userland/man/pages/man1/batch.1) · [All commands](README.md)
