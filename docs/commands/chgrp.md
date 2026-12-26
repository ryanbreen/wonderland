<!-- Written by `python3 scripts/command-pages.py` from userland/man/pages/man1/chgrp.1. Do not edit it by hand. -->

# chgrp

Change the group of a file.

Compared with **GNU Coreutils 9.7**, the version in Debian 13, in 15 of its [16 test cases](../../userland/chgrp/suite).

## Examples

Give a file the same group as another one.

```sh
chgrp --reference=source copy
```

## Usage

```
chgrp [OPTION]... GROUP FILE...
```

Give a group name or numeric ID. A number that is also a name means that name, unless a plus sign stands before it. The file owner stays the same. An empty GROUP changes nothing, but on Linux and FreeBSD even that clears the set-user-ID and set-group-ID bits of a program. Where the group may not execute, Linux keeps the set-group-ID bit, and FreeBSD clears it.

## Options

- **`--from=OWNER[:GROUP]`**\
  Change only entries that have this owner and this group. As for [chown(1)](chown.md), a name alone is an owner, and `:GROUP` is a group alone. With more than one of these options, each sets the parts that it names.

- **`--reference=FILE`**\
  Take the new value from FILE instead of supplying it separately.

- **`-R`**, **`-H`**, **`-L`**, **`-P`**\
  Recurse with `-R`. When walking follow operand links only with `-H`, all links with `-L` or none with `-P`.

- **`-h`**, **`--no-dereference`**, **`--dereference`**\
  Select links themselves or their targets. Recursive `--dereference` needs `-H` or `-L`. With `-h`, a link that `-H` or `-L` follows changes itself, and so does all that is in the directory that it leads to, but not that directory.

- **`--preserve-root`**, **`--no-preserve-root`**\
  Forbid or allow a recursive operation on /.

- **`-v`**, **`-c`**, **`-f`**, **`--quiet`**\
  Report every decision, report changes only or silence file errors.

## Notes

With `-R`, chgrp looks each file up in its open directory, and enters a directory only if it is still the one that it looked at. So when somebody puts a link in the place of a directory meanwhile, chgrp says that it cannot read the directory, and changes nothing behind the link. That does not hold for `-L`, which follows every link, and for the links that `-H` lets it change. Do not use `-L` or `-H` on directories that others can change.

FreeBSD itself leaves those two bits when root changes the group. There chgrp clears them in a second step, right after the change. On macOS they stay as the system leaves them.

## Related

[chown(1)](chown.md), [groups(1)](groups.md)

[Manual page](../../userland/man/pages/man1/chgrp.1) · [All commands](README.md)
