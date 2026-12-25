<!-- Written by `python3 scripts/command-pages.py` from userland/man/pages/man8/nologin.8. Do not edit it by hand. -->

# nologin

Refuse a login.

Compared with **util-linux 2.41.5**, the version in Debian 13, in all of its [7 test cases](../../userland/nologin/suite).

## Examples

Say that this account is not available.

```sh
nologin
```

## Usage

```
nologin [OPTION]... [ARGUMENT]...
```

Display `/etc/nologin.txt` when readable, or a short refusal otherwise. Set an account's login shell to nologin to keep the account from starting a session. No command is executed.

## Options

The shell options that a login program or su can pass are accepted and ignored. Any other option is a usage error.

- **`-c`**, **`--command COMMAND`**\
  Ignored.

- **`-i`**, **`--interactive`**, **`-l`**, **`--login`**, **`-r`**, **`--restricted`**\
  Ignored.

- **`--init-file FILE`**, **`--rcfile FILE`**\
  Ignored.

- **`--noprofile`**, **`--norc`**, **`--posix`**\
  Ignored.

- **`-h`**, **`--help`**\
  Print usage and exit.

- **`-V`**, **`--version`**\
  Print the version and exit.

## Exit status

Always one, including after help, the version, or a usage error.

## Related

[login(1)](login.md), [su(1)](su.md)

[Manual page](../../userland/man/pages/man8/nologin.8) · [All commands](README.md)
