<!-- Written by `python3 scripts/command-pages.py` from userland/man/pages/man1/zipnote.1. Do not edit it by hand. -->

# zipnote

Read or change ZIP comments and member names.

Compared with **Zip 3.0**, the version in Debian 13, in all of its [4 test cases](../../userland/zipnote/suite).

> [!NOTE]
> See [Limits](#limits) for what is missing or different.

## Examples

Write the comments of an archive to a file, change them there, and put them back.

```sh
zipnote photos.zip > notes
vi notes
zipnote -w photos.zip < notes
```

## Usage

```
zipnote [ -wq ] [ -b directory ] archive
```

Print a text form with an @ line for each member and a final section for the archive comment. Keep the marker lines when editing. To rename a member, put @= followed by the new name on a line directly after its name. Escape literal @ and backslash characters in comments with a backslash.

## Options

- **`-w`**\
  Read the edited form on standard input. A note ends at the next line that starts with @, or at the end. Rebuild the directory while copying the compressed member data.

- **`-b directory`**\
  Taken for Info-ZIP's zipnote, which makes its temporary file there. This one needs none that can fill another file system: the new archive is made next to the old one.

- **`-q`**\
  Accepted. It changes nothing in Info-ZIP's zipnote either.

## Limits

If the archive cannot be opened, zipnote names it with the reason and returns 1. Info-ZIP's zipnote 3.0 says that it was interrupted, and returns 9. A member cannot get an empty name, and the archive stays as it was. Info-ZIP's writes an archive that it cannot read. The options `-v` and `-L`, which show the version and the license of Info-ZIP's, are refused.

## Related

[zip(1)](zip.md), [zipinfo(1)](zipinfo.md)

[Manual page](../../userland/man/pages/man1/zipnote.1) · [All commands](README.md)
