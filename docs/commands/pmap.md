<!-- Written by `python3 scripts/command-pages.py` from userland/man/pages/man1/pmap.1. Do not edit it by hand. -->

# pmap

Inspect the memory mappings of processes.

Compared with **procps 4.0.4**, the version in Debian 13, in all of its [5 test cases](../../userland/pmap/suite).

## Examples

Show the memory of process 1, piece by piece.

```sh
pmap -x 1
```

## Usage

```
pmap [OPTION]... PID...
```

Read each process map and list address ranges. Detailed modes need access to the corresponding memory counters. On macOS, `-X` and `-XX` list the available region fields. The `-x` view requires resident and dirty counts that are unavailable for individual regions there. The same holds on FreeBSD.

## Options

- **`-x`**, **`-X`**, **`-XX`**, **`-d`**\
  Show resident and dirty pages, extended counters, all fields or offsets and devices.

- **`-A LOW[,HIGH]`**\
  Restrict the view to a hexadecimal address range.

- **`-q`**, **`-p`**, **`-k`**\
  Hide headings and totals, retain complete paths or use kernel labels.

## Related

[ps(1)](ps.md), [top(1)](top.md)

[Manual page](../../userland/man/pages/man1/pmap.1) · [All commands](README.md)
