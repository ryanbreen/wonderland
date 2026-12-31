<!-- Written by `python3 scripts/command-pages.py` from userland/man/pages/man1/man.1. Do not edit it by hand. -->

# man

Read manual pages or search their summaries.

Compared with **man-db 2.13.1**, the version in Debian 13, in 106 of its [119 test cases](../../userland/man/suite).

> [!NOTE]
> See [Limits](#limits) for what is missing or different.

**On this page:** [Examples](#examples) · [Usage](#usage) · [Options that find pages](#options-that-find-pages) · [Other things to do](#other-things-to-do) · [Options for the text](#options-for-the-text) · [Other options](#other-options) · [Environment](#environment) · [Character sets](#character-sets) · [Languages](#languages) · [Exit status](#exit-status) · [Limits](#limits) · [Related](#related)

## Examples

```sh
man 5 passwd
man -a printf
man -K -w 5 passwd
man -l ./draft.1
man --nh --nj ls | head
man -Tpdf ls >ls.pdf
man -H 7 signal
```

Make the index of a hierarchy of your own, and search the summaries in it. Without an index `-k` and `-f` find nothing.

```
export MANPATH=$HOME/man:
mandb $HOME/man
man -k 'keyboard|console'
man -f ed ex
```

## Usage

```
man [OPTION...] [SECTION] PAGE...
man -k [OPTION...] REGEX...
man -K [OPTION...] [SECTION] TEXT...
man -f [OPTION...] NAME...
man -l [OPTION...] FILE...
man -w [OPTION...] [[SECTION] PAGE...]
```

Show the manual page with the name PAGE. On a terminal it opens in a pager, and otherwise man writes the text to standard output, without fonts.

A section selects one kind of page: 1 has commands, 2 system calls, 3 library functions, 4 devices, 5 file formats, 6 games, 7 conventions and other subjects, and 8 system administration. Without one, man shows the first match in the order 1, n, l, 8, 3, 0, 2, 3type, 3posix, 3pm, 3perl, 3am, 5, 4, 9, 6, and 7. PAGE may also be passwd.5 or [passwd(5)](passwd.5.md).

When PAGE is followed by another word and there is a page for both, joined with a hyphen or an underscore, man shows that one: man git diff is man git-diff.

A PAGE with a slash in it is a file.

Options may also follow a PAGE. The original takes them for the names of pages there.

Pages may use the macros of man(7) or mdoc(7), tables of [tbl(1)](tbl.md), equations of [eqn(1)](eqn.md), and pictures of [pic(1)](pic.md). They may be compressed with [gzip(1)](gzip.md), [bzip2(1)](bzip2.md), [xz(1)](xz.md), [zstd(1)](zstd.md), or compress, which their names end with, as in ls.1.gz. A link to a page may have a name without that end, or with another one: what is in the file counts.

## Options that find pages

- **`-a`**, **`--all`**\
  Show each match in turn. Before each one after the first, man asks: Return shows it, Control-D goes on to the next, and Control-C ends man.

- **`-e`**, **`--extension=EXT`**\
  Find only pages whose extension is EXT, with or without its section: 3pm or pm.

- **`-I`**, **`--match-case`**\
  Tell capital and small letters apart in names.

- **`-i`**, **`--ignore-case`**\
  Do not tell them apart, which is the default. A name in the same case comes first.

- **`-L`**, **`--locale=LOCALE`**\
  Look for translated pages for LOCALE, in directories such as de/man1.

- **`-M`**, **`--manpath=PATH`**\
  Search these colon-separated hierarchies, instead of MANPATH.

- **`-m`**, **`--systems=SYSTEM[,...]`**\
  Search the pages of other systems, in directories with their names below each hierarchy. The name man means this system's own.

- **`--names-only`**\
  Compare the pattern of `--regex` or `--wildcard` with names only.

- **`--no-subpages`**\
  Do not join PAGE with the word after it.

- **`--regex`**\
  Show every page with a name or summary that matches the extended regular expression PAGE.

- **`-s`**, **`-S`**, **`--sections=LIST`**\
  Search these sections in this order, separated by commas or colons.

- **`--wildcard`**\
  Show every page whose whole name matches the shell pattern PAGE, or a word of whose summary does.

## Other things to do

- **`-f`**, **`--whatis`**\
  Show the summary for each NAME, as [whatis(1)](whatis.md) does.

- **`-K`**, **`--global-apropos`**\
  Show each page whose source has TEXT, or with `--regex` a match for it. Every page is read, so give a SECTION when you can.

- **`-k`**, **`--apropos`**\
  Find names and summaries that match, as [apropos(1)](apropos.md) does.

- **`-l`**, **`--local-file`**\
  Show these files. A FILE of `-` is standard input.

- **`-R`**, **`--recode=ENCODING`**\
  Write a page's source in this character set, without the bytes that are no text in the page's own (see [Character sets](#character-sets)). The line that names the page's set names the new one.

- **`-w`**, **`--path`**, **`--where`**, **`--location`**\
  Write the name of the page's file. Without PAGE, write the search path.

## Options for the text

- **`-7`**, **`--ascii`**\
  Accepted for compatibility, without an effect. For ASCII characters only, use `-E` ascii.

- **`-E`**, **`--encoding=ENCODING`**\
  Use this character set for the text, instead of the locale's. It does not say what the page itself is in.

- **`--no-hyphenation`**, **`--nh`**\
  Do not divide words at the end of a line, except at a hyphen that they have.

- **`--no-justification`**, **`--nj`**\
  Leave the right margin ragged.

- **`-P`**, **`--pager=PAGER`**\
  Show the text with this program, whose options may follow its name.

- **`-H`**, **`--html[=BROWSER]`**\
  Show the page in a web browser: BROWSER, or else the commands in the variable BROWSER. In one of these, %s stands for the name of the file with the page, which goes away when the browser ends, %c for a colon, and %% for a percent sign.

- **`-t`**, **`--troff`**\
  Write the page for a printer, in PostScript, or for the device of `-T`.

- **`-T`**, **`--troff-device[=NAME]`**\
  Write the page for a device of [groff(1)](groff.md), without a pager: ps, pdf, html, xhtml, utf8, latin1, or ascii. Without NAME it is ps.

- **`-X`**, **`--gxditview[=DPI]`**\
  Show the page in a window with gxditview, which has to be in PATH.

- **`-Z`**, **`--ditroff`**\
  Write what [troff(1)](troff.md) writes for the driver of a device, which is ps without `-T`.

- **`--warnings[=KIND,...]`**\
  Report problems of these kinds in the page, as `-w` of nroff does, and with a ! before a kind not those. Without a list the kind is mac. Problems are shown on standard error when the text does not go to a terminal, or when `MAN_KEEP_STDERR` is set.

- **`-p`**, **`--preprocessor=LIST`**\
  Prepare the page as these letters say, whatever its first line says: e is for [eqn(1)](eqn.md), p for [pic(1)](pic.md), and t for [tbl(1)](tbl.md), which is always used. The letters g, r, and v, for grap, refer, and vgrind, name programs that are not here.

- **`-r`**, **`--prompt=PROMPT`**\
  Set the prompt of [less(1)](less.md).

## Other options

- **`-C`**, **`--config-file=FILE`**\
  Read FILE instead of `~/.manpath`. See [manpath(5)](manpath.5.md).

- **`-D`**, **`--default`**\
  Forget the options before this one, such as those in MANOPT.

- **`-h`**, **`-?`**, **`--help`**\
  Show the help and exit.

- **`--usage`**\
  Show the synopsis and exit.

- **`-V`**, **`--version`**\
  Show the version and exit.

## Environment

- **`BROWSER`**\
  Commands for `-H`, separated by colons. The first one that works shows the page.

- **`GROFF_NO_SGR`**\
  When set, show bold and underlined text by overstriking, for a pager that gives them colors.

- **`LC_ALL`**, **`LC_CTYPE`**, **`LANG`**\
  The first of these that is not empty names the character set of the text, as in `en_US.UTF-8`. The default is ASCII. `LC_ALL`, `LC_MESSAGES`, and LANG choose translated pages.

- **`LESS`**, **`LESSCHARSET`**\
  man gives [less(1)](less.md) its prompt and options in LESS, with your own after them, and keeps your own in `MAN_ORIG_LESS` too. It sets LESSCHARSET when you have not.

- **`MANLESS`**\
  The prompt of [less(1)](less.md), without `-r`. In it, `$MAN_PN` stands for the page's name.

- **`MANOPT`**\
  Options to use before those of the command. A backslash keeps a space in a word.

- **`MANPAGER`**, **`PAGER`**\
  The pager, when there is no `-P`. MANPAGER comes first. The default is [less(1)](less.md).

- **`MANPATH`**\
  Search these colon-separated hierarchies. An empty part stands for the usual ones, which [manpath(1)](manpath.md) finds. A hierarchy holds pages such as man5/passwd.5, and an index of their summaries: the one that [mandb(8)](mandb.md) makes, or a whatis file.

- **`MANROFFSEQ`**\
  A list for `-p`.

- **`MANSECT`**\
  The sections to search without `-s`, separated by colons.

- **`MANWIDTH`**\
  The width of the text in columns, and without it COLUMNS. The default is that of the terminal, also when the text goes to a pipe or a file, or 80 without a terminal.

- **`MAN_KEEP_FORMATTING`**\
  When it is not empty, keep the fonts in output that is not to a terminal.

- **`MAN_KEEP_STDERR`**\
  When it is not empty, show the formatter's warnings on a terminal too.

## Character sets

A page may name its set in the first line, as [manconv(1)](manconv.md) shows. Without that, a page that is valid UTF-8 is taken as such. Any other one is from before UTF-8, and is taken to be in the set that its language had, by the folder that holds its man1:

```
ja       EUC-JP          cs hr hu pl ro sk sl csb   ISO-8859-2
ko       EUC-KR          mk sr                      ISO-8859-5
zh_TW    BIG5            el                         ISO-8859-7
zh_HK    BIG5-HKSCS      tr                         ISO-8859-9
zh       GBK             lt lv ltg                  ISO-8859-13
vi       TCVN5712-1      ru                         KOI8-R
be bg    CP1251          uk                         KOI8-U
```

Every other one has ISO-8859-1. A folder's name may have a country and a set as well, as in `zh_CN` and `ja_JP.SJIS`, and a set there is the one that counts. A FILE whose folders do not end in man/man1, man/LANGUAGE/man1, or LANGUAGE/man1, for any section, is taken to be in the language of `-L` or of the environment. The original does all of this only in a locale with an old set, and in one with UTF-8 it takes every page to be in UTF-8.

## Languages

A page in a folder of its language, such as man/fr/man1, is set by the rules of that language, whatever the environment says. For Chinese, Czech, French, German, Italian, Japanese, and Swedish, these are the title of the section, the space after a sentence, and where a line may end. Words are divided in French and German pages, and in those without a language, whose text is English. [nroff(1)](nroff.md) names the differences from the original.

## Exit status

0 when each page was shown, 1 for a usage or configuration error, 2 for a file that could not be read or a wrong expression, 3 when the formatter or the pager failed, and 16 when nothing matched. It is also 3 when a picture had a mistake and was left out, and the rest of the page is shown. When some pages are missing and others fail, the status is that of the failure. With `-l`, the status is that of the last file.

## Limits

These options are refused with an error: `-c`, `-d`, `-u`, `-W`, and `--location-cat`. Pages that [catman(8)](catman.md) has formatted ahead of time are not used.

There is no device for TeX's dvi, and `-X` gives gxditview the page as it is for paper.

Graphs, bibliographies, and program listings, which other systems prepare with grap, refer, and vgrind, are not formatted. man shows the rest of the page, with their source in it, and names the program on standard error.

A page that starts with a `.so` request is another name for the page in the request. man shows only that page, and `-w` names it, even when the first one has text of its own after the request. That is the original's way too. Use `-l` with the file to see all of it. When the page in the request is missing, man says so and treats the first one as missing.

Any other `.so` request puts a file in the page. Its name is one such as man1/ls.1 in the hierarchy of the page or in another one of the search path, or one such as ls.1, which is found in the directory of its section. With `-l`, and for a PAGE with a slash in it, the current directory comes first. A request whose file is missing is reported, and the rest of the page is shown.

Somebody else can have written a page, so what it names must be a regular file below the hierarchy of the page, or, for `.so`, below another one of the search path. This holds for the requests `.so`, `.cf`, and `.trf`, for include of eqn, for copy of pic, and for pictures. An absolute name, a name with .. in it, and a link that lead elsewhere are errors, and the rest of the page is shown. A page that is itself a link to a file elsewhere is shown.

The hierarchy of a file that was given itself is the folder above the one of its section, such as man1, man3p, or mann, and for any other file it is its own folder. A home folder, /, and the folders for temporary files, such as `/tmp`, are none, so a page that lies directly in one of these includes nothing from there, however its name was written. Neither does a page from standard input. The hierarchies of `-M`, MANPATH, and the configuration count as they are given, even when one of them is such a folder.

With `-T` and `-H`, a page has no HTML, PostScript, or marks for pdf of its own, but for a place, an entry of the outline, and a link to an address of http, https, ftp, or mailto, or, in HTML, to a manual page. The rest is left out with a warning, and in HTML so are pictures from files. The variables of the environment, which \\V names, are empty for a page.

A loop in a page, or a macro that calls itself, ends with an error after some 20 million steps, and such a page is not shown. Each byte of a file that `.so`, `.cf`, `.trf`, include, or copy reads is a step, too. What a page writes and keeps, such as its strings, its tables, and its finished lines, has a limit as well, so that no page takes more than 256 MB of memory. No real page comes near either of them.

A page may begin with a byte order mark. In the original, the line behind one does not name the programs that prepare the page, so its tables and pictures stay as they are written.

The text of a compressed page, and of a page with the files that it includes, may be 64 MiB at most, so that a small file cannot use up the memory. Text past column 32,766 is left out, as the original does.

Control characters in a page are left out of the text, so a page cannot send commands to the terminal. Nor can it run programs or write files. On a terminal, messages show such characters in a page or in its file name as codes. The prompt of [less(1)](less.md) does too, and has a question mark for a dollar sign, which would end it. Only `-R` writes a page's source as it is.

## Related

[apropos(1)](apropos.md), [groff(1)](groff.md), [less(1)](less.md), [manpath(1)](manpath.md), [nroff(1)](nroff.md), [whatis(1)](whatis.md), [manpath(5)](manpath.5.md), [mandb(8)](mandb.md)

[Manual page](../../userland/man/pages/man1/man.1) · [All commands](README.md)
