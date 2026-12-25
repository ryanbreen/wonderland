<!-- Written by `python3 scripts/command-pages.py` from userland/man/pages/man1/lsirq.1. Do not edit it by hand. -->

# lsirq

List interrupt counts.

Compared with **util-linux 2.41.5**, the version in Debian 13, in 2 of its [4 test cases](../../userland/lsirq/suite).

> [!NOTE]
> **Limitations:** Breenix exposes `/proc/interrupts` on ARM64 only. Live reports on x86-64 require kernel support for that file. Neither architecture exposes `/proc/softirqs`, so on Breenix `-S` needs a saved table named with `-i`.
>
> macOS has no such table, so there lsirq needs `-i`, and without it says that it is not supported.

## Usage

```
lsirq [-nJPS] [-i FILE] [-C CPUS] [-o LIST] [-s COLUMN] [-t MIN]
```

Sum the per-CPU columns in `/proc/interrupts`. Use `-S` for soft interrupts or `-i` to read a saved table. Use `-C` to select a comma list of CPU numbers and ranges.

Select IRQ, TOTAL, and NAME with `-o`, or prefix the list with + to append columns. Use `-s` to sort and `-t` to set the minimum total. Use `-n` to omit headings, `-J` for JSON, or `-P` for quoted pairs.

## Related

proc\_interrupts(5)

[Manual page](../../userland/man/pages/man1/lsirq.1) · [All commands](README.md)
