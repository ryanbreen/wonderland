<!-- Written by `python3 scripts/command-pages.py` from userland/man/pages/man1/find.1. Do not edit it by hand. -->

# find

Walk directory trees and act on matching entries.

Compared with **GNU Findutils 4.10.0**, the version in Debian 13, in 128 of its [129 test cases](../../userland/find/suite).

> [!NOTE]
> See [Limits](#limits) for what is missing or different.

## Examples

List the Rust files below this directory.

```sh
find . -type f -name '*.rs' -print
```

Find the files of more than 100 MiB that changed in the last week.

```sh
find ~ -type f -size +100M -mtime -7
```

Run a command on all that is found.

```sh
find . -name '*.log' -exec gzip {} +
```

Remove empty directories.

```sh
find build -type d -empty -delete
```

## Usage

```
find [OPTION]... [PATH]... [EXPRESSION]
```

Start with the given paths or . and visit their descendants. Adjacent tests mean AND. Use `-o` for OR, ! to negate, and quoted parentheses for grouping. Without an output, execution, or deletion action, matches print by default. The names of a directory come in the order the file system gives them, which is seldom alphabetical. Use [sort(1)](sort.md) for a fixed order.

## Options

- **`-H`**, **`-L`**, **`-P`**\
  Follow only starting links, follow all links, or inspect links themselves. Place these options before paths. The last one given applies.

- **`-D CATEGORY,...`**\
  Describe the work on standard error, in this command's own words. Choose exec for the commands run, opt for the order of tests, rates for how many entries matched, search for each entry visited, stat for each read of its status, time for the start of the search, tree for the expression, or all. Use help for this list.

- **`-O LEVEL`**\
  Accept an optimization level from 0 to 3, written as in `-O2`. It does not change the results.

- **`-mindepth N`**, **`-maxdepth N`**, **`-xdev`**\
  Start testing or stop descending at depth N. The starting point has depth zero. Use `-xdev` to avoid crossing devices.

- **`-name GLOB`**, **`-path GLOB`**, **`-lname GLOB`**, **`-regex RE`**\
  Match the final name, path, link text, or path expression. Prefix the test name with i for case folding. `-regextype` sets the expression syntax. In UTF-8, a glob that does not match a name by characters is tried once more by bytes, as in the original, so `-name` '??' also finds a name of one accented letter.

- **`-type LIST`**, **`-empty`**, **`-size N`**, **`-perm MODE`**\
  Test kinds such as f or d, emptiness, size, or permissions. Use c for bytes, k for KiB and + or `-` for greater or smaller counts.

- **`-user NAME`**, **`-group NAME`**, **`-inum N`**, **`-samefile FILE`**\
  Select ownership, inode number, or identity. A NAME can be a numeric ID, if no account or group has that name or a plus sign stands before it. `-readable`, `-writable`, and `-executable` test access.

- **`-mtime N`**, **`-mmin N`**, **`-newer FILE`**\
  Compare modification age in days or minutes, which may have a decimal part, or select entries changed more recently than FILE's modification time. Use a or c in place of m for access or status changes.

- **`-print`**, **`-print0`**, **`-printf FORMAT`**, **`-ls`**\
  Write names with newline or NUL, format fields such as %p and %s, or give a long listing. %Z reports missing label data. After an action that removes the file, `-ls` and each field that needs more than its path and kind, such as %s, give an error and no part of the record, as in the original, unless an earlier test such as `-size` has read the details of the file or it is a starting point. So write those before `-delete`. %l of a link that is gone is always an error.

- **`-exec`**, **`-execdir`**, **`-ok`**, **`-okdir`**\
  Substitute {} in a command ending with a quoted semicolon. End `-exec` with {} + to batch names. The dir forms run locally and the ok forms ask first, where [rm(1)](rm.md) says which answers are a yes. A batch of `-execdir` runs before the search goes to another level or starting point. The dir forms refuse a PATH that is empty or has an entry that is not absolute.

- **`-prune`**, **`-depth`**, **`-delete`**, **`-quit`**\
  Skip a subtree, process children first, remove matches, or stop the walk. Deletion implies depth order, so pruning cannot protect the children.

- **`-files0-from FILE`**, **`-daystart`**, **`-follow`**\
  Take starting points from NUL-separated records. Use `-daystart` for ages measured from the start of the day and `-follow` to dereference links.

- **`-xtype LIST`**, **`-links N`**, **`-uid N`**, **`-gid N`**\
  Test the other side of a symbolic link, the hard link count, or a numeric owner or group. `-nouser` and `-nogroup` find IDs without account entries, and read the accounts again for each file that seems to have none. If `/etc/passwd` or `/etc/group` is missing or cannot be read, each file is an error and is passed over.

- **`-fstype TYPE`**, **`-newerXY REF`**, **`-used N`**\
  Match a filesystem type, compare timestamp X against Y of a reference, or test the days from the last status change to the last access. The first day is 1, and N may have a decimal part.

- **`-warn`**, **`-nowarn`**\
  Warn of a pattern that cannot match, or of an option such as `-maxdepth` after a test, though it applies to the whole walk. Warnings are on when standard input is a terminal.

- **`-fprint`**, **`-fprint0`**, **`-fprintf`**, **`-fls`**\
  Give an output file after the action name. For `-fprintf` the format follows the file name. A regular file is written in blocks, so a command of `-exec` can find only a part of it, or nothing, until find ends. In a format, \\c writes what is there.

On a terminal, `-print`, and %f, %h, %l, %p, and %P of `-printf`, show a question mark for each character of a name that does not print, so that no name can send commands to it. Elsewhere, and with `-print0`, a name is as it is.

## Environment

- **`LC_ALL`**, **`LC_CTYPE`**, **`LANG`**\
  The first one that is not empty sets what a character is. In `C` and `POSIX`, and without any of them, each byte is one, and those outside ASCII are in no class and have no case. Otherwise text is UTF-8, also under a name that the original does not find installed and reads as C.

- **`LC_ALL`**, **`LC_COLLATE`**, **`LANG`**\
  The first one that is not empty names the locale whose sequence says what is in a range such as \[a-c], as [grep(1)](grep.md) says, but \[0-9] also has the other digits and fractions that are between those two there.

- **`LC_ALL`**, **`LC_TIME`**, **`LANG`**\
  The first one that is not empty names the locale, and its language is that of the names and formats of dates that `-printf` and `-ls` write. Under C, POSIX, or a locale that is not installed, they are in English. [locale(1)](locale.md) says where the files of a locale are.

## Limits

%i of a file that is gone is an error. The original takes the number from the folder.

A test that cannot look at a file ends the expression for that file. In the original the test is false, so that ! makes it true. It also takes every file for one without an owner if the accounts cannot be read, so that `-nouser` `-delete` removes them all.

On Linux, an owner can also have its name from another source of `/etc/nsswitch.conf`, such as a directory. If such a source cannot be asked and no other has the number, `-nouser` and `-nogroup` are that kind of error too, so that nothing is removed because of it. If the action `-delete`, `-exec`, `-execdir`, `-ok`, or `-okdir` comes later in the expression, a number without a name is such an error wherever the line in that file names a directory, such as ldap or sss: the system says the same of an account that is not there and of a directory that is down. The original goes on, and hands the files of everyone in the directory to the command. `-print` and the other actions that only show a file have it here too, so do not remove what they name without a look. To act on the files of an owner that is gone for certain, name the number with `-uid` or `-gid`. [id(1)](id.md) says how each source is asked.

The original looks at a starting point before the batch of `-execdir` for the one before it runs. So a test can speak of a file as it was before the command changed it, and `-empty` `-delete` can remove what the command wrote there.

An equivalence class such as \[\[=a=]] has that letter in both cases and with its accents where the locale of a language is installed as a compiled file, as on Linux. On other systems it has its one character alone. An element of several characters, such as \[\[.ch.]] in Czech, is refused everywhere.

The options are those of GNU: `-regextype` posix-extended stands for `-E` on macOS, and a starting point is never given with `-f`.

## Related

[xargs(1)](xargs.md), [grep(1)](grep.md)

[Manual page](../../userland/man/pages/man1/find.1) · [All commands](README.md)
