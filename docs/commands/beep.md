<!-- Written by `python3 scripts/command-pages.py` from userland/man/pages/man1/beep.1. Do not edit it by hand. -->

# beep

Ring the terminal bell.

Not compared with an original yet. It has [2 test cases](../../userland/beep/suite).

> [!NOTE]
> **What's missing:** The speaker. It rings the terminal's bell, whatever pitch you ask for.
>
> **Limits:** The command does not drive a speaker. The frequency of `-f` is checked, and nothing else is done with it: the pitch is the terminal's.

## Usage

```
beep [-f HZ] [-l MS] [-r COUNT] [-d MS | -D MS]
```

Write BEL, the bell character, to standard output for each repetition. The terminal decides how it sounds, if it sounds at all.

Set the length of each repetition in milliseconds with `-l`. Use `-r` for the repetition count. Each bell occupies the requested time slot. Use `-d` for the gap between slots, or `-D` to include a final gap. Defaults are 200 milliseconds, one repetition, and a 100 millisecond gap.

## Related

console\_ioctl(2)

[Manual page](../../userland/man/pages/man1/beep.1) · [All commands](README.md)
