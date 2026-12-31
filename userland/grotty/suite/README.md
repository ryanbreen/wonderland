# grotty cases

The daily options are `-c -i`. Full coverage adds `-b -B -d -f -F -h -o -r -u -U -v --help`. See
[grotty(1)](https://manpages.debian.org/trixie/groff-base/grotty.1.en.html) and
[groff_out(5)](https://manpages.debian.org/trixie/groff/groff_out.5.en.html).

The input of each case is the formatter's output, written by hand from groff_out(5). The cases
print it with escape sequences and with overstriking, with every option that changes the look of
a face, with colors, lines, and boxes, in Latin-1, and with links.

The reference is groff 1.23.0's. They are recorded from the reference, except for the help text,
the usage, and the version, which are written fresh, never copied, and are marked `manual`.

These differ on purpose, and no case records them:

- escape sequences that mean the same may come in another order;
- warnings name other line numbers.
