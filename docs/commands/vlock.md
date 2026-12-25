<!-- Written by `python3 scripts/command-pages.py` from userland/man/pages/man1/vlock.1. Do not edit it by hand. -->

# vlock

Lock a terminal.

Compared with **vlock 2.2.2**, the version in Debian 13, in 3 of its [5 test cases](../../userland/vlock/suite).

[Where it works](#where-it-works) says how the systems differ.

## Usage

```
vlock [-acns] [-t SECONDS]
```

vlock hides the keyboard from other programs until a password is typed. Press Enter for the prompt. Interrupt, quit, and suspend keys have no effect.

A user other than root unlocks with that user's own password, which su checks. A password whose hash [su(1)](su.md) cannot check does not unlock. A static build cannot check a password with the yescrypt hash `($y$)` that Debian's passwd writes, and refuses it. [passwd(5)](passwd.5.md) says which hashes the builds check. When root locks and nobody's password could be checked, vlock says so and does not lock. With `--all`, the keys and programs that switch virtual consoles have no effect until the lock ends. This needs root, and the lock ends with vlock itself.

## Options

- **`-c`**, **`--current`**\
  Lock this terminal only (the default).

- **`-a`**, **`--all`**\
  Also stop switching between virtual consoles (root only).

- **`-n`**, **`--new`**\
  Like `-a`, on an unused virtual console.

- **`-s`**, **`--disable-sysrq`**\
  It does not turn off the SysRq keys, so on Linux they can still end a lock with `-a`. Without `-a` it has no use, in the original either.

- **`-t`**, **`--timeout=SECONDS`**\
  Accepted; there are no screen savers to start.

- **`-h`**, **`--help`**\
  Show this help and exit.

- **`-v`**, **`--version`**\
  Show version information and exit.

## Environment

- **`USER`**\
  With root as the caller, the user whose password unlocks. Root's password does too.

- **`VLOCK_MESSAGE`**, **`VLOCK_ALL_MESSAGE`**, **`VLOCK_CURRENT_MESSAGE`**\
  Text to show in place of the usual message.

- **`VLOCK_PROMPT_TIMEOUT`**\
  Seconds to wait for a password before going back to the message.

## Where it works

On macOS vlock refuses with status 1. Passwords and sessions belong to Apple's own login system there. Lock the screen instead.

[Manual page](../../userland/man/pages/man1/vlock.1) · [All commands](README.md)
