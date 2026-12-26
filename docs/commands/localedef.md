<!-- Written by `python3 scripts/command-pages.py` from userland/man/pages/man1/localedef.1. Do not edit it by hand. -->

# localedef

Compile a locale, or change the archive of locales.

Compared with **GNU C Library 2.41**, the version in Debian 13, in all of its [13 test cases](../../userland/localedef/suite).

> [!NOTE]
> See [Limits](#limits) for what is missing or different.

**On this page:** [Examples](#examples) · [Usage](#usage) · [Options](#options) · [Limits](#limits) · [Environment](#environment) · [Exit status](#exit-status) · [Notes](#notes) · [Related](#related)

## Examples

Make the French locale, in UTF-8.

```sh
localedef -i fr_FR -f UTF-8 fr_FR.UTF-8
```

Make one with another character set, in a directory of your own.

```sh
localedef -i fr_FR -f ISO-8859-15 ./locales/fr_FR@euro
```

Use the locale from there.

```
LOCPATH=$PWD/locales LC_ALL=fr_FR@euro locale -k LC_TIME
```

## Usage

```
localedef [OPTION ...] [-i SOURCE] [-f MAP] NAME
localedef [OPTION ...] --add-to-archive DIR ...
localedef [OPTION ...] --delete-from-archive NAME ...
localedef [OPTION ...] --list-archive [FILE]
```

Read the source of a locale, and write its twelve compiled categories. The files have the format of the GNU C library, so programs built with that library can use a locale that this command compiled, and [locale(1)](locale.md), [iconv(1)](iconv.md), and [gettext(1)](gettext.md) read the locales that Debian installs.

A NAME with a slash is the directory to write. Its parent must exist. Any other name is a locale to add to `/usr/lib/locale/locale-archive`. The part of the name after the dot is written as the C library looks for it, so `fr_FR.UTF-8` becomes `fr_FR.utf8`. A name without that part is added a second time with it.

A source has one section for each category, from its `LC_` name to END and that name. A section holds either a line with copy and the name of another locale in quotes, or keywords with their values. POSIX defines the format in the chapter Locale. `LC_CTYPE` also accepts include of a file with `translit_start`, class, charclass, map, charconv, and ranges in steps of two (..(2)..). `LC_COLLATE` also accepts script, section-symbol, symbol-equivalence, reorder-after, `codepoint_collation`, and the conditionals define, undef, ifdef, ifndef, else, and endif.

## Options

- **`-i SOURCE`**, **`--inputfile=SOURCE`**\
  Read SOURCE. A name without a slash is looked for in the current directory, and then in the directories below. A dash or no option means the standard input.

- **`-f MAP`**, **`--charmap=MAP`**\
  Use a character map. A name without a slash is looked for in the current directory, in the directories below, and then among the character sets that are built in. [iconv(1)](iconv.md) lists those. The set of a locale cannot be one whose bytes for ASCII are other characters, such as EBCDIC, nor one with shifts or wide units, such as ISO-2022-JP, UTF-7, UCS-2, UTF-16, and UTF-32. The default is `ANSI_X3.4-1968`.

- **`-u FILE`**, **`--repertoire-map=FILE`**\
  Read the code points of symbolic names.

- **`-A FILE`**, **`--alias-file=FILE`**\
  Give the locale the other names that FILE, a list of aliases and names, has for it. Only the archive holds them.

- **`-c`**, **`--force`**\
  Write the locale even if the source has errors.

- **`-v`**, **`--verbose`**, **`--posix`**\
  Write more warnings, among them one for each keyword without a value. With `--list-archive`, write the size, the place, the number of users, and the MD5 checksum of each file.

- **`--quiet`**\
  Write no warnings, and no errors that do not belong to a line of a source.

- **`--warnings=LIST`**, **`--no-warnings=LIST`**\
  Turn on or off the warnings in LIST, separated by commas. The names are ascii, for a character set without all of ASCII, and intcurrsym, for an international currency symbol that is not in ISO 4217. Other names are ignored.

- **`--big-endian`**, **`--little-endian`**\
  Choose the order of the bytes in the files. The default is that of this machine, and its C library reads no other. An archive has one order, and each command that lists or changes it needs the option for that order.

- **`--no-archive`**\
  Write NAME as a directory under `/usr/lib/locale`.

- **`--no-hard-links`**\
  Write each file of a directory by itself. Without this option, a file that is the same as the one of another locale in the same place is a link to it.

- **`--prefix=DIR`**\
  Use DIR/usr/lib/locale. Sources and maps are still read from their own directories.

- **`--add-to-archive`**\
  Add directories that were compiled before, each by its last part.

- **`--delete-from-archive`**\
  Remove locales. A name that is not there is reported, and is no error.

- **`--list-archive`**\
  Write the names in the archive, or in FILE.

- **`--replace`**\
  Replace a locale that is in the archive. Without this option, it is kept.

- **`-?`**, **`--help`**, **`--usage`**, **`-V`**, **`--version`**\
  Show the options, the synopsis, or the release.

## Limits

- reorder-sections-after and more than 32 levels of weights are refused.
- A name of a character that is in neither the character map nor the repertoire map is skipped without a word. A repertoire map that is not found is not reported.
- Where a list of names in `LC_TIME` is too short, only its own line is reported.
- `--verbose` does not write the sizes of the tables of `LC_CTYPE`.
- A category that is copied from another locale does not change the `LC_CTYPE` of the locale. The GNU localedef writes the `LC_CTYPE` of that other locale for some locales in character sets other than UTF-8, such as `fr_CH`.

## Environment

- **`I18NPATH`**\
  Directories, separated by colons, to search before `/usr/share/i18n`. The subdirectories locales, charmaps, and repertoiremaps hold the files of each kind. A file can be compressed with [gzip(1)](gzip.md).

- **`POSIXLY_CORRECT`**\
  The same as `--posix`.

## Exit status

- **`0`**\
  The locale was written without a warning, or the archive was read or changed.

- **`1`**\
  The locale was written with warnings, or the archive cannot be read or changed.

- **`4`**\
  There were errors, and no locale was written, or an option is wrong.

- **`255`**\
  A directory was not added to the archive.

## Notes

The archive is written to a new file that takes the place of the old one. Programs that have the old one open can go on using it, and a crash leaves one of the two. The new file has the owner and the mode of the old one. An archive that was not there before can be read by everyone, whatever the umask is.

A NAME that is a symbolic link, or a directory whose `LC_MESSAGES` is one, is refused, because the files behind the link can be those of another locale. The GNU localedef writes over them.

A locale without `LC_COLLATE` has no character set in that category, as with the GNU localedef. So neither the C library nor [locale(1)](locale.md) accepts it for `LC_ALL` under a name with a character set, such as `xx_YY.UTF-8`. A section with only the line `codepoint_collation` is enough.

In the `ISO_6937` that is built in, a letter with an accent has two bytes. The map file of that name in Debian doesn't give that length, so with it both programs report those letters as too long, and make a locale without them.

As in the GNU localedef, the weights of UNDEFINED and the value of `coll_weight_max` are read and change nothing.

## Related

[gettext(1)](gettext.md), [iconv(1)](iconv.md), [locale(1)](locale.md)

[Manual page](../../userland/man/pages/man1/localedef.1) · [All commands](README.md)
