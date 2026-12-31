<!-- Written by `python3 scripts/command-pages.py` from userland/man/pages/man1/timedatectl.1. Do not edit it by hand. -->

# timedatectl

Show and set the clock, the time zone, and network time.

Compared with **systemd 257.13**, the version in Debian 13, in all of its [13 test cases](../../userland/timedatectl/suite).

**[Where it works](#where-it-works):** Linux: with systemd · macOS: no · FreeBSD: no · Breenix: yes

**On this page:** [Examples](#examples) · [Usage](#usage) · [Options](#options) · [Who may set them](#who-may-set-them) · [Exit status](#exit-status) · [Where it works](#where-it-works) · [Files](#files) · [Related](#related)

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

Show or change the clock, the time zone, and network time. On Linux systemd-timedated answers, over D-Bus, and on Breenix the command does it itself. What only systemd has is marked with "systemd" below.

- **`status`**\
  The time here and in UTC, the hardware clock, the time zone, whether the clock is synchronized, and whether network time is on. This is the command if there is none. The time zone is that of the system, whatever TZ says.

- **`show`**\
  The same as properties for scripts.

- **`set-time TIME`**\
  Set the clock, and the hardware clock with it. TIME is a date and a time as in 2026-12-30 18:17:16, or another form that [journalctl(1)](journalctl.md) lists. It is refused while network time is on.

- **`set-timezone ZONE`**\
  Make this the time zone of the system: `/etc/localtime` becomes a link to its file. Programs that start later use it. On Breenix so do [cron(8)](cron.md) and [syslogd(8)](syslogd.md), which look again.

- **`list-timezones`**\
  The names of the time zones that are installed.

- **`set-ntp BOOL`**\
  Turn network time on or off, now and for later starts of the system. On Breenix this is the setting that Date & Time in Preferences has, and it starts or stops the service ntp. When a later request for that service comes before this one is done, the command says what network time is set to now, and ends with status 1.

- **`set-local-rtc BOOL`**\
  systemd: keep local time in the hardware clock, or UTC, which is better: nothing corrects local time there when daylight saving time begins. Breenix keeps the hardware clock in UTC, so no is how it is, and yes is refused.

- **`timesync-status`**\
  The server that the clock is set by, and how far the clock is from it: that of systemd-timesyncd, or of ntpd on Breenix.

- **`show-timesync`**\
  The same as properties for scripts.

- **`ntp-servers INTERFACE SERVER...`**\
  Set the time servers of an interface. systemd: they hold for an interface of systemd-networkd until it ends or the system starts again. On Breenix they stay, each interface has a list of its own in `/etc/breenix/sntp-servers`, and the servers of all lists, and others that the file names, are asked. One client there sets the clock, and it uses all of them, whichever interface is up.

- **`revert INTERFACE`**\
  Take the time servers of the configuration again. On Breenix the list of this interface goes, and when that was the last one, those that the network names count.

## Options

- **`-p`**, **`--property=NAME`**, **`--value`**, **`-P NAME`**\
  In show and show-timesync, only these properties, only the values, or both.

- **`-a`**, **`--all`**\
  Also properties without a value.

- **`--adjust-system-clock`**\
  systemd: with set-local-rtc, set the clock from the hardware clock, and not the other way around.

- **`--monitor`**\
  timesync-status goes on, and shows each change.

- **`-H`**, **`--host=[USER@]HOST[:PORT]`**\
  systemd: do it on another machine, over [ssh(1)](ssh.md).

- **`-M`**, **`--machine=[USER@]NAME`**\
  systemd: do it in a container that systemd-machined(8) lists, for root.

- **`--no-pager`**\
  Do not use a pager.

- **`--no-ask-password`**\
  Do not ask for a password. On Breenix nothing asks for one.

- **`-h`**, **`--help`**, **`--version`**\
  Show the options, or the version.

## Who may set them

Only root on Breenix. With systemd the rules of polkit(8) say who may, and a user on a terminal is asked for the password there.

## Exit status

0, or 1 for an error.

## Where it works

On a system with neither systemd nor the init of Breenix the command says so and ends with status 1.

## Files

`/etc/localtime`, and for Breenix `/etc/breenix/network-time`, `/etc/breenix/sntp-servers`, and `/run/breenix/ntp-state`

## Related

[date(1)](date.md), [hwclock(8)](hwclock.md), [systemctl(1)](systemctl.md)

[Manual page](../../userland/man/pages/man1/timedatectl.1) · [All commands](README.md)
