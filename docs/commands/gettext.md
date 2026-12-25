<!-- Written by `python3 scripts/command-pages.py` from userland/man/pages/man1/gettext.1. Do not edit it by hand. -->

# gettext

Translate a message for a shell script.

Compared with **GNU gettext 0.23.1**, the version in Debian 13, in 55 of its [57 test cases](../../userland/gettext/suite).

> [!NOTE]
> **Limits:** The character sets are those of [iconv(1)](iconv.md). In any other set, nothing is translated, and a catalog in such a set is skipped. So are a damaged catalog, and one of more than 16 MiB.

**On this page:** [Examples](#examples) · [Usage](#usage) · [Options](#options) · [Environment](#environment) · [Files](#files) · [Notes](#notes) · [Exit status](#exit-status) · [Related](#related)

## Examples

Print a text in the user's language, or as it is without a translation.

```sh
gettext -s 'Backup finished'
```

Name the directory of the translations, and print a text of the program backup in French.

```
export TEXTDOMAINDIR=$HOME/locale
LANG=fr_FR.UTF-8 gettext backup 'Backup finished'
```

Use a translation in a message of a script.

```sh
echo "$(gettext backup 'Files copied:') $count"
```

## Usage

```
gettext [-eE] [-d TEXTDOMAIN] [-c CONTEXT] [TEXTDOMAIN] MSGID
gettext -s [-eEn] [-d TEXTDOMAIN] [-c CONTEXT] [MSGID ...]
```

Print the translation of MSGID without a newline. It comes from a message catalog for the user's language. Without a translation, print MSGID itself.

Options end at the first operand.

## Options

- **`-s`**, **`--shell-script`**\
  Print every MSGID with a space between them, and then a newline.

- **`-n`**\
  With `-s`, leave out the newline.

- **`-e`**\
  Expand these escapes in MSGID before it is looked up: \\a, \\b, \\f, \\n, \\r, \\t, \\v, \\\\, and a backslash with one to three octal digits. \\c prints nothing and leaves out the newline of `-s`. A NUL byte ends that MSGID. Escapes in a translation stay as they are.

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

[echo(1)](echo.md), [envsubst(1)](envsubst.md), [ngettext(1)](ngettext.md), [printf(1)](printf.md)

[Manual page](../../userland/man/pages/man1/gettext.1) · [All commands](README.md)
