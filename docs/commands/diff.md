<!-- Written by `python3 scripts/command-pages.py` from userland/man/pages/man1/diff.1. Do not edit it by hand. -->

# diff

Compare files or directory trees line by line.

Compared with **GNU Diffutils 3.10**, the version in Debian 13, in all of its [126 test cases](../../userland/diff/suite).

> [!NOTE]
> **Limits:** In the C locale on x86-64, Debian's diff `-r` writes the bytes of a name outside ASCII as octal numbers. Here they are written as they are.
>
> With `-y` and `-B` together, blank lines that `-B` ignores can stand at another place beside the lines of the other file than in the original.

## Examples

Show what changed between two files.

```sh
diff -u old new
```

Compare two directories and all that is below them.

```sh
diff -ru project.old project
```

## Usage

```
diff [OPTION]... FILE1 FILE2
```

Use a dash for standard input. Status zero means equal, one means different and two indicates trouble. With no output style selected print normal edits, also selected by `--normal`.

A file or directory equals itself unread, even one that cannot be opened, unless the style shows common lines, as `-y` and `-D` do.

## Options

- **`-u`**, **`--unified`**, **`-U N`**, **`-c`**, **`--context`**, **`-C N`**\
  Choose unified or context output. The uppercase forms set the surrounding line count, and the largest count given applies. Outside the POSIX locale context output dates files as unified output does.

- **`-e`**, **`-f`**, **`-n`**, **`-y`**, **`-W N`**\
  Produce ed commands, forward edits, RCS edits, or parallel columns of width N, at most 1000000. `--left-column` and `--suppress-common-lines` shorten shared rows. The two edit scripts report a file without a final newline, and the status is then 2, unless both names are of the same file.

- **`-q`**, **`-s`**, **`-r`**, **`-N`**, **`-P`**\
  Just report differences, mention equal files, descend into directories, or compare missing files as empty. `-P` does this for missing first-side entries only. A link that leads nowhere is an error below a directory, not a missing file, and so is a file that is not in the directory it is compared with. Below a directory, a device, FIFO, or socket is never opened, and one that a single side has is reported as only there, even with `-N`. With `-q`, two files of different sizes differ, whatever is in them, as operands and with `-r`. The contents decide if one has a size of 0, as files in `/proc` have, if one is a pipe or a standard input that is read in part already, or with an option that ignores some changes: `-i`, `-E`, `-Z`, `-b`, `-w`, `-B`, `-I`, or `--strip-trailing-cr`. Files whose sizes decide are not read, but for operands of up to 64 KiB, which are read anyway. With `-r`, files that small are read anyway only with `--label`, through links, and deep in a tree. A file in `/sys` reports a size that it does not have, so with `-q` it differs from its copy, as with the original.

- **`-x GLOB`**, **`--exclude=GLOB`**, **`-X FILE`**, **`-S NAME`**\
  Exclude names by pattern or list, or start a directory comparison at NAME. `--no-dereference` compares links themselves, and a link on one side alone is then an error with `-N`.

- **`-i`**, **`-E`**, **`-Z`**, **`-b`**, **`-w`**, **`-B`**, **`-I RE`**\
  Ignore case, tab expansion, trailing blanks, changed spacing, all whitespace, blank lines, or edits matching an expression. With `-y`, each line of an ignored edit is shown alone, beside a parenthesis. The original can show the lines after it in the wrong pairs there.

- **`-a`**, **`--binary`**, **`--strip-trailing-cr`**\
  Force text, use binary mode, or drop a final carriage return per line.

- **`-p`**, **`-F RE`**, **`-L LABEL`**, **`-t`**, **`-T`**\
  Annotate changes with function lines or labels, expand tabs, or use an initial tab. A first label stands for the first file, and a second one for the second, also in messages about them.

- **`-D NAME`**, **`--line-format=FMT`**, **`--changed-group-format=FMT`**\
  Write conditional source or customize individual lines and change groups. None of these takes directories. A % that starts no known directive stands for itself.

- **`--from-file=FILE`**, **`--to-file=FILE`**\
  Compare multiple operands against a common first or second file.

- **`-l`**, **`--color[=WHEN]`**, **`--palette=SPEC`**\
  Paginate or select terminal coloring and its palette. SPEC sets rs, hd, ad, de, and ln as in `ad=1;32:de=1;31`. A mistake in it turns color off.

- **`-d`**, **`--minimal`**\
  Find a smallest set of changes, however long that takes. Without it, the changes can be more than the fewest when files of many thousand lines have large parts in another order.

- **`-H`**, **`--speed-large-files`**\
  Ask for a fast comparison of large files with many small changes. The comparison is as fast without it, so it changes nothing.

- **`--horizon-lines=N`**\
  Keep N lines of the common start and of the common end for matching.

- **`--ignore-file-name-case`**, **`--no-ignore-file-name-case`**\
  Fold case when pairing names across directories or require matching case.

- **`--tabsize=N`**, **`--suppress-blank-empty`**\
  Set the distance between tab stops, or omit the blank or the tab that comes before an empty line.

- **`--old-line-format`**, **`--new-line-format`**, **`--unchanged-line-format`**\
  Append =FMT to format removed, added, and retained lines separately. For blocks use `--old-group-format`, `--new-group-format`, and `--unchanged-group-format` with the same argument syntax.

## Related

[cmp(1)](cmp.md), [patch(1)](patch.md)

[Manual page](../../userland/man/pages/man1/diff.1) · [All commands](README.md)
