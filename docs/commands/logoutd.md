<!-- Written by `python3 scripts/command-pages.py` from userland/man/pages/man8/logoutd.8. Do not edit it by hand. -->

# logoutd

Enforce terminal login hours.

Not compared with an original yet. It has [1 test case](../../userland/logoutd/suite).

[Where it works](#where-it-works) says how the systems differ.

## Usage

```
logoutd [OPTIONS]
```

Run in the foreground under supervision. Each `/etc/porttime` line gives terminals, users, and permitted times separated by colons. An empty time list denies access. With an offline root, report denied logins and terminals once without sending signals.

## Options

- **`-R`**, **`--root DIR`**\
  Select an offline account tree owned by the caller.

- **`-h`**, **`--help`**\
  Display this summary.

- **`--version`**\
  Print the program version.

## Where it works

On macOS the accounts are not in `/etc/passwd`, so logoutd refuses there with status 1, unless `-R` names another tree. Apple's tools for accounts are dscl(1) and sysadminctl(8).

[Manual page](../../userland/man/pages/man8/logoutd.8) · [All commands](README.md)
