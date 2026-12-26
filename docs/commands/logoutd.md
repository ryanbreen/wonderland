<!-- Written by `python3 scripts/command-pages.py` from userland/man/pages/man8/logoutd.8. Do not edit it by hand. -->

# logoutd

Log off those who may not be here at this time.

Compared with **shadow-utils 4.13**, as NixOS 23.05 built it, but not in its suite, which has [1 test case](../../userland/logoutd/suite).

**[Where it works](#where-it-works):** Linux: yes · macOS: only other trees (`-R`) · FreeBSD: only other trees (`-R`) · Breenix: yes

> [!NOTE]
> See [Limits](#limits) and [Differences](#differences) for what is missing or different.

**On this page:** [Examples](#examples) · [Usage](#usage) · [Options](#options) · [Rules](#rules) · [Files](#files) · [Where it works](#where-it-works) · [Limits](#limits) · [Differences](#differences) · [Related](#related)

## Examples

In `/etc/porttime`, let ann work only from 9:00 to 17:00, from Monday to Friday:

```
*:ann:Wk0900-1700
```

Keep the console for root and oper:

```
console:root,oper:Al0000-2400
console:*:
```

Let games play only at night and on the weekend:

```
*:games:Wk1700-0900,SaSu0000-2400
```

Start the daemon:

```sh
logoutd
```

See whom a copy of these files in ./test/etc and ./test/run would log off:

```sh
logoutd -R ./test
```

## Usage

```
logoutd [OPTIONS]
```

Look at the logins in `/run/utmp` once a minute, and end each one that `/etc/porttime` does not allow on its terminal, for its user, or at this time.

Such a user first gets a message on the terminal. Ten seconds later, the processes of the login get SIGHUP, and ten seconds after that, SIGKILL. A line in the system log says who was logged off, and where.

A record can outlive its login, and the numbers of its process and its terminal then go to others. So a login is ended only when it is certainly the one of the record: its process did not start after the record, its programs are on that terminal, and they are that user's, also where the record is one of root. [login(1)](login.md) and other processes of root above them do not count. Any other process is left alone, and one line in the log says so.

logoutd puts itself in the background, and only root can start it. It reads `/etc/porttime` again in each round, so a change needs no restart. SIGTERM stops it. It does not keep anyone from logging in again.

## Options

- **`-R`**, **`--root DIR`**\
  Only list the logins that are not allowed now, one to a line with the user and the terminal. The files are those below DIR, which has to belong to the caller. No login ends.

- **`-h`**, **`--help`**\
  Show the usage.

- **`--version`**\
  Show the version.

## Rules

Each line of `/etc/porttime` has three fields, with a colon between them: terminals, users, and times. The first line that is for a login decides, and a login that no line is for may stay. A line that starts with a number sign is a comment.

The terminals are names without `/dev/`, such as tty1 or pts/0, with commas between them. A star stands for the rest of a name, so pts/\* is every pseudo-terminal.

The users are login names, with commas between them, or a star for everyone.

The times are ranges such as 0900-1700, with commas between them. Days may come before a range: Su, Mo, Tu, We, Th, Fr, Sa, Wk for Monday to Friday, and Al for every day. Without a day, the range is for every day. Both ends belong to the range, so 0900-1700 goes on through the minute of 17:00. Without any times, nobody may stay.

A range such as 1700-0900 goes over midnight. Its days are those of the clock, not of the evening before: Fr1700-0900 is Friday until 9:00 and from 17:00 on.

A line with a wrong time, or without any colon, does nothing. After a line with only two fields, or with an unknown day, the rest of the file does nothing either. logoutd logs the number of each wrong line.

## Files

- **`/etc/porttime`**\
  The rules. Without this file, everyone may stay.

- **`/etc/logoutd.mesg`**\
  The message. Without this file, it is "login time exceeded".

- **`/run/utmp`**\
  The logins.

## Where it works

macOS and FreeBSD keep their logins elsewhere, so logoutd refuses there with status 1, unless `-R` names another tree.

## Limits

Only a login with a record in `/run/utmp` is seen. Debian 13's own login writes none.

Only the process group that the record names is ended. A program that left it, such as one that was started with setsid, goes on.

An account from a directory such as LDAP may have no name that logoutd can find. The terminal and the time then have to do, and a login without a terminal is left alone.

A login can go on, with a line in the log, if the clock was set forward by more than 5 seconds after it, or if a program of another user runs right below the shell of root.

## Differences

Debian has no package with logoutd. This one was compared with that of shadow 4.13. In shadow 4.17.4, which is Debian 13's version, logoutd passes over the last name of each list, and so most rules do nothing. These differ:

- Every argument is an error for the original, which then starts all the same. Here an unknown option or an operand ends it with status 2.
- Files that others than root can write are not used, and that is logged. The group of `/run/utmp` may write it.
- A process is ended only if the time, the terminal, and the user of the record agree with it. Any other is left alone, and that is logged.
- Wrong lines are logged. An empty name in a list of users is passed over, and does not end the list.

## Related

[login(1)](login.md), [who(1)](who.md), and [utmpdump(1)](utmpdump.md)

[Manual page](../../userland/man/pages/man8/logoutd.8) · [All commands](README.md)
