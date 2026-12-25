<!-- Written by `python3 scripts/command-pages.py` from userland/man/pages/man1/setterm.1. Do not edit it by hand. -->

# setterm

Change terminal settings.

Compared with **util-linux 2.41.5**, the version in Debian 13, in all of its [23 test cases](../../userland/setterm/suite).

## Usage

```
setterm [--term type] [setting ...]
```

Use TERM unless `--term` selects a different terminal description. Write the selected controls to standard output.

Use `--cursor`, `--linewrap`, `--bold`, `--reverse`, or `--underline` with on or off. Use `--foreground` and `--background` with a color name or default. Use `--clear` with all or rest to erase the screen or the area after the cursor. Use `--reset` to request the terminal reset sequence. On a console, `--blank` followed by minutes sets the idle timeout. Zero disables blanking. `--blank` force blanks the console now, `--blank` poke unblanks it, and `--blank` with no value prints the number of the blanked console, or 0 when none is blanked.

## Notes

`--blank` force, poke, and the query use the TIOCLINUX requests of ioctl\_console(2) on standard input, which Breenix serves on its consoles. When standard input is not a console, setterm prints "cannot force blank", "cannot force unblank", or "cannot get blank status" with the reason, and still exits 0, as util-linux's setterm does. The other settings on the same command line are still written. `--powersave` is not supported: setterm reports "invalid option or argument" and exits 1.

[Manual page](../../userland/man/pages/man1/setterm.1) · [All commands](README.md)
