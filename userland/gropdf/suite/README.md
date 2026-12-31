# gropdf cases

The daily options are `-p -l`. Full coverage adds `-d -e -F -I -s -u -y -v --help`. See
[gropdf(1)](https://manpages.debian.org/trixie/groff/gropdf.1.en.html) and
[groff_out(5)](https://manpages.debian.org/trixie/groff/groff_out.5.en.html).

The input of each case is the formatter's output, written by hand from groff_out(5).

The reference is groff 1.23.0's. All of them are marked `manual`. The reference puts the fonts
into its documents, and ours names the 14 that every reader of PDF has. The pages were compared
as images, and their text as `pdftotext` finds it. No golden here holds the reference's output.

`SOURCE_DATE_EPOCH` gives the document its date in every case.

These differ on purpose, and no case records them:

- fonts other than the 14 are named and not put into the document;
- `-e`, `-F`, and `-y` are taken and change nothing;
- the titles of the outline keep their case;
- `pdfhref`'s reference maps are not there.
