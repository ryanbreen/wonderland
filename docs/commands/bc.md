<!-- Written by `python3 scripts/command-pages.py` from userland/man/pages/man1/bc.1. Do not edit it by hand. -->

# bc

Evaluate decimal calculator statements.

Compared with **GNU bc 1.07.1**, the version in Debian 13, in 60 of its [64 test cases](../../userland/bc/suite).

> [!NOTE]
> See [Limits](#limits) for what is missing or different.

**On this page:** [Examples](#examples) · [Usage](#usage) · [Options](#options) · [Environment](#environment) · [Errors](#errors) · [Limits](#limits) · [Related](#related)

## Examples

Divide, and keep three digits after the point.

```sh
echo 'scale=3; 5/8' | bc -q
```

## Usage

```
bc [OPTION]... [FILE]...
```

Read the files in order, then standard input. Enter an expression to print its value. Set scale for fractional division and ibase and obase for input and output bases. Use define for functions and quit to end the session.

`read()` takes one number from standard input, and the character that ends it. What is on the rest of the line is for the next `read()`. At the end of the input it gives 0. When the terminal marks a paste as one, all of its lines are the program, as in the original, and a `read()` in it waits for a number that is typed. Without such marks, `read()` takes the next line of it, there too.

At a terminal, a line that is typed can be edited, with the keys of bash and the settings of the user's `.inputrc`: the arrows move in it and bring back the lines of this session, and `Ctrl-R` searches them. Tab completes nothing. The original completes the names of files.

`Ctrl-C` stops the statements that run, and does not end bc. What was typed of a line stays. As in the original, a `read()` that waits stops them with the next line that is not empty, and that line is dropped. One long calculation goes on to its end.

## Options

- **`-l`**, **`--mathlib`**\
  Start at scale 20 and provide the math functions s, c, a, l, e, and j.

- **`-q`**, **`-i`**\
  Omit the greeting or request interactive behavior on a pipe.

- **`-s`**, **`-w`**\
  Require standard syntax or warn about extensions.

## Environment

- **`BC_LINE_LENGTH`**\
  How long a line of numbers and strings gets, with the backslash and the newline that end it. The default is 70, and 0 is for lines without an end.

- **`BC_ENV_ARGS`**\
  Options and files to read before those of the command line.

- **`INPUTRC`**\
  The settings of the editor, in place of `~/.inputrc` or `/etc/inputrc`.

- **`POSIXLY_CORRECT`**\
  The same as `-s`.

## Errors

A line with an error does not run, and each error names its line. An error at the end of a line counts for the next one. An error while a line runs names the function and the offset in its code, and drops the rest of the line. The files and standard input are one program: a statement may begin in one and end in the next.

A new definition of a function that has an error in its body forgets the function. With an error before the body, such as a name given twice, the function keeps the body it had, and whether it is void follows the new definition.

## Limits

In a program that comes from a pipe, `read()` takes the next line of the program. The original does not end there, nor when `read()` finds the end of the input. At a terminal, `Ctrl-D` in `read()` gives 0 here too, and the original goes on waiting.

After a syntax error the next line starts afresh. GNU bc 1.07.1 can take the next line as part of the one with the error, and then drops it too. An exponent larger than 2147483649 and an array index larger than 16777215 are refused.

The digits of s, c, a, l, and e are those that GNU bc prints, which are not always those of the exact value. The last can be off: c(2) is -.4159 at scale 4. With a large argument more of s and c are: at scale 20, s(10^15) has six right digits, and s(10^25) has none. Raise scale by the number of digits in the argument to get them right. j is exact, where GNU bc is off by one or two in the last digit at a scale below 5. A scale between 0 and 1 counts as 0. GNU bc takes it for a number that is too large, and sets the largest scale.

A statement that nests too deeply ends the program with "memory exhausted", as GNU bc does, though not at the same depth: some hundred thousand levels fit here, and a few thousand there. A function can call itself about a hundred thousand times before "Function calls nest too deeply" ends the line. GNU bc goes on until the memory runs out.

## Related

[dc(1)](dc.md), [expr(1)](expr.md)

[Manual page](../../userland/man/pages/man1/bc.1) · [All commands](README.md)
