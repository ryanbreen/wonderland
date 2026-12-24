# gettext fixtures

Capture with `bcapture --linux userland/gettext/suite`, with the image ID in
`golden/ORACLE`. The reference is gettext-base 0.23.1-2. The suites of `envsubst`
and `ngettext` use the same package.

Only `help` and `version` are manual.

## Catalogs

`fixtures/catalogs.json` is the same file here and in the suite of `ngettext`. The
catalogs were built from its `fr.po` and `pl.po` with the image's `msgfmt`:

| Directory | Options |
| --- | --- |
| `locale` | - |
| `big` | `--endianness=big` |
| `latin` | `--no-convert`, with `fr.po` changed to ISO-8859-1 |
| `cut` | -, and then cut to 36 bytes |

The image has the locale `fr_FR.UTF-8`, because the reference does not translate in
a locale that is not installed. `LANGUAGE` selects the other languages.

`fixtures/japanese.json`, also in both suites, has a catalog in Shift_JIS that a script
built from the format's description. The same messages in 12 East Asian sets, for 11
locales and 9 values of `OUTPUT_CHARSET`, gave no difference in 1,398 runs.

`fixtures/locale.json` has the same `locale`, and a locale `xx_YY` that the image's
`localedef -c -f ISO-8859-5` compiled from its `xy.src`. Its replacement for one letter is
in no other locale. The way to choose among replacements was observed with such locales:
the entry for the most characters comes first, then the first of its replacements that
the character set has, then the characters to leave out, and then the one for all others.

The format comes from the GNU gettext manual, "The Format of GNU MO Files". The
manual does not say how unusual input is treated. Those answers were observed by
running the reference on catalogs that a script built byte by byte. The unit
tests in `src` build theirs the same way.

## Where ours differs

- A locale does not have to be installed for its name to select a language. The output is
  then in the character set of the name, or UTF-8. The reference translates only if the
  locales of all categories are installed.
- The character sets are the ones of our `iconv`, which lacks some. Both skip a
  catalog in a set that they do not know, and translate nothing for such an output. Ours
  takes a few more spellings of the names, such as `UTF_8`.
- A division by 0 in Plural-Forms gives the untranslated text. The reference is
  killed by SIGFPE.
- An expression can nest 100 levels. A deeper one is malformed, and selects as
  English does.
- The reference can crash, or print part of a string, if offsets or lengths in the
  catalog are wrong. Ours has no translation then.
- A minor format revision above 1 is read, as the manual says. The reference skips
  it. Strings that depend on the system, from revision 1, are not looked up.
- A catalog of more than 16 MiB is skipped.
