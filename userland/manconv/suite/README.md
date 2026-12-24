# manconv cases

The daily options are `-f -t`. Full coverage adds `-q -d --help --usage --version` and
the long names. See [manconv(1)](https://manpages.debian.org/trixie/man-db/manconv.1.en.html).

The reference is man-db 2.13.1's manconv, which Debian keeps in
/usr/libexec/man-db.

These differ on purpose, and no case records them. An unknown character set is an
error with status 2 and no output, where the reference may write the page's first
line and succeed. The character sets are iconv(1)'s, which has none of the Thai,
Vietnamese, and Armenian sets the reference takes from its C library.

The line that declares a page's set is converted with the rest. The reference keeps
its bytes, so a page that goes to UTF-16 has a first line in ASCII, and other letters in
that line are not in the new set.

A backslash and a tilde of a page in Shift_JIS or ISO-2022-JP stay. In the reference
they become a yen sign and an overline, so roff(7) reads every escape as text, in
any page. In the other direction it writes a yen sign with the byte of a backslash,
and ours writes `JPY`.

The host tests (`cargo test -p manconv`) cover an unknown set, a page whose set shows
only near its end, a page in Shift_JIS, and the help and version output, which bcapture does not
record.
