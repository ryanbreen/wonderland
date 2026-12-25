<!-- Written by `python3 scripts/command-pages.py` from userland/man/pages/man1/nice.1. Do not edit it by hand. -->

# nice

Read niceness or adjust it for a new command.

Compared with **GNU Coreutils 9.7**, the version in Debian 13, in 7 of its [10 test cases](../../userland/nice/suite).

> [!NOTE]
> **Limits:** Breenix records niceness but does not yet use it to divide CPU time.

## Examples

Run a command with less claim to the processor. Here nice itself prints the value.

```sh
nice -n 5 nice
```

## Usage

```
nice [-n N] [COMMAND [ARG]...]
```

With no arguments print the current nice value. When starting a command add ten to the inherited value by default.

## Options

- **`-n N`**, **`--adjustment=N`**\
  Add N instead. A negative adjustment can require extra privilege.

## Related

[renice(1)](renice.md)

[Manual page](../../userland/man/pages/man1/nice.1) · [All commands](README.md)
