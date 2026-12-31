<!-- Written by `python3 scripts/command-pages.py` from userland/man/pages/man1/timedatectl.1. Do not edit it by hand. -->

# timedatectl

Show and set the clock, the time zone, and network time.

Compared with **systemd 257.13**, the version in Debian 13, in all of its [14 test cases](../../userland/timedatectl/suite).

**[Where it works](#where-it-works):** Linux: no · macOS: no · FreeBSD: no · Breenix: yes

> [!NOTE]
> **What's missing:** The services of systemd. They speak for Breenix.
>
> **Limits:** timesync-status, show-timesync, ntp-servers, and revert belong to the time client of systemd, and are refused with a line that names what to use.

**On this page:** [Examples](#examples) · [Usage](#usage) · [Options](#options) · [Exit status](#exit-status) · [Where it works](#where-it-works) · [Files](#files) · [Related](#related)

## Examples

```sh
timedatectl
sudo timedatectl set-timezone Europe/Paris
sudo timedatectl set-ntp true
```

## Usage

```
timedatectl [OPTION]... [COMMAND]
```

Show or change what Breenix knows about the time, with the words of systemd's command. Only root can change it.

- **`status`**\
  The time here and in UTC, the hardware clock, the time zone, whether the clock is synchronized, and whether the time client runs. This is the command if there is none. The time zone is that of the system, whatever TZ says.

- **`show`**\
  The same as properties for scripts.

- **`set-time TIME`**\
  Set the clock, and the hardware clock with it. TIME is a date and a time as in 2026-12-30 18:17:16, or another form that [journalctl(1)](journalctl.md) lists. It is refused while network time is on.

- **`set-timezone ZONE`**\
  Make this the time zone of the system: `/etc/localtime` becomes a link to its file. Programs that start later use it, and so do [cron(8)](cron.md) and [syslogd(8)](syslogd.md), which look again.

- **`list-timezones`**\
  The names of the time zones that are installed.

- **`set-ntp BOOL`**\
  Turn network time on or off, now and for later starts of the system. This is the setting that Date & Time in Preferences has, and it starts or stops the service ntp. When a later request for that service comes before this one is done, the command says what network time is set to now, and ends with status 1.

- **`set-local-rtc BOOL`**\
  Breenix keeps the hardware clock in UTC, so no is how it is, and yes is refused.

## Options

- **`-p`**, **`--property=NAME`**, **`--value`**, **`-P NAME`**\
  In show, only these properties, only the values, or both.

- **`-a`**, **`--all`**\
  Also properties without a value.

- **`--no-pager`**\
  Do not use a pager.

- **`--no-ask-password`**\
  Nothing here asks for a password.

- **`-h`**, **`--help`**, **`--version`**\
  Show the options, or the version.

## Exit status

0, or 1 for an error.

## Where it works

On a system without the init of Breenix the command says so and ends with status 1.

## Files

`/etc/localtime`, `/etc/breenix/network-time`, `/etc/breenix/sntp-servers`

## Related

[date(1)](date.md), [hwclock(8)](hwclock.md), [systemctl(1)](systemctl.md)

[Manual page](../../userland/man/pages/man1/timedatectl.1) · [All commands](README.md)
