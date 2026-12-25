<!-- Written by `python3 scripts/command-pages.py` from userland/man/pages/man1/uudecode.1. Do not edit it by hand. -->

# uudecode

Recover an attachment from printable mail text.

Compared with **GNU Sharutils 4.15.2**, the version in Debian 13, in 10 of its [16 test cases](../../userland/uudecode/suite).

> [!NOTE]
> See [Limits](#limits) for what is missing or different.

## Examples

Restore a file from a mail, under a name of your own.

```sh
uudecode -o - report.mail > report.pdf
```

## Usage

```
uudecode [-c] [-o OUTPUT] [FILE]...
```

Scan each file for the first attachment. Read standard input if no file is named. The header selects traditional or base64 data and may itself carry a base64 file name. The names `-` and `/dev/stdout` select standard output.

## Options

- **`-o OUTPUT`**, **`--output-file=OUTPUT`**\
  Choose the destination for a single input, overriding the embedded name. Directory links are followed. Devices and pipes receive the data directly and retain their permissions.

- **`-c`**, **`--ignore-chmod`**\
  Keep the file after a permission change fails and print a warning. Setting `POSIXLY_CORRECT` also selects this behavior.

- **`-h`**, **`--help`**\
  Print usage.

- **`-v`**, **`--version`**\
  Print the release.

## Limits

An embedded path must be relative and cannot contain a parent component. Directories must exist. Embedded names cannot use links or special files. A regular file is replaced after the trailer is checked. This requires write access to the containing directory. Only the nine access bits are restored. The header is limited to 8192 bytes including the newline. Preamble text and base64 data are processed in chunks without a line limit.

## Exit status

An option error returns 1. For multiple inputs the result combines bits 2 for invalid data, 4 for input errors, and 8 for output errors.

## Related

[uuencode(1)](uuencode.md), [base64(1)](base64.md)

[Manual page](../../userland/man/pages/man1/uudecode.1) · [All commands](README.md)
