<!-- Written by `python3 scripts/command-pages.py` from userland/man/pages/man8/agetty.8. Do not edit it by hand. -->

# agetty

Ask for a login name on a terminal line.

Compared with **util-linux 2.41.5**, the version in Debian 13, in all of its [9 test cases](../../userland/agetty/suite).

[Where it works](#where-it-works) says how the systems differ.

## Usage

```
agetty [OPTION]... LINE [BAUD[,BAUD]...] [TERM]
agetty [OPTION]... BAUD[,BAUD]... LINE [TERM]
```

agetty opens a terminal line, makes it the controlling terminal of a new session, also if a program that the last session left behind has it, and returns it to root (mode 0620, group tty). To take the line from another session it needs `CAP_SYS_ADMIN` on Linux, and without that it says so and ends. It then revokes the line from programs the last session left behind, prints the issue text, reads a login name, and runs login.

Start it from init or another supervisor, once per line. It serves one login and ends with it. The supervisor starts it again.

TERM is the terminal type that login gets. Without it the type is linux on a virtual console and vt102 on any other line, whatever TERM is in agetty's own environment. On a Breenix system the console's type is breenix, and agetty's own TERM comes before it.

LINE and BAUD can come in either order. Several speeds are tried in turn when a BREAK arrives. A virtual console or a pseudo-terminal has no speed, so BAUD is accepted there without effect.

## Options

- **`-8`**, **`--8bits`**\
  Treat the line as 8-bit clean.

- **`-a`**, **`--autologin=USER`**\
  Log USER in without asking for a password.

- **`-c`**, **`--noreset`**\
  Keep the control modes of the line.

- **`-E`**, **`--remote`**\
  Pass `--host` and `--nohostname` on to login.

- **`-f`**, **`--issue-file=LIST`**\
  Show these files and directories, separated by colons, instead of `/etc/issue`.

- **`--show-issue`**\
  Print the issue text and exit.

- **`-h`**, **`--flow-control`**\
  Use RTS/CTS flow control.

- **`-H`**, **`--host=HOST`**\
  Record HOST as where the user comes from.

- **`-i`**, **`--noissue`**\
  Do not show the issue text.

- **`-I`**, **`--init-string=STRING`**\
  Send STRING first; \\NNN is an octal byte.

- **`-J`**, **`--noclear`**\
  Do not clear the screen.

- **`-l`**, **`--login-program=FILE`**\
  Run FILE instead of `/bin/login`.

- **`-L`**, **`--local-line[=WHEN]`**\
  Ignore carrier detect: always, never, or auto.

- **`-m`**, **`--extract-baud`**\
  Read the speed from a modem's CONNECT message.

- **`--list-speeds`**\
  List the supported speeds and exit.

- **`-n`**, **`--skip-login`**\
  Do not ask for a login name; the line ends before login runs.

- **`-N`**, **`--nonewline`**\
  Do not print the newline that comes before the issue text, which is printed even when `--noissue` leaves the text out.

- **`-o`**, **`--login-options=OPTIONS`**\
  Pass OPTIONS to login; \\u is the login name.

- **`-p`**, **`--login-pause`**\
  Wait for a key before the login.

- **`-r`**, **`--chroot=DIR`**\
  Change the root directory to DIR.

- **`-R`**, **`--hangup`**\
  Hang the line up first (always done).

- **`-s`**, **`--keep-baud`**\
  Try the current speed before BAUD, and again after the last BAUD.

- **`-t`**, **`--timeout=SECONDS`**\
  Give up when no name is typed in this time.

- **`-U`**, **`--detect-case`**\
  Accept a terminal that has only capitals.

- **`-w`**, **`--wait-cr`**\
  Wait for a line end before the issue text.

- **`--nohints`**\
  Accepted; no hints are printed.

- **`--nohostname`**\
  Leave the host name out of the prompt.

- **`--long-hostname`**\
  Show the host name with its domain.

- **`--erase-chars=CHARS`**\
  Also erase a character at any of CHARS.

- **`--kill-chars=CHARS`**\
  Also erase the name at any of CHARS.

- **`--nologin-message=TEXT`**\
  Show TEXT while the login program is missing.

- **`--chdir=DIR`**\
  Change to DIR before the login.

- **`--delay=SECONDS`**\
  Wait before opening the line.

- **`--nice=NUMBER`**\
  Run login at this priority.

- **`--reload`**\
  Unsupported: the prompt is not redrawn.

- **`--help`**\
  Show this help and exit.

- **`--version`**\
  Show version information and exit.

## Issue text

The text is `/etc/issue` with the files in `/etc/issue.d`, or the same below `/run` or `/usr/lib`. A backslash and a letter insert a value: s, n, r, v, and m from uname, l for the line, b for its speed, d and t for the date and time, u and U for the number of users, 4 and 6 for an interface address, o and O for the domain, S for an os-release value, and e for a color. A backslash before any other character is left out.

4{NAME} and 6{NAME} show the first IPv4 or IPv6 address of the interface NAME, and nothing when it has none. Without a name they show the first address of an interface that is up and is not the loopback interface. S{ITEM} names the os-release item, and e{COLOR} the color.

## Where it works

On FreeBSD agetty starts `/usr/bin/login` if `-l` names no other program. That login never shows the host name in its prompt and has no option for it, so `-E` passes it only `--host`. The sessions are in utmpx(5), and no file has the refused attempts.

## Files

- **`/run/utmp`**, **`/var/log/wtmp`**\
  The sessions that are open, and their history.

- **`/var/log/btmp`**\
  Refused attempts. Only root can read this file.

[Manual page](../../userland/man/pages/man8/agetty.8) · [All commands](README.md)
