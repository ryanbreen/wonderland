<!-- Written by `python3 scripts/command-pages.py` from userland/man/pages/man1/gzip.1. Do not edit it by hand. -->

# gzip

Compress files or expand compressed data.

Compared with **GNU Gzip 1.13**, the version in Debian 13, in 79 of its [91 test cases](../../userland/gzip/suite).

## Examples

Compress a file and keep the original, without its name and time in the result.

```sh
gzip -kn report
```

## Usage

```
gzip [OPTION]... [FILE]...
```

Compress each named file to a sibling with `.gz` appended. If that name is too long, write `.tgz` in place of `.tar`, or shorten the parts between the dots, and show the new name. Save the original basename and modification time in the stream. With several inputs and `-c` write a sequence of independent gzip members. The default level is 6.

An omitted file list or a single dash selects standard input and standard output. Decoding accepts concatenated gzip members, Unix compress streams, also after gzip members, and deflated ZIP files. Use standard input or standard output for ZIP. Of several entries only the first is read, with a warning, and a file that has them, or unknown data after the first, is not replaced. Encrypted archives, pack, and SCO compress `-H` are unsupported.

For file output, refuse an existing destination unless forced. When standard input is a terminal, ask first, and replace it if the answer begins with y. Keep the original until conversion succeeds. An error, or a signal such as that of Control-C, removes what was written so far, but not a file that another program has put in its place. Damaged data or a failed output also ends the work, and the files after it stay as they are. After a wrong checksum, `-t` and `-l` go on with the next file, and after a wrong checksum of the header, every mode does. A .Z file that ends inside a code is damaged, which gzip 1.13 does not notice. Preserve ordinary access permissions, file times, and, as far as the caller may set them, the owner and group.

## Options

- **`-d`**, **`--decompress`**, **`--uncompress`**\
  Decode the input.

- **`-c`**, **`--stdout`**, **`--to-stdout`**\
  Send the result to standard output and leave the input alone. Compressed data goes to a terminal only with this option and a named file, or with `-f`.

- **`-k`**, **`--keep`**\
  Retain input files when writing to disk.

- **`-r`**, **`--recursive`**\
  Process directory contents, including subdirectories. A file that has the suffix already, or none when decoding, testing, or listing, is passed over without a message, unless `-v` is given. A symbolic link is an error. With `-f`, follow symbolic links to files. Never descend through directory links.

- **`-l`**, **`--list`**\
  Show sizes, savings, and output names. For a sequence of gzip members, the expanded size describes the last member. With several operands, a line with the totals follows, unless all of the files are empty. As in gzip 1.13, a file with other bytes after its last member, zeros too, has no line, and does not count in the totals.

- **`-t`**, **`--test`**\
  Decode without writing the contents. Check stored checksums where present.

- **`-n`**, **`--no-name`**\
  Omit the name and time when compressing. Ignore both when decoding. A name that is too long for the suffix is stored all the same.

- **`-m`**, **`-M`**\
  Omit or ignore only the time, or save and restore only the time. The last of `-n`, `-N`, `-m`, and `-M` decides.

- **`-b N`**, **`--bits=N`**\
  Accept a number and ignore it. It once set the size of the codes of .Z files.

- **`-1`**, **`--fast ... -9`**, **`--best`**\
  Choose a search effort from 1 through 9. Higher levels search further for matches.

- **`-f`**, **`--force`**\
  Permit replacement, inputs with multiple hard links, and terminal I/O. When two files would get the same name in one run, the first keeps it, and the second stays as it is, with a warning. gzip 1.13 loses the first. With `-k`, no file is lost, and the second replaces it. When decoding to standard output, copy unrecognized data unchanged. Known formats still undergo integrity checks.

- **`-N`**, **`--name`**\
  Save the basename and time when compressing. A time that the format cannot hold, up to 1970 or after 2106, gives a warning. When expanding a file, use the first gzip member's basename and nonzero modification time if present. Discard directory components and keep output beside the input.

- **`-S SUF`**, **`--suffix=SUF`**\
  Append SUF when compressing. Recognize it in addition to the usual endings when expanding files. The longest one that fits goes: with `-S` z, data.gz becomes data, and `-f` replaces a file of that name. Use 1 to 30 bytes without a slash.

- **`-q`**, **`--quiet`**, **`--silent`**\
  Suppress optional warnings, list headings, and totals. Exit status still reflects warnings, except the one for a file with no known suffix. An existing destination is still reported.

- **`-v`**, **`--verbose`**\
  Report file conversions or successful integrity checks on standard error. Zero bytes after the last member, such as those of a tape, then give a warning and exit status 2. Without `-v` they are passed over. Other bytes there always give the warning. With `-dcf`, or zcat `-f`, all of these bytes are copied to the output after the data, zeros too, as zgrep and zdiff do. With `-l`, include the method, checksum, and timestamp.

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

[gunzip(1)](gunzip.md), [zcat(1)](zcat.md), [uncompress(1)](uncompress.md)

[Manual page](../../userland/man/pages/man1/gzip.1) · [All commands](README.md)
