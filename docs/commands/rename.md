<!-- Written by `python3 scripts/command-pages.py` from userland/man/pages/man1/rename.1. Do not edit it by hand. -->

# rename

Substitute text in file names or link targets.

Compared with **util-linux 2.41.5**, the version in Debian 13, in all of its [6 test cases](../../userland/rename/suite).

## Examples

Give all files another ending. Look first at what would happen.

```sh
rename -nv .jpeg .jpg *.jpeg
rename .jpeg .jpg *.jpeg
```

## Usage

```
rename [OPTION]... FROM TO FILE...
```

Replace the first literal FROM in each final component with TO. If FROM or TO contains a slash, match against the whole path. An empty FROM inserts TO at the start. Existing destinations may be overwritten. Preview changes with `-nv` before renaming a group of files.

## Options

- **`-v`**, **`--verbose`**\
  Print the old and new names for each change.

- **`-n`**, **`--no-act`**\
  Perform the checks without changing files.

- **`-s`**, **`--symlink`**\
  Apply the substitution to the destination stored in each symbolic link. Leave the name of the link and the referenced file alone.

- **`-a`**, **`--all`**\
  Change all nonoverlapping matches. With an empty FROM, insert TO at each end and between adjacent characters.

- **`-l`**, **`--last`**\
  Select the rightmost match instead.

## Exit status

Return 0 for success, 1 for failure, 2 for mixed results, or 4 if no name changed.

[Manual page](../../userland/man/pages/man1/rename.1) · [All commands](README.md)
