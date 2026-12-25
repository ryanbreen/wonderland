# localedef fixtures

Capture with `bcapture --linux userland/localedef/suite`, with the image ID in
`golden/ORACLE`. The reference is libc-bin 2.41-12+deb13u6.

The sources in `fixtures` were written for this suite. `whole` in `sources.json` uses
every category and most keywords, with the character map `map`; `errors` has a mistake
of most kinds; and `copies.json` has the same locale and one that copies and changes
it. The compiled files are compared by size and SHA-256 in the `.tree` files.

## Where the format comes from

The source of a locale is described by POSIX (Base Definitions, chapter 7), and by the
manual pages locale(5), charmap(5), and repertoiremap(5). No description of the compiled
files is published. Their layout was worked out from runs of Debian's `localedef` on
small sources, each with one more character, class, weight, or value than the one
before, and by comparing the bytes. The hash of the archive is known from the places
that names and checksums take in archives with one to a few entries. No source of a C
library was read.

The result was checked with all 509 locales of Debian's `locales` package. Every file is
the same, byte for byte, with two exceptions:

- The table of widths in LC_CTYPE is laid out in another way, with the same width for
  every character.
- LC_CTYPE of `eu_FR`, `eu_FR@euro`, `fr_CH`, `hsb_DE`, and `it_CH`. These copy
  LC_MONETARY or another small category from a locale that has a different LC_CTYPE.
  The reference then writes the LC_CTYPE of that locale. Ours writes the one that the
  source names.

Debian's C library uses an archive that ours wrote, and Debian's `localedef` lists and
changes it.

The locales of Japan, Korea, China, Taiwan, Hong Kong, and Singapore were also compiled
for 13 East Asian character maps. Debian's C library read the same width, classes, cases,
and bytes for each of the first 196,608 characters from both. With the character sets that
are built in, in place of the maps, only what a map lacks and `iconv` has is different.

The word of LC_CTYPE that says whether a byte of ASCII can become another one was the same
for `en_US` in all 233 character maps of Debian.

## Diagnostics

Messages about a line of a source start with the file and line, and those about a whole
category with `[error]` or `[warning]`. Neither has the name of the command, as in the
reference. Only an option error starts with `localedef: `.

## Where ours differs

- `--verbose` does not write the sizes of the tables of LC_CTYPE.
- The archive is written to a new file that takes the place of the old one. The
  reference changes the file in place. The offsets in the archive are not the same.
- `reorder-sections-after` is refused, and so are more than 32 levels of weights.
- `ifndef` works. The reference refuses it.
- `reorder-after` with an ellipsis moves the characters between the two ends. The
  reference leaves them where they were. An element that is put after itself stays,
  and the reference loses it.
- A character in quotes among the weights is that character. The reference looks for a
  symbol of that name.
- A list of names in LC_TIME that is too short is one error. The reference can also
  drop the next line.
- With `--force` and without LC_TIME, the names of days and months are those of the C
  locale in every form. The reference leaves the wide ones empty.
- An output directory that is a symbolic link, or whose LC_MESSAGES is one, is refused.
  The reference writes over the files of the locale behind the link.
- Deleting one name twice in one command says that it is not in the archive.
- The reference crashes when a copied source has a line of only `..` in LC_COLLATE, on
  `section-symbol` without a name, and on an unknown word among transliterations. Ours
  reports a syntax error, or reads the range.
