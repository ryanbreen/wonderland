# pic cases

The daily option is `-t`. Full coverage adds `-c -C -n -S -U -z -v --help`. See
[pic(1)](https://manpages.debian.org/trixie/groff-base/pic.1.en.html).

The pictures themselves are in groff's suite: its cases that start with `picture-` draw them.
The cases here hold what pic does by itself: text that is no picture, the output for TeX,
`print`, macros, `copy`, and what it says and ends with.

The reference is groff 1.23.0's. Only `text` is recorded from the reference. The others are
marked `manual`: the drawing is written in another way and is the same, the messages are worded
in another way, and the help text, the usage, and the version are written fresh, never copied.

Pictures were compared on PostScript by where their text, lines, and curves stand: 44 of 47 are
the same.

These differ on purpose, and no case records them:

- comparisons, logical operators, and `srand` are taken in every expression;
- a loop whose step changes nothing is an error, and so is one that never comes to its end;
- a file that `copy` names and that is not there ends pic with status 1;
- a terminal shows no colors, filled heads of arrows, or line thickness;
- a picture that has a mistake is left out, and may have 400,000 things in it.
