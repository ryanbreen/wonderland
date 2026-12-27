<!-- Written by `python3 scripts/command-pages.py` from userland/man/pages/man1/c++filt.1. Do not edit it by hand. -->

# c++filt

Decode Itanium C++ symbol names.

Compared with **GNU Binutils 2.44**, the version in Debian 13, in all of its [6 test cases](../../userland/cxxfilt/suite).

> [!NOTE]
> **What's missing:** C++ names with parameter packs or `decltype`, and the newer names of Rust. It leaves them as they are.
>
> **Limits:** The decoder handles common types, functions, methods, templates, operators, and special names. Complex template expressions, other mangling styles, and response files are unsupported.

## Examples

Turn a symbol of a C++ program into the name in its source.

```sh
c++filt _ZN4List3addEi
```

Show the symbols of a program with readable names, without the types of their arguments.

```sh
nm app | c++filt -p
```

## Usage

```
c++filt [OPTIONS] [NAME...]
```

Each operand is a complete name. Without operands, the filter reads standard input and tries each run of letters, digits, underscores, dollar signs, and periods. It copies delimiters and unrecognized names unchanged. This lets the filter preserve surrounding assembly text.

## Options

- **`-_`**, **`--strip-underscore`**\
  Remove one extra leading underscore before decoding.

- **`-n`**, **`--no-strip-underscore`**\
  Use the exact input name.

- **`-p`**, **`--no-params`**\
  Omit the function signature.

- **`-t`**, **`--types`**\
  Try type encodings too. This may change ordinary single-letter words.

- **`-i`**, **`--no-verbose`**\
  Use short spellings for standard string and stream types.

- **`-s STYLE`**, **`--format=STYLE`**\
  Select auto or gnu-v3. Both use the Itanium C++ grammar.

- **`-r`**, **`-R`**\
  Raise or restore the nesting limit. Input depth and expansion size remain bounded even with `-r`.

- **`--help`**, **`--version`**\
  Display usage or the version.

## Related

[addr2line(1)](addr2line.md), [nm(1)](nm.md)

[Manual page](../../userland/man/pages/man1/c++filt.1) · [All commands](README.md)
