<!-- Written by `python3 scripts/command-pages.py` from userland/man/pages/man1/which.1. Do not edit it by hand. -->

# which

Find executable files along the search path.

Compared with **GNU which 2.21**, the version in Debian 13, in 12 of its [16 test cases](../../userland/which/suite).

## Examples

Print each program with this name, in the order of PATH.

```sh
which -a cat
```

Let which see the aliases and functions of the shell. This goes into `~/.bashrc`.

```
which() { (alias; declare -f) | command which -i --read-functions "$@"; }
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
  Skip the directories in PATH that are not absolute, such as . and bin, or print a match below the current directory with ./ if its directory in PATH, or the COMMAND, starts with a dot, as ../here does.

- **`--skip-tilde`**, **`--show-tilde`**\
  Skip home matches and tilde directories or abbreviate home for a non-root caller.

- **`--tty-only`**\
  Apply the four options above only if output is a terminal, when they come after this one.

- **`-i`**, **`--read-alias`**\
  Read the aliases that a shell prints from standard input. One of a COMMAND is printed, with the files of the commands in it below.

- **`--read-functions`**\
  Read the functions that a shell prints from standard input, and print one of a COMMAND.

- **`--skip-alias`**, **`--skip-functions`**\
  Cancel these two, wherever they stand.

- **`-v`**, **`-V`**, **`--version`**\
  Print the version.

- **`--help`**\
  Print the options.

Without `-a` an alias comes before a function, and a function before a file. An option that which does not know is reported and left out.

## Exit status

The number of names that were not found, or 255 when no name was given.

## Notes

Of an alias, the first command and those after | and & are looked for, and not those after a semicolon. The original does the same. It stops reading aliases at the first function, and misses the end of a function that ends with a redirection.

As in the original, a COMMAND that is an alias counts as not found with `-a` if there is no file with its name. Without `--read-functions`, the first line of a function is taken for an alias.

## Related

[env(1)](env.md)

[Manual page](../../userland/man/pages/man1/which.1) · [All commands](README.md)
