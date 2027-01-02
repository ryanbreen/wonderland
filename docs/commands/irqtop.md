<!-- Written by `python3 scripts/command-pages.py` from userland/man/pages/man1/irqtop.1. Do not edit it by hand. -->

# irqtop

Watch how often each interrupt comes.

Compared with **util-linux 2.42.4** in all of its [8 test cases](../../userland/irqtop/suite).

**Where it works:** Linux: yes · macOS: no · FreeBSD: no · Breenix: yes

> [!NOTE]
> See [Limits](#limits) for what is missing or different.

**On this page:** [Examples](#examples) · [Usage](#usage) · [Options](#options) · [Limits](#limits) · [Keys](#keys) · [Columns](#columns) · [Exit status](#exit-status) · [Related](#related)

## Examples

Watch what comes most often now, and not since the machine started.

```sh
irqtop -s DELTA
```

Write what came within ten seconds, in the second of two tables.

```sh
irqtop -b -n 2 -d 10 -s DELTA
```

## Usage

```
irqtop [OPTION]...
```

irqtop reads the kernel's counts of interrupts again and again, and shows them on the screen. The first line tells how many interrupts there were in all, how many are new since the last reading, the name of the machine, and the time. Below it stands what part of all interrupts each processor took, and what part of the new ones, in percent. Then comes a line for each interrupt.

## Options

- **`-b`**, **`--batch`**\
  Write one table after another, and not a screen. This is for a file, and for another program.

- **`-c`**, **`--cpu-stat WHEN`**\
  Show the part of each processor `always`, `never`, or, as usual, with `auto` when the terminal is wide enough for all of them.

- **`-C`**, **`--cpu-list LIST`**\
  Count only these processors. LIST holds numbers and ranges with a comma between them, and a range may have a step: 0,4-7,8-15:2.

- **`-d`**, **`--delay SECONDS`**\
  Wait this long between readings, and not 3 seconds. A fraction is allowed. After 0, only a key brings another reading.

- **`-J`**, **`--json`**\
  Write each table as JSON, below its first line. This turns on `-b`.

- **`-n`**, **`--iter COUNT`**\
  Stop after this many readings. 0 does not stop.

- **`-o`**, **`--output LIST`**\
  Show the columns that LIST names, with a comma between them. With a + before them, show them after the usual ones, which are IRQ, TOTAL, DELTA, and NAME.

- **`-s`**, **`--sort COLUMN`**\
  Sort by this column. TOTAL, which is the usual one, and DELTA put the largest count first, IRQ takes the numbers in the names for numbers, and NAME goes by the alphabet.

- **`-S`**, **`--softirq`**\
  Watch the soft interrupts: the work that the kernel puts off until after an interrupt.

- **`-t`**, **`--threshold COUNT`**\
  Show only what came at least COUNT times in all. COUNT may have a suffix: 10K is 10 times 1024, and 10KB is 10 times 1000. M, G, T, and the rest work in the same way.

- **`-h`**, **`--help`**\
  Show a summary.

- **`-V`**, **`--version`**\
  Show the release.

## Limits

The counts come from `/proc/interrupts` and, with `-S`, from `/proc/softirqs`, which Linux and Breenix have. An older Breenix has no `/proc/softirqs`, so that `-S` fails there. macOS and FreeBSD have no such tables at all.

A processor that is off has no column in the kernel's table. irqtop shows and takes the numbers of the processors that the table names, and the irqtop of util-linux counts the columns from 0.

util-linux shows the part of each processor with `auto` also where it does not fit, and cuts it off. A fraction in `-t` is exact: 2.9K is 2969, where util-linux makes it 3072.

With `-b`, util-linux also reads keys from a pipe, and fails where standard input is `/dev/null`, a file, or closed. This one leaves such an input alone, and goes on.

Debian 13 has no irqtop of util-linux. This one follows version 2.42.4.

## Keys

- **`i`**, **`t`**, **`d`**, **`n`**\
  Sort by IRQ, TOTAL, DELTA, or NAME.

- **`q`**\
  Quit. So do Escape and Control-D.

Every key also brings a new reading.

With `-b`, irqtop reads keys only where standard input is a terminal, which passes them on after Enter. Each key brings another table then, and so does Enter. After q comes one last table.

## Columns

- **`IRQ`**\
  The number of the interrupt, or the letters that the kernel gives it.

- **`TOTAL`**\
  How often it came.

- **`DELTA`**\
  How often it came since the last reading, on the processors that were on both times.

- **`NAME`**\
  The controller, the trigger, and the drivers of an interrupt, or what a soft interrupt is for.

## Exit status

1 if the table could not be read, and for a wrong option. Control-C, and the signals INT, TERM, HUP, and QUIT, end irqtop with status 0.

## Related

[lsirq(1)](lsirq.md), proc\_interrupts(5)

[Manual page](../../userland/man/pages/man1/irqtop.1) · [All commands](README.md)
