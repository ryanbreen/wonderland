<!-- Written by `python3 scripts/command-pages.py` from userland/man/pages/man1/dc.1. Do not edit it by hand. -->

# dc

Calculate with a stack and registers.

Compared with **GNU bc 1.07.1**, the version in Debian 13, in all of its [46 test cases](../../userland/dc/suite).

## Examples

Add 3 and 4, and multiply the sum by 2.

```sh
dc -e '3 4 + 2 * p'
```

## Usage

```
dc [OPTION]... [FILE]...
```

Push numbers before operators. The example prints 14. Use +, `-`, \*, /, and ^ for arithmetic and v for a square root. p prints the top, f the whole stack, and q quits. At a terminal, `Ctrl-C` stops the macros of a line, and at the prompt it ends dc. One long calculation goes on to its end, as in the original.

? runs the next line of the input. As in the original, the rest of the line with the ? comes first, once the terminal has the next one. With a second ? in that line, the line that was typed runs there. The original mixes its text with that of the first line, and goes on with what comes later in the same way.

Use k for precision and i and o for input and output bases. Store with s followed by a register letter and retrieve with l and the letter. Enclose commands in brackets and run them with x.

## Options

- **`-e SCRIPT`**, **`-f FILE`**\
  Evaluate commands or read a script in option order. With no scripts or files read standard input.

- **`--max-recursion=N`**\
  Limit nesting of macro calls.

## Macros

q leaves the macro that runs it and the one that ran that. In a script it can end dc, with status 1. Q takes the number of levels to leave from the stack. A script and the text of each `-e` count as one level.

The commands \<, >, and = compare two numbers and run a register's macro. When the register holds a number, that number goes on the stack. A question mark runs a line of standard input. When the script itself comes from there, that is first the rest of the line that is running.

a makes a character of the lowest byte of a number, however large the number is. The original warns above 2147483649, and makes the byte 255.

An array index or a setting larger than 2147483647 is refused, and so is an exponent larger than 2147483649.

## Related

[bc(1)](bc.md)

[Manual page](../../userland/man/pages/man1/dc.1) · [All commands](README.md)
