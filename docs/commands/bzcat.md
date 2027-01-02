<!-- Written by `python3 scripts/command-pages.py` from userland/man/pages/man1/bzcat.1. Do not edit it by hand. -->

# bzcat

Write decompressed bzip2 data to standard output.

Compared with **bzip2 1.0.8**, the version in Debian 13, in all of its [9 test cases](../../userland/bzcat/suite).

## Examples

Join the text of two compressed files.

```sh
bzcat first.bz2 second.bz2 > joined
```

Check a file without writing anything.

```sh
bzcat -t input.bz2
```

## Usage

```
bzcat [-cdfkqstzvLV1-9] [--] [FILE ...]
```

Decode bzip2 streams without changing the input files. With no arguments, read standard input. Members within a file and files on the command line are processed in order. No separator is inserted between them.

An error in a later block can occur after earlier bytes have reached standard output. Check the exit status before using the result.

## Options

- **`-z`**, **`--compress`**\
  Write compressed streams to standard output.

- **`-f`**, **`--force`**\
  When decompressing, copy input with a bad signature unchanged. A damaged stream with a valid header still fails. Testing always checks the header.

- **`-d`**, **`--decompress`**\
  Select decompression, the default.

- **`-c`**, **`--stdout`**\
  Select standard output explicitly.

- **`-k`**, **`--keep`**\
  Accepted for compatibility. Input files are kept by default.

- **`-t`**, **`--test`**\
  Check the block and stream checksums without producing output. Do not combine with an explicit `-c`.

- **`-s`**, **`--small`**\
  Use compact row indexes while decoding. Limit compression to 200,000 bytes per block.

- **`-1 through -9`**\
  Choose the compression block limit in units of 100,000 bytes. The input header supplies the limit when decoding.

- **`--fast`**, **`--best`**\
  Select level 1 or 9, respectively.

- **`--repetitive-fast`**, **`--repetitive-best`**\
  Report the obsolete hint and continue with the same sorting algorithm.

- **`-q`**, **`--quiet`**\
  Suppress optional warnings and recovery advice. Exit status is unchanged.

- **`-v`**, **`--verbose`**\
  Report each result on standard error, including the ratio when compressing. Repeat for block progress, then for more detail about checksums or encoding.

- **`-L`**, **`--license`**, **`-V`**, **`--version`**\
  Show the Wonderland version and license, then exit.

- **`-h`**, **`--help`**\
  Print a summary of the options.

## Environment

Read arguments from BZIP2, then BZIP, then the command line. Whitespace separates words in either variable. Quotes are literal. Short options take effect before long options. Within either group, the last selection of operation or level wins. Use `--` before a file name that begins with a dash.

## Exit status

Exit 0 on success, 1 for an option or file error, and 2 for invalid compressed data. The randomized blocks of old versions of bzip2 are read too.

## Related

[bzip2(1)](bzip2.md), [bunzip2(1)](bunzip2.md)

[Manual page](../../userland/man/pages/man1/bzcat.1) · [All commands](README.md)
