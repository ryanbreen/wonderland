<!-- Written by `python3 scripts/command-pages.py` from userland/man/pages/man1/pic.1. Do not edit it by hand. -->

# pic

Draw pictures for troff or TeX.

Compared with **GNU groff 1.23.0**, the version in Debian 13, in 1 of its [15 test cases](../../userland/pic/suite).

> [!NOTE]
> **Limits:** A picture that has a mistake is left out, and a message says where the mistake is. So that no document keeps pic busy without an end, a picture may have 400,000 things in it, and a loop whose step changes nothing is a mistake.
>
> On a terminal there are no thick lines and no colors.

## Examples

```
.PS
A: box "text"; arrow; circle "troff"; arrow; box "paper"
arrow from A.n up .3 then right 1 ->
.PE
```

Look at a picture on a terminal.

```sh
groff -p -Tutf8 drawing.roff
```

## Usage

```
pic [-CnSU] [FILE...]
pic -t [-cCSUz] [FILE...]
```

Copy each FILE, or standard input, and turn the descriptions of pictures between its lines .PS and .PE into requests for [troff(1)](troff.md). A FILE of `-` is standard input. [groff(1)](groff.md) does this with its option `-p`.

.PS can have a width and a height in inches, to which the picture is scaled. After .PF in place of .PE, the text goes on beside the picture's top, and after .PY at its left. .PS \<*FILE* takes the picture from a file.

## Options

- **`-C`**\
  Know .PS and .PE whatever character follows them.

- **`-n`**\
  Use no drawing commands that only groff has.

- **`-S`**\
  Run no commands of the document. That is the usual way.

- **`-U`**\
  Run the commands that the document gives to sh.

- **`-t`**\
  Write for TeX. The picture is in a box with the name \\graph.

- **`-c`**\
  With `-t`, write as tpic does: a line `.ps` *n* sets the thickness of lines, and other lines that begin with a period are left out.

- **`-z`**\
  With `-t`, make dots of lines without a length.

- **`--help`**\
  Show the help and exit.

- **`-v`**, **`--version`**\
  Show the version and exit.

## Language

A picture is a row of statements, which end with a new line or a semicolon. Things are drawn one after another to the right, until up, down, left, or right says otherwise.

### Things

box, circle, ellipse, arc, line, arrow, spline, move, plot, "text", \[ a picture in the picture ], and { statements after which the place is the same as before }. What follows says how it looks:

- wid, ht, rad, diam, thick, and scaled, with a number. A box with rad has round corners.
- at *PLACE*, with .*CORNER* at *PLACE*, from *PLACE*, to *PLACE*, by (*X*, *Y*), and then for the next part of a line
- up, down, left, and right, with a number for how far
- dashed, dotted, solid, and invis; \<-, ->, and \<->; cw and ccw; chop, same, and aligned
- fill with a number from 0 to 1, shaded "color", outlined "color", color "color", xslanted, and yslanted
- "text", with ljust, rjust, above, or below

### Places

Here, (*X*, *Y*), a label such as A for the thing in A: box, last box, 2nd circle, and 3rd last line. These have corners: .n, `.ne`, .e, `.se`, .s, `.sw`, .w, `.nw`, .c, `.start`, and `.end`. Places can be added, and 1/3 of the way between A and B, or 1/3 \<A, B>, is a place too. A thing has .x, .y, `.wid`, `.ht`, and `.rad`.

### Numbers

```
+ - * / % ^ ! == != < > <= >= && ||
sin cos atan2 log exp sqrt int max min rand srand
sprintf("%g", x)
```

x = 3 makes a variable, and x := 3 sets one outside of a picture in the picture. These say how large things are without a number: arcrad, arrowht, arrowwid, arrowhead, boxht, boxwid, boxrad, circlerad, dashwid, ellipseht, ellipsewid, figname, fillval, lineht, linewid, linethick, maxpsht, maxpswid, moveht, movewid, scale, textht, and textwid. reset gives them their first values back.

### Other statements

```
if x then { ... } else { ... }
for i = 1 to 9 by 2 do { ... }
define name { ... $1 ... }        undef name
copy "file"        copy thru macro until "word"
print x        command "request"        sh { ... }
```

A line that begins with a period goes to troff.

## Exit status

0 on success, 1 when a picture or the command line had a mistake, and 3 when a file could not be read.

## Related

[eqn(1)](eqn.md), [groff(1)](groff.md), [tbl(1)](tbl.md), [troff(1)](troff.md)

[Manual page](../../userland/man/pages/man1/pic.1) · [All commands](README.md)
