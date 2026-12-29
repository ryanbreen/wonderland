# locale on Breenix

Breenix's image has the locale `en_US.utf8`. `installed` is what Debian's locale prints
when that is the one locale that is installed besides those that are built in.

Breenix has the classes of characters in its programs and not in a file for each locale, so any
language with UTF-8 has them. `missing-path-utf8` is Debian's output without the line for LC_CTYPE.
