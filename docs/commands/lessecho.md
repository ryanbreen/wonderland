<!-- Written by `python3 scripts/command-pages.py` from userland/man/pages/man1/lessecho.1. Do not edit it by hand. -->

# lessecho

Escape metacharacters for less.

Compared with **GNU less 668**, the version in Debian 13, in all of its [4 test cases](../../userland/lessecho/suite).

## Usage

```
lessecho [-a] [-mCHAR] [-eCHAR] [WORD]...
```

Separate words with spaces. Mark special bytes with `-m` or their numeric values with `-n`. Choose an escape with `-e` or `-f` (numeric). Use `-e-` to quote words containing special bytes, or `-a` to quote every word. Choose delimiters with `-o` and `-c`, or numbers with `-p` and `-d`.

## Options

```
-a
-o ARG
-c ARG
-p ARG
-d ARG
-m ARG
-n ARG
-e ARG
-f ARG
--version
```

[Manual page](../../userland/man/pages/man1/lessecho.1) · [All commands](README.md)
