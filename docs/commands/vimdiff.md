<!-- Written by `python3 scripts/command-pages.py` from userland/man/pages/man1/vimdiff.1. Do not edit it by hand. -->

# vimdiff

Show where files differ, side by side, and edit them.

Compared with **Vim 9.1.1230**, the version in Debian 13, in all of its [3 test cases](../../userland/vimdiff/suite).

## Examples

See what an edit changed, and take parts of it back with `do`:

```sh
vimdiff notes.txt notes.txt.orig
```

Let Git show its differences this way:

```
git config diff.tool vimdiff
git difftool
```

## Usage

```
vimdiff [OPTIONS] FILE1 FILE2 [FILE ...]
```

Start vi as `vi -d` does: two to eight files open beside each other, or with `-o` one above the other, and what differs between them has colors. If FILE2 is a folder, it stands for the file in it that has the name of FILE1. The options are those of vi.

Lines that are the same are folded but for six around each change, and the windows scroll together. `]c` goes to the next change and `[c` to the one before. `do` gets the change at the cursor from the other file, and `dp` puts it there. `Ctrl-W w` goes to the other window. `:wqa` saves all files and leaves, and `:qa!` leaves without saving.

COMPARING TEXTS in [vi(1)](vi.md) has the other commands, and the option diffopt, which says how the files are compared.

## Related

[vi(1)](vi.md), [diff(1)](diff.md), [sdiff(1)](sdiff.md)

[Manual page](../../userland/man/pages/man1/vimdiff.1) · [All commands](README.md)
