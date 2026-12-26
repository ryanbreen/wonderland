<!-- Written by `python3 scripts/command-pages.py` from userland/man/pages/man1/beep.1. Do not edit it by hand. -->

# beep

Play tones on the speaker.

Compared with **beep 1.4.9**, the version in Debian 13, in all of its [4 test cases](../../userland/beep/suite).

**Where it works:** Linux: yes · macOS: only the terminal's bell · FreeBSD: only the terminal's bell · Breenix: yes, with a sound device

> [!NOTE]
> See [Limits](#limits) for what is missing or different.

**On this page:** [Examples](#examples) · [Usage](#usage) · [Options](#options) · [Limits](#limits) · [Environment](#environment) · [Exit status](#exit-status) · [Notes](#notes) · [Related](#related)

## Examples

Say that a long job is done.

```
make; beep
```

Play three short, high tones.

```sh
beep -f 2000 -l 50 -r 3
```

Play a melody.

```sh
beep -f 523 -l 150 -n -f 659 -l 150 -n -f 784 -l 300
```

Beep for each failed login that arrives in a log.

```sh
tail -f /var/log/auth.log | grep --line-buffered Failed | beep -f 1000 -r 2 -s
```

## Usage

```
beep [-e DEVICE] [--verbose] [TONE] [-n TONE]...
```

Play one or more tones on the speaker of the machine, to say that something is done or went wrong. Each *TONE* is any of `-f`, `-l`, `-r`, `-d`, `-D`, `-s`, and `-c`, and what it does not name has the usual value. The last use of an option counts.

On Linux, beep uses the first of these that it can open and that plays tones:

- `/dev/input/by-path/platform-pcspkr-event-spkr`, which is there while the kernel's pcspkr module is loaded. Its permissions decide who may beep.
- `/dev/tty0` and `/dev/vc/0`, the console that is shown. It takes root, or a login on it.

If there is none, beep says "Could not open any device", and exits 1. That is what happens on a machine without a speaker, and without pcspkr, unless you are root.

On Breenix, beep uses `/dev/sound`, which is there on a machine with a sound device that Breenix has a driver for, or else `/dev/tty0`, the console. Both take root, or the user who owns the seat, and play a soft tone.

Where Breenix lets it use neither, and on macOS and FreeBSD, which have no such device, beep rings the terminal's bell, and the terminal decides how it sounds, if it sounds at all. With `-e` it rings nothing, and fails.

## Options

### For one tone

- **`-f HZ`**\
  The pitch in Hertz, up to 20000. Without it, or with 0, it is 440. A fraction is rounded.

- **`-l MS`**\
  The length in milliseconds, 200 without it.

- **`-r COUNT`**\
  How many times the tone plays, 1 without it.

- **`-d MS`**\
  The pause between two of them in milliseconds, 100 without it.

- **`-D MS`**\
  The same, and a pause after the last one too.

- **`-s`**\
  Copy standard input to standard output, and play the tone after each line.

- **`-c`**\
  The same, and play it after each character, as soon as it comes. One that takes several bytes counts as several.

Lengths, pauses, and counts go up to 300000.

### For all tones

- **`-n`**, **`--new`**\
  Start another tone. What came before `-n` does not count for it.

- **`-e`**, **`--device=DEVICE`**\
  Use this event device, console, or sound device of Breenix, and look for no other. macOS and FreeBSD have none that plays, so there this is an error, with status 1.

- **`--verbose`**, **`--debug`**\
  Say which device plays, and what, on standard output.

- **`-h`**, **`--help`**\
  Show the options.

- **`-V`**, **`-v`**, **`--version`**\
  Show the version.

## Limits

- The terminal's bell has a pitch of its own, so where beep rings that, it checks `-f`, and does nothing else with it.
- A console and `/dev/sound` play no tone under 19 Hertz, and take a lower one for 18.
- Two beeps at once share one speaker, and the one that ends first silences it. On `/dev/sound` each has its own tone.
- A tone plays on if `kill -KILL` or `kill -STOP` hits beep during it, because no program can act on those. Another `beep` silences it. `/dev/sound` falls silent when beep is killed.

## Environment

- **`BEEP_LOG_LEVEL`**\
  A number from 1 to 999 does what `--verbose` does.

## Exit status

0 if everything was played. Otherwise, 1.

## Notes

On Linux and Breenix, beep does not run with root's rights through `sudo`, or as a setuid program, as the original does not. Give yourself access to the device instead.

The errors about devices go to standard output, as the original's do. With `-s` and `-c`, the bell goes to standard error, so that the copy is exact.

Some things differ from the original beep on purpose:

- A line may have any length and any bytes. The original drops the rest of a line after a null byte, and plays the tone twice for a line over 4095 bytes.
- If standard input cannot be read, or standard output not written, beep says so and exits 1. The original exits 0.
- Ctrl+C ends beep at once, also while `-s` waits for a line.
- Ctrl+Z, Ctrl+\\, a hangup, and other signals that stop or end beep silence the speaker first. The original leaves its tone playing. After Ctrl+Z, `fg` plays the rest of it.
- Input is copied as it comes. The original waits for the end of a line, also with `-c`.
- `-h` and `-V` also work with sudo, and what `--verbose` says has other words.

## Related

[wall(1)](wall.md)

[Manual page](../../userland/man/pages/man1/beep.1) · [All commands](README.md)
