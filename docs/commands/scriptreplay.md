<!-- Written by `python3 scripts/command-pages.py` from userland/man/pages/man1/scriptreplay.1. Do not edit it by hand. -->

# scriptreplay

Play a terminal recording using its timing log.

Compared with **util-linux 2.41.5**, the version in Debian 13, in all of its [9 test cases](../../userland/scriptreplay/suite).

## Examples

Play it again, twice as fast.

```sh
scriptreplay -t demo.time -s demo.out -d 2
```

## Usage

```
scriptreplay -t TIMING [-s FILE] [-d FACTOR]
```

Read delays and byte counts from TIMING and send the corresponding parts of the recording to the terminal. Playback does not run the recorded commands.

## Options

- **`-s FILE`**\
  Read terminal output from FILE. The default is typescript.

- **`-d FACTOR`**\
  Divide the delays by FACTOR. A value of 2 plays at double speed.

- **`-m SECONDS`**\
  Limit a single pause to SECONDS. This shortens idle stretches without changing the pace of typing between them.

## Related

[script(1)](script.md)

[Manual page](../../userland/man/pages/man1/scriptreplay.1) · [All commands](README.md)
