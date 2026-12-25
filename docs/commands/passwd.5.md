<!-- Written by `python3 scripts/command-pages.py` from userland/man/pages/man5/passwd.5. Do not edit it by hand. -->

# passwd

Account names and login settings.

## Examples

Show the login name and home directory of each account.

```sh
cut -d: -f1,6 /etc/passwd
```

## Description

Each line in `/etc/passwd` describes a local account. Read the fields from left to right, keeping empty fields between adjacent colons.

```
name:x:uid:gid:gecos:home:shell
```

## Fields

- **`name`**\
  Login name. Commands such as id use it to look up the numeric identity.

- **`x`**\
  The password record lives in `/etc/shadow`. This field carries a marker because other programs need to read the public account list. After [pwunconv(8)](pwunconv.md) there is no `/etc/shadow`, and this field holds the password hash itself. A login reads it there. With `/etc/shadow`, a field that is neither x nor empty still comes first, and the aging comes from `/etc/shadow`. Without `/etc/shadow` no account has days, and a command that would set them refuses. The original's passwd says there that it changed them.

- **`uid`**\
  Numeric owner used for files and processes.

- **`gid`**\
  Primary group number. Check `/etc/group` for additional memberships.

- **`gecos`**\
  Descriptive text, often the account holder's full name.

- **`home`**\
  Directory where a login session normally starts.

- **`shell`**\
  Program started for an interactive login.

## Names

useradd, adduser, and newusers give an account a name of up to 255 letters, digits, periods, underscores, and hyphens, which may end in a dollar sign. It does not start with a hyphen, and it is not a number. Commands also use and edit the accounts that have other names, except a name that starts with a hyphen or a plus sign.

## Passwords

The second field of `/etc/shadow` holds a password hash, and that of `/etc/gshadow` the hash of a group's password. passwd, gpasswd, chpasswd, newusers, and su and login for an expired password write the method SHA512 (`$6$`). [chpasswd(8)](chpasswd.md) and [chgpasswd(8)](chgpasswd.md) have `-c` and `-m` to choose another, and chgpasswd, and chpasswd with `-P`, use the one that `ENCRYPT_METHOD` in `/etc/login.defs` names. `SHA_CRYPT_MIN_ROUNDS` and `SHA_CRYPT_MAX_ROUNDS` there count for these two programs only. A hash of another method stays as it is when another account or another field changes.

chfn, chsh, login, newgrp, passwd, sg, su, sudo, sudoedit, sulogin, and vlock check a typed password. With their own code, every build checks these methods of crypt(5): SHA512 (`$6$`), SHA256 (`$5$`), bcrypt (`$2b$`, `$2a$`, and `$2y$`), scrypt (`$7$`), MD5 (`$1$`), the NT hash (`$3$`), and the three forms of DES, which are the traditional one, bigcrypt, and that of BSDI. Debian's su refuses the last one. The salt of a SHA512 or SHA256 hash can have letters, digits, dots, and slashes, as passwd makes it. A hash with another character in its salt counts as damaged, and so does an scrypt hash that asks for more than 1 GiB of memory.

They have no code for yescrypt (`$y$`), which Debian's passwd writes, nor for gost-yescrypt (`$gy$`), SunMD5 (`$md5`), SHA1 (`$sha1`), and the faulty bcrypt `$2x$`. For these they ask the system's libcrypt on Linux, through crypt\_r(3), as Debian's own commands do. This depends on the build:

- **`Linux`**, **`not static`**\
  A build for the GNU C library loads libcrypt.so.2, or libcrypt.so.1, from the directories of the system's dynamic linker while it runs. No package is needed to build it. Without the library, or without the method in it, the password is refused.

- **`Linux`**, **`static`**\
  A static build, such as each one for the musl targets, cannot load the library. It refuses the password, and changes nothing. su, sudo, sulogin, chsh, and the others say that they cannot check it. login says for any name that some passwords here have such a hash, so that nobody learns which ones.

- **`Breenix`**, **`FreeBSD`**, **`and macOS`**\
  The password is refused.

Set-user-ID commands ignore `LD_LIBRARY_PATH`, as the dynamic linker does for them. In any other command, the library is not loaded while `LD_LIBRARY_PATH` is set, even to nothing, and the password is refused.

A field that is empty, that starts with ! or \*, or that holds a damaged hash matches no password. A hash that is too short, too long, or has a character that its method does not use is known to be damaged. sulogin does not ask for the password then, and vlock does not lock unless it can check another one. A character that was changed to another one that the method uses is not noticed.

## Edits

The commands that change accounts write back every other line as it was, also a line that is no record. The new files keep the owner, the group, and the mode of the old ones, so `/etc/shadow` stays readable by the group shadow where it was.

The files need not agree with each other. A user without an entry in `/etc/shadow` gets one with the first change of the password, of a lock, or of the aging, and a password that is in `/etc/passwd` moves there. A group without an entry in `/etc/gshadow` gets one with the first password, and from gpasswd. What an earlier user or group of the name left in `/etc/shadow` or `/etc/gshadow` goes when the name is given again. A name that a group still has as a member or an administrator is not given again until gpasswd `-d` takes it out, because the new account would get the rights of the old one, as it does with the original programs. An entry that a file has twice is not changed, and the others are. pwck and grpck repair that.

The old contents of passwd, shadow, group, gshadow, subuid, and subgid stay beside each file that a command replaced, with `-` at the end of the name, until the next change. Such a copy has the owner and the group of its file, and at most its mode. Only root can read one of passwd or group that has a password, and only root can write one of shadow or gshadow. A link with the name of the copy is replaced, and what it leads to stays as it is. If a copy cannot be made, the command warns, and the change stands. Such copies have the hashes of earlier passwords, so do not make them readable for others.

Another tree, which most of these commands take as the DIR of `-R` or `-P`, and every directory above it belong to root, and nobody else may write to them, apart from a directory such as `/tmp` above it. A link that leads to DIR belongs to root too. The original follows a link of anybody.

[Manual page](../../userland/man/pages/man5/passwd.5) · [All commands](README.md)
