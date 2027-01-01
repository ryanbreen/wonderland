<!-- Written by `python3 scripts/command-pages.py` from userland/man/pages/man1/expr.1. Do not edit it by hand. -->

# expr

Evaluate integer or string expressions.

Compared with **GNU Coreutils 9.7**, the version in Debian 13, in all of its [25 test cases](../../userland/expr/suite).

> [!NOTE]
> **Limits:** An equivalence class such as \[\[=a=]] has that letter in both cases and with its accents where the locale of a language is installed as a compiled file, as on Linux. On other systems it has its one character alone. An element of several characters, such as \[\[.ch.]] in Czech, is refused everywhere.

## Examples

Take three characters from the second one on: bcd.

```sh
expr substr abcdef 2 3
```

## Usage

```
expr EXPRESSION
```

Pass each operator as a separate word. Quote shell operators such as \* and |. A zero or empty result gives status one.

## Options

- **`+`**, **`-`**, **`*`**, **`/`**, **`%`**\
  Perform integer arithmetic. Use a leading + before a token to quote a keyword.

- **`=`**, **`!=`**, **`<`**, **`<=`**, **`>`**, **`>=`**\
  Compare values. Combine expressions with & or | and use parentheses for grouping.

- **`STRING : BRE`**, **`match STRING BRE`**\
  Match at the start of the string. Return the matched length or the first captured part.

- **`length`**, **`index`**, **`substr`**\
  Count a string, locate the first member of a set or extract text given a one-based start and a length.

## Environment

- **`LC_ALL`**, **`LC_CTYPE`**, **`LANG`**\
  The first one that is not empty sets what a character is. In `C` and `POSIX`, and without any of them, each byte is one, and those outside ASCII are in no class. Otherwise text is UTF-8, also under a name that the original does not find installed and reads as C.

- **`LC_ALL`**, **`LC_COLLATE`**, **`LANG`**\
  The first one that is not empty names the locale. Two operands that are not both integers compare in its order, so that in that of a language, such as `en_US.UTF-8`, a comes before B. In C, POSIX, and C.UTF-8 the bytes decide. [sort(1)](sort.md) says where the order of a language comes from on each system. The locale also says what is in a range such as \[a-c], as [grep(1)](grep.md) says, but \[0-9] also has the other digits and fractions that are between those two there.

## Related

[test(1)](test.md), [printf(1)](printf.md)

[Manual page](../../userland/man/pages/man1/expr.1) · [All commands](README.md)
