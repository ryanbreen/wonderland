<!-- Written by `python3 scripts/command-pages.py` from userland/man/pages/man1/who.1. Do not edit it by hand. -->

# who

List active sessions and system events.

Compared with **GNU Coreutils 9.7**, the version in Debian 13, in all of its [18 test cases](../../userland/who/suite).

## Examples

Show who is logged in and for how long idle, with a heading.

```sh
who -Hu
```

## Usage

```
who [OPTION]... [FILE | WORD WORD]
```

Read a login database, or use the system session list when FILE is absent. Two words select the same terminal as the standard input. A missing FILE, a directory, and a FILE the caller cannot read hold no sessions. FILE is read as whole records, and a partial record at its end is ignored. Any other error reading FILE is reported, and the exit status is 1.

## Options

- **`-a`**, **`--all`**\
  Combine boot, death, login, process, run level, clock, message, and user details.

- **`-b`**, **`--boot`**\
  Show the system start time.

- **`-H`**, **`--heading`**\
  Print column labels.

- **`--lookup`**\
  Show the full name of a remote host, as `/etc/hosts` or a name server gives it. What stands after a colon stays, and so does a host that has no answer.

- **`-m`**\
  Restrict the list to the terminal on standard input.

- **`-q`**, **`--count`**\
  List login names in record order and count the sessions.

- **`-u`**, **`--users`**\
  Include idle times and process IDs.

- **`-T`**, **`-w`**, **`--mesg`**\
  Mark writable terminals with +, blocked terminals with `-`, and unknown ones with ?.

- **`-d`**, **`-l`**, **`-p`**, **`-r`**, **`-t`**\
  Select terminated sessions, login prompts, init processes, run levels, or clock changes.

- **`-s`**\
  Leave out the columns that the other options add, except with `-a` and `-d`. Alone it changes nothing.

## Sources

Whoever keeps utmp(5) records the boot in it: init, or a systemd that was built with utmp. On Linux, when `/run/utmp` has no boot record or is missing, as on Debian 13, the sessions are those of systemd-logind(8), whose files are in `/run/systemd/sessions`, and the boot time is the kernel's. A session has a row for its seat and one for its terminal, and none when it has neither. Service managers are left out, and so are sessions whose first process has ended. The process ID is that of the process that registered the session. FILE is always read as a utmp(5) file, except that `/var/run/utmp` stands for the system's own list.

There are no login prompts, terminated sessions, run levels, or clock changes then.

## Related

[users(1)](users.md), [pinky(1)](pinky.md), [w(1)](w.md), utmp(5)

[Manual page](../../userland/man/pages/man1/who.1) · [All commands](README.md)
