<!-- Written by `python3 scripts/command-pages.py` from userland/man/pages/man1/chown.1. Do not edit it by hand. -->

# chown

Change file ownership.

Compared with **GNU Coreutils 9.7**, the version in Debian 13, in 16 of its [17 test cases](../../userland/chown/suite).

## Examples

Give a file the same owner and group as another one.

```sh
chown --reference=source copy
```

Give a tree of files to a user and a group.

```sh
chown -R alice:staff project
```

## Usage

```
chown [OPTION]... OWNER[:GROUP] FILE...
```

Use an account name or numeric ID. A number that is also a name means that name, unless a plus sign stands before it. Add a colon and a group to set both. A trailing colon selects the primary group for a named account. A numeric ID with a trailing colon is refused. A leading colon changes only the group. An empty owner, or a colon alone, changes neither. On Linux and FreeBSD even that clears the set-user-ID and set-group-ID bits of a program. Where the group may not execute, Linux keeps the set-group-ID bit, and FreeBSD clears it.

## Options

- **`--from=OWNER[:GROUP]`**\
  Leave entries alone unless their current ownership matches the given fields. With more than one of these options, each sets the parts that it names.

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

With `-R`, chown looks each file up in its open directory, and enters a directory only if it is still the one that it looked at. So when somebody puts a link in the place of a directory meanwhile, chown says that it cannot read the directory, and changes nothing behind the link. That does not hold for `-L`, which follows every link, and for the links that `-H` lets it change. Do not use `-L` or `-H` on directories that others can change.

FreeBSD itself leaves those two bits when root changes the owner, so the program would run with the rights of its new owner. There chown clears them in a second step, right after the change. On macOS they stay as the system leaves them.

## Related

[chgrp(1)](chgrp.md), [chmod(1)](chmod.md)

[Manual page](../../userland/man/pages/man1/chown.1) · [All commands](README.md)
