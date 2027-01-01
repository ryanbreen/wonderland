<!-- Written by `python3 scripts/command-pages.py` from userland/man/pages/man1/setpriv.1. Do not edit it by hand. -->

# setpriv

Run a program with other privileges.

Compared with **util-linux 2.41.5**, the version in Debian 13, in all of its [25 test cases](../../userland/setpriv/suite).

[Where it works](#where-it-works) says how the systems differ.

> [!NOTE]
> **Limits:** A user or group ID that is out of range is refused, and the original takes another ID in its place, such as 0 for 4294967296. An unknown word for `--landlock-access` is refused, and the original runs the program without that restriction.

## Examples

Run a program as daemon, and let it gain no privileges.

```sh
setpriv --reuid daemon --regid daemon --init-groups --nnp id
```

## Usage

```
setpriv [options] PROGRAM [ARGUMENT]...
setpriv --dump
```

Set the user and group IDs, capabilities, and other limits of this process, then run a program with them. Unlike [su(1)](su.md), setpriv asks for no password and starts no session: it can do only what the kernel allows the caller.

Everything is checked before the first change, and a change that fails ends setpriv before the program runs. One failure is passed over: a capability that is not both permitted and inheritable cannot be made ambient, and the program runs without it.

## Options

- **`-d`**, **`--dump`**\
  Show the current privileges. Repeat it for more. No other option can go with it.

- **`--list-caps`**\
  List the capabilities that this kernel has.

- **`--ruid USER`**, **`--euid USER`**, **`--reuid USER`**\
  Set the real user ID, the effective user ID, or both, to a name or a number.

- **`--rgid GROUP`**, **`--egid GROUP`**, **`--regid GROUP`**\
  Set the real group ID, the effective group ID, or both. One of the next four options has to say what becomes of the supplementary groups.

- **`--groups GROUP,...`**, **`--clear-groups`**, **`--keep-groups`**, **`--init-groups`**\
  Use these supplementary groups, none, the present ones, or those of the user that `--ruid` or `--reuid` names.

- **`--inh-caps CAPS`**, **`--ambient-caps CAPS`**, **`--bounding-set CAPS`**\
  Change a capability set. CAPS is a list such as `+chown,-kill` or `-all`. The bounding set can only lose capabilities.

- **`--securebits BITS`**\
  Change the securebits: a list with + or `-` before each of noroot, `noroot_locked`, `no_setuid_fixup`, `no_setuid_fixup_locked`, and `keep_caps_locked`.

- **`--no-new-privs`**, **`--nnp`**\
  Let neither the program nor its children gain privileges by running another.

- **`--pdeathsig keep|clear|SIGNAL`**\
  Have the kernel send the program SIGNAL when its parent ends, or clear or keep that setting.

- **`--ptracer PID|any|none`**\
  Say which process can trace the program where Yama limits ptrace(2).

- **`--selinux-label LABEL`**\
  Run in this SELinux context.

- **`--apparmor-profile NAME`**\
  Refused: this setpriv cannot set an AppArmor profile.

- **`--landlock-access ACCESS`**\
  Deny file system accesses with landlock(7): fs for all of them, or fs: and a list. `--help` names them. Implies `--no-new-privs`.

- **`--landlock-rule RULE`**\
  Allow some of the denied accesses beneath a path: path-beneath:ACCESS,...:PATH. This option can be repeated.

- **`--seccomp-filter FILE`**\
  Load a system call filter, as [enosys(1)](enosys.md) writes with `--dump`. Implies `--no-new-privs`.

- **`--reset-env`**\
  Clear the environment, except for TERM, and set HOME, SHELL, USER, LOGNAME, and PATH for the new user.

- **`-h`**, **`--help`**\
  Show a summary of the options and exit.

- **`-V`**, **`--version`**\
  Show the version and exit.

## Exit status

The program's own status. 1 for a mistake in the arguments, 126 when the program cannot be run, and 127 when it is not found or a privilege cannot be set.

## Where it works

On macOS the user and group options work, and names come from the directory service. The kernel keeps the effective group ID as the first supplementary group, so `--clear-groups` leaves that one. It holds 16 groups. `--init-groups` also gives the user those after the sixteenth, and `--groups` fails with more. Capabilities, securebits, seccomp, and the parent death signal belong to Linux and Breenix, and Landlock to Linux alone. Those options fail elsewhere. So does `--nnp` on macOS.

On FreeBSD `--nnp` works too, by procctl(2).

## Related

[su(1)](su.md), [runuser(1)](runuser.md), [enosys(1)](enosys.md), capabilities(7), prctl(2), landlock(7), seccomp(2)

[Manual page](../../userland/man/pages/man1/setpriv.1) · [All commands](README.md)
