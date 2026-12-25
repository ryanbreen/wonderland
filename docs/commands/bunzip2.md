<!-- Written by `python3 scripts/command-pages.py` from userland/man/pages/man1/bunzip2.1. Do not edit it by hand. -->

# bunzip2

Restore files from bzip2 streams.

Compared with **bzip2 1.0.8**, the version in Debian 13, in all of its [10 test cases](../../userland/bunzip2/suite).

## Examples

Restore a tar archive, and keep the compressed file.

```sh
bunzip2 -k logs.tbz2
```

Check a file without writing anything.

```sh
bunzip2 -t data.bz2
```

## Usage

```
bunzip2 [-cdfkqstzvLV1-9] [--] [FILE ...]
```

Read each file as a sequence of compressed members. Strip `.bz2` or `.bz` from its name to choose the output. Replace `.tbz2` or `.tbz` with `.tar`. If the name has another ending, warn and append `.out`.

A successful file conversion preserves the mode and timestamps, then removes the compressed input unless `-k` was given. Existing outputs are left alone unless you give `-f`. With no files, read standard input and write standard output.

## Options

- **`-z`**, **`--compress`**\
  Compress each input instead of restoring it.

- **`-f`**, **`--force`**\
  Replace an existing output after success, even if the input has other hard links. Other names for the input keep their original data. Of a symbolic link, convert the file that it leads to, write the result beside the link, and remove the link. Without `-f`, a link is refused. With `-k` too, so is a link that leads to the place of its own result: the reference loses that file. When two files would get the same name in one run, the first keeps it, and the second is an error and stays as it is, where the reference loses the first. With `-k`, the second replaces it. When decompressing, copy input with a bad signature unchanged. A damaged stream with a valid header still fails. Testing always checks the header.

- **`-d`**, **`--decompress`**\
  Select decompression, the default.

- **`-c`**, **`--stdout`**\
  Write to standard output and keep the inputs.

- **`-k`**, **`--keep`**\
  Keep the input after creating its output.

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

[bzip2(1)](bzip2.md), [bzcat(1)](bzcat.md)

[Manual page](../../userland/man/pages/man1/bunzip2.1) · [All commands](README.md)
