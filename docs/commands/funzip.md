<!-- Written by `python3 scripts/command-pages.py` from userland/man/pages/man1/funzip.1. Do not edit it by hand. -->

# funzip

Write the first member of a ZIP archive to standard output.

Compared with **UnZip 6.0**, the version in Debian 13, in 26 of its [29 test cases](../../userland/funzip/suite).

> [!NOTE]
> See [Limits](#limits) for what is missing or different.

## Examples

Read the first file of an archive while it still arrives.

```sh
curl -s https://www.example.com/data.zip | funzip | head
```

Take a file out of an archive with a password.

```sh
funzip -secret backup.zip > backup.tar
```

## Usage

```
funzip [-password] [file]
```

Read a ZIP archive or a gzip file from *file*, or from standard input, and write its first member to standard output. The rest is not looked at, so this works at the end of a pipe. A warning says that the archive has more members. The name of the member is never used.

The member can be stored, or packed with deflate or Deflate64. If it is encrypted in the traditional way, the word behind a dash in front of the file is its password. Without one, funzip asks once on the terminal. Other users can see a password on the command line in the list of processes.

The checksum and the size are behind the data, so look at the exit status before using the output. If the data themselves are damaged, funzip writes only the whole pieces of 64 KiB in front of the damage.

## Options

- **`--help`**\
  Show a summary. Like `--version`, this is an option only if it is alone, and otherwise a password.

## Limits

A member with AES, or packed with another method, is refused. Use [unzip(1)](unzip.md). A stored member needs its size in front of the data, so one that was itself written to a pipe gives an error unless it is empty.

The original accepts some damaged input that this one refuses: data that end one byte too early, and a stored member that is cut. For a stored member that was written to a pipe, the original can end with success and no output, or write without an end. This one verifies the checksum of the header in a gzip file, and reads a descriptor without a signature or with sizes of 64 bits, all of which the original refuses. It also reports a failure to write to standard output.

## Exit status

- **`0`**\
  Success.

- **`1`**\
  There is no terminal to ask for the password on, or a file could not be read or written.

- **`2`**\
  There is no such file.

- **`3`**\
  The input is no ZIP archive or gzip file, or it is cut. The password is wrong, or the method is not supported.

- **`4`**\
  The data are damaged.

- **`9`**\
  Standard output has no more room.

When the caller ignores SIGPIPE and the reader of standard output goes away, funzip ends with an error, because the reader did not get the whole member. The original ends with status 0.

## Related

[gzip(1)](gzip.md), [unzip(1)](unzip.md), [zip(1)](zip.md)

[Manual page](../../userland/man/pages/man1/funzip.1) · [All commands](README.md)
