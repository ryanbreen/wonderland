<!-- Written by `python3 scripts/command-pages.py` from userland/man/pages/man1/eqn.1. Do not edit it by hand. -->

# eqn

Set equations for troff, or as MathML.

Compared with **GNU groff 1.23.0**, by the places of all that is on a page, but not in its suite, which has [11 test cases](../../userland/eqn/suite).

> [!NOTE]
> **Limits:** MathML has no place for mark and lineup, so equations there do not line up. An equation with a mistake is left out, and a message says where it is.
>
> An equation may use 20,000 definitions, and its parts may stand 200 deep in one another.

## Examples

```
.EQ
x = {-b +- sqrt { b sup 2 - 4ac }} over 2a
.EN
```

An equation for a page of the web.

```sh
printf '.EQ\nsum from {k=1} to n k\n.EN\n' | eqn -TMathML
```

## Usage

```
eqn [-CNrR] [-d XY] [-f FONT] [-m SIZE] [-M FOLDER] [-p SMALLER] [-s SIZE] [-T DEVICE]
    [FILE...]
```

Copy each FILE, or standard input, and turn the equations between its lines .EQ and .EN into requests for [troff(1)](troff.md). A FILE of `-` is standard input. [groff(1)](groff.md) does this with its option `-e`.

An equation in the text of a line stands between two characters that a line such as delim `$$` inside of .EQ and .EN names, or `-d`. The word off after delim turns them off, and on turns them on again.

.EQ I puts an equation to the left, .EQ L does too, and .EQ C puts it in the middle, when a package of macros has these requests. A word after that is the equation's number.

## Options

- **`-C`**\
  Know .EQ and .EN whatever character follows them.

- **`-d XY`**\
  Set what stands between the characters X and Y too.

- **`-f FONT`**\
  Set letters in FONT.

- **`-m SIZE`**\
  Never use type that is smaller than SIZE points.

- **`-N`**\
  Let no equation between X and Y go past the end of its line. A character that stands alone then spoils one line, and not all of the text after it.

- **`-p SMALLER`**\
  Make each script this many points smaller, and not 70% as large.

- **`-r`**\
  Make only the first of the scripts of scripts smaller.

- **`-s SIZE`**\
  Set equations at SIZE points.

- **`-T DEVICE`**\
  Write for this device of [groff(1)](groff.md). For html it is MathML, inside of the requests of the document. With MathML as the DEVICE it is MathML too, for a page of the web that is not made from roff.

- **`-M FOLDER`**, **`-R`**\
  Accepted for compatibility. The definitions to begin with are built in, and no file is read for them.

- **`--help`**\
  Show the help and exit.

- **`-v`**, **`--version`**\
  Show the version and exit.

## Language

Words stand apart by spaces or new lines. Braces make one thing of several. A tilde is a space in the equation, a circumflex half of one, and a tab goes to the next stop. Text in quotation marks is set as it is. Letters are italic, and digits and the names of functions are roman.

- **`a sub b`**, **`a sup b`**\
  a script below or above

- **`a over b`**, **`a smallover b`**\
  a fraction

- **`sqrt a`**\
  a root

- **`a from b to c`**\
  limits below and above, as of sum, prod, int, union, and inter

- **`left c a right c`**\
  fences as high as what is between them: ( ) \[ ] { } | || \< > floor, ceiling, or """" for none

- **`pile`**, **`lpile`**, **`cpile`**, **`or rpile { a above b ... }`**\
  things on top of each other

- **`matrix { ccol { a above b } ... }`**\
  columns whose rows line up, each by ccol, lcol, or rcol

- **`a and dot`**, **`dotdot`**, **`hat`**, **`tilde`**, **`vec`**, **`dyad`**, **`bar`**, **`under`**, **`or utilde`**\
  a mark over or under it. An accent of your own is `accent {` *c* `}` or `uaccent {` *c* `}`.

- **`roman`**, **`italic`**, **`bold`**, **`fat`**, **`font F`**, **`or size n a`**\
  another font or size, which may be as +2; `gfont`, `grfont`, `gbfont`, and `gsize` are for all that follows

- **`up`**, **`down`**, **`fwd`**, **`or back n a`**\
  moved by hundredths of an em

- **`mark`**, **`lineup`**\
  the place in one equation where the next one lines up

- **`type "kind" a`**, **`vcenter a`**, **`split "text"`**, **`special macro a`**\
  the kind of thing that a is, for the space around it; its middle at the height of a minus; text as if its letters were typed one by one; and a macro of your own that draws it

- **`define word % text %`**\
  a word of your own, whose text can use `$1` to `$9`. `tdefine` is for typesetters, `ndefine` for terminals, and `sdefine` for a word that is not looked into again. `undef` forgets one, `ifdef` *word* `%` *text* `%` has text for when it is there, and `include "file"` reads a file.

- **`set name value`**, **`chartype "kind" characters`**\
  one of the measures of the layout, and the kind of characters

The Greek letters have their names, and those in capitals are capital letters. Other words are approx, cdot, cdots, del, dollar, grad, half, inf, ldots, nothing, partial, prime, and times, and there are signs such as >=, !=, +-, ->, \<\<, and ... as well.

## Exit status

0 on success, also when an equation had a mistake, 1 when the command line had one, and 3 when a file could not be read or an equation had no end.

## Related

[groff(1)](groff.md), [neqn(1)](neqn.md), [pic(1)](pic.md), [tbl(1)](tbl.md), [troff(1)](troff.md)

[Manual page](../../userland/man/pages/man1/eqn.1) · [All commands](README.md)
