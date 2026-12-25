<!-- Written by `python3 scripts/command-pages.py` from userland/man/pages/man1/zdiff.1. Do not edit it by hand. -->

# zdiff

Show line differences between compressed files.

Compared with **GNU Gzip 1.13**, the version in Debian 13, in 32 of its [35 test cases](../../userland/zdiff/suite).

## Examples

Show what changed between two compressed files.

```sh
zdiff -u before.gz after.gz
```

## Usage

```
zdiff [OPTION]... FILE [FILE]
```

With two operands, expand each file whose name ends in `.gz`, `-gz`, .z, `-z`, .Z, `.tgz`, or `.taz` and run `diff` on the results. It reads any other file, link, or folder itself. Use a dash to read standard input, which is expanded if compressed. With one operand, strip the compression suffix to find the plain file. For example, a.z, a-gz, a-z, and a.tgz each select a. With a bare name, append `.gz` to find the compressed copy. The compressed copy comes first in the comparison. Input files are left intact.

The comparison runs on pipes. Messages from diff can name a pipe or standard input instead of the original file.

## Options

Options may follow operands. Use `--` to end option processing.

- **`-u`**, **`-L LABEL`**\
  Show a unified diff. Give `-L` twice to label both sides.

- **`-c`**, **`-e`**, **`-n`**, **`-y`**\
  Show a context diff, an ed script, an RCS diff, or two columns.

- **`-i`**, **`-b`**, **`-w`**, **`-B`**, **`-I RE`**\
  Ignore case, changed spacing, all white space, blank lines, or changes whose lines all match an expression.

- **`-q`**\
  Report whether the inputs differ without listing changes. Use `-s` to report equal inputs too.

The other options that compare two files work as [diff(1)](diff.md) describes. Those for folders, such as `-r`, compare two folders, but expand no file in them. A compressed file is never compared as a link, so `--no-dereference` is for the other files. A name that leads to no file is an error, also with `-N` or `--no-dereference`.

## Exit status

Return 0 for equal inputs, 1 for differences, or 2 for trouble.

## Related

[diff(1)](diff.md), [gzip(1)](gzip.md), [zcmp(1)](zcmp.md)

[Manual page](../../userland/man/pages/man1/zdiff.1) · [All commands](README.md)
