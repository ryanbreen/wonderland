<!-- Written by `python3 scripts/command-pages.py` from userland/man/pages/man1/getopt.1. Do not edit it by hand. -->

# getopt

Arrange command options for a shell script.

Compared with **util-linux 2.41.5**, the version in Debian 13, in all of its [15 test cases](../../userland/getopt/suite).

## Examples

Sort the options of a script from its other arguments.

```sh
getopt -o ab: -l output: -- -a -b file text
```

## Usage

```
getopt -o SHORT [-l LONG] [OPTION]... -- ARG...
```

Describe the options before `--` and put the arguments to parse after it. Output groups options with their values, then a separator and remaining operands.

## Options

- **`-o SHORT`**, **`-l LONG`**\
  List short letters together and long names separated by commas. Append one colon for a required value or two for an optional value.

- **`-a`**, **`-n NAME`**\
  Allow long names after one dash or set the name in diagnostics.

- **`-s SHELL`**, **`-u`**\
  Choose sh or csh quoting or turn quoting off.

- **`-q`**, **`-Q`**, **`-T`**\
  Hide errors, suppress normal output or probe the interface by returning status 4.

## Related

[env(1)](env.md)

[Manual page](../../userland/man/pages/man1/getopt.1) · [All commands](README.md)
