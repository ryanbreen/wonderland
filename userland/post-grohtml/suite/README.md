# post-grohtml cases

The daily options are `-l -r`. Full coverage adds `-b -C -F -G -h -j -n -s -S -V -x -y -v
--help`. See [grohtml(1)](https://manpages.debian.org/trixie/groff/grohtml.1.en.html) and
[groff_out(5)](https://manpages.debian.org/trixie/groff/groff_out.5.en.html).

The input of each case is the formatter's output, written by hand from groff_out(5).

The reference is groff 1.23.0's. All of them are marked `manual`. Our pages are HTML5, or XHTML
with `-x`, in UTF-8, with headings, paragraphs, lists, and tables as marks of their own, and
with pictures as SVG inside the page.

`SOURCE_DATE_EPOCH` gives the page its date in every case.

These differ on purpose, and no case records them:

- no files of images are written, so the options `-a`, `-D`, `-g`, `-i`, `-I`, and `-o` are not
  here;
- a drawing outside of a picture is left out with a warning, and a line across the page is an
  `<hr>`;
- the output says where paragraphs and tables begin, so `pre-grohtml` is not needed, and is not
  here.
