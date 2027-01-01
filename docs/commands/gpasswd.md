<!-- Written by `python3 scripts/command-pages.py` from userland/man/pages/man1/gpasswd.1. Do not edit it by hand. -->

# gpasswd

Maintain group access and protected group records.

Compared with **shadow-utils 4.17.5**, the version in Debian 13, in all of its [6 test cases](../../userland/gpasswd/suite).

[Where it works](#where-it-works) says how the systems differ.

> [!WARNING]
> This command has had no outside audit. Outside Breenix, do not install it set-user-ID or set-group-ID, and do not put it in place of the system's own.

## Usage

```
gpasswd [OPTIONS] GROUP
```

Only root replaces lists. A group administrator may edit individual memberships or set a password of 1 to 1024 bytes, or 511 with yescrypt. Without a terminal on standard input, the password is read from there, twice, one line each. The original wants a terminal.

`ENCRYPT_METHOD` in `/etc/login.defs` chooses the method of the password: YESCRYPT, SHA512, SHA256, MD5, or DES. The default is SHA512, where that of the original is DES. If it names a method that gpasswd does not know, gpasswd says so and uses SHA512, and so it does for YESCRYPT where `/usr/libexec/yescrypt-hash` is missing, here or in an installation of Breenix in the DIR of `-Q`. [passwd(5)](passwd.5.md) says more about that program. `YESCRYPT_COST_FACTOR` sets its cost, 1 to 11, and the default is 5. `SHA_CRYPT_MIN_ROUNDS` and `SHA_CRYPT_MAX_ROUNDS` set the iteration count of SHA512 and SHA256. The default is 500000, where the original has 5000.

An empty password, which would let anyone into the group, is refused. The original takes one. `MAX_MEMBERS_PER_GROUP` is not used: a group has one line. Only a process without elevated IDs may select an offline tree.

## Options

- **`-a`**, **`--add USER`**\
  Include a member.

- **`-d`**, **`--delete USER`**\
  Remove a member.

- **`-A`**, **`--administrators LIST`**\
  Replace the comma-separated administrators.

- **`-M`**, **`--members LIST`**\
  Replace the comma-separated members.

- **`-r`**, **`--remove-password`**\
  Permit members only.

- **`-R`**, **`--restrict`**\
  Lock the group password.

- **`-h`**, **`--help`**\
  Show usage.

- **`-Q`**, **`--root DIR`**\
  Use an offline account tree owned by the caller.

## Where it works

On macOS the accounts are not in `/etc/passwd`, so gpasswd refuses there with status 1, unless `-Q` names another tree. Apple's tools for accounts are dscl(1) and sysadminctl(8).

FreeBSD has no gshadow(5), so there are no administrators of a group and no passwords of one: gpasswd refuses `-A`, `-r`, `-R`, and a new password. Root changes the members, and pw(8) keeps the same lock.

[Manual page](../../userland/man/pages/man1/gpasswd.1) · [All commands](README.md)
