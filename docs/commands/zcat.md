<!-- Written by `python3 scripts/command-pages.py` from userland/man/pages/man1/zcat.1. Do not edit it by hand. -->

# zcat

Write decompressed files to standard output.

Compared with **GNU Gzip 1.13**, the version in Debian 13, in all of its [6 test cases](../../userland/zcat/suite).

## Examples

Join the text of two compressed files.

```sh
zcat part1.gz part2.Z > combined
```

## Usage

```
zcat [OPTION]... [FILE]...
```

Read the named streams in order and send the expanded bytes to standard output, like `gzip -dc`. A suffix is optional. Files remain in place. Damaged data ends the work, and leaves a valid prefix on standard output.

An omitted file list or a single dash selects standard input and standard output. Decoding accepts concatenated gzip members, Unix compress streams, also after gzip members, and deflated ZIP files. Use standard input or standard output for ZIP. Of several entries only the first is read, with a warning, and a file that has them, or unknown data after the first, is not replaced. Encrypted archives, pack, and SCO compress `-H` are unsupported.

## Options

- **`-d`**, **`--decompress`**, **`--uncompress`**\
  Decode the input (the default).

- **`-c`**, **`--stdout`**, **`--to-stdout`**\
  Send the result to standard output and leave the input alone (the default).

- **`-k`**, **`--keep`**\
  Retain input files when writing to disk.

- **`-r`**, **`--recursive`**\
  Process directory contents, including subdirectories. With `-f`, follow symbolic links to files. Never descend through directory links.

- **`-l`**, **`--list`**\
  Show sizes, savings, and output names. For a sequence of gzip members, the expanded size describes the last member. As in gzip 1.13, a file with other bytes after its last member, zeros too, has no line, and does not count in the totals.

- **`-t`**, **`--test`**\
  Decode without writing the contents. Check stored checksums where present.

- **`-n`**, **`--no-name`**\
  Omit the name and time when compressing. Ignore both when decoding.

- **`-m`**, **`-M`**\
  Omit or ignore only the time, or save and restore only the time. The last of `-n`, `-N`, `-m`, and `-M` decides.

- **`-b N`**, **`--bits=N`**\
  Accept a number and ignore it. It once set the size of the codes of .Z files.

- **`-1`**, **`--fast ... -9`**, **`--best`**\
  Select compression effort. This has no effect when decoding.

- **`-f`**, **`--force`**\
  Copy unrecognized input to standard output unchanged. Permit terminal input. Known formats still undergo integrity checks.

- **`-N`**, **`--name`**\
  Use the first gzip member's basename and time, if present, for listings.

- **`-S SUF`**, **`--suffix=SUF`**\
  Append SUF when compressing. Recognize it in addition to the usual endings when expanding files. Use 1 to 30 bytes without a slash.

- **`-q`**, **`--quiet`**, **`--silent`**\
  Suppress optional warnings, list headings, and totals. Exit status still reflects warnings. An existing destination is still reported.

- **`-v`**, **`--verbose`**\
  Report file conversions or successful integrity checks on standard error. Zero bytes after the last member, such as those of a tape, then give a warning and exit status 2. Without `-v` they are passed over. Other bytes there always give the warning. With `-l`, include the method, checksum, and timestamp.

- **`-a`**, **`--ascii`**\
  Warn unless quiet. Leave line endings unchanged.

- **`--rsyncable`**\
  Choose byte-aligned restart points from the input during compression. A local edit can then leave later compressed blocks unchanged.

- **`--synchronous`**\
  Applies to file replacement. Standard output stays a stream.

- **`-h`**, **`-H`**, **`--help`**\
  Show a command summary.

- **`-L`**, **`--license`**\
  Show licensing information for the Wonderland implementation.

- **`-V`**, **`--version`**\
  Print the Wonderland command version.

## Environment

`GZIP` supplies whitespace-separated defaults before command-line options. Use compression levels, `-n`, `-N`, `-q`, `-v`, or `--rsyncable`. Other options and file operands cause an error. This variable is deprecated and normally produces a warning.

## Exit status

Return 0 on success, 1 on error, or 2 for a warning.

## Related

[gzip(1)](gzip.md), [gunzip(1)](gunzip.md), [uncompress(1)](uncompress.md)

[Manual page](../../userland/man/pages/man1/zcat.1) · [All commands](README.md)
