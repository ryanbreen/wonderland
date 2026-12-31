<!-- Written by `python3 scripts/command-pages.py` from userland/man/pages/man1/chsh.1. Do not edit it by hand. -->

# chsh

Select a login shell.

Compared with **shadow-utils 4.17.5** in 8 and with **util-linux 2.41.6** in 1 of its [9 test cases](../../userland/chsh/suite).

[Where it works](#where-it-works) says how the systems differ.

> [!WARNING]
> This command has had no outside audit. Outside Breenix, do not install it set-user-ID or set-group-ID, and do not put it in place of the system's own.

## Usage

```
chsh [OPTIONS] [LOGIN]
```

Ordinary callers must authenticate with their password. [passwd(5)](passwd.5.md) says which hashes can be checked, and which program a yescrypt one needs. For them both shells must appear in `/etc/shells`. Root may set any absolute path, and gets a warning when it is not listed there, or is not a program. Root may also set an empty path, which means `/bin/sh`. The original lets root set a relative path, which login programs would look for in the home directory. This chsh refuses it.

On a Linux or Breenix system with rules in [pam.d(5)](pam.d.5.md), those of the service chsh say who the caller is, and whether the account may be used, in place of the question for the password. They are asked for root too, and Debian's own let root in without a password. With `-R` they are not asked.

Without `-s`, chsh shows the present shell, and asks for another. An empty line keeps the present one, and a line of blanks clears it. Only a process without elevated IDs may select an offline tree.

## Options

- **`-s`**, **`--shell PATH`**\
  Use an absolute executable path.

- **`-l`**, **`--list-shells`**\
  Print the permitted shells.

- **`-V`**, **`--version`**\
  Print the program version.

- **`-h`**, **`--help`**\
  Show usage.

- **`-R`**, **`--root DIR`**\
  Use an offline account tree owned by the caller.

## Where it works

On macOS the accounts are not in `/etc/passwd`, so chsh refuses there with status 1, unless `-R` names another tree. Apple's tools for accounts are dscl(1) and sysadminctl(8).

On FreeBSD chsh changes `/etc/master.passwd`, and pwd\_mkdb(8) makes the databases of it. [passwd(1)](passwd.md) says more under [Where it works](#where-it-works).

[Manual page](../../userland/man/pages/man1/chsh.1) · [All commands](README.md)
