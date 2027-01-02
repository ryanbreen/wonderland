<!-- Written by `python3 scripts/command-pages.py` from userland/man/pages/man1/slabtop.1. Do not edit it by hand. -->

# slabtop

Monitor kernel object caches.

Compared with **procps 4.0.4**, the version in Debian 13, in all of its [2 test cases](../../userland/slabtop/suite).

**[Where it works](#where-it-works):** Linux: yes · macOS: no · FreeBSD: no · Breenix: yes

> [!NOTE]
> See [Differences](#differences) for what is missing or different.
>
> **Limits:** A snapshot can contain up to 8192 caches in 1 MiB.

**On this page:** [Examples](#examples) · [Usage](#usage) · [Options](#options) · [Differences](#differences) · [Keys](#keys) · [Where it works](#where-it-works) · [Related](#related)

## Examples

The ten caches that take the most memory:

```
    slabtop -o -s c | head -n 17
```

## Usage

```
slabtop [-o | -d SECONDS] [-s KEY] [--human]
```

Show the caches that the kernel keeps its objects in, from `/proc/slabinfo` version 2.1: a summary, and then a line for each cache. The screen is made again every three seconds. Only root may read the file on most systems.

Sizes are in KiB. The summary counts the bytes of the objects. The size of a cache is its slabs times the pages of a slab times the size of a page, so it includes what the slabs waste.

## Options

- **`-o`**, **`--once`**\
  Write one report of every cache to the standard output, and exit.

- **`-d`**, **`--delay SECONDS`**\
  Make the screen again after this whole number of seconds instead of 3. It can't go with `-o`.

- **`-s`**, **`--sort KEY`**\
  Order the caches by KEY, largest first. Caches that tie keep the order of the file. Only the first letter counts, in either case, and any other letter means o.

  - **`a`**\
    active objects

  - **`b`**\
    objects per slab

  - **`c`**\
    size of the cache

  - **`l`**\
    slabs

  - **`n`**\
    name, from A to Z

  - **`o`**\
    objects, the default

  - **`p`**\
    pages per slab, which has no column

  - **`s`**\
    size of an object

  - **`u`**\
    share of the objects that are active

  - **`v`**\
    active slabs, which have no column

- **`--human`**\
  Give each size in the unit that fits it, such as 1.4Mi.

- **`-h`**, **`--help`**\
  Show the options.

- **`-V`**, **`--version`**\
  Show the release.

## Differences

The slabtop of procps has no `--human`. A line that is as wide as the terminal or wider goes on in the next row there, and ours cuts it at the edge. On a terminal of 10 rows or fewer, that slabtop draws a screen of 24 rows, so it writes several caches over the last row. Ours shows those that fit.

## Keys

The letters of `-s`, in either case, order the screen by that key, and q ends slabtop. Any other key, such as Space, Return, or `Ctrl-L`, makes the screen again at once, ordered by objects. The last row stays empty.

## Where it works

macOS and FreeBSD have no slabinfo(5), and there slabtop says so and fails.

## Related

[free(1)](free.md), slabinfo(5), [vmstat(8)](vmstat.md)

[Manual page](../../userland/man/pages/man1/slabtop.1) · [All commands](README.md)
