<!-- Written by `python3 scripts/command-pages.py` from userland/man/pages/man1/neqn.1. Do not edit it by hand. -->

# neqn

Set equations for a terminal.

Compared with **GNU groff 1.23.0**, by the places of all that is on a page, but not in its suite, which has [5 test cases](../../userland/neqn/suite).

## Examples

```sh
neqn notes.roff | nroff | less
```

With the characters of UTF-8, such as Greek letters.

```sh
groff -e -Tutf8 notes.roff | less -R
```

## Usage

```
neqn [-CNrR] [-d XY] [-f FONT] [-m SIZE] [-M FOLDER] [-p SMALLER] [-s SIZE] [-T DEVICE]
     [FILE...]
```

Copy each FILE, or standard input, and turn the equations between its lines .EQ and .EN into requests for [nroff(1)](nroff.md). neqn is [eqn(1)](eqn.md) with `-Tascii`, and has its language and its options. Another `-T` counts more than that one.

A terminal has one size of type, so scripts, limits, and the parts of a fraction are on lines of their own. Where such a thing needs half a line, it gets one or none.

## Exit status

0 on success, also when an equation had a mistake, 1 when the command line had one, and 3 when a file could not be read or an equation had no end.

## Related

[eqn(1)](eqn.md), [groff(1)](groff.md), [nroff(1)](nroff.md)

[Manual page](../../userland/man/pages/man1/neqn.1) · [All commands](README.md)
