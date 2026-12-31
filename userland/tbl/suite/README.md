# tbl cases

The daily option is `-C`. Full coverage adds `-v --help`. See
[tbl(1)](https://manpages.debian.org/trixie/groff-base/tbl.1.en.html).

The tables themselves are in groff's suite: its cases that start with `table-` set them. The
cases here hold what tbl does by itself: text without a table, one table's output, old names,
and what it says and ends with.

The reference is groff 1.23.0's. All of them are marked `manual`. Our requests for the formatter
are of our own, and put everything in the same place; the messages are worded in another way;
and the help text, the usage, and the version are written fresh, never copied.

These differ on purpose, and no case records them:

- a boxed table goes on across pages;
- a table that tbl gives up on is left out, with a message;
- each entry begins with the text formatting that the table began with.
