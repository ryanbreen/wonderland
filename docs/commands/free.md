<!-- Written by `python3 scripts/command-pages.py` from userland/man/pages/man1/free.1. Do not edit it by hand. -->

# free

Report memory and swap use.

Compared with **procps 4.0.4**, the version in Debian 13, in all of its [9 test cases](../../userland/free/suite).

**Where it works:** Linux: yes · macOS: no · FreeBSD: yes · Breenix: yes

## Examples

Show the memory in readable units, with buffers and cache apart.

```sh
free -hw
```

## Usage

```
free [OPTION]...
```

Used memory is total minus available. Free memory counts unused pages. Use repeated reports to see changing counts without starting an interactive monitor.

## Options

- **`-b`**, **`-k`**, **`-m`**, **`-g`**, **`-h`**\
  Use bytes, KiB, MiB, GiB or automatically scaled units. `--si` selects decimal scaling. Larger binary units include `--tebi` and `--pebi`. Select fixed decimal units with `--kilo`, `--mega`, `--giga`, `--tera` or `--peta`.

- **`-w`**, **`-t`**, **`-l`**, **`-L`**, **`-v`**\
  Separate buffers and cache, add totals, show low and high memory, condense to one line or include commitments. The last number of the commitments is what may still be promised. It is negative when more than the limit is promised already, which the kernel allows in most settings.

- **`-s SECONDS`**, **`-c COUNT`**\
  Set the interval between reports and the number of reports to produce.

## Environment

- **`LC_ALL`**, **`LC_NUMERIC`**, **`LANG`**\
  The first one that is not empty names the locale. Its decimal mark is that of the sizes of `-h`. [locale(1)](locale.md) says where the files of a locale are. If they are not installed, numbers are those of the C locale.

## Notes

free reads proc\_meminfo(5) on Linux and Breenix. macOS reports no shared memory, buffer, or reclaimable slab counter, so free is not supported there: it says so and exits with status 1.

On FreeBSD buffers are the buffer cache, the cache is the inactive pages, available is the free and inactive pages, and shared is the real memory that processes share, files included, which the kernel samples every five seconds.

## Related

[vmstat(1)](vmstat.md), [top(1)](top.md)

[Manual page](../../userland/man/pages/man1/free.1) · [All commands](README.md)
