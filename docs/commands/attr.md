<!-- Written by `python3 scripts/command-pages.py` from userland/man/pages/man1/attr.1. Do not edit it by hand. -->

# attr

Manage extended attributes using short names.

Compared with **attr 2.5.2**, the version in Debian 13, in all of its [5 test cases](../../userland/attr/suite).

## Examples

Read a binary value into a file.

```sh
attr -qg thumbnail photo > preview
```

## Usage

```
attr [-LRSq] -s NAME [-V VALUE] PATH
attr [-LRSq] {-g NAME | -r NAME | -l} PATH
```

Use names relative to the selected namespace. For example, the default name tag refers to user.tag. By default operations on a symbolic link address the link itself.

## Options

- **`-s NAME`**\
  Set an attribute from standard input. Newlines are part of the value.

- **`-V VALUE`**\
  Use the argument as the value for `-s`, leaving standard input untouched.

- **`-g NAME`**\
  Read an attribute.

- **`-l`**\
  List names and value lengths in bytes.

- **`-r NAME`**\
  Remove the attribute.

- **`-q`**\
  Suppress status text. A read writes the exact bytes, a list prints one name per line, and a successful write produces no output.

- **`-L`**\
  Follow a symbolic link to its target.

- **`-R`**\
  Use the privileged root namespace.

- **`-S`**\
  Use the security namespace.

## Related

[getfattr(1)](getfattr.md), [setfattr(1)](setfattr.md)

[Manual page](../../userland/man/pages/man1/attr.1) · [All commands](README.md)
