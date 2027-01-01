<!-- Written by `python3 scripts/command-pages.py` from userland/man/pages/man8/chgpasswd.8. Do not edit it by hand. -->

# chgpasswd

Set group passwords in one batch.

Compared with **shadow-utils 4.17.5**, the version in Debian 13, in all of its [3 test cases](../../userland/chgpasswd/suite).

[Where it works](#where-it-works) says how the systems differ.

## Usage

```
chgpasswd [OPTIONS]
```

Supply group:password records on standard input. The entire batch must validate before publication. A plain password has 1 to 1024 bytes, or 511 with YESCRYPT.

## Options

- **`-c`**, **`--crypt-method METHOD`**\
  Use METHOD, which is YESCRYPT, SHA512, SHA256, MD5, or DES. The default is what `ENCRYPT_METHOD` in `/etc/login.defs` names, which Debian installs as YESCRYPT. If chgpasswd does not know that method, it says so and uses SHA512. YESCRYPT needs another program, `/usr/libexec/yescrypt-hash`, as [passwd(5)](passwd.5.md) says. An installation of Breenix in the DIR of `-R` needs it too. Without that, `-c` YESCRYPT is an error, and chgpasswd uses SHA512, with a warning, for the YESCRYPT of login.defs. Without `ENCRYPT_METHOD` it is SHA512, where the original uses DES, or MD5 if `MD5_CRYPT_ENAB` is yes, as in the original. MD5 and DES are weak, and DES uses only the first eight bytes of a password. NONE of the original, and every name that it does not know, are an error, and the exit status is 2. NONE would store the password itself.

- **`-e`**, **`--encrypted`**\
  Import stored fields directly.

- **`-m`**, **`--md5`**\
  The same as `-c` MD5.

- **`-s`**, **`--sha-rounds COUNT`**\
  Set the iteration count of SHA512 or SHA256, or the cost of YESCRYPT, which is 1 to 11. A higher one counts as 11, and 0 as 5. For SHA512 and SHA256, 0 stands for 500000, where the original has 5000. A number below 1000 counts as 1000, and one above 999999999 as that. MD5 and DES ignore it. This needs `-c`. Without `-s`, `YESCRYPT_COST_FACTOR` in `/etc/login.defs` is the cost of YESCRYPT, or else 5. For SHA512 and SHA256, `SHA_CRYPT_MIN_ROUNDS` and `SHA_CRYPT_MAX_ROUNDS` in `/etc/login.defs` count: the larger one, where the original takes a number between them at random. Without those it is 500000.

- **`-R`**, **`--root DIR`**\
  Select an offline account tree owned by the caller.

- **`-h`**, **`--help`**\
  Display this summary.

- **`--version`**\
  Print the program version.

## Where it works

On macOS the accounts are not in `/etc/passwd`, so chgpasswd refuses there with status 1, unless `-R` names another tree. Apple's tools for accounts are dscl(1) and sysadminctl(8).

[Manual page](../../userland/man/pages/man8/chgpasswd.8) · [All commands](README.md)
