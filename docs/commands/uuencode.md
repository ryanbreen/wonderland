<!-- Written by `python3 scripts/command-pages.py` from userland/man/pages/man1/uuencode.1. Do not edit it by hand. -->

# uuencode

Wrap a binary file in printable mail text.

Compared with **GNU Sharutils 4.15.2**, the version in Debian 13, in all of its [7 test cases](../../userland/uuencode/suite).

## Examples

Make a file fit into a mail, in Base64.

```sh
uuencode -m report.pdf report.pdf > report.mail
```

## Usage

```
uuencode [-em] [FILE] NAME
```

Read FILE or standard input. Write a header with an octal mode and the suggested output NAME, followed by the encoded data and a trailer. The traditional format carries up to 45 input bytes per line. For standard input the mode starts with read and write permission for each class and excludes bits in the creation mask.

## Options

- **`-m`**, **`--base64`**\
  Use the MIME alphabet and end with a line of four equals signs.

- **`-e`**, **`--encode-file-name`**\
  Use base64 for NAME independently of how the data is encoded. Select this when NAME contains a line break.

- **`-h`**, **`--help`**\
  Print usage.

- **`-v`**, **`--version`**\
  Print the release.

## Related

[uudecode(1)](uudecode.md), [base64(1)](base64.md)

[Manual page](../../userland/man/pages/man1/uuencode.1) · [All commands](README.md)
