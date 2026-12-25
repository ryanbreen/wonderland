<!-- Written by `python3 scripts/command-pages.py` from userland/man/pages/man1/pv.1. Do not edit it by hand. -->

# pv

Copy input to standard output and show progress on the terminal.

Compared with **pv 1.9.31**, the version in Debian 13, in 50 of its [52 test cases](../../userland/pv/suite).

> [!NOTE]
> See [Limits](#limits) for what is missing or different.

**On this page:** [Examples](#examples) · [Usage](#usage) · [Limits](#limits) · [Display options](#display-options) · [Copying options](#copying-options) · [Format](#format) · [Exit status](#exit-status)

## Examples

Show how far a copy is, and how fast it goes.

```sh
pv disk.img | gzip > disk.img.gz
```

## Usage

```
pv [OPTION]... [FILE]...
pv [OPTION]... -d PID[:FD]...
```

Copy each FILE to standard output in order, or standard input without a FILE. A dash stands for standard input. How the copy goes is shown on standard error once a second when standard error is a terminal.

Without options that pick what is shown, these are the bytes, the time, the rate, a bar, and the time that is left. Picking a field turns off the others that are not picked as well. The size is that of the files, or of standard input when that is a file or a block device. Without a known size the bar shows only that data moves, and the time that is left is not shown.

A SIZE may have a fraction and a suffix of K, M, G, or T for a power of 1024, or of 1000 after `-k`.

## Limits

`-c` (several displays with cursor positioning), `-R` (change the options of a running pv), `-K` (direct input and output), and `-x` (show the progress in the title of a window or a process) of other versions are not supported.

`-d` reads `/proc`, and reports that it cannot on a system without it. It shows no line for a file once that is closed, except in a list with others.

`-E` fails for an input without a size, such as a pipe or a directory. Other versions may never end on one.

## Display options

- **`-p`**, **`--progress`**\
  Show a bar and the percentage.

- **`-t`**, **`--timer`**\
  Show the time since the start.

- **`-e`**, **`--eta`**\
  Show how much time is left at the rate so far.

- **`-I`**, **`--fineta`**\
  Show the time of day of the end, with the date when that is more than six hours away.

- **`-r`**, **`--rate`**\
  Show the rate of the last interval. The last line of a copy shows the rate of the whole copy.

- **`-a`**, **`--average-rate`**\
  Show the average rate over the time of `-m`.

- **`-m`**, **`--average-rate-window SEC`**\
  Average over the last SEC seconds. The default is 30.

- **`-b`**, **`--bytes`**\
  Show how much was copied.

- **`-T`**, **`--buffer-percent`**\
  Show how full the buffer is: what has been read and still waits for the reader of the output.

- **`-A`**, **`--last-written NUM`**\
  Show the last NUM bytes written, with a period for each one that is not a printable ASCII character.

- **`-F`**, **`--format FORMAT`**\
  Show [Format](#format), with the sequences under [Format](#format) below replaced.

- **`-n`**, **`--numeric`**\
  Write a number on a line of its own at each interval, also when standard error is no terminal: the percentage. With `-t`, `-b`, or `-r`, write the seconds, the bytes, or the rate as plain numbers instead.

- **`-q`**, **`--quiet`**\
  Show nothing.

- **`-8`**, **`--bits`**\
  Count bits instead of bytes.

- **`-k`**, **`--si`**\
  Use powers of 1000 instead of 1024 for what is shown and for a SIZE in the options that follow.

- **`-l`**, **`--line-mode`**\
  Count lines instead of bytes. This also holds for `-s`, `-S`, and `-L`. The lines of files are counted first, to know the size.

- **`-0`**, **`--null`**\
  Count like `-l`, with items that end with a null byte.

- **`-s`**, **`--size SIZE`**\
  Take SIZE as the size of the whole copy. `@FILE` stands for the size of FILE.

- **`-g`**, **`--gauge`**\
  Without a known size, show the rate as a part of the highest rate so far.

- **`-W`**, **`--wait`**\
  Show nothing, and start the time, only when the first byte arrives.

- **`-D`**, **`--delay-start SEC`**\
  Show nothing for the first SEC seconds.

- **`-i`**, **`--interval SEC`**\
  Update every SEC seconds, from 0.1 to 600. The default is 1.

- **`-w`**, **`--width COLUMNS`**\
  Take the terminal to be so wide. The default is its own width, or 80.

- **`-H`**, **`--height LINES`**\
  Accepted for a terminal of so many lines, which changes nothing that this version shows.

- **`-N`**, **`--name NAME`**\
  Start the line with NAME.

- **`-u`**, **`--bar-style STYLE`**\
  Draw the bar in the style plain, block, granular, or shaded. All but plain need a terminal that shows UTF-8.

- **`-v`**, **`--stats`**\
  At the end, show the lowest, average, and highest rate of an interval and their standard deviation.

- **`-f`**, **`--force`**\
  Show the progress even when standard error is no terminal.

## Copying options

- **`-o`**, **`--output FILE`**\
  Write to FILE, which is emptied first, instead of standard output. A new FILE can be read by its owner alone. It is made before the inputs are opened, so an input of the same name is found, empty. When FILE is also an input, nothing is emptied or copied. Other versions empty it before they report that.

- **`-L`**, **`--rate-limit SIZE`**\
  Copy no more than SIZE bytes a second. Zero is no limit.

- **`-B`**, **`--buffer-size SIZE`**\
  Read up to SIZE bytes at once. Zero, and the default, is 128K.

- **`-C`**, **`--no-splice`**\
  Read and write the data instead of leaving the copy to the kernel. This version always does.

- **`-E`**, **`--skip-errors`**\
  Go on after a read error in a file or a block device with a size, and write zeros for what cannot be read. The part that is skipped grows from 1 byte to 512 while errors follow each other. Given twice, report only the first error.

- **`-Z`**, **`--error-skip-block SIZE`**\
  Skip SIZE bytes at each error with `-E`.

- **`-S`**, **`--stop-at-size`**\
  Stop when as much as the size of the copy has been written. No more than that is read from standard input, so the next command that reads it finds the rest, with `-l` and `-0` too.

- **`-Y`**, **`--sync`**\
  Flush the output to its device after each write. An error that shows up only then ends the copy, like one of the write itself. Other versions do not report it.

- **`-X`**, **`--discard`**\
  Write nothing.

- **`-U`**, **`--store-and-forward FILE`**\
  Read all of the input into FILE first, then write it out. FILE stays, and only its owner can read it when it is new. A dash stands for a scratch file that is removed. `-S` applies to what goes into FILE. As for `-o`, FILE cannot be an input too. Standard output can be one, because the input is read to its end before anything is written there: pv `-U` `-` data >> data adds the data to itself once.

- **`-d`**, **`--watchfd PID[:FD]`**\
  Copy nothing, and show how far process PID is in its open file FD, or in each file it has open, until it closes them. This can be given more than once.

- **`-P`**, **`--pidfile FILE`**\
  Keep the process ID in FILE while running. FILE cannot be an input.

- **`-h`**, **`--help`**\
  Show a summary of the options.

- **`-V`**, **`--version`**\
  Show the version.

## Format

A number after the percent sign sets the width of a bar, or how much `%A` and `%L` show.

- **`%p`**, **`%{progress}`**\
  The bar and the percentage.

- **`%{progress-amount-only}`**, **`%{progress-bar-only}`**\
  The percentage alone, and the bar alone.

- **`%{bar-plain}`**, **`%{bar-block}`**, **`%{bar-granular}`**, **`%{bar-shaded}`**\
  The bar alone, in that style.

- **`%t`**, **`%{timer}`**\
  The time.

- **`%e`**, **`%{eta}`**\
  The time that is left.

- **`%I`**, **`%{fineta}`**\
  The time of day of the end.

- **`%r`**, **`%{rate}`**\
  The rate.

- **`%a`**, **`%{average-rate}`**\
  The average rate.

- **`%b`**, **`%{bytes}`**, **`%{transferred}`**\
  What was copied.

- **`%T`**, **`%{buffer-percent}`**\
  How full the buffer is.

- **`%A`**, **`%{last-written}`**\
  The last bytes written.

- **`%L`**, **`%{previous-line}`**\
  The last whole line written, with `-l` or `-0`.

- **`%N`**, **`%{name}`**\
  The name.

- **`%{sgr:NAMES}`**\
  Set the colors and the look of what follows: black, red, green, yellow, blue, magenta, cyan, or white, the same after bg- for the background, bold, dim, italic, underscore, blink, reverse, the same after no-, a number, or reset, with commas between them.

- **`%%`**\
  A percent sign.

## Exit status

- **`0`**\
  All was copied.

- **`1`**\
  The file of `-P` could not be written.

- **`2`**\
  A file could not be opened, or the process of `-d` was not there.

- **`4`**\
  An input is also the output, or a file of `-U` or `-P`.

- **`16`**\
  A file could not be read to its end, or the output could not be written.

- **`64`**\
  The options or their values are wrong.

Several of 2, 4, and 16 are added together. A file that fails does not keep the next ones from being copied.

[Manual page](../../userland/man/pages/man1/pv.1) · [All commands](README.md)
