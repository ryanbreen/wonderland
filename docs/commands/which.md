<!-- Written by `python3 scripts/command-pages.py` from userland/man/pages/man1/which.1. Do not edit it by hand. -->

# which

Find executable files along the search path.

Compared with **GNU which 2.21**, the version in Debian 13, in 8 of its [11 test cases](../../userland/which/suite).

> [!NOTE]
> **Limits:** Reading shell definitions with `-i`, `--read-alias`, or `--read-functions` is refused. `--skip-alias` and `--skip-functions` cancel the respective requests.

## Examples

Print each program with this name, in the order of PATH.

```sh
which -a cat
```

## Usage

```
which [OPTION]... COMMAND...
```

Search PATH in order. A slash in the command selects a path directly. Normally print the first match for each name.

## Options

- **`-a`**, **`--all`**\
  Print later matches too.

- **`--skip-dot`**, **`--show-dot`**\
  Skip dot-prefixed directories or preserve ./ on relative matches.

- **`--skip-tilde`**, **`--show-tilde`**\
  Skip home matches and tilde directories or abbreviate home for a non-root caller.

- **`--tty-only`**\
  Apply subsequent options only on a terminal.

An option that which does not know is reported and left out.

## Related

[env(1)](env.md)

[Manual page](../../userland/man/pages/man1/which.1) · [All commands](README.md)
