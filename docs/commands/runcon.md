<!-- Written by `python3 scripts/command-pages.py` from userland/man/pages/man1/runcon.1. Do not edit it by hand. -->

# runcon

Run a command in another SELinux security context.

Compared with **GNU Coreutils 9.7**, the version in Debian 13, in all of its [20 test cases](../../userland/runcon/suite).

## Examples

Show the current context.

```sh
runcon
```

Run a program with another type.

```sh
runcon -t unconfined_t id -Z
```

Run a server in the context that the policy gives it, at another level.

```sh
runcon -c -l s0:c42 /usr/sbin/teapot
```

## Usage

```
runcon context command [arg]...
runcon [-c] [-u user] [-r role] [-t type] [-l range] command [arg]...
runcon
```

Run *command* in the security context *context*, or in the current context with the parts that `-u`, `-r`, `-t`, and `-l` name changed. With no operand, print the current context. Options end at the first operand, so the command's own options follow it.

A context is a user, a role, a type, and often a range, with colons between them. The policy must have it, and must also let the calling process change to it.

On a kernel without SELinux, such as Breenix's, the current context cannot be read, and runcon refuses to run a command, saying that it may be used only on a SELinux kernel.

## Options

- **`-c`**, **`--compute`**\
  Start from the context that running the command would give, and not from the current one. The command is then the name of its file, and PATH is not searched for that context.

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

That of the command, or

- **`125`**\
  if runcon itself fails.

- **`126`**\
  if the command is found but cannot be run.

- **`127`**\
  if the command is not found.

## Related

[chcon(1)](chcon.md)

[Manual page](../../userland/man/pages/man1/runcon.1) · [All commands](README.md)
