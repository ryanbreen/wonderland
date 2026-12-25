<!-- Written by `python3 scripts/command-pages.py` from userland/man/pages/man1/envsubst.1. Do not edit it by hand. -->

# envsubst

Fill in environment variables in text.

Compared with **GNU gettext 0.23.1**, the version in Debian 13, in 14 of its [16 test cases](../../userland/envsubst/suite).

## Examples

Fill the variables of the environment into a template.

```sh
envsubst < site.conf.in > site.conf
```

Fill in only these two, and leave all others as they are.

```sh
envsubst '$HOST $PORT' < site.conf.in
```

## Usage

```
envsubst [SHELL-FORMAT]
envsubst -v SHELL-FORMAT
```

Copy standard input to standard output. Replace each `$NAME` and `${NAME}` with the value of that environment variable. A variable that is not set gives nothing.

A NAME has letters, digits, and underscores, and does not start with a digit. Everything else stays as it is, including `${NAME:-word}` and the other forms of the shell. There is no way to quote a dollar sign. Values are copied as they are, so a `$NAME` inside one is not replaced.

With SHELL-FORMAT, replace only the variables that it refers to, in either form. Other references stay in the text. Other words in SHELL-FORMAT are ignored.

## Options

- **`-v`**, **`--variables`**\
  Print the name of each variable that SHELL-FORMAT refers to, one per line. Do not read standard input.

- **`-h`**, **`--help`**\
  Print a summary of the options.

- **`-V`**, **`--version`**\
  Print the release.

## Exit status

Exit 0 on success, and 1 after an error.

## Notes

Quote SHELL-FORMAT, or the shell replaces the variables first.

## Related

[env(1)](env.md), [gettext(1)](gettext.md), [printenv(1)](printenv.md), [sed(1)](sed.md), sh(1)

[Manual page](../../userland/man/pages/man1/envsubst.1) · [All commands](README.md)
