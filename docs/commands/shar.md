<!-- Written by `python3 scripts/command-pages.py` from userland/man/pages/man1/shar.1. Do not edit it by hand. -->

# shar

Write files as a shell script that makes them again.

Compared with **GNU Sharutils 4.15.2**, the version in Debian 13, in all of its [37 test cases](../../userland/shar/suite).

## Examples

Pack the C files here into a script that unpacks them.

```sh
shar *.c > programs.shar
```

Pack a tree into several scripts of at most 50 KiB.

```sh
find src -type f | shar -S -L 50 -o /tmp/src
```

## Usage

```
shar [option]... file...
shar -S [option]...
```

`shar` writes a shell archive to standard output: a script for sh(1) that makes each *file* again, with its contents, permissions, and modification time. A directory stands for the files below it. Empty directories are left out, and symbolic links are followed. Without *file*, the names come from standard input, one on each line.

Text goes into the archive as it is. Any other file, and any compressed file, is stored in the form that [uuencode(1)](uuencode.md) writes. A file is text when it is empty, or when it ends with a newline and has no control characters except backspace, tab, newline, and form feed, no bytes above 127, no line longer than 200 bytes, and no line that starts with "from " in any case.

Options come before the first *file*. With `-p`, those marked \* may also come between files, and hold for the files after them.

## Options

### Compression

- **`-p`**, **`--intermix-type`**\
  Let options come between files, or on lines of their own in a list of files.

- **`-C`**, **`--compactor=program *`**\
  Compress each file with `gzip`, `bzip2`, or `xz`, or, with `none`, not at all.

- **`-z`**, **`--gzip *`**\
  The same as `-C gzip`.

- **`-j`**, **`--bzip2 *`**\
  The same as `-C bzip2`.

- **`-g`**, **`--level-of-compression=n`**, **`--level-for-gzip=n *`**\
  Compress at a level from 1 to 9. The default is 9.

### Encoding

At most one of these may come before the first file.

- **`-M`**, **`--mixed-uuencode *`**\
  Uuencode the files that are not text. This is the default.

- **`-B`**, **`--uuencode *`**\
  Uuencode every file.

- **`-T`**, **`--text-files *`**\
  Store every file as text. A file with a NUL, or whose last line has no newline, cannot be stored so. It is uuencoded, with a message.

### Input and output

- **`-o`**, **`--output-prefix=name`**\
  Write to `name.01`, `name.02`, and so on. When *name* has a percent sign, it is a [printf(1)](printf.md) format with one integer, such as part%03d.

- **`-l`**, **`--whole-size-limit=n`**\
  Start another output file when the next file would make this one larger than *n* kilobytes. Files are not split, so each output file unpacks by itself, and one can be larger than the limit. A number from 8 to 1023 counts units of 1024 bytes, and one from 8192 to 4194304 counts bytes. The suffixes k, K, m, and M multiply by 1000, 1024, 1000000, and 1048576. This option requires `-o`.

- **`-L`**, **`--split-size-limit=n`**\
  The same, but split a file that does not fit, and never go over the limit. The output files must be unpacked in order, and in the same directory, where the pieces wait in a directory that the script makes. A script that is run too early says which one comes first. With `-T`, a file with a line too long for one output file is uuencoded, with a message. A file that cannot be made to fit is an error, and no archive is written.

- **`-I`**, **`--input-file-list=file`**\
  Read the names of the files from *file*, or from standard input when it is `-`. No file may be named on the command line.

- **`-S`**, **`--stdin-file-list`**\
  The same as `-I -`.

- **`-f`**, **`--basename`**\
  Store each *file* under the last part of its name. The names below a directory stay.

- **`-q`**, **`--quiet`**, **`--silent`**\
  Do not name each file on standard error.

### Headers

- **`-n`**, **`--archive-name=name`**\
  Name the archive in its comments.

- **`-a`**, **`--net-headers`**\
  Start with the lines Submitted-by: and Archive-name:, and an empty line. The name is followed by /part01, or by 01 when it has a slash. This option requires `-n`.

- **`-s`**, **`--submitter=address`**\
  The address for `-a`. The default is the user and the host.

- **`-c`**, **`--cut-mark`**\
  Start with a line that says to cut there.

### The script

- **`-V`**, **`--vanilla-operation`**\
  Write a script that needs only `echo`, `test`, `sed`, and `mkdir`. It does not restore permissions or times, and does not check what it wrote. Files are stored as text, whatever `-B` or `-M` says. A file with a NUL, or whose last line has no newline, is an error, and no archive is written. With `-L`, the script cannot remove the directory where the pieces of a file waited, so it names the directory instead. This option cannot be used with compression, `-p`, or `-X`.

- **`-P`**, **`--no-piping`**\
  Use temporary files between commands in place of pipes. They are in a directory that the script makes for them and removes.

- **`-x`**, **`--no-check-existing`**\
  Overwrite files that exist. Otherwise the script keeps them and says so.

- **`-X`**, **`--query-user`**\
  Ask on `/dev/tty` before a file is overwritten. Without a terminal, it is kept.

- **`-F`**, **`--force-prefix`**\
  Put an X, which the script removes, before every line. Otherwise only the lines that mail or [unshar(1)](unshar.md) could change or misread have it.

- **`-d`**, **`--here-delimiter=word`**\
  End each file in the script with *word*. The default is `SHAR_EOF`. Underscores are added when a line of the file is the same.

- **`-m`**, **`--no-timestamp`**\
  Do not restore modification times.

- **`--no-character-count`**\
  Do not check the size of each file.

- **`-D`**, **`--no-md5-digest`**\
  Do not check the MD5 digest of each file. The check is also left out where there is no [md5sum(1)](md5sum.md).

- **`-Q`**, **`--quiet-unshar`**\
  Write a script that reports only errors and the files it kept.

- **`-t`**, **`--translate`**, **`--no-i18n`**\
  Accepted. The script's messages are always in English.

### Information

- **`--print-text-domain-dir`**\
  Print the directory of message catalogs.

- **`-h`**, **`--help`**\
  Show usage.

- **`-v`**, **`--version`**\
  Show the version.

## Exit status

- **`0`**\
  The archive was written. A *file* that does not exist is reported, and left out, with this status too.

- **`1`**\
  An option is wrong.

- **`3`**\
  A directory could not be read.

- **`4`**\
  A *file* is not a regular file, could not be read, or cannot be stored as the options ask, or the output could not be written.

- **`64`**\
  There are no input files, or the names of the files or of the output are wrong.

## Notes

An archive runs any command that is in it. Read one from a stranger before running it.

The directory for a script's own files is named `shar_`, a number, and part of an MD5 digest, with the suffix `.tmp`. When something has that name already, the script leaves it alone and fails. Remove it if it is from a script that was interrupted.

The archives differ from those of GNU `shar`, and either's `unshar` unpacks both. The compress(1) options, and the options that save and load settings, are not provided.

## Related

[unshar(1)](unshar.md), sh(1), [tar(1)](tar.md), [uudecode(1)](uudecode.md), [uuencode(1)](uuencode.md)

[Manual page](../../userland/man/pages/man1/shar.1) · [All commands](README.md)
