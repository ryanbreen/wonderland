<!-- Written by `python3 scripts/command-pages.py` from userland/man/pages/man1/getfattr.1. Do not edit it by hand. -->

# getfattr

Inspect extended attributes on files and directories.

Compared with **attr 2.5.2**, the version in Debian 13, in all of its [4 test cases](../../userland/getfattr/suite).

## Examples

Save all user attributes in a tree for a later restore.

```sh
getfattr -Rhd documents > saved.attrs
```

## Usage

```
getfattr [OPTION]... PATH...
```

List names in the user namespace, grouped by file. Each nonempty group begins with a file header and ends with a blank line. Use a dump to save values for setfattr, or request raw bytes for a pipeline.

## Options

- **`-n`**, **`--name NAME`**\
  Read one attribute by its full name, including the namespace.

- **`-d`**, **`--dump`**\
  Include values with the matching names.

- **`-m`**, **`--match PATTERN`**\
  Select full names with an extended regular expression. A single dash selects all namespaces.

- **`-e`**, **`--encoding FORMAT`**\
  Choose text for quoted strings, hex for hexadecimal pairs with a 0x prefix, or base64 for Base64 data with a 0s prefix.

- **`--only-values`**\
  Concatenate the stored bytes without headers, quotes, or separators.

- **`--absolute-names`**\
  Preserve initial slashes in file headers.

- **`-h`**, **`--no-dereference`**\
  Examine a symbolic link itself.

- **`-R`**, **`--recursive`**\
  Include descendants. By default, only links named as operands can lead the walk into another directory.

- **`-L`**, **`--logical`**\
  Allow links at every level to lead into directories.

- **`-P`**, **`--physical`**\
  Do not enter linked directories.

- **`--help`**, **`--version`**\
  Display usage or release information and exit.

## Related

[setfattr(1)](setfattr.md), [attr(1)](attr.md)

[Manual page](../../userland/man/pages/man1/getfattr.1) · [All commands](README.md)
