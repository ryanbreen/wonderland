# locale fixtures

Capture with `bcapture --linux userland/locale/suite`, with the image ID in
`golden/ORACLE`. The reference is libc-bin 2.41-12+deb13u6.

`fixtures/compiled.json` is the locale `xx_YY`, compiled by Debian's `localedef` from the
source `whole` in the suite of `localedef`. The README there says where the format of
the compiled files comes from. LC_CTYPE and LC_COLLATE are left out.

Only `installed` is manual. Debian's image has `fr_FR.utf8` for the suites of `gettext`,
and another system that replays the suite may not. The expected output is the list with it
on Linux, where the suites run in that image, and the list without it elsewhere.

The other output, for the locales C, POSIX, C.UTF-8, and `fr_FR` in two character sets,
`ja_JP.UTF-8`, `fa_IR`, and `en_IN`, was compared with Debian's in a container where they
were installed: all keywords and categories with and without `-c` and `-k`, `-a`, `-m`,
and `-v`, `LOCPATH`, and locales that are missing. No difference was found.

## Where ours differs

- `-m` lists the character sets that are built in if the system has no character maps.
