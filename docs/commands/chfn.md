<!-- Written by `python3 scripts/command-pages.py` from userland/man/pages/man1/chfn.1. Do not edit it by hand. -->

# chfn

Change the public profile fields.

Compared with **shadow-utils 4.17.5**, the version in Debian 13, in all of its [15 test cases](../../userland/chfn/suite).

[Where it works](#where-it-works) says how the systems differ.

> [!WARNING]
> This command has had no outside audit. Outside Breenix, do not install it set-user-ID or set-group-ID, and do not put it in place of the system's own.

## Usage

```
chfn [OPTIONS] [LOGIN]
```

Authenticate to update your own entry. `CHFN_RESTRICT` in login.defs controls allowed fields. Without this setting, only root may change the profile. [passwd(5)](passwd.5.md) says which hashes can be checked, and which program a yescrypt one needs. The login, password placeholder, profile, home, and shell must fit in 1024 bytes including their terminating NULs.

On a Linux or Breenix system with rules in [pam.d(5)](pam.d.5.md), those of the service chfn say who the caller is, and whether the account may be used, in place of the question for the password. They are asked for root too, and Debian's own let root in without a password. With `-R` they are not asked.

Without an option that sets a field, chfn asks for each one, and shows its value. An empty line keeps the value, and a line of blanks clears it. Blanks around a new value are left out. Text outside ASCII, the control characters of C1 included, is stored as it is, with a warning. Colons and the control characters of ASCII are refused. Root is asked for the other information too, and for everyone else it stays as it is. Fields that `CHFN_RESTRICT` does not allow are shown and not asked for. A line may have up to 1024 bytes. Only a process without elevated IDs may select an offline tree.

## Options

- **`-f`**, **`--full-name NAME`**\
  Set the display name.

- **`-r`**, **`--room`**, **`--office ROOM`**\
  Set the room number.

- **`-w`**, **`--work-phone`**, **`-p`**, **`--office-phone NUMBER`**\
  Set the work number.

- **`-h`**, **`--home-phone NUMBER`**\
  Set the home number.

- **`-o`**, **`--other TEXT`**\
  Set the other information, the end of the profile. Only root may, and it is the one field that may have a comma or an equals sign.

- **`-V`**, **`--version`**\
  Print the program version.

- **`-u`**, **`--help`**\
  Show usage.

- **`-R`**, **`--root DIR`**\
  Use an offline account tree owned by the caller.

## Where it works

On macOS the accounts are not in `/etc/passwd`, so chfn refuses there with status 1, unless `-R` names another tree. Apple's tools for accounts are dscl(1) and sysadminctl(8).

On FreeBSD chfn changes `/etc/master.passwd`, and pwd\_mkdb(8) makes the databases of it. [passwd(1)](passwd.md) says more under [Where it works](#where-it-works).

[Manual page](../../userland/man/pages/man1/chfn.1) · [All commands](README.md)
