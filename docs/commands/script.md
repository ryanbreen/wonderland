<!-- Written by `python3 scripts/command-pages.py` from userland/man/pages/man1/script.1. Do not edit it by hand. -->

# script

Record a terminal session.

Compared with **util-linux 2.41.5**, the version in Debian 13, in all of its [14 test cases](../../userland/script/suite).

## Examples

Record what a command shows, and when.

```sh
script -q -c 'stty size' -T demo.time demo.out
```

## Usage

```
script [-aqe] [-c COMMAND] [-T TIMING] [FILE]
```

Run a shell on a pseudo-terminal and copy its output to FILE. The default file is typescript. End the session by exiting the shell.

## Options

- **`-c COMMAND`**\
  Run a single command in place of the interactive session.

- **`-a`**\
  Add output after the existing recording.

- **`-q`**\
  Omit the start and finish messages on the terminal.

- **`-e`**\
  Return the recorded command's exit status. Without it, script returns 0 when the session ends, even when the shell could not start.

- **`-T TIMING`**\
  Save a separate record of the delays and byte counts for scriptreplay.

- **`-t[TIMING]`**\
  Do the same in the classic format, on standard error when no file is attached.

- **`-O FILE`**\
  Name the output log.

- **`-I FILE`**\
  Save the input in FILE.

- **`-B FILE`**\
  Save input and output together in FILE.

- **`-m FORMAT`**\
  Write the timing record in the classic or the advanced format.

- **`-E WHEN`**\
  Echo input on the terminal: always, never, or auto.

- **`-o SIZE`**\
  Stop when the logs pass SIZE bytes. K, M, and G multiply by powers of 1024.

- **`-f`**\
  Write each record to the log as soon as it arrives.

- **`--force`**\
  Let the default log, typescript, be a link.

Input logs made with `-I` or `-B` can include passwords typed while echo was off. Use an output log alone when recording a demonstration.

When nobody reads the output any more, as in script log | head `-5`, script ends the session and itself. The log is then whole, and the terminal is as it was. The original leaves the terminal raw, and can lose the end of the log. When the caller ignores SIGPIPE, the session goes on, and the log gets all of it, as with the original.

## Environment

- **`SHELL`**\
  The shell to run. Without it, script runs `/bin/sh`, whatever shell the account has in `/etc/passwd`. When the named file is missing or not executable, script looks for the last part of its name in PATH. When that fails too, the terminal and the log both say why, and the session ends with status 1.

[Manual page](../../userland/man/pages/man1/script.1) · [All commands](README.md)
