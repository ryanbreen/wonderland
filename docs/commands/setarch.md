<!-- Written by `python3 scripts/command-pages.py` from userland/man/pages/man8/setarch.8. Do not edit it by hand. -->

# setarch

Run a program with another execution domain or personality flags.

Compared with **util-linux 2.41.5**, the version in Debian 13, in all of its [47 test cases](../../userland/setarch/suite).

**Where it works:** Linux: yes · macOS: no · FreeBSD: no · Breenix: only the kinds of Linux

## Examples

Run a program without random addresses, as for debugging.

```sh
setarch -R ./program
```

Run one that takes the system for one of 32 bits.

```
linux32 uname -m
```

Name what a number stands for.

```sh
setarch --show=0x0040008
```

## Usage

```
setarch [arch] [options] [program [argument...]]
arch [options] [program [argument...]]
```

Set the persona of personality(2), an execution domain and its flags, then run *program* with its arguments, or `/bin/sh` when no program is given. The persona is kept across the exec. The execution domain decides what uname(2) reports as the machine: under linux32 a 64-bit kernel reports its 32-bit machine.

Invoked as setarch, a first word that does not begin with `-` names the architecture. Invoked as linux32, linux64, uname26, i386, or `x86_64`, the name is the architecture, and `--list` and `--show` are not options.

Every host knows linux32, linux64, and uname26. An x86-64 host also knows i386, i486, i586, i686, athlon (all 32-bit), and `x86_64`; an aarch64 host knows armv7l, armv8l, armh, arm (all 32-bit), arm64, and aarch64. uname26 runs with UNAME26, under which uname(2) reports a 2.6 release.

With no architecture, at least one flag is needed, and the execution domain is Linux's. Options are read in order and end at the program, whose own options follow it.

## Options

- **`-R`**, **`--addr-no-randomize`**\
  Turn on `ADDR_NO_RANDOMIZE`: no randomization of the address space.

- **`-L`**, **`--addr-compat-layout`**\
  Turn on `ADDR_COMPAT_LAYOUT`, the legacy layout of the address space.

- **`-3`**, **`--3gb`**\
  Turn on `ADDR_LIMIT_3GB`.

- **`--4gb`**\
  Accepted and ignored.

- **`-B`**, **`--32bit`**\
  Turn on `ADDR_LIMIT_32BIT`.

- **`-F`**, **`--fdpic-funcptrs`**\
  Turn on `FDPIC_FUNCPTRS`.

- **`-I`**, **`--short-inode`**\
  Turn on `SHORT_INODE`.

- **`-S`**, **`--whole-seconds`**\
  Turn on `WHOLE_SECONDS`.

- **`-T`**, **`--sticky-timeouts`**\
  Turn on `STICKY_TIMEOUTS`.

- **`-X`**, **`--read-implies-exec`**\
  Turn on `READ_IMPLIES_EXEC`.

- **`-Z`**, **`--mmap-page-zero`**\
  Turn on `MMAP_PAGE_ZERO`.

- **`--uname-2.6`**\
  Turn on UNAME26.

- **`-v`**, **`--verbose`**\
  Report each flag turned on after this option, then the program run.

- **`--list`**\
  List the architectures this host knows, and exit. Whether the kernel takes each is the kernel's choice.

- **`--show[=persona]`**\
  Show the current persona, or the one given in hexadecimal, and exit: the personality's name, or the execution domain's with its flags in parentheses.

- **`-h`**, **`--help`**\
  Show the help and exit.

- **`-V`**, **`--version`**\
  Show the version and exit.

## Exit status

The program's status once it runs; 1 when an option, the architecture, or the persona is refused; 126 when the program cannot be run, and 127 when it is not found.

## Notes

Breenix takes the Linux and 32-bit Linux domains (the latter on x86-64 only) and every flag; it refuses the other domains with EINVAL, which setarch reports. Hosts without personality(2) report ENOSYS.

## Related

personality(2), uname(2), proc\_pid\_personality(5)

[Manual page](../../userland/man/pages/man8/setarch.8) · [All commands](README.md)
