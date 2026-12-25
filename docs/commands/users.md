<!-- Written by `python3 scripts/command-pages.py` from userland/man/pages/man1/users.1. Do not edit it by hand. -->

# users

List login names.

Compared with **GNU Coreutils 9.7**, the version in Debian 13, in all of its [10 test cases](../../userland/users/suite).

## Examples

Print the names in the login records of one file.

```sh
users /run/utmp
```

## Usage

```
users [FILE]
```

Read FILE or the current session database. Print one sorted line of names. A name occurs once for each active session. An empty database prints nothing. A missing FILE, a directory, and a FILE the caller cannot read hold no sessions. Without FILE the sessions come from the same source as those of [who(1)](who.md). FILE is read as whole records, and a partial record at its end is ignored. Any other error reading FILE is reported, and the exit status is 1.

## Related

[who(1)](who.md)

[Manual page](../../userland/man/pages/man1/users.1) · [All commands](README.md)
