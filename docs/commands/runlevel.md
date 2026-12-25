<!-- Written by `python3 scripts/command-pages.py` from userland/man/pages/man8/runlevel.8. Do not edit it by hand. -->

# runlevel

Report the last run level change.

Compared with **sysvinit 3.14**, the version in Debian 13, in all of its [3 test cases](../../userland/runlevel/suite).

## Examples

Print the last change in one login file.

```sh
runlevel /run/utmp
```

## Usage

```
runlevel [UTMP]
```

Read the run level record from UTMP or the live login database. Print the previous level, a space, and the current level. N in the first position means no previous level was recorded. If the live record is unavailable, use the first byte of `/var/run/runlevel` as the current level and print N for the previous level.

## Exit status

Return zero for a pair of levels. Print unknown and return one when the levels cannot be determined.

## Related

[who(1)](who.md), [utmpdump(1)](utmpdump.md), utmp(5)

[Manual page](../../userland/man/pages/man8/runlevel.8) · [All commands](README.md)
