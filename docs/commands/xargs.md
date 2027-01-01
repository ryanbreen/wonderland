<!-- Written by `python3 scripts/command-pages.py` from userland/man/pages/man1/xargs.1. Do not edit it by hand. -->

# xargs

Run a command with batches of input arguments.

Compared with **GNU Findutils 4.10.0**, the version in Debian 13, in 52 of its [55 test cases](../../userland/xargs/suite).

> [!NOTE]
> See [Limits](#limits) for what is missing or different.

## Examples

Count the lines of all files here, whatever their names are.

```sh
find . -type f -print0 | xargs -0 -r wc -l
```

Fetch the addresses in a list, four at a time.

```sh
xargs -n 1 -P 4 curl -sSO < urls.txt
```

## Usage

```
xargs [OPTION]... [COMMAND [ARG]...]
```

Append words from standard input to COMMAND, which defaults to echo. Ordinary input recognizes quotes and backslashes. For path names with arbitrary bytes, pair `-0` with find `-print0`. An empty word, such as '' or a lone quotation mark, counts for nothing when the input ends right after it.

## Options

- **`-0`**, **`-d BYTE`**, **`-a FILE`**, **`-E WORD`**\
  Split on NUL or an explicit delimiter, read a file, or stop at a marker word. No argument can hold a NUL. Without `-0`, one ends its word, and the rest of the word is left out, with a warning unless `-d` is given. It still counts for the size that `-s` limits.

- **`-I TEXT`**, **`-L N`**, **`-n N`**\
  Replace TEXT with an input line, group logical lines, or limit the number of appended arguments. The last of the three applies, with a warning. With `-L`, a blank at the end of a line, also one after a backslash, joins the next line to it.

- **`-s N`**, **`-x`**, **`--show-limits`**\
  Limit bytes including terminators, fail when a group cannot fit, or report the available space. A limit out of range is replaced by the nearest one in it, with a warning.

- **`-P N`**, **`--process-slot-var=VAR`**\
  Run up to N children at once. Zero removes the limit. Export a slot number to each child with VAR.

- **`-r`**, **`-t`**, **`-p`**, **`-o`**\
  Skip empty input, print invocations, confirm them interactively, or connect child input to the terminal.

- **`-e[WORD]`**, **`-i[TEXT]`**, **`-l[N]`**\
  These forms take attached optional values. Omission clears the end marker, selects {} as the replacement, or sets one logical line per invocation.

## Limits

With `-I`, a NUL in the input ends what takes the place of TEXT, and the rest of the argument stays. The original ends the whole argument there.

Without `-P`, xargs waits for COMMAND before it reads more input. So it ends at once when COMMAND exits with 255, and with `-o` and arguments from a terminal, what you type while COMMAND runs is for COMMAND. The original reads on, ends when more input comes, and can take what was typed for COMMAND as the next argument.

Input that cannot be read, such as a directory after `-a`, is an error. The original runs COMMAND as if the input were empty.

As in GNU, and not as on macOS, COMMAND runs once when the input is empty: `-r` keeps it from that. For `-J` there, put the last operand first with the option `-t` of cp, mv, or ln, and add `-r`.

## Related

[find(1)](find.md)

[Manual page](../../userland/man/pages/man1/xargs.1) · [All commands](README.md)
