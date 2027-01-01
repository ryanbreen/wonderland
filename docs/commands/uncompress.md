<!-- Written by `python3 scripts/command-pages.py` from userland/man/pages/man1/uncompress.1. Do not edit it by hand. -->

# uncompress

Decode Unix compress and gzip data.

Compared with **GNU Gzip 1.13**, the version in Debian 13, in 6 of its [10 test cases](../../userland/uncompress/suite).

## Examples

Write the text of a compressed file to another file, and keep the first.

```sh
uncompress -c notes.Z > notes.txt
```

## Usage

```
uncompress [OPTION]... [FILE]...
```

Decode by default, like `gzip -d`. A file ending in .Z is expanded beside the input with the suffix removed. The Unix compress format lacks a checksum. An undetected change to a valid code can change the output.

An omitted file list or a single dash selects standard input and standard output. Decoding accepts concatenated gzip members, Unix compress streams, also after gzip members, and deflated ZIP files. Use standard input or standard output for ZIP. Of several entries only the first is read, with a warning, and a file that has them, or unknown data after the first, is not replaced. Encrypted archives, pack, and SCO compress `-H` are unsupported.

For file output, refuse an existing destination unless forced. Keep the original until conversion succeeds. Preserve ordinary access permissions, file times, and, as far as the caller may set them, the owner and group.

## Options

- **`-d`**, **`--decompress`**, **`--uncompress`**\
  Decode the input (the default).

- **`-c`**, **`--stdout`**, **`--to-stdout`**\
  Send the result to standard output and leave the input alone.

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
  Permit replacement, inputs with multiple hard links, and terminal I/O. When two files would get the same name in one run, the first keeps it, and the second stays as it is, with a warning. gzip 1.13 loses the first. When decoding to standard output, copy unrecognized data unchanged. Known formats still undergo integrity checks.

- **`-N`**, **`--name`**\
  Save the basename and time when compressing. When expanding a file, use the first gzip member's basename and nonzero modification time if present. Discard directory components and keep output beside the input.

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
  Sync file contents and the destination directory before deleting input.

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

[gzip(1)](gzip.md), [gunzip(1)](gunzip.md), [zcat(1)](zcat.md)

[Manual page](../../userland/man/pages/man1/uncompress.1) · [All commands](README.md)
