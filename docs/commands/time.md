<!-- Written by `python3 scripts/command-pages.py` from userland/man/pages/man1/time.1. Do not edit it by hand. -->

# time

Measure elapsed time and resource use.

Compared with **GNU Time 1.9**, the version in Debian 13, in 4 of its [7 test cases](../../userland/time/suite).

> [!NOTE]
> **Limits:** Average memory fields %X, %D, %p, %K and %t return zero because those counters are not maintained.

## Examples

Show how many seconds a command takes, and how much memory in KiB.

```sh
time -f '%e %M' sort data
```

## Usage

```
time [OPTION]... COMMAND [ARG]...
```

Run COMMAND and write a resource report to standard error after it exits. Its own standard output remains separate.

## Options

- **`-v`**, **`-p`**, **`-f FORMAT`**\
  Choose a detailed report, a portable summary or custom fields. %e gives elapsed seconds, %U and %S give user and system seconds, %M peak resident size and %x exit status.

- **`-o FILE`**, **`-a`**, **`-q`**\
  Save the report to FILE, append rather than truncate with `-a` or omit the exit diagnostic with `-q`.

## Related

[timeout(1)](timeout.md), [top(1)](top.md)

[Manual page](../../userland/man/pages/man1/time.1) · [All commands](README.md)
