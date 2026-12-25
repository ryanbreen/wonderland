<!-- Written by `python3 scripts/command-pages.py` from userland/man/pages/man5/magic.5. Do not edit it by hand. -->

# magic

Pattern files for [file(1)](file.md).

> [!NOTE]
> See [Limits](#limits) for what is missing or different.

**On this page:** [Examples](#examples) · [Description](#description) · [Limits](#limits) · [Offsets](#offsets) · [Types](#types) · [Values](#values) · [Messages](#messages) · [More about a line](#more-about-a-line) · [Order](#order) · [Related](#related)

## Examples

Name a format of pictures, with its size.

```
# A picture with a big-endian width and height
0     string  PIX!    picture
!:mime  image/x-pix
!:ext   pix
>4    beshort x       \b, %d x
>6    beshort x       %d
>8    byte    1       \b, grayscale
```

## Description

A pattern file says how to recognize a kind of file from its bytes. [file(1)](file.md) reads one with `-m` or from MAGIC. Its own formats are built in, so it needs none.

Each line is a test with four fields, separated by blanks:

```
offset  type  value  message
```

Blank lines and lines that begin with # are ignored. The message is the rest of the line, and can be left out. It is printed if the test holds.

A line that begins with > belongs to the line above it, and is tried only if that one held. Each further > is one level deeper. Several lines of one level are all tried. A line without > starts a new pattern.

## Limits

A file with a wrong line is refused, with a warning for each such line. A use can be 100 deep, and an indirect 50. The `-P` option of [file(1)](file.md) changes these and the length for regex.

Patterns see as much of a file as `-P` bytes lets [file(1)](file.md) read. Places after that hold nothing. A line that counts back from the end sees as many of the last bytes, and its offsets, as offset shows them, count from the start of what was read. In UTF-16 text, patterns see the text as UTF-8, but a line that counts back from the end sees the file.

A float is compared, and changed by an operator, in single precision.

The tests >= and \<=, and the type der, are not supported. After a line that counts back from the end, relative offsets count from the true place of the match.

## Offsets

- **`n`**\
  The byte to look at, in decimal, in octal after 0, or in hexadecimal after 0x.

- **`-n`**\
  Count back from the end of the file. The end of a pipe is not known, so there the line does not hold.

- **`&n`**\
  Count from the end of the match one level up.

- **`(n.t)`**\
  Read the offset from the file at *n*. The letter *t* is its type: b for a byte, s or h for 2 bytes, l for 4 bytes, q for 8 bytes, e for a double, m for 4 bytes in PDP-11 order, i for an ID3 size, and o for octal digits. A small letter is little-endian, and a capital is big-endian. After a comma in place of the dot, the number is signed. Without a letter it is l.

- **`(n.t+m)`**\
  Change the number first. The operators are +, `-`, \*, /, %, &, |, and ^. If *m* is in parentheses, it is read from the file too, *m* bytes after the number.

An & before the parenthesis or inside it counts from the match one level up.

## Types

- **`byte`**, **`short`**, **`long`**, **`quad`**\
  Numbers of 1, 2, 4, and 8 bytes. A u before the type makes it unsigned. The prefixes be, le, and me fix the byte order, as in beshort, ulelong, and melong. Without one it is that of the machine.

- **`float`**, **`double`**\
  Numbers of 4 and 8 bytes, also with be and le.

- **`date`**, **`qdate`**, **`ldate`**, **`qldate`**, **`qwdate`**\
  Seconds since 1970 in 4 or 8 bytes, shown in UTC, or in local time for the types with an l before date. qwdate is a Windows file time, always shown in UTC. All take be and le.

- **`msdosdate`**, **`msdostime`**\
  The 2-byte dates and times of FAT, also with be and le.

- **`beid3`**, **`leid3`**\
  An ID3 size, 7 bits in each of 4 bytes.

- **`guid`**\
  A GUID, written like 04030201-0605-0807-090A-0B0C0D0E0F10.

- **`string`**\
  These characters. After a slash, W lets one blank stand for several, w lets blanks be missing, c and C ignore the case of small or capital letters in the value, T trims blanks around the value that is printed, f wants the end of a word after it, and t and b keep the pattern to text files or to others.

- **`pstring`**\
  A string after its length. The length is a byte, or as /H, /h, /L, or /l say, 2 or 4 bytes, big-endian for a capital. With /J the length counts itself too.

- **`bestring16`**, **`lestring16`**\
  A string in UTF-16.

- **`search/n`**\
  Look for the characters at each of the next *n* bytes. It takes the letters of string. With /s, the next relative offset counts from the start of the match.

- **`regex/n`**\
  A POSIX extended regular expression, in the next *n* bytes or, with /l, lines. It looks at no more than 8192 bytes. /c ignores case, and /s is as for search. Write \\^ for ^ at the start of a line, because ^ alone is an operator here.

- **`octal`**\
  A number in octal digits.

- **`offset`**\
  The offset itself, which is the size of the file at `-0`.

- **`default`**, **`clear`**\
  default holds if no line before it at this level did. clear forgets them.

- **`name`**, **`use`**\
  name at level 0 starts a named pattern, which is not tried by itself. use tries the one with this name, counting from this offset. It can be in another file of `-m`, and the first file with the name counts. With \\^ before the name, little-endian and big-endian change places in it.

- **`indirect`**\
  Try all patterns, those of the other files of `-m` too, on the file from this offset.

The value of default, clear, and indirect is x. A number can have an operator and a second number after its type, as in ubyte&0x0f. The operators are +, `-`, \*, /, %, &, |, and ^, and they are applied before the test.

## Values

- **`value or =value`**\
  Equal.

- **\<*value*, >*value***\
  Less or greater. For strings, the order is that of the bytes.

- **`!value`**\
  Not equal. This also holds if the file has fewer bytes than the test needs. No other test of a value does.

- **&*value*, ^*value***\
  All bits of the value are set, or at least one of them is not.

- **`x`**\
  Anything.

In strings, a backslash keeps the next character, so a blank is written "\\ ". \\a, \\b, \\f, \\n, \\r, \\t, \\v, \\*ooo*, and \\x*hh* are as in C.

## Messages

A message can have one conversion of printf(3) for the value from the file: %d, %i, %u, %x, %X, %o, or %c for whole numbers, with ll before the letter for the types of 8 bytes and for offset, as in %lld. It is %e, %f, or %g for the others, and %s for strings, dates, and GUIDs. Messages are joined with blanks. \\b at the start leaves out the blank. At most 63 bytes of a message count.

## More about a line

These lines add to the line before them:

- **!:mime *type***\
  The MIME type for `-i`.

- **!:ext *a*/*b***\
  The extensions for `--extension`.

- **!:apple *code***\
  The creator and type for `--apple`.

- **!:strength *operator number***\
  Change the strength of the pattern. The operators are +, `-`, \*, and /.

The first three need a line with a message.

## Order

[file(1)](file.md) tries the strongest pattern first, and stops at the first answer unless `-k` is given. Longer and more exact values are stronger, and a pattern that takes anything is the weakest. `file -l -m` *NAME* shows the order and the numbers. Patterns for text come after the others: those that start with a regex or a search for readable characters, and those with /t.

## Related

[file(1)](file.md), [grep(1)](grep.md)

[Manual page](../../userland/man/pages/man5/magic.5) · [All commands](README.md)
