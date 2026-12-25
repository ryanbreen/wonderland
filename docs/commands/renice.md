<!-- Written by `python3 scripts/command-pages.py` from userland/man/pages/man1/renice.1. Do not edit it by hand. -->

# renice

Change niceness for existing processes.

Compared with **util-linux 2.41.5**, the version in Debian 13, in 8 of its [10 test cases](../../userland/renice/suite).

> [!NOTE]
> **Limits:** Breenix records niceness but does not yet use it to divide CPU time.

## Examples

Give this shell a little less claim to the processor.

```sh
renice --relative 1 -p $$
```

## Usage

```
renice [OPTION] N [-p PID | -g GROUP | -u USER]...
```

Report the old and new nice values for selected targets. Give process IDs by default. The selection switches can change the interpretation of later operands.

## Options

- **`--priority`**, **`--relative`**, **`-n`**\
  Set N directly or add N to each old value. `-n` sets an absolute value unless `POSIXLY_CORRECT` is set, when it adds N.

- **`-p`**, **`-g`**, **`-u`**\
  Choose processes, process groups, or users. A user is a name, or a number that no user has for a name.

## Related

[nice(1)](nice.md), [ionice(1)](ionice.md)

[Manual page](../../userland/man/pages/man1/renice.1) · [All commands](README.md)
