<!-- Written by `python3 scripts/command-pages.py` from userland/man/pages/man1/coresched.1. Do not edit it by hand. -->

# coresched

Show or change the core scheduling cookie of tasks.

Compared with **util-linux 2.41.5**, the version in Debian 13, in all of its [18 test cases](../../userland/coresched/suite).

**Where it works:** Linux: yes · macOS: no · FreeBSD: no · Breenix: no

## Examples

Run a program that shares a processor core with no other.

```sh
coresched new -- ./untrusted --flag
```

Show the cookie of a process.

```sh
coresched get -s 1234
```

Give one process the cookie of another, so that they can share a core.

```sh
coresched copy -s 1234 -d 5678
```

## Usage

```
coresched [get] [-s pid]
coresched new [-t type] {-d pid | [--] command [argument...]}
coresched copy [-s pid] [-t type] {-d pid | [--] command [argument...]}
```

A kernel with core scheduling lets two tasks run at the same time on the threads of one CPU core only when their cookies are equal. Tasks that do not trust each other are given different cookies. A task starts with its parent's cookie, and 0 stands for none.

The first operand is the function:

- **`get`**\
  Show the cookie of a task. This is the default.

- **`new`**\
  Give a task a new cookie, or run *command* with one.

- **`copy`**\
  Give a task the cookie of the source, or run *command* with it.

Put `--` before a command that has options of its own.

## Options

- **`-s`**, **`--source pid`**\
  The task whose cookie to read. The default is coresched itself.

- **`-d`**, **`--dest pid`**\
  The task whose cookie to change.

- **`-t`**, **`--dest-type type`**\
  What `--dest` names: pid for one thread, tgid for a whole process, or pgid for a process group. The default is tgid.

- **`-v`**, **`--verbose`**\
  Report each cookie that is set, on standard error.

- **`-h`**, **`--help`**\
  Show the help and exit.

- **`-V`**, **`--version`**\
  Show the version and exit.

## Exit status

The command's status once it runs; 1 when an option is refused or the kernel refuses the change; 126 when the command cannot be run, and 127 when it is not found.

## Notes

Reading or changing the cookie of another user's task needs the permissions of ptrace(2). Breenix has no core scheduling. There, and on a machine whose cores have one thread, coresched says that the system does not support it.

## Related

prctl(2), [taskset(1)](taskset.md)

[Manual page](../../userland/man/pages/man1/coresched.1) · [All commands](README.md)
