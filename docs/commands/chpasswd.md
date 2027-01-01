<!-- Written by `python3 scripts/command-pages.py` from userland/man/pages/man8/chpasswd.8. Do not edit it by hand. -->

# chpasswd

Read login:password pairs from standard input and commit them together.

Compared with **shadow-utils 4.17.5**, the version in Debian 13, in all of its [4 test cases](../../userland/chpasswd/suite).

[Where it works](#where-it-works) says how the systems differ.

## Usage

```
chpasswd [OPTIONS]
```

A plain password has 1 to 1024 bytes, or 511 with YESCRYPT. If one line is wrong, or names an unknown user, no password changes. Debian's chpasswd changes those on the other lines. Only a process without elevated IDs may select an offline tree.

## Options

- **`-e`**, **`--encrypted`**\
  Take stored password fields, and write them as they are. Any hash can be written, also one that login cannot check. See [passwd(5)](passwd.5.md). An empty field, which would let anyone in, is refused. passwd `-d` makes one.

- **`-c`**, **`--crypt-method METHOD`**\
  Use METHOD, which is YESCRYPT, SHA512, SHA256, MD5, or DES. The default is YESCRYPT on Linux and Breenix, as on Debian, and SHA512 elsewhere. Only with `-P` does `ENCRYPT_METHOD` in the `/etc/login.defs` of DIR choose the method, as in the original. Without `ENCRYPT_METHOD` there, or with one that chpasswd does not know, which it says, the method is SHA512. YESCRYPT needs another program, `/usr/libexec/yescrypt-hash`, as [passwd(5)](passwd.5.md) says. An installation of Breenix in the DIR of `-R` or `-P` needs it too. Without that, `-c` YESCRYPT is an error, and in place of YESCRYPT as the default chpasswd uses SHA512, with a warning. MD5 and DES are weak, and DES uses only the first eight bytes of a password. NONE of the original, and every name that it does not know, are an error, and the exit status is 2. NONE would store the password itself.

- **`-m`**, **`--md5`**\
  The same as `-c` MD5.

- **`-s`**, **`--sha-rounds N`**\
  Set the iteration count of SHA512 or SHA256, or the cost of YESCRYPT, which is 1 to 11. A higher one counts as 11, and 0 as 5. For SHA512 and SHA256, 0 stands for 500000, where the original has 5000. A number below 1000 counts as 1000, and one above 999999999 as that. MD5 and DES ignore it. This needs `-c`. Without `-s`, `YESCRYPT_COST_FACTOR` in `/etc/login.defs` is the cost of YESCRYPT, or else 5. For SHA512 and SHA256, `SHA_CRYPT_MIN_ROUNDS` and `SHA_CRYPT_MAX_ROUNDS` in `/etc/login.defs` count: the larger one, where the original takes a number between them at random. Without those it is 500000.

- **`-P`**, **`--prefix DIR`**\
  Read and update account files below DIR.

- **`-h`**, **`--help`**\
  Show usage.

- **`-R`**, **`--root DIR`**\
  Use an offline account tree owned by the caller.

## Where it works

On macOS the accounts are not in `/etc/passwd`, so chpasswd refuses there with status 1, unless `-R` or `-P` names another tree. Apple's tools for accounts are dscl(1) and sysadminctl(8).

On FreeBSD chpasswd changes `/etc/master.passwd`, and pwd\_mkdb(8) makes the databases of it. [passwd(1)](passwd.md) says more under [Where it works](#where-it-works). The method of a hash is then that of [passwd(1)](passwd.md), unless `-c` names one.

[Manual page](../../userland/man/pages/man8/chpasswd.8) · [All commands](README.md)
