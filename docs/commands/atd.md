<!-- Written by `python3 scripts/command-pages.py` from userland/man/pages/man8/atd.8. Do not edit it by hand. -->

# atd

Run the jobs of at and batch when they are due.

Compared with **at 3.2.5**, the version in Debian 13, in 4 of its [11 test cases](../../userland/atd/suite).

**[Where it works](#where-it-works):** Linux: yes · macOS: only a folder of your own (`--spool`) · FreeBSD: only a folder of your own (`--spool`) · Breenix: yes

> [!NOTE]
> See [Limits](#limits) for what is missing or different.

> [!WARNING]
> This command has had no outside audit. Outside Breenix, do not put it in place of the system's own.
>
> atd runs as root and does not read what a job says. For each job it starts itself again, and that process becomes the owner for good before it reads the job. The owner is that of the file, as the kernel keeps it. A file that is no regular file, that its group or others can write to, that has a second name, or whose first lines name another owner never runs. Of the files that atd has open, a job gets only its own two.

**On this page:** [Examples](#examples) · [Usage](#usage) · [Options](#options) · [Files](#files) · [Exit status](#exit-status) · [Limits](#limits) · [Where it works](#where-it-works) · [Related](#related)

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

Each job runs as its owner, with the groups that the owner has now, with `/bin/sh`, and with nothing from atd but its input and a file for what it prints. When it ends, that output is mailed as the owner through `/usr/sbin/sendmail`.

On a Linux or Breenix system with rules in [pam.d(5)](pam.d.5.md), those of the service atd are asked first, and they need no password. A job whose owner they refuse does not run and stays, and the log says why. atd tries it again when it gets the signal HUP, and when it starts again. They open a session, which is closed when the job's shell has ended, and the groups, the limits, and the umask that they set are for the job.

The log has a line for each start. atd writes it to the system log with the facility cron.

### When something goes wrong

A job is removed only when its shell has started and ended, and sendmail has taken its output.

A job whose time passed while the system was off runs as soon as atd starts. One that could not start, or whose output sendmail did not take, stays. atd tries that step again after a minute, then after two, and so on up to once an hour, and the log says why.

A job never runs twice. When a crash or a power cut ends one that had started, or a signal ends its shell, it may have done half of its work. The log and the mail with its output say so. The mail itself can come twice, if atd ends right after sendmail took it.

A job goes on when atd ends or another atd takes its place. The new one waits for its end, and sends the output.

A job belongs to an account by name and number. When the account is gone, or its number has another name now, the job does not run and stays, and the log names it. root can remove it with [atrm(1)](atrm.md). A job that the at of Debian made has only the number, and runs for the account that has it now, as with the original. When a user other than root makes one, that at cannot wake this atd, which finds the job within a minute.

A full disk does not end atd, and jobs still start. The output of a job for which there is no room is lost: the log says so when its file cannot be made, and a job that writes more than fits sees the error itself, as with the original. What atd cannot write for itself is told once, and is written within a minute of there being room.

When it gets the signal HUP, atd looks at the folder again, and tries at once what it had refused or put off.

## Options

- **`-l LOAD`**\
  Start jobs of [batch(1)](batch.md) only while the load of the last minute is below LOAD. The default is 1.5. A computer with several processors can take more: a little less than their number is a good choice.

- **`-b SECONDS`**\
  Start them at least so long after one another. The default is 60. This also holds from one atd to the next.

- **`-d`**\
  Write the log to standard error, and stay in the foreground.

- **`-f`**\
  Stay in the foreground.

- **`-s`**\
  Start what is due, wait for its end, and exit. It is an error while another atd runs. At most one job of [batch(1)](batch.md) starts.

- **`--spool DIR`**\
  Run the jobs in DIR, as yourself, and print what they say. DIR is a folder of yours with mode 0700, and [at(1)](at.md) has the same option.

- **`-h`**, **`--help`**\
  Show the usage.

- **`-V`**, **`--version`**\
  Show the version.

## Files

- **`/var/spool/cron/atjobs`**\
  The jobs. It belongs to root and the group daemon, with mode 1770. atd makes it when it is not there. The mode of a job's file is 0700 while it waits, 0500 when it has started, and 0400 when it has ended and its output is still to be sent. That output is beside it, in a file whose name begins with a period and ends in `.out`. The running atd locks the folder, and a second one ends.

- **`/var/spool/cron/atjobs/.batch`**\
  The time of the last start of a job of [batch(1)](batch.md).

- **`/etc/pam.d/atd`**\
  The rules, if this system has any. See [pam.d(5)](pam.d.5.md).

- **`/run/atd.pid`**\
  The process ID, on Linux and Breenix. It is locked too, for the atd of another system that knows only this file.

## Exit status

0 in the background, or when all went well with `-s`. 1 for an error, and with `-s` also when a job that is due could not run or its output was not sent.

## Limits

The original starts a job again that a crash ended.

If the system stops in the instant between the mark that a job has started and the start of its shell, the job did not run and does not run later. Its mail says that it may not have done all of its work.

While the load of the system cannot be read, jobs of [batch(1)](batch.md) wait, and the log says why.

What a program in the background of a job prints after the job's shell has ended is not mailed, as with the original.

A job has the limits of resources that atd has, or those that the modules of [pam.d(5)](pam.d.5.md) set. Without such rules, those of `/etc/security/limits.conf` count too. As with the original, the variables of the modules do not reach it. The groups that they give do, and with the original they do not. The modules run as root, so in their lines in the log the session is opened by the user ID 0.

## Where it works

On Breenix atd runs as a service. On macOS and FreeBSD, use `--spool`.

## Related

[at(1)](at.md), [batch(1)](batch.md), [mail(1)](mail.md), [at.allow(5)](at.allow.5.md), [cron(8)](cron.md), [sendmail(8)](sendmail.md), [pam.d(5)](pam.d.5.md), [pam\_modules(8)](pam_modules.md)

[Manual page](../../userland/man/pages/man8/atd.8) · [All commands](README.md)
