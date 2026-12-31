# grops cases

The daily options are `-p -l`. Full coverage adds `-b -c -F -g -I -m -P -w -v --help`. See
[grops(1)](https://manpages.debian.org/trixie/groff-base/grops.1.en.html) and
[groff_out(5)](https://manpages.debian.org/trixie/groff/groff_out.5.en.html).

The input of each case is the formatter's output, written by hand from groff_out(5).

The reference is groff 1.23.0's. `no-output` is recorded from the reference. The others are
marked `manual`: our document has procedures of our own, written from the PostScript Language
Reference, and never the reference's, so its text can't be the same. The pages were drawn with
Ghostscript and compared as images. No golden here holds the reference's output.

`SOURCE_DATE_EPOCH` gives the document its date in every case.

These differ on purpose, and no case records them:

- the document names its fonts and holds none, and a `PROLOGUE` file of the reference does not
  work with it.
