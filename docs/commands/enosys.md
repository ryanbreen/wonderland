<!-- Written by `python3 scripts/command-pages.py` from userland/man/pages/man1/enosys.1. Do not edit it by hand. -->

# enosys

Run a program for which chosen system calls fail.

Compared with **util-linux 2.41.5**, the version in Debian 13, in all of its [26 test cases](../../userland/enosys/suite).

**Where it works:** Linux: yes · macOS: no · FreeBSD: no · Breenix: yes

## Examples

Run ls as if the system had no statx, and as if it forbade openat2.

```sh
enosys -s statx -s openat2:EPERM ls -l
```

## Usage

```
enosys [options] [--] PROGRAM [ARGUMENT]...
```

Run a program under a seccomp(2) filter that makes some of its system calls fail at once, as they would on a kernel that lacks them. This shows how the program does without them. The filter also applies to every program that it starts, and it sets `no_new_privs`, so none of them can gain privileges.

## Options

- **`-s`**, **`--syscall CALL[:ERROR]`**\
  Make a system call fail. CALL is a name from `--list` or a number. ERROR is a name such as EPERM or a number up to 4095, and is ENOSYS by default. This option can be repeated, and the last one for a call counts.

- **`-i`**, **`--ioctl REQUEST[:ERROR]`**\
  Make an ioctl(2) request fail. REQUEST is a name from `--list-ioctl` or a number, and ERROR is ENOTTY by default. This option can be repeated.

- **`-l`**, **`--list`**\
  List the system calls that enosys knows by name, with their numbers on this machine.

- **`-m`**, **`--list-ioctl`**\
  List the requests that enosys knows by name.

- **`-d`**, **`--dump[=FILE]`**\
  Write the filter, as an array of struct `sock_filter`, to FILE or to standard output. With FILE, a program can still be given and is run. [setpriv(1)](setpriv.md) loads such a file with `--seccomp-filter`.

- **`-h`**, **`--help`**\
  Show a summary of the options and exit.

- **`-V`**, **`--version`**\
  Show the version and exit.

## Exit status

The program's own status, or 1 for a mistake in the arguments, or 2 when the kernel has no seccomp filters or the program cannot be run.

## Notes

With `-s` execve the program still starts, and only the programs that it runs in turn are refused. With `-s` `exit_group` a program cannot end by itself, and most then end by a signal.

## Related

[setpriv(1)](setpriv.md), seccomp(2), errno(3), syscalls(2)

[Manual page](../../userland/man/pages/man1/enosys.1) · [All commands](README.md)
