<!-- Written by `python3 scripts/command-pages.py` from userland/man/pages/man1/irqtop.1. Do not edit it by hand. -->

# irqtop

Watch interrupt counters.

Compared with **util-linux 2.41.6** in all of its [2 test cases](../../userland/irqtop/suite).

> [!NOTE]
> **Limitations:** Breenix exposes `/proc/interrupts` on ARM64 only. Live reports on x86-64 require kernel support for that file. Neither architecture exposes `/proc/softirqs`, so `-S` fails on Breenix.

## Usage

```
irqtop [-bJS] [-n COUNT] [-d SECONDS] [-o LIST] [-s COLUMN]
```

Refresh the interrupt table every three seconds unless `-d` sets a different period. DELTA shows the increase since the last refresh. Use `-n` to stop after COUNT displays and `-b` for batch output. JSON output (`-J`) also selects batch mode.

Use `-S` for soft interrupts, `-C` for a CPU list, `-t` for a minimum count, and `-c` with auto, always, or never for per-CPU totals. Choose IRQ, TOTAL, DELTA, or NAME with `-o` and sort with `-s`. In the interactive display press i, t, d, or n to select those sort keys. Press q to exit.

## Related

proc\_interrupts(5)

[Manual page](../../userland/man/pages/man1/irqtop.1) · [All commands](README.md)
