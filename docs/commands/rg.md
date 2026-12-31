<!-- Written by `python3 scripts/command-pages.py` from userland/man/pages/man1/rg.1. Do not edit it by hand. -->

# rg

Look for text in a tree of files.

Compared with **ripgrep 14.1.1**, the version in Debian 13, in 191 of its [197 test cases](../../userland/rg/suite).

> [!NOTE]
> See [Limits](#limits) for what is missing or different.

**On this page:** [Examples](#examples) · [Usage](#usage) · [Options](#options) · [Files that are searched](#files-that-are-searched) · [Pattern syntax](#pattern-syntax) · [Environment](#environment) · [Exit status](#exit-status) · [Notes](#notes) · [Limits](#limits) · [Related](#related)

## Examples

Every TODO of the project.

```sh
rg TODO
```

Functions by name, in Python files only.

```sh
rg -tpy -w 'def (get|set)_\w+' src
```

Rename something in all files that have it.

```sh
rg -l old_name | xargs sed -i 's/\bold_name\b/new_name/g'
```

Show only two groups, the other way round.

```sh
rg -or '$2 $1' '(\w+), (\w+)' names
```

Look into hidden and ignored files too.

```sh
rg -uu password /etc
```

List files, and search none.

```sh
rg --files -g '*.md' -g '!docs/**'
```

Search packed logs as well.

```sh
rg -zi error /var/log
```

Show all, with some words in color.

```sh
make 2>&1 | rg --passthru -i warning
```

## Usage

```
rg [OPTION]... PATTERN [PATH]...
rg [OPTION]... --files [PATH]...
```

Show the lines that PATTERN matches, in each file PATH and in all files of each folder PATH. Without a PATH, search the current folder, or standard input if it is a file or a pipe. `-` is standard input.

rg knows what belongs to a project: it passes over what `.gitignore` names, hidden files, and binary files. Several threads work at once. On a terminal, the lines of a file stand below its name, with numbers and colors. In a pipe or a file, each line starts with the name when more than one file is searched, as [grep(1)](grep.md) has it.

## Options

Of options that say the opposite, the last one counts.

### What to look for

- **`-e`**, **`--regexp=PATTERN`**\
  Look for PATTERN. With more than one, a line matches if one of them does. A PATTERN here can start with `-`.

- **`-f`**, **`--file=FILE`**\
  Look for each line of FILE as a pattern. `-` is standard input.

- **`-F`**, **`--fixed-strings`**\
  Patterns are plain texts.

- **`-i`**, **`--ignore-case`**\
  Letters match in either case.

- **`-s`**, **`--case-sensitive`**\
  Letters match only as they are (the default).

- **`-S`**, **`--smart-case`**\
  As `-i`, unless a pattern has a capital letter.

- **`-w`**, **`--word-regexp`**\
  Take only matches with no part of a word on either side.

- **`-x`**, **`--line-regexp`**\
  Take only matches that are a whole line.

- **`-v`**, **`--invert-match`**\
  Look for lines without a match.

- **`-U`**, **`--multiline`**\
  A match can go over the ends of lines.

- **`--multiline-dotall`**\
  With `-U`, a . matches the end of a line too.

- **`-P`**, **`--pcre2`**\
  Patterns as Perl has them, with look-around and references to groups. [Pattern syntax](#pattern-syntax) says more.

- **`--engine=ENGINE`**\
  default is the engine of its own, pcre2 the one of `-P`, and auto takes `-P` only for a pattern that needs it.

- **`--auto-hybrid-regex`**\
  The same as `--engine=auto`.

- **`--no-unicode`**\
  Classes and case are those of ASCII alone.

- **`--crlf`**\
  Take CR LF as the end of a line too, so that \$ matches before it.

- **`--null-data`**\
  Take NUL as the end of a line, and not LF.

- **`--stop-on-nonmatch`**\
  Leave a file at the first line without a match after one with a match.

- **`-m`**, **`--max-count=N`**\
  Leave a file after N lines with a match. 0 finds nothing.

- **`--regex-size-limit=N`**, **`--dfa-size-limit=N`**\
  These are read and do nothing.

### Where to look

- **`-g`**, **`--glob=GLOB`**\
  Search only files that match GLOB, or with ! before it no files that do. Of more than one, the last that matches counts. With a slash at its start or in it, it counts from the current folder.

- **`--iglob=GLOB`**\
  As `-g`, in either case of letters.

- **`--glob-case-insensitive`**\
  Take every `-g` as an `--iglob`.

- **`-t`**, **`--type=TYPE`**\
  Search only files of TYPE. With all, search only files of any known type. `--type-list` shows the types.

- **`-T`**, **`--type-not=TYPE`**\
  Search no files of TYPE.

- **`--type-add=TYPE:GLOB`**\
  Add GLOB to TYPE for this run, or make a new type. TYPE:include:OTHER,... adds the globs of other types.

- **`--type-clear=TYPE`**\
  Take all globs away from TYPE for this run.

- **`--type-list`**\
  Show the types and their globs.

- **`--files`**\
  Show the files that would be searched.

- **`-d`**, **`--max-depth=N`**\
  Go no more than N folders down.

- **`--max-filesize=SIZE`**\
  Pass over files with more than SIZE bytes, but not over a PATH that is a file. SIZE can end with K, M, or G, for 1024 bytes and its powers.

- **`--one-file-system`**\
  Stay on the file system of each PATH.

- **`-L`**, **`--follow`**\
  Follow links.

- **`-.`**, **`--hidden`**\
  Search hidden files too.

- **`--no-ignore`**\
  Read no ignore files at all.

- **`--no-ignore-dot`**\
  Do not read `.ignore` and `.rgignore`.

- **`--no-ignore-exclude`**\
  Do not read `.git/info/exclude`.

- **`--no-ignore-files`**\
  Do not read the files of `--ignore-file`.

- **`--no-ignore-global`**\
  Do not read the global ignore file of git.

- **`--no-ignore-parent`**\
  Do not read the ignore files of folders above the PATH.

- **`--no-ignore-vcs`**\
  Do not read `.gitignore` and the other files of git.

- **`--no-require-git`**\
  Heed `.gitignore` outside a repository too.

- **`--ignore-file=FILE`**\
  Read FILE as if it were a `.gitignore`.

- **`--ignore-file-case-insensitive`**\
  Match the lines of ignore files in either case of letters.

- **`-u`**, **`--unrestricted`**\
  Pass over less: once, the same as `--no-ignore`; twice, `--hidden` too; three times, `--binary` too.

- **`--binary`**\
  Search binary files, and end each with a message at its first match. [Files that are searched](#files-that-are-searched) says what is binary.

- **`-a`**, **`--text`**\
  Search binary files as if they were text.

- **`-E`**, **`--encoding=NAME`**\
  The files have the encoding NAME, such as latin1, utf-16le, `shift_jis`, or euc-kr. auto, the default, looks for the mark of UTF-8 or UTF-16 at the start of a file, and none searches the bytes as they are.

- **`-z`**, **`--search-zip`**\
  Search what is in gz, bz2, xz, lz4, lzma, br, zst, and Z files.

- **`--pre=COMMAND`**\
  Run COMMAND with the path of each file as its argument and the file as its input, and search what it prints. It is no shell command, but a program.

- **`--pre-glob=GLOB`**\
  Run the COMMAND of `--pre` only for files that match GLOB, and search the others as they are.

### What to show

- **`-A`**, **`--after-context=N`**\
  Show N lines after each match too.

- **`-B`**, **`--before-context=N`**\
  Show N lines before each match too.

- **`-C`**, **`--context=N`**\
  Show N lines before and after each match too.

- **`--passthru`**\
  Show all lines. Matches still have their colors.

- **`-o`**, **`--only-matching`**\
  Show only what matched, each match on its own line.

- **`-r`**, **`--replace=TEXT`**\
  Show TEXT in place of each match. `$1` or `${1}` is the first group, `$name` or `${name}` a named one, `$0` the match, and `$$` a dollar sign. A name is as long as it can be, so `$1x` is the group 1x. No file changes.

- **`-c`**, **`--count`**\
  Show for each file how many lines match, and not the lines.

- **`--count-matches`**\
  Show for each file how many matches it has.

- **`--include-zero`**\
  With `-c`, show files without a match too.

- **`-l`**, **`--files-with-matches`**\
  Show only the names of files with a match.

- **`--files-without-match`**\
  Show only the names of files without a match.

- **`-q`**, **`--quiet`**\
  Show nothing, and stop at the first match. The exit status tells.

- **`-n`**, **`--line-number`**\
  Show the numbers of lines. On a terminal this is the default.

- **`-N`**, **`--no-line-number`**\
  Show no numbers of lines.

- **`--column`**\
  Show the column of the first match of each line, counted in bytes from 1.

- **`-b`**, **`--byte-offset`**\
  Show where each line is in its file, counted in bytes from 0. With `-o`, where each match is.

- **`-H`**, **`--with-filename`**\
  Show the name of the file at each line. For more than one file this is the default.

- **`-I`**, **`--no-filename`**\
  Show no names of files.

- **`--heading`**\
  Show the name of a file once, above its lines. On a terminal this is the default.

- **`--no-heading`**\
  Show the name at each line.

- **`--vimgrep`**\
  Show a line for each match, with the name, the line, and the column, as editors read it.

- **`--json`**\
  Write messages in JSON, one on each line: begin, match, context, end, and summary. Text that is not UTF-8 stands there in base64.

- **`--stats`**\
  Show at the end how much was searched and found.

- **`--trim`**\
  Leave out the blanks at the start of lines.

- **`-M`**, **`--max-columns=N`**\
  Show no line that is longer than N bytes, but only that there is one.

- **`--max-columns-preview`**\
  With `-M`, show the start of a long line.

- **`-0`**, **`--null`**\
  Write a NUL after each name of a file, for xargs `-0`.

- **`--color=WHEN`**\
  WHEN is auto, for a terminal only, always, never, or ansi, which is the same as always.

- **`--colors=PART:STYLE`**\
  Set the colors of a PART: path, line, column, or match. STYLE is fg: or bg: with a color, by name, by number from 0 to 255, or as three numbers with commas, or style: with bold, intense, underline, or no in front of one of them. none takes all away. An example is match:fg:magenta.

- **`-p`**, **`--pretty`**\
  The same as `--color=always` `--heading` `-n`.

- **`--context-separator=TEXT`**\
  Show TEXT between groups of lines, in place of `--`.

- **`--no-context-separator`**\
  Show nothing there.

- **`--field-match-separator=TEXT`**, **`--field-context-separator=TEXT`**\
  Show TEXT after names and numbers, in place of : for matches and `-` for the lines around them.

- **`--path-separator=C`**\
  Show the character C in place of each slash of a name.

- **`--sort=ORDER`**\
  Show the files by path, modified, accessed, or created. Then one thread does it all. By path, each PATH keeps its place. none is the default, and the order is that in which the threads end.

- **`--sortr=ORDER`**\
  As `--sort`, from the last to the first.

- **`--no-messages`**\
  Do not say which files cannot be read.

- **`--no-ignore-messages`**\
  Do not say what is wrong in ignore files.

### Other

- **`-j`**, **`--threads=N`**\
  Use N threads. With 0, the default, there is one for each processor, and at most 8.

- **`--line-buffered`**\
  Write each line at once.

- **`--block-buffered`**\
  Write much at once.

- **`--mmap`**, **`--no-mmap`**\
  These are read and do nothing.

- **`--no-config`**\
  Do not read the file of settings.

- **`--pcre2-version`**\
  Say what matches the patterns of `-P`.

- **`-h`**, **`--help`**\
  Show this help.

- **`-V`**, **`--version`**\
  Show the version.

## Files that are searched

A file that is named on the command line is always searched. In a folder, these are left out:

- **`Ignored files`**\
  A line of an ignore file is a glob, as gitignore(5) describes it. With a slash at the end it is for folders only, with another slash it counts from the folder of the file, \*\* is any number of folders, and with ! before it, it takes a file in again. The last line that matches counts. `.rgignore` counts more than `.ignore`, that more than `.gitignore`, and that more than `.git/info/exclude`, whatever folders they are in. Of two with one name, the deeper one counts more. They are read up to the root, but those of git only up to the folder with `.git`. Then comes the file that core.excludesFile names in the settings of git, or `~/.config/git/ignore`, and after it the FILE of `--ignore-file`. The lines of these two count from the current folder. Those of git count only in a repository, or with `--no-require-git`.

- **`Hidden files`**\
  Names that start with a dot, unless an ignore file takes them in with a !.

- **`Other files`**\
  Those that `-g` and `-t` leave out. A `-g` that matches counts more than any ignore file.

- **`The output`**\
  The file that standard output goes to, so that rg does not find what it writes.

- **`Links`**\
  What a link leads to is searched only with `-L`. A link that leads to a folder above it is told, and not followed.

- **`Binary files`**\
  A file with a NUL byte is binary. When rg meets one, it leaves the file, and if there was a match before, a line says so. `--binary` goes on to the first match. For a file named on the command line, that is the default. `-a` takes it as text.

A file with the mark of UTF-16 is searched as text.

## Pattern syntax

Patterns are regular expressions, and the time that they need grows only with the length of the text. The first alternative that matches counts, not the longest.

- **`. \. ^ $`**\
  Any character but the end of the line, a dot, and the start and the end of a line.

- **`[a-z] [^a-z] [[:alpha:]] [a-z&&[^b]] [\w--\d] [a-c~~b-d]`**\
  Classes, and what is in both, in the first only, or in one of them.

- **`\d \s \w \D \S \W`**\
  Digits, blanks, letters of words, and what is not one of them, in all of Unicode.

- **`\pL \p{Greek} \p{sc=Greek} \P{Lu}`**\
  Characters by category, script, or property of Unicode, and all others.

- **`x* x+ x? x{2} x{2,} x{2,5}`**\
  Repeated, and as much as possible. With ? after it, as little as possible.

- **`(x) (?:x) (?P<name>x) (?<name>x) x|y`**\
  A group, one without a number, a named one, and alternatives.

- **`(?i) (?i:x) (?m) (?s) (?R) (?U) (?x) (?-u)`**\
  Flags, from here on or for one group: either case, ^ and \$ at each line, . for the end of a line too, CR LF as the end of lines, \* and \*? the other way round, blanks and # comments in the pattern, and bytes in place of characters.

- **`\b \B \b{start} \b{end} \b{start-half} \b{end-half} \A \z`**\
  The edge of a word, no edge, the start and the end of a word, half of them, and the start and the end of the text.

- **`\t \n \r \x7F \x{10FFFF} \u007F`**\
  Characters by name and by number. \\n needs `-U`.

With `-P` there are also (?=x), (?!x), (?\<=x), (?\<!x), \\1, (?>x), and what else pcre2 of Wonderland's grep `-P` knows. Such a pattern can need very much time for some texts, so rg gives up and says so after a fixed number of steps.

## Environment

- **`RIPGREP_CONFIG_PATH`**\
  A file with one argument on each line, such as `--smart-case` or `--glob=!*.min.js`. They come before those of the command line. Empty lines and those that start with # are passed over.

- **`HOME`**, **`XDG_CONFIG_HOME`**\
  Where the settings of git and its global ignore file are.

- **`TERM`**, **`NO_COLOR`**\
  Without a TERM, with `TERM=dumb`, or if `NO_COLOR` is set, there are no colors but those of `--color=always`.

## Exit status

0 if there was a match, 1 if there was none, and 2 if something went wrong. It is 2 too if no PATH is given and no file is left to search. With `-q`, a match counts more than an error.

## Notes

With more than one thread, the order of the files can differ from run to run. The lines of a file stay together.

A file of 8 MB or more that is searched alone is divided among the threads, unless an option such as `-C`, `-v`, or `--json` needs it in one piece. With `-U` the threads read it into memory, as a whole, and one of them searches it.

Names and lines are shown as they are. `--json` is the form for programs.

## Limits

`--debug`, `--trace`, `--generate`, `--hostname-bin`, `--hyperlink-format`, and `--pcre2-unicode` are refused. `--mmap`, `--regex-size-limit`, and `--dfa-size-limit` are read and do nothing: files are read in blocks, and a pattern has fixed bounds, after which it is too large. \\p{Age}, and the edges of sentences and lines of Unicode, are not known. `--crlf` has no effect on \$ with `-U`. An edge of a word in Unicode cannot stand in a pattern with `(?-u)` bytes.

A few rare cases differ from the original, whose version is in the first row: how `-U` counts lines with `-v`, where ^ and \\b hold after an earlier match with `-U`, whether a word ends at a byte that is not UTF-8, what `-P` matches at the end of a line with `--crlf`, an empty match beside a CR, a CR that ends a file, an empty match that \\K leaves, how many bytes `--stats` counts with `-m` or in a binary file, what is shown of a damaged packed file before its error, and which lines `-B`, `-C`, and `--passthru` show beside the NUL of a binary file. An error in a pattern with `-P` comes without its place. When the reader of a pipe leaves, rg ends with status 0. A pattern in an ignore file above the PATH counts as gitignore(5) says, however the PATH is written.

## Related

[grep(1)](grep.md), [fd(1)](fd.md), [find(1)](find.md), [sed(1)](sed.md), [xargs(1)](xargs.md)

[Manual page](../../userland/man/pages/man1/rg.1) · [All commands](README.md)
