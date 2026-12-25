<!-- Written by `python3 scripts/command-pages.py` from userland/man/pages/man1/slabtop.1. Do not edit it by hand. -->

# slabtop

Monitor kernel object caches.

Compared with **procps 4.0.4**, the version in Debian 13, in all of its [2 test cases](../../userland/slabtop/suite).

[Where it works](#where-it-works) says how the systems differ.

> [!NOTE]
> **Limits:** A snapshot can contain up to 8192 caches in 1 MiB.

## Usage

```
slabtop [-o | -d SECONDS] [-s KEY] [--human]
```

Read `/proc/slabinfo` version 2.1. Use `-o` or `--once` for a single report. Otherwise refresh every three seconds or use `-d` or `--delay` to set the interval. Type q to quit or Space to update immediately.

Use `-s` or `--sort` to choose a key, or type it during monitoring. The keys are o for object count (default), a for active objects, b for objects per slab, c for cache size, l for slab count, v for active slabs, n for name, p for pages per slab, s for object size, and u for utilization.

Sizes use KiB unless `--human` selects scaled units. The summary counts object bytes. Cache size is the slab count times pages per slab times page size, including overhead.

## Where it works

macOS and FreeBSD have no slabinfo(5), and there slabtop says so and fails.

## Related

slabinfo(5), [vmstat(8)](vmstat.md)

[Manual page](../../userland/man/pages/man1/slabtop.1) · [All commands](README.md)
