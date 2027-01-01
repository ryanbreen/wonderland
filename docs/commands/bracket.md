<!-- Written by `python3 scripts/command-pages.py` from userland/man/pages/man1/[.1. Do not edit it by hand. -->

# \[

Evaluate a condition enclosed in brackets.

Compared with **GNU Coreutils 9.7**, the version in Debian 13, in all of its [10 test cases](../../userland/bracket/suite).

## Examples

Do something only if a file is there.

```
if [ -f report ]; then cat report; fi
```

Make a directory unless there is one.

```sh
[ -d backup ] || mkdir backup
```

Compare text and numbers.

```sh
[ "$USER" = root ] && echo 'You are root.'
[ "$count" -gt 10 ] && echo 'More than ten.'
```

## Usage

```
[ EXPRESSION ]
```

The opening bracket is the command name. The closing bracket must be a separate final argument. A missing closing bracket is an error.

Return 0 for true, 1 for false and 2 for malformed input. An empty expression is false. Give each operator and operand its own argument.

## Options

- **`-n TEXT`**, **`-z TEXT`**\
  Test for nonempty or empty text. Compare strings with =, !=, \< or >. Quote shell metacharacters.

- **`-e FILE`**, **`-f FILE`**, **`-d FILE`**\
  Check for an existing path, regular file or directory. Use `-L` or `-h` for a symbolic link, including a dangling one.

- **`-b FILE`**, **`-c FILE`**, **`-p FILE`**, **`-S FILE`**\
  Check for a block device, character device, named pipe, or socket.

- **`-s FILE`**, **`-N FILE`**\
  Check that a file is not empty, or that it changed since it was last read.

- **`-r FILE`**, **`-w FILE`**, **`-x FILE`**\
  Check that you can read, write, or execute a file. On a directory, `-x` means that you can search it.

- **`-O FILE`**, **`-G FILE`**\
  Check that a file belongs to your effective user or group.

- **`-u FILE`**, **`-g FILE`**, **`-k FILE`**\
  Check for the set-user-ID, set-group-ID, or sticky bit.

- **`-t FD`**\
  Check that a file descriptor number is open on a terminal.

- **`A -ef B`**, **`A -nt B`**, **`A -ot B`**\
  Test for the same file or for A newer or older than B.

- **`-eq`**, **`-ne`**, **`-lt`**, **`-le`**, **`-gt`**, **`-ge`**\
  Place between two integers to compare for equality, inequality, less, at most, greater or at least. An integer can also be `-l` TEXT, the length of the text in bytes. To the \[ of [psh(1)](psh.md) a `-l` is text, as in other shells.

- **`!`**, **`-a`**, **`-o`**\
  Negate a condition, require both or accept either. Group with separate parenthesis arguments.

## Environment

- **`LC_ALL`**, **`LC_COLLATE`**, **`LANG`**\
  The first one that is not empty names the locale whose order \< and > go by. In that of a language, such as `en_US.UTF-8`, a comes before B. In C, POSIX, and C.UTF-8 the bytes decide, as they do in the \[ of a shell. [sort(1)](sort.md) says where the order of a language comes from on each system.

## Related

[test(1)](test.md)

[Manual page](../../userland/man/pages/man1/[.1) · [All commands](README.md)
