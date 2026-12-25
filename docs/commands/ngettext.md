<!-- Written by `python3 scripts/command-pages.py` from userland/man/pages/man1/ngettext.1. Do not edit it by hand. -->

# ngettext

Translate a message that depends on a number.

Compared with **GNU gettext 0.23.1**, the version in Debian 13, in 38 of its [40 test cases](../../userland/ngettext/suite).

> [!NOTE]
> **Limits:** The character sets are those of [iconv(1)](iconv.md). In any other set, nothing is translated, and a catalog in such a set is skipped. So are a damaged catalog, and one of more than 16 MiB.

**On this page:** [Examples](#examples) · [Usage](#usage) · [Options](#options) · [Environment](#environment) · [Files](#files) · [Notes](#notes) · [Exit status](#exit-status) · [Related](#related)

## Examples

Print the right form for a number, such as 1 file or 5 files.

```sh
printf "$(ngettext '%d file' '%d files' "$n")\n" "$n"
```

## Usage

```
ngettext [-eE] [-d TEXTDOMAIN] [-c CONTEXT] [TEXTDOMAIN] MSGID MSGID-PLURAL
         COUNT
```

Print the translation of MSGID in the form for COUNT, without a newline. It comes from a message catalog for the user's language, whose Plural-Forms field selects the form. A malformed field selects as English does.

Without a translation, or if the field divides by zero, print MSGID if COUNT is 1, and MSGID-PLURAL otherwise. A COUNT that is not a whole number counts as 99.

Options end at the first operand.

## Options

- **`-e`**\
  Expand these escapes in MSGID and MSGID-PLURAL: \\a, \\b, \\f, \\n, \\r, \\t, \\v, \\\\, and a backslash with one to three octal digits. A NUL byte ends the message. MSGID is looked up with its escapes expanded. Those in a translation stay.

- **`-E`**\
  Accepted for compatibility. Escapes stay as they are without `-e`.

- **`-d`**, **`--domain=TEXTDOMAIN`**\
  Look in the catalogs of TEXTDOMAIN. A TEXTDOMAIN operand comes before this option, and both come before the variable.

- **`-c`**, **`--context=CONTEXT`**\
  Look for the message that has this context in the catalog. It tells apart messages with the same text.

- **`-h`**, **`--help`**\
  Print a summary of the options.

- **`-V`**, **`--version`**\
  Print the release.

## Environment

- **`TEXTDOMAIN`**\
  The domain, if the command line names none.

- **`TEXTDOMAINDIR`**\
  The directory of the catalogs. The default is `/usr/share/locale`.

- **`LC_ALL`**, **`LC_MESSAGES`**, **`LANG`**\
  The first of these that is not empty names the locale, such as `fr_FR.UTF-8`. With C, POSIX, or C.UTF-8, and without any of them, nothing is translated.

- **`LANGUAGE`**\
  A list of languages with colons between them, such as sv:de. It replaces the locale's own language, unless nothing is translated. C ends the list.

- **`LC_ALL`**, **`LC_CTYPE`**, **`LANG`**\
  The first of these that is not empty gives the character set of the output. That is the one of the installed locale. If the locale is not installed, it is the one in its name, or UTF-8. With C and POSIX, and without any of them, it is ASCII.

- **`OUTPUT_CHARSET`**\
  The character set of the output, in place of that of the locale. [iconv(1)](iconv.md) lists those that are known.

- **`LOCPATH`**\
  Directories with compiled locales, separated by colons.

## Files

- **`TEXTDOMAINDIR/LOCALE/LC_MESSAGES/TEXTDOMAIN.mo`**\
  A catalog in the MO format of the GNU gettext manual, in either byte order. For `fr_FR.UTF-8`, LOCALE is `fr_FR.UTF-8`, `fr_FR.utf8`, `fr_FR`, fr.UTF-8, fr.utf8, and then fr. If a message is not in one catalog, the next one is tried.

- **`/usr/lib/locale`**\
  The installed locales, in directories and in locale-archive. See [localedef(1)](localedef.md).

## Notes

A character that the output's character set does not have is replaced as the locale says in `LC_CTYPE`, such as € by EUR, or by a question mark. In a locale that is not installed, only replacements in ASCII are known. A message without a possible replacement is not translated.

A locale does not have to be installed to select a language.

## Exit status

Exit 0 on success, and 1 after an error.

## Related

[gettext(1)](gettext.md), [printf(1)](printf.md)

[Manual page](../../userland/man/pages/man1/ngettext.1) · [All commands](README.md)
