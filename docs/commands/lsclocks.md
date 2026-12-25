<!-- Written by `python3 scripts/command-pages.py` from userland/man/pages/man1/lsclocks.1. Do not edit it by hand. -->

# lsclocks

Display clock values and resolutions.

Compared with **util-linux 2.42.4** in all of its [3 test cases](../../userland/lsclocks/suite).

## Usage

```
lsclocks [-Jnr] [-o LIST] [-t CLOCK]
```

Use `-t` for a single timestamp or `-o` to choose table columns. Use `-n` to omit headings, `-r` for raw values, and `-J` for JSON. Add a process CPU clock with `-c`, a dynamic device with `-d`, or a hardware clock with `-x`.

## Options

```
-J, --json
-n, --noheadings
-o ARG, --output ARG
--output-all
-r, --raw
-t ARG, --time ARG
--no-discover-dynamic
-d ARG, --dynamic-clock ARG
--no-discover-rtc
-x ARG, --rtc ARG
-c ARG, --cpu-clock ARG
-h, --help
-V, --version
```

[Manual page](../../userland/man/pages/man1/lsclocks.1) · [All commands](README.md)
