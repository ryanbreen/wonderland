<!-- Written by `python3 scripts/command-pages.py` from userland/man/pages/man1/unix2dos.1. Do not edit it by hand. -->

# unix2dos

Convert newlines to CRLF endings.

Compared with **dos2unix 7.5.2**, the version in Debian 13, in all of its [15 test cases](../../userland/unix2dos/suite).

## Examples

Write a copy with the line ends of Windows, and leave the original alone.

```sh
unix2dos -n report.lf report.txt
```

Show the line breaks of two files.

```sh
unix2dos -ih report.lf report.txt
```

## Usage

```
unix2dos [OPTION]... [FILE]...
unix2dos [OPTION]... -n INPUT OUTPUT ...
```

Put a carriage return before each line feed that has none. Files are changed in place. With no files, convert standard input to standard output. A byte order mark is kept.

## Options

### What is converted

- **`-ascii`**, **`-c ascii`**\
  Convert line breaks only. This is the default.

- **`-c`**, **`--convmode MODE`**\
  Take the mode by name: `ascii`, `7bit`, `iso`, or `mac`. Capital letters are the same.

- **`-c mac`**\
  Write the line breaks of the first Macintosh, which are carriage returns. A carriage return and line feed pair is left alone. Under the name `unix2mac`, the program does this without the option.

- **`-e`**, **`--add-eol`**\
  End the last line with a line break if it has none. `--no-add-eol` turns this off.

- **`-l`**, **`--newline`**\
  Write two line breaks for each one converted.

- **`-f`**, **`--force`**\
  Convert files that hold control characters too, which are skipped as binary files otherwise. Tab, form feed, and line breaks are no sign of a binary file. `-s` or `--safe` turns this off.

- **`-iso`**, **`-c iso`**\
  Convert characters between code page 437 and ISO 8859-1 as well. A character that the other set lacks becomes a period.

- **`-1252`**, **`-437`**, **`-850`**, **`-860`**, **`-863`**, **`-865`**\
  The same with that code page.

- **`-7`**, **`-c 7bit`**\
  Turn each byte from 128 on into a space.

### Unicode

A byte order mark shows that a file is UTF-8, UTF-16, or GB18030. Its characters are never taken for those of a code page. A file of UTF-16 becomes UTF-8.

- **`-b`**, **`--keep-bom`**\
  Keep a byte order mark. This is the default. A file that is read with `-ul` or `-ub` gets one if it has none.

- **`-r`**, **`--remove-bom`**\
  Remove a byte order mark, and turn off `-m`.

- **`-m`**, **`--add-bom`**\
  Start the result with a byte order mark.

- **`-u`**, **`--keep-utf16`**\
  Write UTF-16 as UTF-16, in the same byte order.

- **`-ul`**, **`--assume-utf16le`**\
  Read a file without a mark as UTF-16 with the low byte first.

- **`-ub`**, **`--assume-utf16be`**\
  Read a file without a mark as UTF-16 with the high byte first.

### Files

- **`-n`**, **`--newfile`**\
  Take the names after this in pairs, an input and the new file to write.

- **`-o`**, **`--oldfile`**\
  Convert each file in place. This is the default.

- **`-O`**, **`--to-stdout`**\
  Write to standard output, and leave the files alone.

- **`-k`**, **`--keepdate`**\
  Give the result the times of its input.

- **`-S`**, **`--skip-symlink`**\
  Leave symbolic links alone, and do not write to one with `-n`. This is the default.

- **`-F`**, **`--follow-symlink`**\
  Convert the file that a symbolic link names.

- **`-R`**, **`--replace-symlink`**\
  Replace the link by the converted file, and leave the other file alone.

- **`--allow-chown`**\
  Convert a file even when its new copy cannot have the same owner and group. `--no-allow-chown` is the default, which leaves such a file alone.

### Reports

- **`-i`**, **`--info[=FLAGS]`**\
  Convert nothing. Print a line for each file: how many line breaks of DOS, Unix, and Mac it has, its byte order mark, whether it is text or binary, and its name. The flags choose columns: `d` for DOS, `u` for Unix, `m` for Mac, `b` for the mark, `t` for text or binary, and `e` for the end of the last line. With `c` only the files that a conversion would change are printed, and with no column but their name. With `h` the columns have titles, with `p` a name is printed without its folder, and with `0` a line ends with a zero byte. Short flags follow the letter, as in `-ic`.

- **`-v`**, **`--verbose`**\
  Say how many line breaks were converted, what mark was read or written, and what encoding `-ul` or `-ub` assumes.

- **`-q`**, **`--quiet`**\
  Print no messages. A file that does not exist is then no failure.

- **`-L`**, **`--license`**\
  Print the license.

- **`-h`**, **`--help`**\
  Print the options.

- **`-V`**, **`--version`**\
  Print the version.

## Exit status

0 if every file was converted or skipped, and all of the output was taken. Otherwise it is the number of the system error of the last file that failed, such as 2 for a missing file, or 1.

## Notes

Options hold for the files after them. All arguments are checked before the first file is changed.

A converted file is written beside the old one, and takes its place when it is whole. Another hard link to the old file keeps the old text.

This differs from dos2unix 7.5.2:

- UTF-16 that ends in the middle of a character is an error, and its file stays as it was. The original drops the rest without a word. With `-u`, both keep half of a pair of surrogates.
- With `-i` nothing is written, with `-n` too. The original converts such a pair, and replaces the second file.
- With `-n` the last name without a partner is an error, and a folder or a device is no new file. The original does nothing in the first case, and leaves a temporary file in the second.
- A new file never gets the set-user-ID and set-group-ID bits of its input.
- Text that cannot be written to standard output is an error, also when nobody reads it any more. Its status is 1, and not the number of the system error.
- A file that cannot be reached, read, or converted is an error with `-q` too, and text on standard output that ends at a binary symbol is one always. The original exits with 0 for most of these.
- Bad UTF-16 on standard input ends with status 1, not 0.
- UTF-16 becomes UTF-8 in every locale. The original writes the character set of the locale, and fails where that lacks a character.
- One-letter options may be joined, as in `-kq`.
- Two carriage returns and a line feed stay as they are. The original adds a third.
- With `-863` the characters that the code page lacks become periods. The original writes the bytes that they have in other code pages.

## Related

[dos2unix(1)](dos2unix.md), [iconv(1)](iconv.md)

[Manual page](../../userland/man/pages/man1/unix2dos.1) · [All commands](README.md)
