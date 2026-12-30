<!-- Written by `python3 scripts/command-pages.py` from userland/man/pages/man8/atd.8. Do not edit it by hand. -->

# atd

Run the jobs of at and batch when they are due.

Compared with **at 3.2.5**, the version in Debian 13, in 3 of its [10 test cases](../../userland/atd/suite).

**[Where it works](#where-it-works):** Linux: yes · macOS: only a folder of your own (`--spool`) · FreeBSD: only a folder of your own (`--spool`) · Breenix: yes

> [!NOTE]
> **What's missing:** PAM, so `/etc/security/limits.conf` does not reach a job.
>
> **Limits:** The original starts a job again that a crash ended.
>
> A job of an account that was removed does not run. The log names it, and the job is gone.
>
> What a job prints is kept in `/tmp` until the mail is sent, in a file without a name.

> [!WARNING]
> This command has had no outside audit. Outside Breenix, do not put it in place of the system's own.
>
> atd runs as root and does not read what a job says. For each job it starts itself again, and that process becomes the owner for good before it reads the job. The owner is that of the file, as the kernel keeps it. A file that is no regular file, that its group or others can write to, that has a second name, or whose first lines name another owner never runs.

**On this page:** [Examples](#examples) · [Usage](#usage) · [Options](#options) · [Files](#files) · [Exit status](#exit-status) · [Where it works](#where-it-works) · [Related](#related)

## Examples

Try a job in a folder of your own, without root.

```sh
mkdir -m 700 jobs
echo 'echo hello' | at --spool jobs now
atd -s --spool jobs
```

Start the daemon by hand, and look at its log.

```sh
atd -d
```

## Usage

```
atd [-l LOAD] [-b SECONDS] [-dfs] [--spool DIR]
```

Wait in the background, and run each job of [at(1)](at.md) when its time comes, and each job of [batch(1)](batch.md) when the system has little to do. [at(1)](at.md) wakes atd, so it does not look at the folder again and again. Between jobs it sleeps.

A job whose time passed while the system was off runs as soon as atd starts. A job that a crash or a power cut ended does not run again, because it may have done half of its work. The log names it.

Each job runs as its owner, with the groups that the owner has now, with `/bin/sh`, and with nothing from atd but its input. When it ends, what it printed is mailed as the owner through `/usr/sbin/sendmail`. Without that program the output is lost, and the log says so.

The log has a line for each start. atd writes it to the system log with the facility cron.

When it gets the signal HUP, atd looks at the folder again.

## Options

- **`-l LOAD`**\
  Start jobs of [batch(1)](batch.md) only while the load of the last minute is below LOAD. The default is 1.5. A computer with several processors can take more: a little less than their number is a good choice.

- **`-b SECONDS`**\
  Start them at least so long after one another. The default is 60.

- **`-d`**\
  Write the log to standard error, and stay in the foreground.

- **`-f`**\
  Stay in the foreground.

- **`-s`**\
  Start what is due, wait for its end, and exit.

- **`--spool DIR`**\
  Run the jobs in DIR, as yourself, and print what they say. DIR is a folder of yours with mode 0700, and [at(1)](at.md) has the same option.

- **`-h`**, **`--help`**\
  Show the usage.

- **`-V`**, **`--version`**\
  Show the version.

## Files

- **`/var/spool/cron/atjobs`**\
  The jobs. It belongs to root and the group daemon, with mode 1770. atd makes it when it is not there.

- **`/run/atd.pid`**\
  The process ID, on Linux and Breenix. A second atd finds it locked and ends.

## Exit status

0 after `-s` or in the background, and 1 for an error.

## Where it works

On Breenix atd runs as a service. On macOS and FreeBSD, use `--spool`.

## Related

[at(1)](at.md), [batch(1)](batch.md), [mail(1)](mail.md), [at.allow(5)](at.allow.5.md), [cron(8)](cron.md), [sendmail(8)](sendmail.md)

[Manual page](../../userland/man/pages/man8/atd.8) · [All commands](README.md)
