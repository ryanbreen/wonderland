<!-- Written by `python3 scripts/command-pages.py` from userland/man/pages/man1/tones.1. Do not edit it by hand. -->

# tones

Play notes on the sound device of Breenix.

A command of our own, with no original. It has [5 test cases](../../userland/tones/suite).

**Where it works:** Linux: no · macOS: no · FreeBSD: no · Breenix: yes, with a sound device

## Examples

Hear whether the sound works.

```sh
tones
```

Play a tone of 440 Hertz for two seconds.

```sh
tones -p 440 -l 2000
```

Play a melody of three notes, the last one longer.

```sh
tones -l 150 -p 523.25 -n -p 659.26 -n -p 783.99 -l 450
```

Play two notes with a rest between them.

```sh
tones -l 200 -p 880 -n -L 0 -n -L 25
```

## Usage

```
tones [NOTE] [-n NOTE]... [-t]
```

Play one note after another on `/dev/sound`, the sound device of Breenix, and end when the last one is over. Each *NOTE* is any of `-p`, `-l`, and `-L`. Without `-p`, tones plays a scale of seven notes, which take the length and the loudness that you give.

tones is a command of Wonderland's own, made for Breenix. On other systems it says that it needs Breenix, and exits with 1.

Other programs that play at the same time are heard too. The device takes root, or the user who is logged in at the screen.

## Options

- **`-p`**, **`--pitch=HZ`**\
  The pitch of the note, from 1 to 20000 Hertz, also with a fraction. Without any `-p` the scale plays, and a note before the first `-p` has 440.

- **`-l`**, **`--length=MS`**\
  Its length in milliseconds, 1000 without it. The notes of the scale take 280 without it, and the last one 600.

- **`-L`**, **`--loudness=PERCENT`**\
  How loud it is, from 0 to 100, also with a fraction. 25 without it. A note of 0 is a rest.

- **`-n`**, **`--new`**\
  Start another note. It has the pitch, the length, and the loudness of the one before, until an option after `-n` says otherwise. A line with `-n` needs a `-p`, because the scale has no other notes.

- **`-t`**, **`--time`**\
  At the end, print when the first sample was written, in nanoseconds since the start of 1970. With a recording, this shows how late the first note was heard. Nothing is printed if every note has a length of 0.

- **`-h`**, **`--help`**\
  Show the options.

- **`-V`**, **`--version`**\
  Show the version.

## Files

- **`/dev/sound`**\
  The device. It is there on a machine whose sound device Breenix has a driver for.

## Exit status

0 if everything was played. Otherwise, 1.

## Related

[beep(1)](beep.md)

[Manual page](../../userland/man/pages/man1/tones.1) · [All commands](README.md)
