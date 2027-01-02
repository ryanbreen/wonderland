<!-- Written by `python3 scripts/command-pages.py` from userland/man/pages/man1/awk.1. Do not edit it by hand. -->

# awk

Process records with the Wonderland awk interpreter.

Compared with **GNU Awk 5.2.1**, the version in Debian 13, in all of its [20 test cases](../../userland/awk/suite).

> [!NOTE]
> See [Limits](#limits) for what is missing or different.

## Examples

Add up the first column of a file.

```sh
awk '{sum += $1} END {print sum}' counts
```

Print the names of the accounts whose shell is Bash.

```sh
awk -F: '$7 ~ /bash$/ {print $1}' /etc/passwd
```

Count how often each word stands at the start of a line.

```sh
awk '{count[$1]++} END {for (word in count) print count[word], word}' log
```

## Usage

```
awk [OPTION]... PROGRAM [FILE | NAME=VALUE]...
```

This name uses the same interpreter as gawk. It does not turn on traditional mode.

Apply pattern and action pairs to records from files or standard input. `$0` holds the record and `$1` through `$NF` its fields. NR counts records. BEGIN runs before input, BEGINFILE at a file boundary and END after input.

Use print with OFS between values or printf for an explicit format. split fills an array, gsub replaces matches in a variable and gensub returns edited text. asort orders values and strftime formats a timestamp.

## Options

- **`-F SEP`**, **`-v NAME=VALUE`**\
  Set FS or another variable before BEGIN. Assignments among file operands take effect as input reaches them.

- **`-f FILE`**, **`-e SOURCE`**, **`-i LIB`**, **`-E FILE`**\
  Load a script, add inline rules or include a library once through AWKPATH. With `-E` treat remaining words as file names.

- **`-k`**, **`--csv`**, **`-b`**\
  Use quoted CSV fields with `-k`. Select byte positions in strings with `-b`.

- **`-M`**, **`-n`**\
  Compute with whole numbers of any length and binary fractions of any precision, or allow octal and hexadecimal input. [gawk(1)](gawk.md) describes PREC and ROUNDMODE. With `-n`, octal and hexadecimal input keeps its spelling when it is printed.

- **`-P`**, **`--posix`**, **`-c`**, **`-S`**\
  Request POSIX or traditional rules. Sandbox mode blocks external commands and redirections.

- **`-L`**, **`-t`**, **`-d`**, **`-o`**, **`-g`**\
  Request portability or old-language warnings, dump globals, format source without running it or extract translation strings.

## Environment

- **`LC_ALL`**, **`LC_TIME`**, **`LANG`**\
  The first one that is not empty names the locale, and its language is that of the names and formats of `strftime()`. Under C, POSIX, or a locale that is not installed, they are in English. [locale(1)](locale.md) says where the files of a locale are.

- **`LC_ALL`**, **`LC_NUMERIC`**, **`LANG`**\
  The first one that is not empty names the locale. Under `-N` or `-P`, input and output have its decimal mark; the program text always has a point. The flag ' of printf, as in %'d, puts the marks of the locale between groups of digits. [locale(1)](locale.md) says where the files of a locale are. If they are not installed, numbers are those of the C locale.

## Limits

`-I` (`--trace`) shows instructions of our own, which [gawk(1)](gawk.md) describes. `-r`, `-O`, and `-s` do not change evaluation. [gawk(1)](gawk.md) also has the other options, the debugger of `-D`, the modules, and what they lack.

As in gawk, a program can print to more files than a process may have open, and an output file is closed for a while to make room. [gawk(1)](gawk.md) says which one, what that means for a FIFO, and what differs from the original when too many files are open.

A for loop over an array visits text subscripts in byte order, and then integers from the lowest. The original's order depends on how the array was filled. Set `PROCINFO["sorted_in"]` when the order matters. Among equal values, the integers of an array whose first subscript was an integer then go up, in a descending order too. The original can have negative ones in another order.

The reference is GNU Awk 5.2.1, the version in Debian 13. `-k` is an extension from a later version. As in the reference, \\u in a string is a plain u, and a warning names an escape sequence that means nothing.

`rand()` has a sequence of its own, so a program that sets `srand()` gets other numbers than from the original. PROCINFO\["version"] is Wonderland's version.

Text that is not valid in the locale keeps its bytes. `toupper()`, `tolower()`, and a precision or width in printf can replace or drop such a byte in the original. In `gsub()`, `gensub()`, and `split()`, a pattern that matches an empty string matches between characters, and not inside one as in the original.

Calls that wait for one another can hold 512 MiB of values and strings. A program that needs more stops with an error.

In a UTF-8 locale a byte such as \\251 in FS, RS, or a pattern matches only where it stands alone, and not inside a character. The original can match it inside one in a pattern.

## Related

[gawk(1)](gawk.md), [cut(1)](cut.md)

[Manual page](../../userland/man/pages/man1/awk.1) · [All commands](README.md)
