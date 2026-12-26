<!-- Written by `python3 scripts/command-pages.py` from userland/man/pages/man1/w.1. Do not edit it by hand. -->

# w

Show system load and terminal activity.

Compared with **procps 4.0.4**, the version in Debian 13, in all of its [2 test cases](../../userland/w/suite).

> [!NOTE]
> **Differences:** The original ignores a USER operand with `-t`, and crashes when `-p` is given with it. In the locales C and POSIX, letters beyond ASCII in WHAT are shown and not replaced.

## Examples

Show who does what, in short lines without a heading.

```sh
w -hs
```

## Usage

```
w [-husfotip] [USER]
```

Show the current time, uptime, session count, and load averages. Select one login name or list all sessions. More names after the first one are ignored, as in the original. JCPU includes every current job on the terminal. PCPU belongs to the process shown in WHAT, and is ? when that process has used no time. WHAT is the newest process in the foreground of the terminal that the user of the session runs, and the lowest process ID of several as new. A control character in its arguments is shown as ?. When procfs lacks a foreground group, CPU columns show ? and WHAT shows a dash.

## Options

- **`-h`**, **`--no-header`**\
  Omit both heading lines.

- **`-u`**, **`--no-current`**\
  Show in WHAT the newest process in the foreground whoever runs it, as after [su(1)](su.md).

- **`-s`**, **`--short`**\
  Hide the login time and CPU columns.

- **`-f`**, **`--from`**\
  Toggle the remote field.

- **`-i`**, **`--ip-addr`**\
  Use a recorded numeric address when available.

- **`-o`**, **`--old-style`**\
  Leave a time of up to a minute blank, and put the letter m after minutes and not after hours.

- **`-p`**, **`--pids`**\
  Put before WHAT the process ID that the session began with, a slash, and the process ID of the process shown.

- **`-t`**, **`--terminal`**\
  List each terminal that has processes, in place of the sessions. The user is the owner of the terminal, the login time is the start of its oldest process, and WHAT is the newest process on it, in the foreground or not. A USER operand keeps the terminals that this user owns.

## Environment

- **`COLUMNS`**\
  The width of a line, at which WHAT ends. WHAT has at least 7 bytes. Without the variable, the width is that of the terminal, and a line that goes elsewhere is not cut.

- **`PROCPS_USERLEN`**, **`PROCPS_FROMLEN`**\
  The widths of the user column, from 8 to 32, and of the remote column, from 8 to 256. They are 8 and 16 without the variables. Any other value has a warning and no effect.

- **`LC_ALL`**, **`LC_NUMERIC`**, **`LANG`**\
  The first one that is not empty names the locale. Its decimal mark is that of the load averages. [locale(1)](locale.md) says where the files of a locale are. If they are not installed, numbers are those of the C locale.

## Sources

Whoever keeps utmp(5) records the boot in it: init, or a systemd that was built with utmp. On Linux, when `/run/utmp` has no boot record or is missing, as on Debian 13, the sessions are those of systemd-logind(8), whose files are in `/run/systemd/sessions`, where the classes that begin with "user" count, and login screens and service managers do not. When there are none, those of `/run/utmp` count.

For a session of systemd-logind, WHAT and PCPU belong to the process that registered the session when nothing of the user's is in the foreground of its terminal, as in the original. A session whose registering process has ended counts in the heading and has no row. For a session of utmp, WHAT is then the newest process of another user.

## Related

[who(1)](who.md), [uptime(1)](uptime.md), utmp(5)

[Manual page](../../userland/man/pages/man1/w.1) · [All commands](README.md)
