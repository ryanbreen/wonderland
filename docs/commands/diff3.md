<!-- Written by `python3 scripts/command-pages.py` from userland/man/pages/man1/diff3.1. Do not edit it by hand. -->

# diff3

Compare three versions of a file.

Compared with **GNU Diffutils 3.10**, the version in Debian 13, in all of its [48 test cases](../../userland/diff3/suite).

## Examples

Merge two edits of the same file, and mark where they disagree.

```sh
diff3 -m mine original theirs > merged
```

## Usage

```
diff3 [OPTION]... MINE BASE THEIRS
```

MINE and THEIRS are edits of BASE. By default each report lists the affected lines in all three files. A number after the separator identifies the file that differs from the other two. Merge mode marks unresolved changes by default. Other selection modes produce an ed script unless combined with merge mode. An ed script cannot say that a file ends without a newline, so a message says it for each comparison and file with a change there. Exit status is 1 for marked conflicts and 2 for trouble.

One of the files can be `-`, which is standard input. Without an option that asks for a merge or a script, MINE and BASE can both be. BASE then gets all that is there, and MINE is empty, also if standard input is the file THEIRS. The original can show no difference there if the file is less than a few seconds old. With `-m`, MINE can be `-` here, which the original refuses.

## Options

- **`-m`**, **`--merge`**\
  Write merged text instead of a script.

- **`-e`**, **`--ed`**\
  Apply their changes, preferring them on conflict.

- **`-A`**, **`--show-all`**\
  Include the base text in marked conflicts.

- **`-E`**, **`--show-overlap`**\
  Mark conflicts with just the two alternatives. A script doubles a dot that starts an inserted line, and takes one away again. The original's does that for too many lines here, which can take the dot of a line that was not inserted.

- **`-3`**, **`--easy-only`**\
  Apply only nonoverlapping changes.

- **`-x`**, **`--overlap-only`**\
  Apply only conflicting changes.

- **`-X`**\
  The same as `-x`.

- **`-i`**\
  Append the commands that write the file and quit to an ed script. It cannot be used with `-m`.

- **`--strip-trailing-cr`**\
  Remove a carriage return before each newline.

- **`-L`**, **`--label NAME`**\
  Set a marker label in operand order, with `-m`, `-A`, or `-E`.

- **`-T`**, **`--initial-tab`**\
  Indent report lines with a tab.

- **`-a`**, **`--text`**\
  Compare binary input as lines.

- **`--diff-program=PROGRAM`**\
  Find the changes with PROGRAM, which must list them as diff does. It is run once for each of the two comparisons, as PROGRAM `[-a]` `[--strip-trailing-cr]` `--horizon-lines=100` `--` FILE FILE. In place of a pipe or another FILE that can be read only once, PROGRAM gets a temporary copy, where the original can wait forever. A list that does not fit the files is refused.

[Manual page](../../userland/man/pages/man1/diff3.1) · [All commands](README.md)
