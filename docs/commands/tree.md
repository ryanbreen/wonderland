<!-- Written by `python3 scripts/command-pages.py` from userland/man/pages/man1/tree.1. Do not edit it by hand. -->

# tree

Draw a directory hierarchy with entry counts.

Compared with **tree 2.2.1**, the version in Debian 13, in all of its [64 test cases](../../userland/tree/suite).

> [!NOTE]
> See [Limits](#limits) for what is missing or different.

**On this page:** [Examples](#examples) · [Usage](#usage) · [What is listed](#what-is-listed) · [What is shown](#what-is-shown) · [Order](#order) · [Form](#form) · [Input](#input) · [Exit status](#exit-status) · [Limits](#limits) · [Related](#related)

## Examples

Show two levels, directories first.

```sh
tree -L 2 --dirsfirst src
```

Show only the Rust and TOML files, without those that Git ignores.

```sh
tree --gitignore --prune -P '*.rs|*.toml'
```

Show how much space the directories take.

```sh
tree --du -h -d /var
```

## Usage

```
tree [OPTION]... [DIRECTORY]...
```

Draw what is below each DIRECTORY, or below the current one, and count the directories and files shown. A link to a directory counts as one, but is only entered with `-l`. Options may come after the names. In a word of several letters, such as `-La`, each letter that needs a value takes the next word.

## What is listed

- **`-a`**, **`-d`**\
  Include hidden names, or list directories only.

- **`-l`**, **`-x`**\
  Follow links to directories, each directory at most once, or stay on the file system of the root.

- **`-L N`**\
  Go N levels down. The number may follow the letter: `-L2`.

- **`-P PATTERN`**, **`-I PATTERN`**\
  List only the files that match, or leave out what matches. A vertical bar separates alternatives, a slash at the end stands for directories, and both options may be repeated. Directories are shown whether `-P` matches or not.

- **`--matchdirs`**, **`--ignore-case`**\
  Show everything directly inside a directory that `-P` matches, and match either case.

- **`--gitignore`**, **`--gitfile FILE`**\
  Leave out what the `.gitignore` files name, those of the directories above up to the one with `.git` among them, and what `$GIT_DIR/info/exclude` names. FILE is read first, so the others override it.

- **`--prune`**, **`--filelimit N`**\
  Leave out empty directories, and do not open one with more than N entries.

- **`--noreport`**, **`-o FILE`**\
  Leave out the counts, and write to FILE. When FILE is also a list to read, such as that of `--fromfile`, it is left alone and the status is 1. Other versions empty it before they read it.

## What is shown

- **`-f`**\
  Show the path from the root with each name.

- **`-p`**, **`-u`**, **`-g`**, **`-s`**, **`--inodes`**, **`--device`**\
  Show the permissions, owner, group, size in bytes, inode number, and device number.

- **`-h`**, **`--si`**\
  Show sizes scaled by 1024 or by 1000, which counts if both are given. XML has them in bytes.

- **`--du`**\
  Add to the size of a directory the sizes of all that is listed in it, and report the total.

- **`-D`**, **`--timefmt FORMAT`**\
  Show when each entry was modified, or with `-c` when its status changed. FORMAT is as for strftime(3), in the words of the locale. Without it, months have their English names, and times older than six months show the year.

- **`-F`**\
  Add / for a directory, \* for a program, = for a socket, | for a FIFO, and @ for a link that is a root. With `-d` it adds nothing.

- **`--metafirst`**\
  Put these facts ahead of the lines.

- **`-q`**, **`-N`**, **`-Q`**\
  Show control characters in names as ?, show names as they are, or put them in double quotes. Otherwise such characters are octal escapes. In a name that is not UTF-8, and in a locale other than UTF-8, so is all that is not ASCII, and a backslash stands before a space.

## Order

- **`-v`**, **`-t`**, **`-c`**, **`-U`**, **`--sort WORD`**\
  Sort by version, by modification, by status change, or not at all. WORD is name, version, size, mtime, ctime, or none. Names sort as in [ls(1)](ls.md), in the order of the locale, sizes with the largest first, and times with the oldest first.

- **`-r`**, **`--dirsfirst`**, **`--filesfirst`**\
  Reverse the order, and put directories or files ahead either way.

## Form

- **`-i`**, **`-A`**, **`-S`**, **`--charset NAME`**\
  Draw no lines, or draw them with the line characters of a terminal, of code page 437, or of the character set NAME. `$TREE_CHARSET` names one too. Otherwise the lines are UTF-8 in a UTF-8 locale, and ASCII elsewhere.

- **`-C`**, **`-n`**\
  Always use colors, or do not. `$TREE_COLORS` or `$LS_COLORS` gives them, as [dircolors(1)](dircolors.md) prints them. Without `-C`, a terminal gets colors when one of these or `$CLICOLOR` is set and `$NO_COLOR` is not, and `$CLICOLOR_FORCE` asks for them everywhere. `$TERM` has to be set.

- **`-J`**, **`-X`**\
  Print JSON or XML. With `-i` neither has line breaks.

- **`-H BASE`**, **`-T TITLE`**, **`--nolinks`**\
  Print HTML in which each name links to BASE and its path, change the title, or leave out the links. A BASE that starts with `-` is used without that sign and leaves out the name of the root.

- **`--hintro FILE`**, **`--houtro FILE`**\
  Use FILE for what comes before the listing in HTML, or after it.

- **`--hyperlink`**, **`--scheme TEXT`**, **`--authority HOST`**\
  Make each name a hyperlink of the terminal. The link starts with file:// and the name of this host unless TEXT and HOST say otherwise.

## Input

- **`--fromfile`**, **`--fromtabfile`**\
  Take each operand as a file of paths, or of names indented by tabs, and draw the tree they describe. A period stands for standard input, and a slash at the end of a path makes it a directory.

- **`--fflinks`**\
  Take "path -> target" in such a file as a link. When other lines name something below the link, that shows with `-l`, and JSON and XML call the link a directory if such a line came after its own.

- **`--opt-toggle`**\
  Let an option without a value turn itself off when it is repeated.

## Exit status

0, or 2 if a directory could not be read. A root that is a file is no error. 1 is for a mistake on the command line.

## Limits

`--info`, `--infofile`, and `-R` with `-L`, which would write a file into each directory at the last level, are not supported.

HTML has a style sheet of its own, with the usual class names. Its links encode every special character, so that no name can end the attribute it stands in. JSON and XML stay well formed when a root cannot be read. In `.gitignore` files the last line that matches decides, as in git, also where an outer file has an exception. Names in JSON and XML that are not UTF-8 are printed as they are, as other versions do, so a strict reader refuses such a listing. So are the words that `--timefmt` takes from a locale other than UTF-8, such as the name of a month in ISO-8859-1. For a listing that a program reads, set `LC_ALL=C` or use a UTF-8 locale.

`--matchdirs` works at every depth.

A root with more entries than `--filelimit` allows gets the message about that also with `--prune` and `--du`. The original says then that it cannot open the directory, and counts it as a file.

## Related

[ls(1)](ls.md), [du(1)](du.md), [find(1)](find.md)

[Manual page](../../userland/man/pages/man1/tree.1) · [All commands](README.md)
