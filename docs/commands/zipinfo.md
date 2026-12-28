<!-- Written by `python3 scripts/command-pages.py` from userland/man/pages/man1/zipinfo.1. Do not edit it by hand. -->

# zipinfo

List names and attributes in a ZIP archive.

Compared with **UnZip 6.0**, the version in Debian 13, in 58 of its [61 test cases](../../userland/zipinfo/suite).

> [!NOTE]
> See [Limits](#limits) for what is missing or different.

**On this page:** [Examples](#examples) · [Usage](#usage) · [Options](#options) · [Limits](#limits) · [Environment](#environment) · [Exit status](#exit-status) · [Related](#related)

## Examples

List what is in an archive, with details.

```sh
zipinfo docs.zip
```

Print only the names of the text files.

```sh
zipinfo -1 docs.zip '*.txt'
```

Print only the heading and the totals.

```sh
zipinfo -ht docs.zip
```

## Usage

```
zipinfo [-12smlvhtzCMTUW] archive [pattern...] [-x pattern...]
unzip -Z [-12smlvhtzCMTUW] archive [pattern...]
```

List members in the order of the archive's directory. The archive is found as in [unzip(1)](unzip.md): `.zip` is added to a name that does not exist, and a pattern stands for all archives that it matches. Quote patterns so the shell leaves them intact. Those behind `-x` leave members out.

A line has the permissions, the version and the system of the program that made the member, its size, two letters, the method, the date, and the name. The first letter is `t` for text or `b` for binary, and uppercase if the member is encrypted. The second one is `l` for a local header without sizes, `x` for extra fields, `X` for both, and a dash for neither. The permissions look as they do on the system that the member comes from.

## Options

- **`-1`**\
  Print names only.

- **`-2`**\
  Print names, and also what `-h`, `-t`, and `-z` ask for.

- **`-s`**\
  Print a line as above. This is the default, with the header and the totals if there are no patterns.

- **`-m`**\
  Add how much smaller the data are, in percent.

- **`-l`**\
  Add the compressed size.

- **`-v`**\
  Describe the end of the archive, and every field and extra field of each member, one on a line. For an extra field of a kind that it does not know, zipinfo shows the first bytes. A pattern chooses the members, and leaves the end of the archive in.

- **`-h`**\
  Show the archive's name, size, and number of members. Alone, it leaves out the members.

- **`-t`**\
  Show how many members there are, their sizes, and the ratio. Alone, it leaves out the members.

- **`-z`**\
  Include the archive's comment.

- **`-M`**\
  Show a screenful at a time, if standard output is a terminal. At the prompt, Enter shows one more line, Space another screenful, and q ends zipinfo. If nobody can answer, the rest comes at once.

- **`-T`**\
  Write dates as digits that can be sorted, with seconds.

- **`-C`**\
  Ignore case in patterns, for ASCII letters.

- **`-W`**\
  Let \* and ? in patterns match no slash. Two stars do.

- **`-U`**, **`-UU`**\
  Show characters outside ASCII as #U and hexadecimal digits, or ignore the names that an archive has in Unicode beside the others.

- **`-x pattern ...`**\
  Leave out what these patterns match. This goes behind the archive.

A dash in front of a letter turns the option off, as in `-s-t`.

## Limits

The options `-O` and `-I`, which name a character set in some versions of zipinfo, are refused. Debian's does not have them. Names are shown as [unzip(1)](unzip.md) makes them. The permissions of members from Theos look like those of Unix, and with `-v` they are hexadecimal digits.

With `-v`, the extra fields of VMS, of AOS/VS, and of Fred Kantor's MD5 sums are shown as bytes. A system without a name is unknown, with its number, where the original writes (null).

Of an archive in several parts, only the last one is looked at. It has the whole directory, unless that starts in another part.

An archive on standard input may have up to 256 MiB.

Behind the archive, `-d` and a directory bring a warning, as in the original. They are for [unzip(1)](unzip.md). Behind a pattern or `-x`, they also end the command line: zipinfo ignores what follows.

## Environment

- **`ZIPINFO`**, **`ZIPINFOOPT`**\
  Options that go before the ones on the command line. The second counts if the first is not set or empty. Quotes hold words together.

## Exit status

- **`0`**\
  Success.

- **`1`**\
  There were warnings, or the archive has no members.

- **`2`**, **`3`**\
  The archive is damaged.

- **`9`**\
  There is no such archive, or it is none.

- **`10`**\
  The command line can not be used.

- **`11`**\
  No member matches, or the archive is not the last part of one in several parts.

- **`50`**\
  Standard output has no room, such as on a full disk. The original says nothing, and ends with status 0.

## Related

[unzip(1)](unzip.md), [zip(1)](zip.md)

[Manual page](../../userland/man/pages/man1/zipinfo.1) · [All commands](README.md)
