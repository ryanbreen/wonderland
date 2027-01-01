<!-- Written by `python3 scripts/command-pages.py` from userland/man/pages/man1/lsirq.1. Do not edit it by hand. -->

# lsirq

List how often each interrupt came.

Compared with **util-linux 2.42.4** in 7 and with **util-linux 2.41.5** in 6 of its [13 test cases](../../userland/lsirq/suite).

**Where it works:** Linux: yes · macOS: no · FreeBSD: no · Breenix: yes

> [!NOTE]
> See [Limits](#limits) for what is missing or different.

**On this page:** [Examples](#examples) · [Usage](#usage) · [Options](#options) · [Limits](#limits) · [Columns](#columns) · [Exit status](#exit-status) · [Related](#related)

## Examples

Show what came more than a million times.

```sh
lsirq -t 1M
```

Show the soft interrupts of the first processor.

```sh
lsirq -S -C 0
```

Write the counts for another program.

```sh
lsirq -J -o IRQ,TOTAL
```

## Usage

```
lsirq [OPTION]...
```

The kernel counts the interrupts that each processor took since it started. lsirq adds up the counts of all processors, and shows the interrupt that came most often first.

## Options

- **`-C`**, **`--cpu-list LIST`**\
  Count only these processors. LIST holds numbers and ranges with a comma between them, and a range may have a step: 0,4-7,8-15:2.

- **`-i`**, **`--input FILE`**\
  Read FILE, a saved copy of `/proc/interrupts`, or with `-S` of `/proc/softirqs`.

- **`-J`**, **`--json`**\
  Write JSON.

- **`-n`**, **`--noheadings`**\
  Leave out the column names.

- **`-o`**, **`--output LIST`**\
  Show the columns that LIST names, with a comma between them. With a + before them, show them after the usual ones, which are IRQ, TOTAL, and NAME.

- **`-P`**, **`--pairs`**\
  Write each value as `NAME="value"`.

- **`-s`**, **`--sort COLUMN`**\
  Sort by this column. TOTAL, which is the usual one, puts the largest count first, IRQ takes the numbers in the names for numbers, and NAME goes by the alphabet.

- **`-S`**, **`--softirq`**\
  List the soft interrupts: the work that the kernel puts off until after an interrupt.

- **`-t`**, **`--threshold COUNT`**\
  Show only what came at least COUNT times. COUNT may have a suffix: 10K is 10 times 1024, and 10KB is 10 times 1000. M, G, T, and the rest work in the same way.

- **`-h`**, **`--help`**\
  Show a summary.

- **`-V`**, **`--version`**\
  Show the release.

## Limits

The counts come from `/proc/interrupts` and, with `-S`, from `/proc/softirqs`, which Linux and Breenix have. An older Breenix has no `/proc/softirqs`, and macOS has no such tables at all. With `-i`, a saved table can be read on each of them.

A processor that is off has no column in the table. `-C` goes by the numbers of the processors that the table names, and the lsirq of util-linux by the place of the column.

A fraction in `-t` is exact: 2.9K is 2969, where util-linux makes it 3072.

`-i` is that of util-linux 2.42.4. Everything else is as in 2.41.5, whose lsirq has no `-i`.

## Columns

- **`IRQ`**\
  The number of the interrupt, or the letters that the kernel gives it.

- **`TOTAL`**\
  How often it came.

- **`DELTA`**\
  Always 0 here. [irqtop(1)](irqtop.md) shows in it what came since its last reading.

- **`NAME`**\
  The controller, the trigger, and the drivers of an interrupt, or what a soft interrupt is for.

## Exit status

1 if the table could not be read, and for a wrong option.

## Related

[irqtop(1)](irqtop.md), proc\_interrupts(5)

[Manual page](../../userland/man/pages/man1/lsirq.1) · [All commands](README.md)
