<!-- Written by `python3 scripts/command-pages.py` from userland/man/pages/man8/chroot.8. Do not edit it by hand. -->

# chroot

Run a program with a different filesystem root.

Compared with **GNU Coreutils 9.7**, the version in Debian 13, in 21 of its [23 test cases](../../userland/chroot/suite).

[Where it works](#where-it-works) says how the systems differ.

## Examples

Run a program with another directory as the root. Here it is the same one.

```sh
chroot / pwd
```

## Usage

```
chroot [OPTION]... ROOT [COMMAND [ARG]...]
```

Change the root and start COMMAND in its root directory. With no command start an interactive shell. The executable must be available under the selected root.

## Options

- **`--userspec=USER[:GROUP]`**, **`--groups=LIST`**\
  Choose the identity and a comma-separated list of supplementary groups. Without `--groups`, the user's own groups are set. A user ID without an account needs a GROUP. A dot in place of the colon works, with a warning.

- **`--skip-chdir`**\
  Keep the working directory. This is refused unless ROOT is the old root.

## Exit status

125 if chroot itself fails, 126 if COMMAND cannot be run, 127 if it is not found, and COMMAND's own status otherwise.

## Where it works

On macOS a process holds 16 groups. Of a user with more, it gets the first 16, and `--groups` fails with more.

## Related

[pwd(1)](pwd.md), [env(1)](env.md)

[Manual page](../../userland/man/pages/man8/chroot.8) · [All commands](README.md)
