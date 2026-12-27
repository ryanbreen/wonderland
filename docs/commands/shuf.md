<!-- Written by `python3 scripts/command-pages.py` from userland/man/pages/man1/shuf.1. Do not edit it by hand. -->

# shuf

Sample records in random order.

Compared with **GNU Coreutils 9.7**, the version in Debian 13, in all of its [23 test cases](../../userland/shuf/suite).

> [!NOTE]
> See [Limits](#limits) for what is missing or different.

## Examples

Draw three numbers from 1 to 20.

```sh
shuf -i 1-20 -n 3
```

Put the lines of a file in random order.

```sh
shuf -o names.txt names.txt
```

## Usage

```
shuf [OPTION]... [FILE]
```

Draw without replacement from a file or standard input. With no count limit print a permutation of the input.

## Options

- **`-e`**, **`-i LO-HI`**\
  Draw from the argument list or from the inclusive integer range.

- **`-n N`**, **`-r`**\
  Stop after N draws or return each selection to the pool. With `-r` use a limit for finite output.

- **`-z`**, **`--random-source=FILE`**\
  Use NUL records, or read randomness from a file.

- **`-o FILE`**\
  Write to FILE, which can be the file that the records come from.

## Limits

With `-r` and `-n`, an input of more than 8 MiB does not have to fit in memory, as it has to for the original: only as many records as are drawn are kept. A file is read twice for that, and it is an error when it gets shorter meanwhile. From a pipe, which can be read only once, the same file of `--random-source` gives another choice than that of the original.

When the file of `-o` is the input too, the whole result goes to a file in the temporary directory first, which TMPDIR names, and stays there until the last byte is in the file of `-o`. Without room for that, shuf fails and the file stays as it was. A signal such as that of `Ctrl-C` waits until all is written. After an error, the temporary file is kept, and shuf names it. The original writes over the file at once, and a signal then loses records. With `-r` and no `-n`, such a file would be lost under output without an end, so shuf refuses that.

## Related

[sort(1)](sort.md), [seq(1)](seq.md)

[Manual page](../../userland/man/pages/man1/shuf.1) · [All commands](README.md)
