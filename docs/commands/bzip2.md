<!-- Written by `python3 scripts/command-pages.py` from userland/man/pages/man1/bzip2.1. Do not edit it by hand. -->

# bzip2

Compress files or restore bzip2 streams.

Compared with **bzip2 1.0.8**, the version in Debian 13, in 43 of its [49 test cases](../../userland/bzip2/suite).

## Examples

Compress a file as well as possible, and keep the original.

```sh
bzip2 -9k notes
```

Check the compressed file.

```sh
bzip2 -t notes.bz2
```

Print its text.

```sh
bzip2 -dc notes.bz2
```

## Usage

```
bzip2 [-cdfkqstzvLV1-9] [--] [FILE ...]
```

By default, replace each regular file with a compressed file whose name ends in `.bz2`. With no file names, compress standard input to standard output. A named output inherits the mode and timestamps of its input, without its set-user-ID and set-group-ID bits. An existing output stops that conversion unless you give `-f`.

For decompression, strip `.bz` or `.bz2`, change `.tbz` or `.tbz2` to `.tar`, or append `.out` if no suffix matches. A file that has one of the suffixes is not compressed. Concatenated members decode in order.

## Options

- **`-z`**, **`--compress`**\
  Select compression, the default.

- **`-f`**, **`--force`**\
  Replace an existing output after success, even if the input has other hard links. Other names for the input keep their original data. Of a symbolic link, convert the file that it leads to, write the result beside the link, and remove the link. Without `-f`, a link is refused. With `-k` too, so is a link that leads to the place of its own result: the reference loses that file. When two files would get the same name in one run, the first keeps it, and the second is an error and stays as it is, where the reference loses the first. With `-k`, the second replaces it. When decompressing, copy input with a bad signature unchanged. A damaged stream with a valid header still fails. Testing always checks the header.

- **`-d`**, **`--decompress`**\
  Restore compressed input.

- **`-c`**, **`--stdout`**\
  Write to standard output and keep the inputs.

- **`-k`**, **`--keep`**\
  Keep the input after creating its output.

- **`-t`**, **`--test`**\
  Check the block and stream checksums without producing output. Do not combine with an explicit `-c`.

- **`-s`**, **`--small`**\
  Use compact row indexes while decoding. Limit compression to 200,000 bytes per block.

- **`-1 through -9`**\
  Choose the compression block limit in units of 100,000 bytes. The default is `-9`.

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

Exit 0 on success, 1 for an option or file error, and 2 for invalid compressed data. Damaged data, except with `-t`, and an error in reading or writing end the work, with a count of the files that are left. The randomized blocks of old versions of bzip2 are read too.

When a hangup, `Ctrl-C`, or a termination signal comes while a file is converted or tested, bzip2 removes the unfinished output, says so, and exits 1. With `-c`, or without a file, the signal ends the program. An output that `-f` was to replace is still there, where the reference has removed it, and a signal that was ignored when bzip2 started, as after [nohup(1)](nohup.md), stays ignored, where the reference stops.

## Related

[bunzip2(1)](bunzip2.md), [bzcat(1)](bzcat.md)

[Manual page](../../userland/man/pages/man1/bzip2.1) · [All commands](README.md)
