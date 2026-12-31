# groff cases

The daily options are `-T -m -t -e -p -k -P -l`. Full coverage adds `-a -b -c -C -d -D -E -f -F
-g -G -i -I -j -K -L -M -n -N -o -r -R -s -S -U -V -w -W -X -z -Z -v -h`. See
[groff(1)](https://manpages.debian.org/trixie/groff-base/groff.1.en.html).

The cases drive the whole of it: groff runs the preprocessors, the formatter, and the driver.
Those that start with `equation-`, `table-`, `picture-`, and `encoding-` are the suites of what
eqn, tbl, pic, and preconv make of a document, and those that start with `shows` record the
commands that `-V` prints.

The reference is groff 1.23.0's. Most are recorded from the reference on a terminal, or as the
formatter's output for a typesetter. These are marked `manual`: the pictures, whose terminal
drawing has no warnings and leaves out what a terminal can't show; `equation-places`,
`table-places`, and `picture-places`, where everything stands in the same place but other
commands move there; two equations whose reference output has messages from its own definitions;
and the help text, the usage, the version, and the message about a device that is not there.

No golden here holds the reference's PostScript or PDF: pages were drawn with Ghostscript and
compared as images.

Limits:

- the devices are `ascii`, `latin1`, `utf8`, `html`, `xhtml`, `pdf`, and `ps`;
- the macro packages are `man`, `mdoc`, `mandoc`, and those for the rules of a language. `ms`,
  `me`, `mm`, and `mom` are in another package in Debian, and are not here;
- `-g`, `-G`, and `-j` name commands that are not here either.
