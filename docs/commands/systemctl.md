<!-- Written by `python3 scripts/command-pages.py` from userland/man/pages/man1/systemctl.1. Do not edit it by hand. -->

# systemctl

Show and control the services of Breenix.

Compared with **systemd 257.13**, the version in Debian 13, in 42 of its [43 test cases](../../userland/systemctl/suite).

**[Where it works](#where-it-works):** Linux: no · macOS: no · FreeBSD: no · Breenix: yes

> [!NOTE]
> **What's missing:** Unit files, `mask`, `edit`, and the files of systemd's journal. They speak for the init and the logs of Breenix, and say so on any other system. [Limits](#limits) has more.

**On this page:** [Examples](#examples) · [Usage](#usage) · [Options](#options) · [Limits](#limits) · [Commands that show](#commands-that-show) · [Commands that change](#commands-that-change) · [Exit status](#exit-status) · [Where it works](#where-it-works) · [Files](#files) · [Related](#related)

## Examples

See how the ssh server is.

```sh
systemctl status sshd
```

Stop cron now and for later starts of the system.

```sh
sudo systemctl disable --now cron
```

Use it in a script.

```
if systemctl is-active --quiet sshd; then echo runs; fi
```

## Usage

```
systemctl [OPTION]... [COMMAND] [NAME]...
```

Breenix does not run systemd. Its init starts the services of the table `/etc/breenix/services`, and svc(8) controls them. This command does the same with the words, the layout, and the exit statuses that systemd's command has, for people and scripts that know those. What has no meaning for Breenix is refused with a line that names what to use.

NAME is the name of a service, with or without `.service`. The names that Debian uses lead to the same service: ssh is sshd, and crond is cron. A pattern such as 's\*' means the services that init has. A name is never a path.

Who may start, stop, restart, or reload a service is up to init, and the rule is that of svc(8): root, and for a service that runs as another user, that user as well.

## Options

- **`-t`**, **`--type=TYPE`**\
  Only units of this type. Here all are services. `-t` help lists the types.

- **`--state=STATE`**, **`--failed`**\
  Only units in one of these states, or those that have failed.

- **`-a`**, **`--all`**\
  Also units that do not run, and in show also properties without a value.

- **`-p`**, **`--property=NAME`**, **`--value`**, **`-P NAME`**\
  Only these properties, only the values, or both.

- **`-n`**, **`--lines=N`**\
  So many lines of the log in status, 10 without it.

- **`-o`**, **`--output=FORMAT`**\
  How status shows them, as `-o` of [journalctl(1)](journalctl.md).

- **`-l`**, **`--full`**\
  Do not cut lines at the width of the terminal.

- **`--plain`**, **`--no-legend`**, **`--legend=BOOL`**\
  Lists without marks, or without headings and counts.

- **`--timestamp=pretty|utc|unix`**\
  How to show times.

- **`--now`**\
  With enable and disable, start or stop the service as well.

- **`--no-block`**\
  Ask init, and do not wait until it is done.

- **`-f`**, **`--force`**\
  With reboot, poweroff, and halt, do not stop the services first.

- **`--root=DIR`**\
  Read the table of the system below DIR, and enable and disable there. Nothing there runs, so commands that need init are refused.

- **`-q`**, **`--quiet`**\
  Print less. The is- commands then only have a status.

- **`--no-pager`**\
  Do not show long output with a pager. Without it, `SYSTEMD_PAGER` or PAGER names the pager, and it is less otherwise.

- **`--system`**, **`--no-wall`**, **`--no-ask-password`**, **`--no-reload`**, **`--no-warn`**, **`-i`**\
  These ask for what is so here in any case.

- **`-h`**, **`--help`**, **`--version`**\
  Show the options, or the version.

## Limits

A service of Breenix has no description, no dependencies but the services, the network, and the random numbers that it waits for, no control group, and no figures of its memory. Those lines and properties are left out. mask, edit, kill, list-dependencies, set-default, suspend, and others are refused with a line that names what to use.

With a Breenix that is older than this command, enable, disable, and reload say that init does not know them, and status leaves out the times that init does not tell.

## Commands that show

- **`status [NAME|PID]...`**\
  For each service its state, its processes, and the last lines of its log. With a process ID, the service that it belongs to. Without a name, the state of the system and all the processes of services.

- **`show [NAME]...`**\
  Properties, one to a line, by the names that systemd has. Without a name, those of init.

- **`cat NAME...`**\
  The lines of the service in its table, after a comment with the path.

- **`is-active`**, **`is-failed`**, **`is-enabled NAME...`**\
  Print a word for each service. `is-failed` without a name is about the system.

- **`is-system-running`**\
  Print running, or degraded if a service has failed.

- **`list-units [PATTERN]...`**\
  The services that run or have failed, and with `--all` every service. This is the command if there is none.

- **`list-unit-files [PATTERN]...`**\
  The services of the tables, and whether they start with the system.

- **`list-timers`**\
  Breenix has no timers of init. These are the jobs of [cron(8)](cron.md) by the time of their next run, with the table that each is in. What cron does not write down, such as the time of the last run, is left out. Tables that you may not read are named on standard error.

## Commands that change

- **`start`**, **`stop`**, **`restart`**, **`reload NAME...`**\
  Do it, and wait until it is done. Only a service that has a reload in its table can be reloaded.

- **`try-restart NAME...`**\
  Restart a service that runs, and leave one that does not.

- **`reload-or-restart`**, **`try-reload-or-restart NAME...`**\
  Reload a service that can, and restart another one.

- **`enable`**, **`disable`**, **`reenable NAME...`**\
  Whether init starts it with the system. With `--now` also start or stop it. The names of disabled services are in `/etc/breenix/disabled`.

- **`daemon-reload`**\
  Init reads its table of services again, and the command says what changed. When the table cannot be read, all services stay as they are, and the status is 1. daemon-reexec is refused, because init runs until the next start of the system.

- **`reboot`**, **`poweroff`**, **`halt`**, **`rescue`**\
  Stop the services, and then restart the machine, turn it off, stop it, or go to the maintenance level. [shutdown(8)](shutdown.md) can do so later, and tells the users.

## Exit status

- **`0`**\
  Success. For the is- commands, one of the services is active, has failed, or is enabled.

- **`1`**\
  An error, a command line that is refused, a service that is not enabled, or one that has not failed.

- **`3`**\
  In status and is-active, a service does not run. In reload, it has no reload.

- **`4`**\
  In status, is-active, is-failed, and is-enabled, there is no such service.

- **`5`**\
  There is no such service to start, stop, restart, or reload.

## Where it works

This command speaks for the init of Breenix alone. On a system without it, the command says so and ends with status 1, except with `--root`. It never talks to systemd.

## Files

`/etc/breenix/services`, `/etc/breenix/disabled`, `/run/breenix/services`

## Related

[journalctl(1)](journalctl.md), [service(8)](service.md), svc(8), services(5), [shutdown(8)](shutdown.md), [crontab(1)](crontab.md)

[Manual page](../../userland/man/pages/man1/systemctl.1) · [All commands](README.md)
