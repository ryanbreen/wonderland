<!-- Written by `python3 scripts/command-pages.py` from userland/man/pages/man1/setfattr.1. Do not edit it by hand. -->

# setfattr

Write, restore, or remove extended attributes.

Compared with **attr 2.5.2**, the version in Debian 13, in all of its [4 test cases](../../userland/setfattr/suite).

## Examples

Store the three bytes 65, 0, and 66 in an attribute.

```sh
setfattr -n user.tag -v 0x410042 report
```

## Usage

```
setfattr [-h] -n NAME [-v VALUE] PATH...
setfattr [-h] -x NAME PATH...
setfattr [-hP] --restore=FILE
```

Supply the namespace as part of each name. Changes affect file metadata, leaving the file contents intact.

## Options

- **`-n`**, **`--name NAME`**\
  Create or replace an attribute. Omitting its value stores zero bytes.

- **`-v`**, **`--value VALUE`**\
  Supply text, hexadecimal byte pairs after 0x, or Base64 data after 0s. Double quotes delimit literal text. A backslash quotes another backslash or a double quote, and three octal digits after a backslash specify a byte.

- **`--raw`**\
  Store the value exactly as passed, including any quotes or encoding prefix.

- **`-x`**, **`--remove NAME`**\
  Delete the named attribute.

- **`-h`**, **`--no-dereference`**\
  Apply changes to the symbolic link itself.

- **`--restore FILE`**\
  Apply records from a getfattr dump. A dash reads standard input. The file headers determine which paths will be changed, so use only trusted dumps.

- **`-P`**, **`--physical`**\
  Refuse to traverse symbolic links in restore paths.

- **`--help`**, **`--version`**\
  Display usage or release information and exit.

## Related

[getfattr(1)](getfattr.md), [attr(1)](attr.md)

[Manual page](../../userland/man/pages/man1/setfattr.1) · [All commands](README.md)
