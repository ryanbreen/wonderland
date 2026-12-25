<!-- Written by `python3 scripts/command-pages.py` from userland/man/pages/man1/view.1. Do not edit it by hand. -->

# view

Open a file in the editor for reading.

Compared with **Vim 9.1.1230**, the version in Debian 13, in all of its [4 test cases](../../userland/view/suite).

## Usage

```
view [OPTIONS] [FILE ...]
```

Start vi with its read-only setting enabled. You can still move, search, select text, and change the editing buffer. An ordinary write back to FILE is refused, and `:w!` overrides that. The options are those of vi.

Type / and a pattern to search. Return starts the search and n repeats it. Leave with `:q`. If you changed the buffer and want to discard the changes, use `:q!` instead.

## Related

[vi(1)](vi.md)

[Manual page](../../userland/man/pages/man1/view.1) · [All commands](README.md)
