<!-- Written by `python3 scripts/command-pages.py` from userland/man/pages/man1/mkpasswd.1. Do not edit it by hand. -->

# mkpasswd

Print the hash of a password.

Compared with **whois 5.6.3**, the version in Debian 13, in all of its [20 test cases](../../userland/mkpasswd/suite).

## Usage

```
mkpasswd [OPTION]... [PASSWORD [SALT]]
```

mkpasswd prints the hash of PASSWORD in the form of crypt(5), for a file such as `/etc/shadow`. Without PASSWORD it asks for one. Other users can see the arguments of a command, so use the prompt or standard input for a password that matters. A password has up to 1024 bytes, or 511 with yescrypt, and no NUL byte.

An empty line gives the hash of an empty password. An input that ends before its first byte is an error, so that a command that fails to print the password does not lead to such a hash. The original makes that hash.

Without SALT, the salt is random.

## Options

- **`-m`**, **`--method=TYPE`**\
  Use this method, in capitals or small letters. TYPE help lists them.

- **`-5`**\
  The same as `--method=md5crypt`.

- **`-S`**, **`--salt=SALT`**\
  Use SALT, which can also be the second operand. Its characters are letters, digits, dots, and slashes. A SALT that starts with \$ is a whole setting of crypt(5), with the method, the cost, and the salt. It cannot change a method, a number of rounds, or a cost that another option names, so both have to say the same. The original ignores that option. A SHA-crypt setting without a number of rounds gets that of `-R`. The salt in a SHA-crypt setting must have 8 to 16 characters too.

- **`-R`**, **`--rounds=NUMBER`**\
  Use this number of rounds, or this cost. 0 is the usual one.

- **`-P`**, **`--password-fd=NUM`**\
  Read the password from the file descriptor NUM. It ends before the first newline or carriage return.

- **`-s`**, **`--stdin`**\
  The same as `--password-fd=0`. A terminal gets the prompt all the same, and does not show the password.

- **`-h`**, **`--help`**\
  Show the options and exit.

- **`-V`**, **`--version`**\
  Show version information and exit.

## Methods

- **`yescrypt`**\
  yescrypt (`$y$`), the method when none is named on Linux and Breenix. The cost is 1 to 11, and 5 is the usual one. It takes a salt only as part of a whole setting. Another program computes it, `/usr/libexec/yescrypt-hash`. [passwd(5)](passwd.5.md) says how to install that. Without it, this method is an error, and mkpasswd says so and uses SHA512 when no method is named.

- **`sha512crypt`**, **`sha-512`**\
  SHA512 (`$6$`), the method when none is named on other systems. The salt has 8 to 16 characters. There are 5000 rounds, or 1000 to 999999999. Without SALT, a number outside these limits becomes the nearest one.

- **`sha256crypt`**, **`sha-256`**\
  SHA256 (`$5$`), with the same limits.

- **`bcrypt`**, **`bcrypt-a`**\
  bcrypt, as `$2b$` or as the older `$2a$`. The salt has 22 characters, and the last one is a dot, O, e, or u. The cost is 5 to 31, and a lower number counts as 5. Each step doubles the work. bcrypt ignores what comes after 72 bytes of the password.

- **`scrypt`**\
  scrypt (`$7$`). The cost is 6 to 11, and 7 is the usual one. It takes a salt only as part of a whole setting.

- **`md5crypt`**, **`md5`**\
  MD5 (`$1$`), with a salt of 8 characters. It is weak.

- **`bsdicrypt`**\
  The DES of BSDI, with 725 rounds or up to 16777215. An even number becomes the next odd one. It takes no SALT. It is weak.

- **`descrypt`**, **`des`**\
  Traditional DES, with a salt of 2 characters. It ignores what comes after 8 bytes of the password. It is weak.

- **`nt`**\
  The NT hash (`$3$`), which has no salt. It is weak.

The original also has gost-yescrypt and sunmd5. This mkpasswd refuses them with an error.

## Environment

- **`MKPASSWD_OPTIONS`**\
  Words to put before the arguments. Spaces separate them, and nothing quotes a space.

## Exit status

0 for success, 1 for a wrong option, method, number, or salt, or an input without a password, and 2 for a password that cannot be read from NUM or a cost that the method does not have.

## Related

[passwd(5)](passwd.5.md), [passwd(1)](passwd.md), [chpasswd(8)](chpasswd.md)

[Manual page](../../userland/man/pages/man1/mkpasswd.1) · [All commands](README.md)
