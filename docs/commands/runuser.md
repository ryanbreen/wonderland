<!-- Written by `python3 scripts/command-pages.py` from userland/man/pages/man1/runuser.1. Do not edit it by hand. -->

# runuser

Run a shell or a command as another user without a password.

Compared with **util-linux 2.41.5**, the version in Debian 13, in all of its [19 test cases](../../userland/runuser/suite).

[Where it works](#where-it-works) says how the systems differ.

> [!WARNING]
> This command has had no outside audit. Outside Breenix, do not install it set-user-ID or set-group-ID, and do not put it in place of the system's own.

## Usage

```
runuser [OPTION]... -u USER [--] COMMAND [ARGUMENT]...
runuser [OPTION]... [-] [USER [ARGUMENT]...]
```

runuser is for scripts and services that run as root. It does not ask for a password and no other user may run it.

With `-u`, the words after the user are the command and its arguments, and no shell reads them. HOME, USER, and LOGNAME become the user's, except that USER and LOGNAME stay when the user is root. SHELL and PATH stay the caller's. Without `-u` it works as su does, except that USER and LOGNAME stay when the user is root. See [su(1)](su.md).

Also with `-u`, the user has the limits of [limits.conf(5)](limits.conf.5.md), and of the caller's those that [su(1)](su.md) keeps.

Where a Linux or Breenix system has rules in [pam.d(5)](pam.d.5.md), those of the types auth and session for the service runuser, or runuser-l with `--login`, say what the session gets: its limits, groups, umask, and variables. Nobody is asked for a password, and a rule cannot keep an account out but by refusing the session.

## Options

- **`-u`**, **`--user=USER`**\
  Run COMMAND directly, without a shell.

- **`-`**, **`-l`**, **`--login`**\
  Start a login shell with a fresh environment.

- **`-c`**, **`--command=COMMAND`**\
  Run COMMAND with the shell's `-c` option.

- **`--session-command=COMMAND`**\
  Like `-c`, but stay in the caller's session.

- **`-s`**, **`--shell=SHELL`**\
  Run SHELL instead of the one in the account.

- **`-m`**, **`-p`**, **`--preserve-environment`**\
  Keep HOME, SHELL, USER, LOGNAME, and PATH.

- **`-w`**, **`--whitelist-environment=LIST`**\
  With `--login`, also keep these variables (names separated by commas).

- **`-f`**, **`--fast`**\
  Pass `-f` to the shell.

- **`-g`**, **`--group=GROUP`**\
  Use this primary group. With `-g` or `-G`, the user's own groups are left out.

- **`-G`**, **`--supp-group=GROUP`**\
  Use this supplementary group (repeatable).

- **`-P`**, **`--pty`**\
  Run on a new pseudoterminal.

- **`-T`**, **`--no-pty`**\
  Do not create a pseudoterminal.

- **`-h`**, **`--help`**\
  Show this help and exit.

- **`-V`**, **`--version`**\
  Show version information and exit.

## Exit status

The status of the shell or command, 128 plus the signal number if a signal ended it, 126 if it cannot run, 127 if it does not exist, or 1 if runuser itself failed.

## Where it works

On macOS runuser refuses at the start with status 1. Passwords and sessions belong to Apple's own login system there. Use Apple's su(1).

[Manual page](../../userland/man/pages/man1/runuser.1) · [All commands](README.md)
