<!-- Written by `python3 scripts/command-pages.py` from userland/man/pages/man1/runcon.1. Do not edit it by hand. -->

# runcon

Run a command in another SELinux security context.

Compared with **GNU Coreutils 9.7**, the version in Debian 13, in all of its [19 test cases](../../userland/runcon/suite).

> [!NOTE]
> **What's missing:** Running a command in another SELinux context, which is its purpose.

## Examples

Run a program with another type.

```sh
runcon -t unconfined_t true
```

## Usage

```
runcon context command [arg]...
runcon [-c] [-u user] [-r role] [-t type] [-l range] command [arg]...
runcon
```

Run *command* in the security context *context*, or in the current context with the parts that `-u`, `-r`, `-t`, and `-l` name changed. With no operand, print the current context. Options end at the first operand, so the command's own options follow it.

Breenix has no SELinux. As on a Linux kernel without it, the current context cannot be read, and runcon refuses to run any command, saying it may be used only on a SELinux kernel. It never runs the command.

## Options

- **`-c`**, **`--compute`**\
  Compute the context the transition to the command would give.

- **`-u`**, **`--user user`**\
  The user part of the context.

- **`-r`**, **`--role role`**\
  The role part.

- **`-t`**, **`--type type`**\
  The type part.

- **`-l`**, **`--range range`**\
  The range part.

- **`--help`**\
  Show the help and exit.

- **`--version`**\
  Show the version and exit.

## Exit status

125 when runcon itself fails, which on a kernel without SELinux is always, and 0 after showing a context.

## Related

[chcon(1)](chcon.md)

[Manual page](../../userland/man/pages/man1/runcon.1) · [All commands](README.md)
