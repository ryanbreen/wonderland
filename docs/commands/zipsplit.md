<!-- Written by `python3 scripts/command-pages.py` from userland/man/pages/man1/zipsplit.1. Do not edit it by hand. -->

# zipsplit

Partition a ZIP archive into independent archives.

Compared with **Zip 3.0**, the version in Debian 13, in all of its [10 test cases](../../userland/zipsplit/suite).

> [!NOTE]
> See [Limits](#limits) for what is missing or different.

## Usage

```
zipsplit [ -tipqs ] [ -n bytes ] [ -r bytes ] [ -b directory ] archive
```

Assign whole entries to numbered ZIP files. Each part has its own directory. The name of a part is the start of the archive's name, up to a dot, and a number, with eight characters in all. If a digit is cut off there, the character before the number becomes an underscore, or a dash if it was one: the first part of reports2.zip is `report_1.zip`.

A part takes the place of an older file of its name. If the name is a link, the file that it leads to stays. When one of the names leads to the archive itself, to something that is no file, or to a file that may not be written to, zipsplit ends with status 15 before it writes the first part. Info-ZIP's zipsplit writes over the archive.

The entries stay in their order, unless putting the larger ones first saves a part. The operation fails with status 6 if a single member cannot fit with its headers.

## Options

- **`-n bytes`**\
  Limit each part to this many bytes, headers included. The default is 36000 bytes.

- **`-b directory`**\
  Create parts under this existing directory.

- **`-i`**\
  Also write zipsplit.idx, a list of the entries with the number of the part that has each, and leave room for it next to the first part. An older file of that name is replaced. If the name is a link, the file that it leads to stays, where Info-ZIP's zipsplit writes over that.

- **`-p`**\
  Ask for the next disk before each part, and go on after a line on standard input. At the end of the input nobody can answer, and all other parts are written at once, as Info-ZIP's zipsplit does.

- **`-q`**\
  Accepted. It changes nothing in Info-ZIP's zipsplit either.

- **`-r bytes`**\
  Leave this many bytes free next to the first part, which stays empty if no entry fits with them.

- **`-s`**\
  Keep the order of the entries, even if that takes more parts.

- **`-t`**\
  Report the number of parts without writing them.

## Limits

A program before the archive, as in one that extracts itself, is left out of the parts. Encrypted entries keep the 16 or 24 bytes that stand behind their data, and they count too. Info-ZIP's zipsplit 3.0 does not count them, and its parts can be larger than `-n` allows. If the archive cannot be opened, zipsplit names it with the reason and returns 1. Info-ZIP's zipsplit 3.0 says that it was interrupted, and returns 9. A number for `-n` or `-r` that is not one is refused, and room of `-n` bytes or more leaves the first part empty. Info-ZIP's zipsplit 3.0 takes the digits in front of a letter, and with such room makes parts of any size. The options `-v` and `-L`, which show the version and the license of Info-ZIP's, are refused.

## Related

[zip(1)](zip.md), [zipinfo(1)](zipinfo.md)

[Manual page](../../userland/man/pages/man1/zipsplit.1) · [All commands](README.md)
