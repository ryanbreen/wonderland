<!-- Written by `python3 scripts/command-pages.py` from userland/man/pages/man8/sulogin.8. Do not edit it by hand. -->

# sulogin

Ask for the root password before a maintenance shell.

Compared with **util-linux 2.41.5**, the version in Debian 13, in all of its [7 test cases](../../userland/sulogin/suite).

[Where it works](#where-it-works) says how the systems differ.

## Usage

```
sulogin [OPTION]... [TTY]
```

sulogin protects a maintenance shell that init starts when the system cannot finish booting. It asks for root's password until it is right. Control-D leaves, so that the boot goes on. Enter ends the password, also on a line that sends a carriage return and does not turn it into a newline. When root has no password, Enter alone starts the shell.

When root's account is locked or cannot be read there is no shell unless `--force` is given. sulogin says so, waits for Enter, and exits with status 1, or with status 0 when the timeout passes first.

With `--force` and such an account, sulogin asks for Enter to start the shell or Control-D to leave. The shell runs on the console, with its standard output and standard error there too, and sulogin exits with the shell's status. A root password that sulogin cannot check is not such an account: `--force` does not skip it. [passwd(5)](passwd.5.md) says which hashes the builds check. A static build, or a system whose libcrypt is not there, cannot check the yescrypt that Debian's passwd writes, and says so.

`$SUSHELL` or `$sushell` names the shell. When it cannot run, sulogin tries root's login shell and then `/bin/sh`.

TERM stays the caller's. Without one it is linux on a virtual console and vt102 on any other line. On a Breenix system the console's type is breenix.

## Options

- **`-e`**, **`--force`**\
  Start the shell without a password when root's account is locked or cannot be read. A password of a hash method sulogin cannot check refuses as it does without `--force`.

- **`-p`**, **`--login-shell`**\
  Start a login shell.

- **`-t`**, **`--timeout=SECONDS`**\
  Leave when no key is typed in this time.

- **`-h`**, **`--help`**\
  Show this help and exit.

- **`-V`**, **`--version`**\
  Show version information and exit.

## Where it works

On macOS sulogin refuses at the start with status 1. Passwords and sessions belong to Apple's own login system there.

[Manual page](../../userland/man/pages/man8/sulogin.8) · [All commands](README.md)
