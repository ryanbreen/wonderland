<!-- Written by `python3 scripts/command-pages.py` from userland/man/pages/man1/fd.1. Do not edit it by hand. -->

# fd

Find files by name.

Compared with **fd 10.2.0**, the version in Debian 13, in 83 of its [97 test cases](../../userland/fd/suite).

> [!NOTE]
> See [Limits](#limits) for what is missing or different.

**On this page:** [Examples](#examples) · [Usage](#usage) · [Options](#options) · [Limits](#limits) · [Text of a command](#text-of-a-command) · [Files that are passed over](#files-that-are-passed-over) · [Environment](#environment) · [Exit status](#exit-status) · [Notes](#notes) · [Related](#related)

## Examples

Everything with net in its name.

```sh
fd net
```

Files by extension, in one folder.

```sh
fd -e rs -e toml . src
```

Files by a regular expression.

```sh
fd '^test_.*\.py$'
```

Convert pictures, as many at once as there are processors.

```sh
fd -g '*.jpg' -x convert {} {.}.png
```

Delete files of one name, hidden ones too.

```sh
fd -H '^\.DS_Store$' -tf -X rm
```

Large files of this week, with their sizes.

```sh
fd -tf -S +100m --changed-within 1week -l
```

Give names to another program, whatever is in them.

```sh
fd -0 -e log | xargs -0 gzip
```

## Usage

```
fd [OPTION]... [PATTERN [PATH]...]
fd [OPTION]... [PATTERN [PATH]...] -x COMMAND...
```

Show the files and folders below each PATH, or below the current folder, with PATTERN somewhere in their names. Without a PATTERN, or with one that is empty or a dot, show all.

PATTERN is a regular expression, as [rg(1)](rg.md) describes it. If it has a capital letter, it minds the case, and otherwise not. Hidden files, and what `.gitignore` names, are passed over. Several threads work at once.

A folder is shown with a slash at the end. When all is found in a tenth of a second, it comes in order, and otherwise as the threads find it.

fdfind is a second name of the same program, the one that Debian gives it.

## Options

### What PATTERN is

- **`--regex`**\
  PATTERN is a regular expression. This is the default.

- **`-g`**, **`--glob`**\
  PATTERN is a glob, which has to match the whole name.

- **`-F`**, **`--fixed-strings`**\
  PATTERN is plain text. The same as `--literal`.

- **`--and=PATTERN`**\
  Show only names that this PATTERN matches as well. More than one can be given.

- **`-i`**, **`--ignore-case`**\
  Letters match in either case.

- **`-s`**, **`--case-sensitive`**\
  Letters match only as they are.

- **`-p`**, **`--full-path`**\
  Match PATTERN against the whole absolute path, and not only the name.

### Where to look

- **`-H`**, **`--hidden`**\
  Take in hidden files and folders.

- **`-I`**, **`--no-ignore`**\
  Read no ignore files at all.

- **`--no-ignore-vcs`**\
  Do not read `.gitignore` and the other files of git.

- **`--no-ignore-parent`**\
  Do not read the ignore files of folders above the PATH.

- **`--no-global-ignore-file`**\
  Do not read the file fd/ignore in the folder for settings, which is `$XDG_CONFIG_HOME` or `~/.config`.

- **`--no-require-git`**\
  Heed `.gitignore` outside a repository too.

- **`-u`**, **`--unrestricted`**\
  The same as `-H` `-I`.

- **`--ignore-file=FILE`**\
  Read what is ignored from FILE too.

- **`-E`**, **`--exclude=GLOB`**\
  Pass over what GLOB matches, as a line of `.gitignore` would. A slash in it makes it count from each PATH.

- **`-L`**, **`--follow`**\
  Follow links.

- **`--one-file-system`**\
  Stay on the file system of each PATH. The same as `--xdev` and `--mount`.

- **`-d`**, **`--max-depth=N`**\
  Go no more than N folders down.

- **`--min-depth=N`**\
  Show nothing that is less than N folders down.

- **`--exact-depth=N`**\
  Show only what is N folders down.

- **`--prune`**\
  Do not look into a folder that matches. It does not go with `--exact-depth` or `--size`.

- **`--base-directory=DIR`**\
  Start in DIR and not in the current folder.

- **`--search-path=PATH`**\
  Look in PATH, and in no PATH after the PATTERN. More than one can be given.

### What to show

- **`-t`**, **`--type=TYPE`**\
  Show only files (f), folders (d), links (l), sockets (s), pipes (p), block devices (b), character devices (c), files that can be run (x), or files and folders with nothing in them (e). The words file, directory, symlink, socket, pipe, block-device, char-device, executable, and empty mean the same. More than one can be given.

- **`-e`**, **`--extension=EXT`**\
  Show names that end with a dot and EXT, in either case of letters. More than one can be given.

- **`-S`**, **`--size=SIZE`**\
  Show files of SIZE: with + at least, with `-` at most, and otherwise exactly. The unit has to be there: b, k, m, g, or t, or for powers of 1024 ki, mi, gi, or ti.

- **`--changed-within=TIME`**\
  Show what was changed after TIME: a length up to now, such as 2weeks or "1h 30min", a date, a date with a time, or @ and the seconds since 1970.

- **`--changed-before=TIME`**\
  Show what was changed before TIME.

- **`-o`**, **`--owner=USER:GROUP`**\
  Show what belongs to USER and GROUP, by name or number. One of them can be left out, and a ! before one means anybody else.

### What to do with it

- **`-x`**, **`--exec COMMAND [;]`**\
  Run COMMAND for each, many at once.

- **`-X`**, **`--exec-batch COMMAND [;]`**\
  Run COMMAND once with all.

- **`--batch-size=N`**\
  No more than N in one run of `-X`.

- **`-l`**, **`--list-details`**\
  Run ls `-l` for all. It does not go with `-a` or `-0`.

- **`--format=TEXT`**\
  Show TEXT for each.

### How to show it

- **`-a`**, **`--absolute-path`**\
  Show absolute paths.

- **`-0`**, **`--print0`**\
  End each with a NUL and not with an LF.

- **`-c`**, **`--color=WHEN`**\
  WHEN is auto, for a terminal only, always, or never. `LS_COLORS` says which colors.

- **`--strip-cwd-prefix[=WHEN]`**\
  Say whether ./ is left out before what is in the current folder: always, never, or auto, which leaves it out but for `-0`, `-x`, `-X`, and `-l`. Without WHEN, it is always.

- **`--path-separator=TEXT`**\
  Put this in the place of each slash.

- **`--max-results=N`**\
  Stop after N.

- **`-1`**, **`--max-one-result`**\
  Stop after one.

- **`-q`**, **`--quiet`**\
  Show nothing. The exit status says whether there is anything.

- **`--show-errors`**\
  Tell which folders cannot be read.

- **`-j`**, **`--threads=N`**\
  Work with N threads. The default is one for each processor, and at most 8. With `-x`, that many commands run at once.

- **`--max-buffer-time=MS`**\
  Hold back what is found for MS milliseconds, 100 without the option. If all is found by then, it is shown in order. What comes later is shown at once.

- **`-h`**, **`--help`**\
  Show this help.

- **`-V`**, **`--version`**\
  Show the version.

## Limits

`--hyperlink` and `--gen-completions` are refused. The completions for bash are part of bash here.

These differ from the original, whose version is in the first row: without `LS_COLORS`, the colors are the few of [ls(1)](ls.md); a name that is not UTF-8 goes to a terminal as it is; a GLOB of `-E` with a slash counts from each PATH when there are several; a pattern in an ignore file above the PATH counts as gitignore(5) says, however the PATH is written; and messages are in our own words.

## Text of a command

In the arguments of `-x` and `-X`, and in the TEXT of `--format`, these stand for a result, here for src/a.tar.gz:

- **`{}`**\
  The path, src/a.tar.gz

- **`{/}`**\
  The name, a.tar.gz

- **`{//}`**\
  The folder, src

- **`{.}`**\
  The path without the last extension, src/a.tar

- **`{/.}`**\
  The name without it, a.tar

- **`{{ }}`**\
  Braces.

A COMMAND goes to the end of the line, or to an argument ; on its own, which the shell needs as \\; or ';'. After that, more options can follow, and a second `-x`, which runs after the first for each result. If a command fails, the ones after it do not run for that result. The output of a command stays together. `-X` puts all results in place of its one argument with a placeholder, as many as a command line can hold, and the text beside the placeholder stands around each of them.

{/}, {.}, and {/.} start with a dash if the name does. An argument `--` before them keeps most COMMANDS from reading it as an option.

## Files that are passed over

Names that start with a dot, without `-H`, and what these files name, without `-I`: `.fdignore`, `.ignore`, and `.gitignore` in each folder from the top of the repository on, `.git/info/exclude`, the global ignore file of git, and fd/ignore in the folder for settings. [rg(1)](rg.md) says how they are read. Those of git count only in a repository, or with `--no-require-git`.

A PATTERN that only names with a dot at the start can match needs `-H`. Without it, fd says so and ends.

A link is shown as a link. With `-L` it counts as what it leads to, and one that leads nowhere is shown still, but not with `--min-depth` or `--exact-depth`. A link that leads to a folder above it is told, and not followed.

## Environment

- **`LS_COLORS`**\
  The colors, in the form of [dircolors(1)](dircolors.md). Without it, they are those of [ls(1)](ls.md).

- **`NO_COLOR`**\
  If it is set and not empty, there are no colors but those of `--color=always`.

- **`HOME`**, **`XDG_CONFIG_HOME`**\
  Where fd/ignore and the settings of git are.

- **`TZ`**\
  The zone for the times of `--changed-within` and `--changed-before`.

## Exit status

0 if all went well, also if nothing was found. 1 if something failed, if a command of `-x` or `-X` did, or if `-q` found nothing. 2 for wrong options.

## Notes

Names are shown as they are, also those with control characters or an LF in them. In a script, use `-0` with xargs `-0`, or `-x`.

A tree can change while fd reads it. What is gone when fd gets there is not shown, and is no error.

## Related

[find(1)](find.md), [rg(1)](rg.md), [locate(1)](locate.md), [xargs(1)](xargs.md), [dircolors(1)](dircolors.md)

[Manual page](../../userland/man/pages/man1/fd.1) · [All commands](README.md)
