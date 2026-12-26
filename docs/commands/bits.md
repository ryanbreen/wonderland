<!-- Written by `python3 scripts/command-pages.py` from userland/man/pages/man1/bits.1. Do not edit it by hand. -->

# bits

Combine bit lists and masks.

Compared with **util-linux 2.41.5**, the version in Debian 13, in 7 of its [8 test cases](../../userland/bits/suite).

> [!NOTE]
> See [Limits](#limits) for what is missing or different.

## Examples

The processors of a mask, without the first:

```
    bits -l 0xff '~0'
```

## Usage

```
bits [option ...] [set ...]
```

Combine sets of bits, such as the processors of an affinity mask, and print the result.

A set is a list of numbers and ranges with commas between them, such as 1,4-7. A range can have a step: 10-20:2 is every second bit from 10. A set can also be a hexadecimal mask, which starts with 0x or with a comma, as in 0xeec2 and ,ff,00000000.

Each set adds its bits to the result, also with | before it. With & before a set, only the bits stay that both have. With ^, the bits of the set change, and with \~ they go. Quote these characters for the shell.

Without a set, read one from each line of standard input.

## Options

- **`-m`**, **`--mask`**\
  Print a hexadecimal mask. This is the default.

- **`-g`**, **`--grouped-mask`**\
  Print a hexadecimal mask in groups of 32 bits, with commas between them.

- **`-b`**, **`--binary`**\
  Print a binary mask.

- **`-l`**, **`--list`**\
  Print a list. Nothing is printed for no bits.

- **`-w n`**, **`--width=n`**\
  Leave out the bits from *n* up. The default is 8192, and the most is 131072.

- **`-h`**, **`--help`**\
  Print a summary.

- **`-V`**, **`--version`**\
  Print the version.

Of two forms, the last one counts.

## Limits

A set that is not wholly a list or a mask is an error. The reference takes what stands before the mistake, and leaves out the rest without a word: of "1 2" on a line it reads only the 1, and of ff or the backward range 10-1 nothing.

Blanks before and after a set have no meaning here. The reference reads nothing of a set with a blank before it, such as "  3" on a line.

A number too large for any width is left out; the reference takes 4294967296 for 0. A width of 0 is refused, where the reference does not end.

## Related

[taskset(1)](taskset.md)

[Manual page](../../userland/man/pages/man1/bits.1) · [All commands](README.md)
