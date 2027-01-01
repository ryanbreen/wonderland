<!-- Written by `python3 scripts/command-pages.py` from userland/man/pages/man1/hexdump.1. Do not edit it by hand. -->

# hexdump

Inspect input as bytes or formatted words.

Compared with **util-linux 2.41.5**, the version in Debian 13, in all of its [34 test cases](../../userland/hexdump/suite).

## Examples

Show the first 64 bytes as hexadecimal numbers and as text.

```sh
hexdump -C -n 64 data
```

## Usage

```
hexdump [OPTION]... [FILE]...
```

Read files in sequence or use standard input. Each row begins at an offset in the input. Use hd for the combined hex and text layout.

## Options

- **`-b`**, **`-X`**, **`-c`**, **`-C`**\
  Print individual bytes in octal, hex, or character notation. `-C` pairs hexadecimal bytes with a text column.

- **`-d`**, **`-o`**, **`-x`**\
  Interpret two-byte words as decimal, octal, or hexadecimal.

- **`-s N`**, **`-n N`**, **`-v`**\
  Skip initial bytes, limit the bytes read, or keep repeated rows instead of collapsing them. N can have a unit: K or KiB is 1024 bytes, KB is 1000, and so on through M, G, T, P, and E. 0x begins a hexadecimal number, and 0 an octal one.

- **`-e FORMAT`**, **`-f FILE`**\
  Give a format directly, or load formats from a file, one on each line that is not empty and does not begin with #.

- **`-L[[=]WHEN]`**, **`--color[=WHEN]`**\
  Color the fields whose format names a color: always, never, or, by default, auto, which does so on a terminal with colors if `NO_COLOR` is not set.

## Formats

A format is a list of units: \[ROUNDS]\[/BYTES] "TEXT". A unit is shown ROUNDS times, or, if it is the last one and has no number, as often as the longest format has room for. BYTES is the size of its value. Text without a value takes no bytes, but BYTES makes the block longer by as many.

- **`%d`**, **`%i`**, **`%o`**, **`%u`**, **`%x`**, **`%X`**\
  An integer of 1, 2, 4, or 8 bytes. The default is 4.

- **`%e`**, **`%E`**, **`%f`**, **`%g`**, **`%G`**\
  A floating value of 4 or 8 bytes. The default is 8.

- **`%c`**, **`%_c`**, **`%_p`**, **`%_u`**\
  A byte as it is, with an escape or in octal if it does not print, with a dot for it, or with its ASCII name or in hex.

- **`%s`**\
  Text of BYTES bytes, or as many as the precision says, up to a zero byte.

- **`%_ad`**, **`%_ao`**, **`%_ax`**, **`%_Ad`**, **`%_Ao`**, **`%_Ax`**\
  The offset of the next value in decimal, octal, or hex. With A, the offset of the end, once, after the data. The last unit with one is shown, and what follows it in a format is not.

- **`_L[COLOR[:VALUE][@FIRST[-LAST]],...]`**\
  Right after a conversion: color it if the byte or the number is VALUE, which is text of the same length, or a number that begins with 0, and if its offset is in the range. An exclamation mark in front asks for any other value. The first rule that fits counts. The colors are black, red, green, brown, blue, magenta, cyan, gray, and lightgray, darkgray, lightred, lightgreen, yellow, lightblue, lightmagenta, lightcyan, and white, and bold, halfbright, blink, reverse, and reset. A name that is not one of them turns the rules of the unit off.

## Notes

The original stops at a skip on a pipe with "Illegal seek". Here the bytes are read and dropped. A dash is standard input, %% is a percent sign, a folder is an error in the exit status, and a precision or BYTES limits every round of %s, where the original shows the rest of the block. A conversion that there is not is an error where its format is read, before any mistake in a later option. A color with a range that begins inside of a unit fits the units after it.

## Related

[hd(1)](hd.md), [od(1)](od.md), [xxd(1)](xxd.md)

[Manual page](../../userland/man/pages/man1/hexdump.1) · [All commands](README.md)
