# eqn cases

The daily options are `-T -d`. Full coverage adds `-C -f -m -M -N -p -r -R -s -v --help`. See
[eqn(1)](https://manpages.debian.org/trixie/groff-base/eqn.1.en.html).

The equations themselves are in groff's suite: its cases that start with `equation-` set them on
a terminal, on a PDF, and on PostScript, and record what the whole of groff makes of them. The
cases here hold what eqn does by itself: MathML in the page's text, delimiters, old names, and
what it says and ends with.

The reference is groff 1.23.0's. All of them are marked `manual`. The marks of MathML say the
same as the reference's in another way, the messages are worded in another way, and the help
text, the usage, and the version are written fresh, never copied.

The requests that eqn writes for the formatter are of our own design, and nothing was taken from
the reference's. What was compared is where each character and each line of a page stands: 352
of 357 equations stand where the reference puts them.

These differ on purpose, and no case records them:

- `big` and `nosplit` do what the manual page says;
- `-R` keeps our definitions, and our eqn reads no start file of the reference;
- options with a value that means nothing are errors.
