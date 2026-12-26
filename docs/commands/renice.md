<!-- Written by `python3 scripts/command-pages.py` from userland/man/pages/man1/renice.1. Do not edit it by hand. -->

# renice

Change niceness for existing processes.

Compared with **util-linux 2.41.5**, the version in Debian 13, in 10 of its [12 test cases](../../userland/renice/suite).

> [!NOTE]
> See [Limits](#limits) for what is missing or different.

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
  Set N directly or add N to each old value. `-n` sets an absolute value unless `POSIXLY_CORRECT` is set, when it adds N. An empty N is 0, and one that is out of range stands for the nearest value.

- **`-p`**, **`-g`**, **`-u`**\
  Choose processes, process groups, or users. A user is a name, or a number that no user has for a name. Without an ID behind it, the option does nothing.

## Limits

An empty ID, or one above 2147483647, is refused. The original takes an empty one for 0, which is renice itself, or with `-g` the process group of the caller, and it cuts off large ones, also for N, so that 4294967300 is 4 there and 19 here.

Breenix records niceness but does not yet use it to divide CPU time.

## Related

[nice(1)](nice.md), [ionice(1)](ionice.md)

[Manual page](../../userland/man/pages/man1/renice.1) · [All commands](README.md)
